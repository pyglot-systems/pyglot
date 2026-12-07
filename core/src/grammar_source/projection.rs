//! Compilation of authored lowering evidence into the deployable diagnostic projection.
//!
//! The lowering already carries everything a good parser error needs — which relation
//! makes a symbol required at a position, and the byte span of that construct in the
//! grammar source — but it lives in the generator process and is keyed by authored node
//! identities. The deployed runtime artifact is keyed by plan-local ordinals. This module
//! is the single, tested bridge between those identity domains.
//!
//! The identity lattice, stated exactly:
//!
//! * A plan **node id** is the ordinal of that authored [`GrammarNodeKey`] in
//!   [`BasicGrammar::node_keys`] order — the same canonical enumeration
//!   [`crate::pilot::elr1::pilot`] uses to emit `grammar.nodes`, which is why the two
//!   artifacts agree without exchanging authored identities. The bridge re-derives the
//!   enumeration and refuses to compile on any disagreement with the plan (count or
//!   per-node owning-rule mismatch), rather than producing plausible-but-shifted evidence.
//! * A plan **edge ordinal** is the index in the deployed `plan.grammar.edges` array —
//!   the wire order the runtime's `entry_for(edge)` consults, not a parallel walk that
//!   could drift from it.
//! * The join key is the exact topology triple. An authored
//!   `(from_key, Terminal(name), to_key)` corresponds to the plan edge
//!   `(node_id(from_key), RuntimeSymbol::Terminal(name), node_id(to_key))`.
//! * The **owner name** is read from the plan itself: `grammar.nodes[from].rule` indexes
//!   `grammar.rules`, and plan rule names are the authored rule names by construction of
//!   the runtime projection. No authored identifier travels in the artifact, and the
//!   owner a consumer displays is the name the grammar author wrote.
//!
//! Scope, stated rather than hidden: **terminal edges only**. `LoweredGrammar::transitions`
//! keys nonterminal moves as `Nonterminal { name, target: SourceRuleId }`, and an
//! expectation that a *component* may appear at a coordinate is justified by call/return
//! reachability across component boundaries — origin-sensitive evidence this derived
//! artifact does not carry. Component coordinates therefore receive no entry and the
//! runtime evaluator reports them `Unavailable`, which is the documented degradation, not
//! an approximation. (A rejected shortcut worth keeping in mind: reconstructing the
//! authored nonterminal key from `BasicGrammar` alone is *impossible* — `SourceRuleId`
//! lives only in the lowering's `source_to_rule`/`rule_to_source` maps — so any walk-based
//! rebuild of transition keys silently invents identities. Reading the lowering's own
//! transition map, as this module does, is the only exact route.)
//!
//! Terminal-only coverage is exactly what the two initial case classes require: a missing
//! terminal inside an authored sequence, and a missing repetition separator.

use std::collections::BTreeMap;

use pyglot_runtime::{
	CoordinateFrame, DiagnosticProjection, EvidenceCause, EvidenceGrade, GrammarSpan, OwnerKind,
	ProjectionEntry, PROJECTION_FORMAT_VERSION,
};

use super::candidate::PositionSymbol;
use super::positions::RelationCause;
use super::publish::LoweredGrammar;
use crate::graph::grammar::{BasicGrammar, GrammarNodeKey, RuleId};

/// Authored relation kind that justifies an expectation, in the projection's own
/// vocabulary so no generator-side type, lifetime, or occurrence identity crosses into the
/// deployed artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthoredCauseKind {
	SequenceBoundary,
	RepeatLoop,
	OneOrMoreLoop,
	AlternativeBranch,
	Enclosure,
	Root,
	Other,
}

