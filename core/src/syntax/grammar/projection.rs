//! Compilation of authored lowering evidence into the deployed plan's edge ordinals.
//!
//! The lowering already carries everything a good parser error needs — which relation
//! makes a symbol required at a position, and the byte span of that construct in the
//! grammar source — but it lives in the generator process and is keyed by authored node
//! identities. The deployed runtime artifact is keyed by plan-local ordinals. This
//! module is the single, tested bridge between those identity domains.
//!
//! The bridge is the **edge emission loop itself**: [`crate::pilot::elr1::pilot`] walks
//! the authored topology (`BasicGrammar::node_keys` order) and pushes each deployed
//! edge, so consulting [`LoweredGrammar::transitions`] at the push site — keyed by the
//! authored `(from, terminal, to)` triple that loop already holds, with the record
//! keyed by the ordinal `edges.len()` the loop is about to produce — joins authored to
//! deployed identity with no re-derived coordinate and no parallel walk that could
//! drift. An earlier revision re-derived node ordinals in a separate compilation pass
//! and cross-checked node counts and per-node owning rules against the plan; that
//! checker was load-bearing only because the join happened away from the emission
//! site, and it was deleted when the join moved to where the ordinals are made.
//!
//! The identity lattice, stated exactly:
//!
//! * A plan **node id** is the ordinal of that authored [`GrammarNodeKey`] in
//!   [`BasicGrammar::node_keys`] order — the enumeration the runtime projection
//!   itself iterates, so author and deployment cannot disagree.
//! * A plan **edge ordinal** is the index in the deployed `plan.grammar.edges` array —
//!   the same `Vec` the emission loop pushes into, taken before each push.
//! * The join key is the exact topology triple. An authored
//!   `(from_key, Terminal(name), to_key)` corresponds to the plan edge
//!   `(node_id(from_key), RuntimeSymbol::Terminal(name), node_id(to_key))`, and both
//!   sides of that equation are in scope at the emission site.
//!
//! Scope, stated rather than hidden: **terminal edges only**. An expectation that a
//! *component* may appear at a coordinate is justified by call/return reachability
//! across component boundaries — origin-sensitive evidence this derived artifact does
//! not carry — so component coordinates receive no record and the runtime evaluator
//! reports them `Unavailable`, which is the documented degradation, not an
//! approximation. Two facts worth keeping together: `LoweredGrammar::transitions`
//! keys nonterminal moves as `Nonterminal { name, target: SourceRuleId }`, and that
//! authored rule identity exists only in the lowering's `source_to_rule`/`rule_to_source`
//! maps — a rebuild of transition keys from `BasicGrammar` alone is *impossible* and
//! any such walk silently invents identities. Even with the lowering in hand, the
//! reachability requirement above is what actually bars component records; the
//! keying fact only says why no cheaper shortcut exists.
//!
//! Terminal-only coverage is exactly what the two initial case classes require: a
//! missing terminal inside an authored sequence, and a missing repetition separator.

use std::collections::BTreeMap;

use crate::recognizer::{EvidenceGrade, ProjectionEntry, RelationKind};

use super::candidate::PositionSymbol;
use super::positions::RelationCause;
use super::publish::LoweredGrammar;
use crate::graph::grammar::GrammarNodeKey;

/// Counts, per authored topology node, how many source occurrences map to it.
///
/// This is the inverted `LoweredGrammar::states` map (`OccurrenceId → GrammarNodeKey`).
/// A node fed by exactly one occurrence has a unique source correspondence — opening its
/// authored position lands on one grammar span — while a count above one marks where
/// lowering merged authored positions, which is precisely when naming a single span
/// would overstate certainty. Computed once per projection compilation, not per edge.
pub(crate) fn authored_occurrence_counts(
	lowered: &LoweredGrammar,
) -> BTreeMap<GrammarNodeKey, usize> {
	let mut counts: BTreeMap<GrammarNodeKey, usize> = BTreeMap::new();
	for key in lowered.states.values() {
		*counts.entry(*key).or_insert(0) += 1;
	}
	counts
}