impl AuthoredCauseKind {
	fn of(cause: &RelationCause) -> Self {
		match cause {
			RelationCause::SequenceBoundary { .. } => Self::SequenceBoundary,
			RelationCause::RepeatLoop { .. } => Self::RepeatLoop,
			RelationCause::OneOrMoreLoop { .. } => Self::OneOrMoreLoop,
			RelationCause::AlternativeBranch { .. } => Self::AlternativeBranch,
			RelationCause::OptionalEnclosure { .. }
			| RelationCause::GroupEnclosure { .. }
			| RelationCause::RepeatEnclosure { .. }
			| RelationCause::OneOrMoreEnclosure { .. } => Self::Enclosure,
			RelationCause::RootFirst { .. }
			| RelationCause::RootLast { .. }
			| RelationCause::RootNullable { .. } => Self::Root,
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
			| RelationCause::OneOrMoreEnclosure { span, .. } => span,
		};
		// Authored spans are half-open UTF-8 byte offsets in the grammar source and fit
		// the artifact's u32 offsets by construction of the source validator; a source
		// beyond 4 GiB is rejected earlier, so no truncation can occur here.
		(span.start as u32, span.end as u32)
	}

	fn to_runtime(self) -> EvidenceCause {
		match self {
			Self::SequenceBoundary => EvidenceCause::SequenceBoundary,
			Self::RepeatLoop => EvidenceCause::RepeatLoop,
			Self::OneOrMoreLoop => EvidenceCause::OneOrMoreLoop,
			Self::AlternativeBranch => EvidenceCause::AlternativeBranch,
			Self::Enclosure => EvidenceCause::Enclosure,
			Self::Root => EvidenceCause::Root,
			Self::Other => EvidenceCause::Other,
		}
	}
}

/// Authored justification for one published topology edge, keyed entirely in authored
/// identities. Conversion to plan edge ordinals happens once, in [`compile_projection`].
#[derive(Clone, Debug)]
pub(crate) struct AuthoredEdgeEvidence {
	pub(crate) from: GrammarNodeKey,
	/// The authored terminal spelling this edge consumes. Nonterminal edges are never
	/// collected here; see the module scope note.
	pub(crate) symbol: String,
	pub(crate) to: GrammarNodeKey,
	/// Authored relation causes merged by the publisher for this transition. More than
	/// one is the normal case for convergence, and it is what forces an approximate grade.
	pub(crate) causes: Vec<AuthoredCause>,
}

/// One authored relation cause with its grammar-source span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AuthoredCause {
	pub(crate) kind: AuthoredCauseKind,
	pub(crate) start: u32,
	pub(crate) end: u32,
}

/// Collects the authored justification for every **terminal** edge of the published
/// topology, read directly from the lowering's own transition evidence.
///
/// This is the only place that reads the lowering for diagnostics, and it deliberately
/// retains nothing else, so a `ParserPlan` does not keep the whole lowering (occurrence
/// maps, justification graphs, final records) alive just to explain parse failures.
pub(crate) fn collect_terminal_edge_evidence(
	lowered: &LoweredGrammar,
) -> Vec<AuthoredEdgeEvidence> {
	let mut evidence = Vec::new();
	for ((from, symbol, to), causes) in &lowered.transitions {
		// The transitions map is the exact authored identity domain; component moves carry
		// a `SourceRuleId` target this artifact cannot represent and must not approximate.
		let PositionSymbol::Terminal(name) = symbol else { continue };
		evidence.push(AuthoredEdgeEvidence {
			from: *from,
			symbol: name.clone(),
			to: *to,
			causes: causes
				.iter()
				.map(|cause| AuthoredCause {
					kind: AuthoredCauseKind::of(cause),
					start: AuthoredCauseKind::span_of(cause).0,
					end: AuthoredCauseKind::span_of(cause).1,
				})
				.collect(),
		});
	}
	evidence
}

/// Compiles the deployable sidecar for one exact plan from collected authored evidence.
///
/// `authored` must be the exact `BasicGrammar` the evidence was collected from (the one
/// the artifact retained); the lowering itself is deliberately not required here, so a
/// `ParserPlan` can compile the sidecar long after lowering was discarded. The plan is
/// taken as the *deployed* artifact: entries are keyed by its edge array order, its
/// coordinate counts become the frame, and its serialized payload is the digest the
/// runtime verifies before presenting any evidence. Authored evidence whose triple is
/// absent from the plan yields no entry (an expectation can only justify an edge that
/// actually ships); every emitted entry is keyed by an in-range ordinal, and emission
/// walks ordinals ascending, which is the entry-order invariant.
pub(crate) fn compile_projection(
	plan: &pyglot_runtime::RuntimePlan,
	authored: &BasicGrammar,
	evidence: &[AuthoredEdgeEvidence],
) -> Result<DiagnosticProjection, String> {
	// Re-derive the plan node coordinate exactly as the runtime projection emitted it:
	// canonical node_keys order for ids, sorted owning-rule set for rule ids. Any drift
	// between this grammar and the deployed plan is a wiring bug and must fail loudly
	// here rather than misattribute authored spans at read time.
	let keys: Vec<GrammarNodeKey> = authored.node_keys().collect();
	if keys.len() != plan.grammar.nodes.len() {
		return Err("authored topology and deployed plan disagree on node count".to_string());
	}
	let node_ids: BTreeMap<GrammarNodeKey, u32> =
		keys.iter().enumerate().map(|(index, &key)| (key, index as u32)).collect();
	let rule_keys: std::collections::BTreeSet<RuleId> = keys.iter().map(|key| key.rule).collect();
	let rule_ids: BTreeMap<RuleId, u32> =
		rule_keys.iter().enumerate().map(|(index, &id)| (id, index as u32)).collect();
	for (index, key) in keys.iter().enumerate() {
		let expected_rule = rule_ids
			.get(&key.rule)
			.ok_or_else(|| "authored node references a rule outside the plan domain".to_string())?;
		if plan.grammar.nodes[index].rule != *expected_rule {
			return Err(format!(
				"authored node {index} is owned by a different rule in the deployed plan"
			));
		}
	}

	// Authored triples to evidence. Identical triples from separately authored positions
	// (transitions already merged by the publisher) cannot be distinguished by the plan,
	// which is precisely why convergence degrades the grade downstream.
	let by_triple: BTreeMap<(u32, u32, &str), &AuthoredEdgeEvidence> = evidence
		.iter()
		.map(|entry| {
			let from = node_ids
				.get(&entry.from)
				.ok_or_else(|| "authored evidence references a node outside the plan".to_string())?;
			let to = node_ids
				.get(&entry.to)
				.ok_or_else(|| "authored evidence references a node outside the plan".to_string())?;
			Ok(((*from, *to, entry.symbol.as_str()), entry))
		})
		.collect::<Result<BTreeMap<_, _>, String>>()?;

	let mut entries = Vec::new();
	for (ordinal, edge) in plan.grammar.edges.iter().enumerate() {
		// Component edges get no entry by design (module scope note); they degrade to
		// `Unavailable` in the evaluator rather than borrowing a span that does not
		// establish a component expectation.
		let pyglot_runtime::RuntimeSymbol::Terminal(name) = &edge.symbol else { continue };
		let Some(authored_edge) = by_triple.get(&(edge.from, edge.to, name.as_str())) else {
			continue;
		};
		let Some(first) = authored_edge.causes.first() else { continue };
		let (kind, grade) = summarize(&authored_edge.causes);
		// Owner identity travels entirely inside plan coordinates: node → owning rule →
		// authored rule name, all three owned by the deployed artifact.
		let owner = plan
			.grammar
			.rules
			.get(plan.grammar.nodes[edge.from as usize].rule as usize)
			.map(|rule| rule.name.clone())
			.ok_or_else(|| "plan edge references a node outside the plan domain".to_string())?;
		entries.push(ProjectionEntry {
			edge: ordinal as u32,
			owner_kind: OwnerKind::Terminal,
			owner,
			symbol: name.clone(),
			cause: kind.to_runtime(),
			grade,
			// Under `Approximate` this is a pointer into the grammar, not a unique
			// derivation — the grade is what tells the consumer so.
			grammar_span: GrammarSpan { start: first.start, end: first.end },
		});
	}

	Ok(DiagnosticProjection {
		format_version: PROJECTION_FORMAT_VERSION,
		plan_digest: pyglot_runtime::plan_digest(plan)
			.map_err(|error| format!("cannot digest deployed plan: {error:?}"))?,
		coordinates: CoordinateFrame::of_plan(plan),
		entries,
	})
}