/// Authored relation records justifying one emitted plan edge, or none.
///
/// Called from the runtime projection's edge emission loop with the authored triple it
/// is deploying and the ordinal that deployment is about to assign. One record per
/// *distinct* authored relation cause: identical causes the publisher merged (same kind,
/// same span) collapse by identity — that is deduplication, not selection — while
/// genuinely distinct relations all travel, because deciding among them at the edge
/// would be the runtime inventing a relation no author wrote (the evaluator reports
/// divergence as contested support instead).
///
/// The grade is this module's judgement, not the runtime's: `Exact` requires a single
/// distinct authored relation **and** both endpoint nodes having unique source
/// correspondence ([`authored_occurrence_counts`] with count one, the `states`/
/// `state_origins` domain). A single recorded cause alone proves neither — merged
/// lowering leaves one cause at a shared endpoint — so endpoint uniqueness is checked
/// separately and its failure degrades to `Approximate`, never the reverse.
pub(crate) fn authored_records(
	lowered: &LoweredGrammar,
	occurrences: &BTreeMap<GrammarNodeKey, usize>,
	from: GrammarNodeKey,
	terminal: &str,
	to: GrammarNodeKey,
	edge: u32,
) -> Vec<ProjectionEntry> {
	let Some(causes) =
		lowered.transitions.get(&(from, PositionSymbol::Terminal(terminal.to_owned()), to))
	else {
		// No authored transition justifies this edge: absence is emitted as absence.
		// (Nonterminal edges never appear here because the caller only asks for terminal
		// edges; see the module scope note.)
		return Vec::new();
	};
	let mut distinct: Vec<(RelationKind, u32, u32)> = Vec::new();
	for cause in causes {
		let kind = relation_of(cause);
		let (start, end) = span_of(cause);
		if !distinct.iter().any(|seen| *seen == (kind, start, end)) {
			distinct.push((kind, start, end));
		}
	}
	if distinct.is_empty() {
		return Vec::new();
	}
	let unique_endpoints = occurrences.get(&from) == Some(&1) && occurrences.get(&to) == Some(&1);
	let grade = match distinct.len() {
		1 if unique_endpoints => EvidenceGrade::Exact,
		_ => EvidenceGrade::Approximate,
	};
	distinct
		.into_iter()
		.map(|(relation, start, end)| ProjectionEntry {
			edge,
			relation,
			grade,
			grammar_span: crate::recognizer::GrammarSpan { start, end },
		})
		.collect()
}

/// The authored relation kind, in the deployed artifact's vocabulary.
///
/// Total over [`RelationCause`]: every authored distinction the runtime can phrase
/// survives (enclosures and loop kinds stay separate), and a future lowering cause with
/// no deployed phrasing must be mapped or a version bump issued here — there is
/// deliberately no catch-all that would absorb a new relation into an old label.
fn relation_of(cause: &RelationCause) -> RelationKind {
	match cause {
		RelationCause::RootFirst { .. } => RelationKind::RootFirst,
		RelationCause::SequenceBoundary { .. } => RelationKind::SequenceBoundary,
		RelationCause::RepeatLoop { .. } => RelationKind::RepeatLoop,
		RelationCause::OneOrMoreLoop { .. } => RelationKind::OneOrMoreLoop,
		RelationCause::RootLast { .. } => RelationKind::RootLast,
		RelationCause::RootNullable { .. } => RelationKind::RootNullable,
		RelationCause::AlternativeBranch { .. } => RelationKind::AlternativeBranch,
		RelationCause::OptionalEnclosure { .. } => RelationKind::OptionalEnclosure,
		RelationCause::GroupEnclosure { .. } => RelationKind::GroupEnclosure,
		RelationCause::RepeatEnclosure { .. } => RelationKind::RepeatEnclosure,
		RelationCause::OneOrMoreEnclosure { .. } => RelationKind::OneOrMoreEnclosure,
		// A counted repetition's causes cannot reach the grammar projection: the
		// textual grammar language has no count syntax, which the candidate walk
		// and the lowering's nullability probe enforce with the same boundary. A
		// future grammar count must add the deployed `RelationKind` vocabulary and
		// issue the artifact version bump this function's contract requires.
		RelationCause::CountedCopyBoundary { .. }
		| RelationCause::CountedRepetitionEnclosure { .. } => {
			unreachable!("grammar source has no counted repetition")
		}
	}
}

fn span_of(cause: &RelationCause) -> (u32, u32) {
	let span = match cause {
		RelationCause::RootFirst { span, .. }
		| RelationCause::SequenceBoundary { span, .. }
		| RelationCause::RepeatLoop { span, .. }
		| RelationCause::OneOrMoreLoop { span, .. }
		| RelationCause::RootLast { span, .. }
		| RelationCause::RootNullable { span, .. }
		| RelationCause::AlternativeBranch { span, .. }
		| RelationCause::OptionalEnclosure { span, .. }
		| RelationCause::GroupEnclosure { span, .. }
		| RelationCause::RepeatEnclosure { span, .. }
		| RelationCause::OneOrMoreEnclosure { span, .. }
		| RelationCause::CountedCopyBoundary { span, .. }
		| RelationCause::CountedRepetitionEnclosure { span, .. } => span,
	};
	// Authored spans are half-open UTF-8 byte offsets in the grammar source and fit
	// the artifact's u32 offsets by construction of the source validator; a source
	// beyond 4 GiB is rejected earlier, so no truncation can occur here.
	(span.start as u32, span.end as u32)
}

#[cfg(test)]
mod tests {
	use crate::parser::ParserPlan;
	use crate::recognizer::{
		ArtifactError, EvidenceGrade, EvidenceSupport, ExcerptError, LoadedArtifact,
		ProjectionCapability, RelationKind, RuntimeLookahead, RuntimePlan, RuntimeTokenSource,
		ValidatedPlan, encode_artifact, parse_runtime_plan, parse_with_failure_context,
	};

	struct Tokens(Vec<String>);
	impl RuntimeTokenSource for Tokens {
		fn peek(&mut self) -> Option<&str> { self.0.first().map(String::as_str) }
		fn bump(&mut self) { self.0.remove(0); }
	}

	const SEQUENCE: &str = "axiom Start\nterminal A\nterminal B\nStart = A B\n";
	const LIST: &str =
		"axiom List\nterminal L\nterminal X\nterminal S\nterminal R\nList = L X (S X)* R\n";

	/// The reduce-before-shift demonstration grammar: `[ 1 , 2 3 ]` fails one item
	/// past the separator with the completed `Item -> NUMBER *` survivor.
	const LIST_DEMO: &str =
		"axiom List;\nterminal NUMBER;\nList = \"[\" Item (\",\" Item)* \"]\";\nItem = NUMBER;\n";

	/// Builds through the diagnostics pipeline, encodes with the sidecar and loads it
	/// back, so every assertion below runs over the exact deployed bytes a consumer
	/// receives.
	fn deploy(source: &str) -> (String, LoadedArtifact) {
		let parser = ParserPlan::build_with_diagnostics(source).expect("test grammar compiles");
		let bytes = parser.runtime_artifact_bytes_with_diagnostics().expect("sidecar artifact encodes");
		let loaded = LoadedArtifact::from_bytes(&bytes).expect("artifact decodes and verifies");
		assert!(
			matches!(loaded.projection(), ProjectionCapability::Available(_)),
			"an artifact encoded with the sidecar must decode with a verified capability"
		);
		(source.to_string(), loaded)
	}

	fn diagnose(loaded: &LoadedArtifact, tokens: &[&str]) -> crate::recognizer::Diagnostic {
		let mut source = Tokens(tokens.iter().map(|token| (*token).to_string()).collect());
		let outcome = parse_with_failure_context(loaded.plan(), &mut source, None);
		assert!(outcome.result.is_err(), "fixture must reach a failing configuration");
		let context = outcome.failure.expect("failure context captured");
		// The bound explain path: plan, capability and context cannot come from
		// different artifacts, and a foreign context would be refused here.
		loaded.explain(&context).expect("deployment carries a verified capability")
	}

	/// The plain entry point's typed expectation for the same input: the executor's
	/// own error value, against which the diagnostic's primary set must be equal.
	fn plain(loaded: &LoadedArtifact, tokens: &[&str]) -> crate::recognizer::ParseError {
		let mut source = Tokens(tokens.iter().map(|token| (*token).to_string()).collect());
		parse_runtime_plan(loaded.plan(), &mut source, None)
			.expect_err("fixture must reach a failing configuration")
	}