/// Merges one transition's causes into a single reported kind and grade.
///
/// A lone cause is the exact-correspondence case: one authored occurrence, one relation,
/// so naming its span is a factual claim. Several causes mean the published transition
/// merged authored positions (convergence), and the runtime contract treats that grade
/// as approximate rather than picking a winner. Mixed kinds after merging collapse to
/// `Other`, which the artifact vocabulary exposes honestly instead of hiding behind one
/// relation label that only some of the causes support.
fn summarize(causes: &[AuthoredCause]) -> (AuthoredCauseKind, EvidenceGrade) {
	match causes {
		[] => (AuthoredCauseKind::Other, EvidenceGrade::Approximate),
		[only] => (only.kind, EvidenceGrade::Exact),
		multiple => {
			let kind = multiple
				.iter()
				.map(|cause| cause.kind)
				.reduce(|left, right| if left == right { left } else { AuthoredCauseKind::Other })
				.unwrap_or(AuthoredCauseKind::Other);
			(kind, EvidenceGrade::Approximate)
		}
	}
}

#[cfg(test)]
mod tests {
	use crate::parser::ParserPlan;
	use pyglot_runtime::{
		parse_with_failure_context, encode_artifact, EvidenceCause, EvidenceGrade, LoadedArtifact,
		Obligation, ProjectionCapability, RuntimeLookahead, RuntimePlan, RuntimeTokenSource,
		ValidatedPlan,
	};

	struct Tokens(Vec<String>);
	impl RuntimeTokenSource for Tokens {
		fn peek(&mut self) -> Option<&str> { self.0.first().map(String::as_str) }
		fn bump(&mut self) {
			self.0.remove(0);
		}
	}

	const SEQUENCE: &str = "axiom Start\nterminal A\nterminal B\nStart = A B\n";
	const LIST: &str =
		"axiom List\nterminal L\nterminal X\nterminal S\nterminal R\nList = L X (S X)* R\n";

	/// Builds through the public pipeline, encodes with the sidecar and loads it back,
	/// so every assertion below runs over the exact deployed bytes a consumer receives.
	fn deploy(source: &str) -> (String, LoadedArtifact) {
		let parser = ParserPlan::build(source).expect("test grammar compiles");
		let bytes = parser
			.runtime_artifact_bytes_with_diagnostics()
			.expect("sidecar artifact encodes");
		let loaded = LoadedArtifact::from_bytes(&bytes).expect("artifact decodes and verifies");
		assert!(
			matches!(loaded.projection(), ProjectionCapability::Available(_)),
			"an artifact encoded with the sidecar must decode with a verified capability"
		);
		(source.to_string(), loaded)
	}

	fn diagnose(loaded: &LoadedArtifact, tokens: &[&str]) -> pyglot_runtime::Diagnostic {
		let mut source = Tokens(tokens.iter().map(|token| (*token).to_string()).collect());
		let outcome = parse_with_failure_context(loaded.plan(), &mut source, None);
		assert!(outcome.result.is_err(), "fixture must reach a failing configuration");
		let context = outcome.failure.expect("failure context captured");
		// The bound explain path: plan, capability and context cannot come from
		// different artifacts, and a foreign context would be refused here.
		loaded.explain(&context).expect("deployment carries a verified capability")
	}