	/// The authored pointer behind any covered support, so attribution assertions do
	/// not silently depend on a fixture happening to be fully covered.
	fn covered_pointer(support: &EvidenceSupport) -> &crate::recognizer::AuthoredPointer {
		match support {
			EvidenceSupport::Grounded { pointer, .. }
			| EvidenceSupport::PartiallyCovered { pointer, .. } => pointer,
			other => panic!("expected covered support, got {other:?}"),
		}
	}

	#[test]
	fn a_missing_terminal_inside_an_authored_sequence_names_its_exact_occurrence() {
		let (source, loaded) = deploy(SEQUENCE);
		let diagnostic = diagnose(&loaded, &["A"]);
		assert_eq!(diagnostic.expected, vec![RuntimeLookahead::Terminal("B".to_string())]);
		// Contract, not coincidence: the diagnostic's primary expectation equals the
		// executor's own typed expectation for the identical run.
		assert_eq!(diagnostic.expected, plain(&loaded, &["A"]).expected_atoms);
		// One viable candidate expects B; that is the executor's local fact and the
		// whole requirement this diagnostic asserts. The deleted obligation layer
		// used to rephrase the same fact as `Mandatory` — same atoms, no new
		// information, one more authority to keep honest, so the evidence rows carry
		// it directly now.
		let row = &diagnostic.evidence[..];
		let entry = row
			.iter()
			.find(|entry| entry.atom == RuntimeLookahead::Terminal("B".to_string()))
			.expect("B is reported with its support row");
		let pointer = covered_pointer(&entry.support);
		assert_eq!(pointer.grade, EvidenceGrade::Exact);
		assert_eq!(pointer.owner, "Start");
		assert_eq!(pointer.relation, RelationKind::SequenceBoundary);
		// Grammar-source byte spans, extractable from the authored text on exact
		// bounds: the reported span is where the author wrote the requirement — the
		// sequence itself, which is what a user must see to locate it, not just a
		// bare token occurrence.
		assert_eq!(
			&source[pointer.grammar_span.start as usize..pointer.grammar_span.end as usize],
			"A B"
		);
	}

	#[test]
	fn a_missing_repetition_separator_is_attributed_to_the_repeat_operator() {
		let (source, loaded) = deploy(LIST);
		// `L X S X X` — one repetition completed; at the loop coordinate another item
		// requires S, and the closing R is the alternative escape.
		let diagnostic = diagnose(&loaded, &["L", "X", "S", "X", "X"]);
		assert_eq!(diagnostic.expected, plain(&loaded, &["L", "X", "S", "X", "X"]).expected_atoms);
		assert!(diagnostic.expected.contains(&RuntimeLookahead::Terminal("S".to_string())));
		let separator = diagnostic
			.evidence
			.iter()
			.find(|entry| entry.atom == RuntimeLookahead::Terminal("S".to_string()))
			.expect("S is reported with evidence");
		let pointer = covered_pointer(&separator.support);
		assert_eq!(pointer.grade, EvidenceGrade::Exact);
		assert_eq!(pointer.relation, RelationKind::RepeatLoop);
		assert_eq!(
			&source[pointer.grammar_span.start as usize..pointer.grammar_span.end as usize],
			"(S X)*"
		);
		// The escape keeps its *own* row with its own authored position — the two
		// expectations were never merged, which is the v2 shape replacing `OneOf`.
		let escape = diagnostic
			.evidence
			.iter()
			.find(|entry| entry.atom == RuntimeLookahead::Terminal("R".to_string()))
			.expect("the closing alternative is reported with its own evidence");
		let escape_pointer = covered_pointer(&escape.support);
		assert_eq!(escape_pointer.relation, RelationKind::SequenceBoundary);
		assert_eq!(
			&source[escape_pointer.grammar_span.start as usize..escape_pointer.grammar_span.end as usize],
			"L X (S X)* R"
		);
	}

	#[test]
	fn recognition_only_deployment_parses_and_invents_no_evidence_channel() {
		let parser = ParserPlan::build(SEQUENCE).expect("test grammar compiles");
		let plain = parser.runtime_artifact_bytes().expect("plan-only artifact encodes");
		let validated = ValidatedPlan::from_bytes(&plain).expect("plan-only decodes");
		let mut accepted = Tokens(vec!["A".to_string(), "B".to_string()]);
		crate::recognizer::parse_runtime_plan(&validated, &mut accepted, None)
			.expect("the sidecar is not required for recognition");
		let loaded = LoadedArtifact::from_bytes(&plain).expect("plan-only loads");
		assert!(matches!(loaded.projection(), ProjectionCapability::Absent), "no section, no evidence");
		// The failure path keeps working with no capability: expectations come from
		// the executor and stay fully available; explain refuses typed-absence rather
		// than inventing an authored story — the guarantee the obligation-invention
		// test carried, now asserted where no obligation authority exists to invent.
		let mut failing_input = Tokens(vec!["A".to_string(), "C".to_string()]);
		let outcome = parse_with_failure_context(loaded.plan(), &mut failing_input, None);
		assert!(outcome.result.is_err());
		let context = outcome.failure.expect("failure context captured");
		assert_eq!(
			loaded.explain(&context),
			Err(crate::recognizer::ExplainBlocked::Absent),
			"absence is reported as absence, not as empty evidence"
		);
		assert!(
			context
				.static_row(loaded.plan().as_plan())
				.contains(&RuntimeLookahead::Terminal("B".to_string()))
		);
	}

	#[test]
	fn a_projection_paired_with_a_foreign_plan_is_refused_at_production() {
		let sequence = ParserPlan::build_with_diagnostics(SEQUENCE).expect("sequence compiles");
		let list = ParserPlan::build(LIST).expect("list compiles");
		let foreign =
			sequence.runtime_artifact_bytes_with_diagnostics().expect("sequence sidecar encodes");
		let foreign_loaded = LoadedArtifact::from_bytes(&foreign).expect("decodes");
		let ProjectionCapability::Available(projection) = foreign_loaded.projection() else {
			panic!("the sequence artifact deployed its projection")
		};
		let foreign_bytes = list.runtime_artifact_bytes().expect("list plan encodes");
		let foreign_plan = RuntimePlan::from_bytes(&foreign_bytes).expect("list plan decodes");
		// Domain-compatible in shape, foreign by digest — and the producer refuses by
		// name: a self-caught inconsistency, not a transport complaint.
		assert!(
			matches!(
				encode_artifact(&foreign_plan, Some(projection)),
				Err(ArtifactError::ProducerRejected(
					"projection plan_digest does not match the plan being encoded"
				))
			),
			"a producer cannot even write a mismatched plan/projection pair, and says so"
		);
	}

	#[test]
	fn the_ordinary_build_ships_no_evidence_and_is_byte_identical() {
		// The zero-evidence ordinary path, executed byte-exact: `build` allocates no
		// projection state, so even the *diagnostics-shaped* encoder emits exactly the
		// recognition-only envelope. Documentation may claim the ordinary deployment
		// carries no sidecar only because this test pins it.
		let parser = ParserPlan::build(LIST).expect("test grammar compiles");
		let plain = parser.runtime_artifact_bytes().expect("plan-only artifact encodes");
		let shaped = parser
			.runtime_artifact_bytes_with_diagnostics()
			.expect("diagnostics-shaped encoding of an evidence-free plan");
		assert_eq!(plain, shaped, "no authored entries means no section bytes at all");
		let loaded = LoadedArtifact::from_bytes(&shaped).expect("loads");
		assert!(matches!(loaded.projection(), ProjectionCapability::Absent));
	}