	#[test]
	fn a_missing_terminal_inside_an_authored_sequence_names_its_exact_occurrence() {
		let (source, loaded) = deploy(SEQUENCE);
		let diagnostic = diagnose(&loaded, &["A"]);
		assert_eq!(diagnostic.expected, vec![RuntimeLookahead::Terminal("B".to_string())]);
		let Obligation::Mandatory { atom, evidence } = diagnostic.obligation else {
			panic!("one viable candidate requiring B is a mandatory obligation");
		};
		assert_eq!(atom, RuntimeLookahead::Terminal("B".to_string()));
		assert_eq!(evidence.grade, Some(EvidenceGrade::Exact));
		assert_eq!(evidence.owner.as_deref(), Some("Start"));
		assert_eq!(evidence.cause, Some(EvidenceCause::SequenceBoundary));
		// Grammar-source byte spans, extractable from the authored text on exact bounds:
		// the reported span is where the author wrote the required terminal.
		let span = evidence.grammar_span.expect("exact grade carries a span");
		// The authored span names the construct that requires the terminal — here the
		// sequence itself, which is what RelationCause carries and what a user must see
		// to locate the requirement, not just a bare token occurrence.
		assert_eq!(&source[span.start as usize..span.end as usize], "A B");
	}

	#[test]
	fn a_missing_repetition_separator_is_attributed_to_the_repeat_operator() {
		let (source, loaded) = deploy(LIST);
		// `L X S X X` — one repetition completed; at the loop coordinate another item
		// requires S, and the closing R is the alternative escape.
		let diagnostic = diagnose(&loaded, &["L", "X", "S", "X", "X"]);
		let Obligation::OneOf { alternatives } = &diagnostic.obligation else {
			panic!("the loop coordinate admits the repeat and the escape together");
		};
		let separator = alternatives
			.iter()
			.find(|entry| entry.atom == RuntimeLookahead::Terminal("S".to_string()))
			.expect("S is reported with evidence");
		assert_eq!(separator.grade, Some(EvidenceGrade::Exact));
		assert_eq!(separator.cause, Some(EvidenceCause::RepeatLoop));
		assert_eq!(separator.owner.as_deref(), Some("List"));
		let span = separator.grammar_span.expect("exact grade carries a span");
		assert_eq!(&source[span.start as usize..span.end as usize], "(S X)*");
		let escape = alternatives
			.iter()
			.find(|entry| entry.atom == RuntimeLookahead::Terminal("R".to_string()))
			.expect("the closing alternative is reported with its own evidence");
		assert_eq!(escape.cause, Some(EvidenceCause::SequenceBoundary));
		let escape_span = escape.grammar_span.expect("exact grade carries a span");
		assert_eq!(&source[escape_span.start as usize..escape_span.end as usize], "L X (S X)* R");
		assert!(diagnostic.expected.contains(&RuntimeLookahead::Terminal("S".to_string())));
	}

	#[test]
	fn recognition_only_deployment_still_parses_and_reports_no_obligation_invention() {
		let parser = ParserPlan::build(SEQUENCE).expect("test grammar compiles");
		let plain = parser.runtime_artifact_bytes().expect("plan-only artifact encodes");
		let validated = ValidatedPlan::from_bytes(&plain).expect("plan-only decodes");
		let mut accepted = Tokens(vec!["A".to_string(), "B".to_string()]);
		pyglot_runtime::parse_runtime_plan(&validated, &mut accepted, None)
			.expect("the sidecar is not required for recognition");
		let loaded = LoadedArtifact::from_bytes(&plain).expect("plan-only loads");
		assert!(matches!(loaded.projection(), ProjectionCapability::Absent), "no section, no evidence");
	}

	#[test]
	fn a_projection_paired_with_a_foreign_plan_is_refused_at_production() {
		let sequence = ParserPlan::build(SEQUENCE).expect("sequence compiles");
		let list = ParserPlan::build(LIST).expect("list compiles");
		let foreign = sequence
			.runtime_artifact_bytes_with_diagnostics()
			.expect("sequence sidecar encodes");
		let foreign_loaded = LoadedArtifact::from_bytes(&foreign).expect("decodes");
		let ProjectionCapability::Available(projection) = foreign_loaded.projection() else {
			panic!("the sequence artifact deployed its projection")
		};
		let foreign_bytes = list.runtime_artifact_bytes().expect("list plan encodes");
		let foreign_plan = RuntimePlan::from_bytes(&foreign_bytes).expect("list plan decodes");
		assert!(
			encode_artifact(&foreign_plan, Some(projection)).is_err(),
			"a producer cannot even write a mismatched plan/projection pair"
		);
	}
}