	#[test]
	fn identical_plan_different_source_is_refused_by_excerpt_not_by_digest() {
		// The identity lattice, executed: two authored sources that differ only in
		// inter-token whitespace lower to one *byte-identical* plan payload — the
		// executable identity cannot tell them — while their authored spans index
		// different byte sequences. Excerpt rendering is where the source axis
		// answers, and it refuses the near-miss text rather than quoting wrong bytes.
		let spaced = "axiom Start\nterminal A\nterminal B\nStart  =  A B\n";
		let (source, loaded) = deploy(SEQUENCE);
		let spaced_parser =
			ParserPlan::build_with_diagnostics(spaced).expect("whitespace variant compiles");
		let own_plan =
			ParserPlan::build(SEQUENCE).unwrap().runtime_artifact_bytes().expect("plan encodes");
		let spaced_plan = spaced_parser.runtime_artifact_bytes().expect("variant plan encodes");
		assert_eq!(
			own_plan, spaced_plan,
			"whitespace outside the topology must not move executable identity"
		);
		let sep = source.find('A').expect("fixture source names A") as u32;
		let span = crate::recognizer::GrammarSpan { start: sep, end: sep + 1 };
		assert_eq!(loaded.authored_excerpt(&source, span).unwrap(), "A");
		assert_eq!(
			loaded.authored_excerpt(spaced, span),
			Err(ExcerptError::SourceMismatch),
			"the plan digest agrees across both texts, which is exactly why excerpting checks the source digest"
		);
		// The variant's own deployment quotes its own text: both snapshots are valid,
		// only cross-quoting is refused.
		let spaced_bytes =
			spaced_parser.runtime_artifact_bytes_with_diagnostics().expect("variant sidecar encodes");
		let spaced_loaded = LoadedArtifact::from_bytes(&spaced_bytes).expect("loads");
		let spaced_sep = spaced.find('A').expect("variant names A") as u32;
		assert_eq!(
			spaced_loaded
				.authored_excerpt(
					spaced,
					crate::recognizer::GrammarSpan { start: spaced_sep, end: spaced_sep + 1 }
				)
				.unwrap(),
			"A"
		);
	}

	#[test]
	fn a_boundary_whose_continuation_passes_through_a_reduction_reports_the_row() {
		// `List = "[" Item ("," Item)* "]"` fed `[ 1 , 2 3 ]`: the failure sits one
		// item past the separator, where the surviving candidate is the completed
		// child-rule item `Item → NUMBER •`. Consuming `,` or `]` from here goes
		// through the reduction of `Item` first, so the plan's `candidate_flows` —
		// the direct-transition relation — has no rows at that node at all. The
		// boundary's consumables are still exactly the action row, which is what the
		// executor's dispatch consulted to reject `3`, and authored attribution
		// covers direct transitions — so the rows report their support honestly as
		// unavailable rather than borrowing the pointer from the pre-reduction node.
		let (_source, loaded) = deploy(LIST_DEMO);
		let input = &["[", "NUMBER", ",", "NUMBER", "NUMBER"];
		let diagnostic = diagnose(&loaded, input);
		let error = plain(&loaded, input);
		// Equality with the executor's own typed expectation, and the atoms the
		// boundary really takes:
		assert_eq!(diagnostic.expected, error.expected_atoms);
		assert_eq!(
			diagnostic.expected,
			vec![RuntimeLookahead::Terminal(",".into()), RuntimeLookahead::Terminal("]".into())]
		);
		// Every expected atom keeps a row for every surviving group with complete
		// coordinates; liveness of an authored edge is the flow relation's answer,
		// and at this reduction boundary it honestly says "nothing directly here".
		assert!(!diagnostic.evidence.is_empty());
		for atom in [&RuntimeLookahead::Terminal(",".into()), &RuntimeLookahead::Terminal("]".into())] {
			let rows: Vec<_> = diagnostic.evidence.iter().filter(|row| &row.atom == atom).collect();
			assert!(!rows.is_empty(), "{atom:?} keeps its evidence rows");
			for row in rows {
				assert_eq!(row.support, EvidenceSupport::Unavailable);
			}
		}
	}

	#[test]
	fn the_boundary_row_atoms_are_executed_not_just_tabulated() {
		// The action row is the authority only if its atoms are genuinely
		// consumable at the failing coordinate — a table reading cannot establish
		// that, execution can. The boundary after `[ 1 , 2` lists `,` and `]` as
		// expected while the Item reduction sits between the failing state and any
		// goto; the very same loaded artifact then ACCEPTS when each expected atom
		// is supplied instead of the rejecting `3`, proving the executor consumes
		// both atoms at exactly the coordinate whose row admits them. A change
		// making the row overstate consumability turns these accepts into
		// failures.
		let (_source, loaded) = deploy(LIST_DEMO);
		let failing = &["[", "NUMBER", ",", "NUMBER", "NUMBER"];
		let diagnostic = diagnose(&loaded, failing);
		assert_eq!(
			diagnostic.expected,
			vec![RuntimeLookahead::Terminal(",".into()), RuntimeLookahead::Terminal("]".into())]
		);
		let continuations: [(&str, &[&str]); 2] = [
			("comma", &["[", "NUMBER", ",", "NUMBER", ",", "NUMBER", "]"]),
			("close", &["[", "NUMBER", ",", "NUMBER", "]"]),
		];
		for (name, input) in continuations {
			let mut tokens = Tokens(input.iter().map(|token| (*token).to_string()).collect());
			let outcome = parse_with_failure_context(loaded.plan(), &mut tokens, None);
			assert!(
				outcome.result.is_ok(),
				"the executor must accept the `{name}` continuation: {:?}",
				outcome.result
			);
		}
	}

	#[test]
	fn rho_names_reduction_eligibility_and_not_the_next_atoms() {
		// `S = A T | B`, `T = X`: after `A` the surviving candidate is `T -> • X`
		// with rho equal to the follows-set of `T`, `{EOF}` — rho answers "when may
		// `T -> X •` reduce", not "what can be consumed next". A filter that
		// conflates the two would expect nothing after `A` and reject the only
		// accepting continuation; this artifact ACCEPTS `A X`, and the boundary's
		// row — `[X]` — already says so. Executed witness for the second
		// counterexample cited by the executor-side record of the filter's removal.
		let src = "axiom S;\nterminal A;\nterminal B;\nterminal X;\nS = A T | B;\nT = X;\n";
		let (_text, loaded) = deploy(src);
		let mut failing = Tokens(vec!["A".into(), "A".into()]);
		let outcome = parse_with_failure_context(loaded.plan(), &mut failing, None);
		let context = outcome.failure.expect("second A must fail after the first");
		let rhos: Vec<_> = context.candidates().iter().map(|candidate| candidate.rho.clone()).collect();
		// Both survivors (`S -> A • T` and `T -> • X`) carry a follows-set rho of
		// `{EOF}`: no terminal anywhere, while the row admits `X`.
		assert_eq!(
			rhos,
			vec![vec![RuntimeLookahead::EndOfInput], vec![RuntimeLookahead::EndOfInput]],
			"surviving candidate rhos are nonterminal follows-sets, not next-atom sets"
		);
		let diagnostic = loaded.explain(&context).expect("deployment carries a verified capability");
		assert_eq!(diagnostic.expected, vec![RuntimeLookahead::Terminal("X".into())]);
		let mut accepting = Tokens(vec!["A".into(), "X".into()]);
		let continued = parse_with_failure_context(loaded.plan(), &mut accepting, None);
		assert!(continued.result.is_ok(), "`A X` must ACCEPT: {:?}", continued.result);
	}

	#[test]
	fn the_boundary_trace_is_the_failing_state_alone() {
		// Refutation fixture for the "explain should walk the chain" reading, on
		// the grammars that exercise reductions nearest a failure: the LIST loop
		// EOF boundary, the reduce-before-shift demo, and a plain sequence. In
		// each, the executor's recorded decision trace from the last consuming
		// shift to the rejection is exactly `[state_id]` — reductions applied
		// eagerly during closure never enter the trace, so there is no second
		// admitting state whose row could hold an expectation `explain` fails to
		// attribute. Its scoping to `state_id` is therefore total, not partial.
		// If a future executor starts recording eager reductions into the trace,
		// these assertions fail and the scoping claim must be re-derived from
		// evidence rather than assumed from the field's existence.
		let cases: [(&str, &[&str]); 3] = [
			(LIST, &["L", "X", "S", "X"]),
			(LIST_DEMO, &["[", "NUMBER", ",", "NUMBER", "NUMBER"]),
			(SEQUENCE, &["A"]),
		];
		for (source, input) in cases {
			let (_text, loaded) = deploy(source);
			let mut tokens = Tokens(input.iter().map(|token| (*token).to_string()).collect());
			let outcome = parse_with_failure_context(loaded.plan(), &mut tokens, None);
			assert!(outcome.result.is_err(), "fixture `{input:?}` must fail");
			let context = outcome.failure.expect("failure captured");
			assert_eq!(
				context.boundary_states(),
				&[context.state_id()],
				"no executed supported failure records a pre-reduction boundary entry: {source}"
			);
		}
	}
}
