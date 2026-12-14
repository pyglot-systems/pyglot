//! End-to-end consumability-probe verification over deployed artifacts.
//!
//! Two responsibilities, both over the exact deployed bytes a consumer
//! receives (generator → artifact encoding → decode → probe):
//!
//! 1. **Baseline witness.** For `Start = Item B | C; Item = A` with consumed
//!    prefix `[A]`: `B` is consumable only after the pending `Item -> A`
//!    reduction runs first; `C` — a reachable, known atom, not an unknown
//!    spelling — and end-of-input are each rejected without being consumed;
//!    and the executor rejects `C` and end-of-input in *distinctly typed*
//!    ways (unexpected named token versus genuine early end-of-input), which
//!    the probe folds into the same `NotConsumable` outcome because both are
//!    ordinary action failures at the probed boundary.
//!
//! 2. **Discriminating-case search.** The observation design asks whether any
//!    generated plan exhibits a boundary where the static action row admits an
//!    atom but the executor rejects that atom before consuming it — a
//!    row-admission that is not consumability. The search below enumerates
//!    every token sequence up to length 3 over each pilot's terminal
//!    vocabulary, reconstructs the consumed prefix and rejected atom of every
//!    failing execution, and at that boundary cross-checks the failing state's
//!    static row against the probe's consumability answer for *every* atom of
//!    the vocabulary, plus the invariant that consumption implies row
//!    admission. Under the tested constraints (these pilots, prefixes up to
//!    length 3, name-based replay) no discriminating case exists; the
//!    assertion pins that negative result as a regression guard, and a future
//!    generator or executor change that introduces one fails here with the
//!    exact witness (grammar, prefix, atom).
//!
//! The probe's own classification rules (prefix rejection, progress refusal,
//! non-ordinary failures) are pinned by the runtime crate's unit tests; this
//! file verifies the probe against real generated plans and the executor's own
//! observable behaviour.

use pyglot::parser::ParserPlan;
use pyglot::recognizer::{
	LoadedArtifact, ParseErrorKind, ProbeOutcome, ProbeWork, RuntimeLookahead, RuntimeTokenSource,
	parse_runtime_plan, parse_with_failure_context, probe_batch_consumability, probe_consumability,
};

struct Tokens(Vec<String>);
impl RuntimeTokenSource for Tokens {
	fn peek(&mut self) -> Option<&str> { self.0.first().map(String::as_str) }
	fn bump(&mut self) { self.0.remove(0); }
}

/// Builds through the ordinary production path, encodes the artifact and loads
/// it back, so every assertion runs over deployed bytes.
fn deploy(source: &str) -> LoadedArtifact {
	let parser = ParserPlan::build(source).expect("test grammar compiles");
	let bytes = parser.runtime_artifact_bytes().expect("artifact encodes");
	LoadedArtifact::from_bytes(&bytes).expect("artifact decodes and verifies")
}

fn parse(loaded: &LoadedArtifact, tokens: &[&str]) -> Result<(), pyglot::recognizer::ParseError> {
	let mut source = Tokens(tokens.iter().map(|token| (*token).to_string()).collect());
	parse_runtime_plan(loaded.plan(), &mut source, None)
}

/// The boundary a failing input reaches: the tokens the executor consumed
/// before rejecting, the atom it rejected there, and the failing frame's
/// static row when the executor captured a failure context.
///
/// A rejection never consumes the atom it rejects, so the remaining unconsumed
/// head of the source is exactly the rejected atom; an empty remainder means
/// the executor faced genuine end-of-input.
fn failure_boundary(
	loaded: &LoadedArtifact,
	tokens: &[&str],
) -> (Vec<String>, RuntimeLookahead, Option<Vec<RuntimeLookahead>>) {
	let mut source = Tokens(tokens.iter().map(|token| (*token).to_string()).collect());
	let outcome = parse_with_failure_context(loaded.plan(), &mut source, None);
	assert!(outcome.result.is_err(), "fixture input must fail");
	let consumed = tokens.len() - source.0.len();
	let prefix = tokens[..consumed].iter().map(|token| (*token).to_string()).collect();
	let rejected = if consumed < tokens.len() {
		RuntimeLookahead::Terminal(tokens[consumed].to_string())
	} else {
		RuntimeLookahead::EndOfInput
	};
	let row = outcome.failure.map(|context| context.static_row(loaded.plan().as_plan()));
	(prefix, rejected, row)
}

/// The baseline witness of the observation design.
#[test]
fn baseline_witness_reduce_before_shift_and_distinct_rejections() {
	let source =
		"axiom Start;\nterminal A;\nterminal B;\nterminal C;\nStart = Item B | C;\nItem = A;\n";
	let loaded = deploy(source);

	// `B` at the `[A]` boundary: consumable, but only after the pending
	// `Item -> A` reduction runs — the replay consumes `B` through a
	// reduce-before-shift, which no row-only reading of the boundary can see.
	assert_eq!(
		probe_consumability(loaded.plan(), &["A"], RuntimeLookahead::Terminal("B".into())).unwrap(),
		ProbeOutcome::Consumable
	);

	// `C` is a reachable, known atom: consumable from the initial
	// configuration (so the vocabulary and reachability facts are pinned, not
	// assumed), and `[C]` accepts outright.
	assert_eq!(
		probe_consumability(loaded.plan(), &[], RuntimeLookahead::Terminal("C".into())).unwrap(),
		ProbeOutcome::Consumable
	);
	assert!(parse(&loaded, &["C"]).is_ok(), "`C` alone accepts: C is reachable");

	// At the `[A]` boundary `C` is rejected without being consumed: it is
	// known, but nothing at that boundary admits it.
	assert_eq!(
		probe_consumability(loaded.plan(), &["A"], RuntimeLookahead::Terminal("C".into())).unwrap(),
		ProbeOutcome::NotConsumable
	);

	// End-of-input at the `[A]` boundary: also rejected without consumption —
	// the first alternative still needs `B`, and the second was not taken.
	assert_eq!(
		probe_consumability(loaded.plan(), &["A"], RuntimeLookahead::EndOfInput).unwrap(),
		ProbeOutcome::NotConsumable
	);

	// The executor rejects `C` and end-of-input *distinctly*: an unexpected
	// named token versus genuine early end-of-input. The probe folds both into
	// `NotConsumable` because both are ordinary action failures at the probed
	// boundary; the distinctness lives in the executor's typed errors, which is
	// where a consumer that needs the difference reads it.
	assert_eq!(parse(&loaded, &["A", "C"]).unwrap_err().kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(parse(&loaded, &["A"]).unwrap_err().kind, ParseErrorKind::EarlyEof);

	// The completing continuation pins the first alternative's semantics.
	assert!(parse(&loaded, &["A", "B"]).is_ok(), "`A B` accepts: B completes the alternative");
}

/// The batch probe must give, at one preparation, the atom-for-atom answer the
/// single-atom reference gives over the whole corpus: the same typed outcome for
/// every atom of every one of the 258 failing boundaries, including the budget
/// variant of `Unknown`.
///
/// This is the corpus-scale half of the equivalence claim; the runtime crate's unit
/// tests pin the classification rules on hand-built fixtures, and the
/// `backend-bench`-gated test below pins the work accounting. It is a separate test
/// rather than an extension of the search loop above because it re-walks the corpus
/// with its own probe route: the search file stays as it was, and its cost grows by
/// one corpus pass instead of by a second probe per atom.
#[test]
fn batch_probe_agrees_with_the_single_probe_atom_for_atom_over_the_corpus() {
	let mut boundaries = 0usize;
	let mut disagreements: Vec<(usize, Vec<String>, String, String)> = Vec::new();
	let mut unknown_outcomes: Vec<(usize, Vec<String>, String)> = Vec::new();

	for (grammar_index, source) in SEARCH_CORPORA.iter().enumerate() {
		let loaded = deploy(source);
		let plan = loaded.plan().as_plan();
		let terminals = &plan.dispatch.terminals;
		let vocabulary: Vec<RuntimeLookahead> = terminals
			.iter()
			.map(|name| RuntimeLookahead::Terminal(name.clone()))
			.chain([RuntimeLookahead::EndOfInput])
			.collect();

		for prefix in enumerate_prefixes(terminals, 3) {
			let prefix_refs: Vec<&str> = prefix.iter().map(String::as_str).collect();
			if parse(&loaded, &prefix_refs).is_ok() {
				continue;
			}
			let (consumed, _rejected, row) = failure_boundary(&loaded, &prefix_refs);
			if row.is_none() {
				continue;
			}
			let consumed_refs: Vec<&str> = consumed.iter().map(String::as_str).collect();
			boundaries += 1;

			let batch = probe_batch_consumability(loaded.plan(), &consumed_refs).expect("valid plan");
			// The batch probes exactly the atom domain the search enumerates, in the
			// same order: vocabulary order with end-of-input last.
			assert_eq!(
				batch.candidates.iter().map(|entry| entry.atom.clone()).collect::<Vec<_>>(),
				vocabulary,
				"grammar {grammar_index}: unexpected candidate domain at {consumed:?}"
			);
			// The boundary was reached: a failing input's consumed prefix is a
			// replayable prefix, and the default budget is sized for this corpus, so
			// no atom may come back `Unknown`.
			for entry in &batch.candidates {
				if let ProbeOutcome::Unknown(reason) = &entry.outcome {
					unknown_outcomes.push((
						grammar_index,
						consumed.clone(),
						format!("{:?}: {reason:?}", entry.atom),
					));
				}
			}
			// Atom-for-atom agreement with the reference path, typed and exact.
			for entry in &batch.candidates {
				let reference = probe_consumability(loaded.plan(), &consumed_refs, entry.atom.clone())
					.expect("valid plan");
				if reference != entry.outcome {
					disagreements.push((
						grammar_index,
						consumed.clone(),
						format!("{:?}", entry.atom),
						format!("{reference:?} != {:?}", entry.outcome),
					));
				}
			}
			// The published work is the sum of its per-atom parts: no hidden charge.
			assert_eq!(
				batch.work,
				ProbeWork {
					prefix_charged: batch.work.prefix_charged,
					branch_charged: batch.candidates.iter().map(|entry| entry.charged).sum(),
				},
				"grammar {grammar_index}: batch work disagrees with its per-atom charges"
			);
			assert!(
				batch.work.prefix_charged > 0 && batch.work.branch_charged > 0,
				"grammar {grammar_index}: a batch that probed {consumed:?} charged {:?}",
				batch.work
			);
		}
	}

	assert_eq!(
		boundaries, 258,
		"the batch corpus pass must see the same failing boundaries as the search above"
	);
	assert!(disagreements.is_empty(), "batch and single probe disagree: {disagreements:?}");
	assert!(
		unknown_outcomes.is_empty(),
		"non-ordinary batch outcome over a generated pilot corpus: {unknown_outcomes:?}"
	);
}

/// Interleaving batch and single probes on one deployed plan must not change what
/// either answers, in either direction: the fork the batch takes is a private copy of
/// the boundary, and the boundary itself is dropped at the end of the call rather
/// than kept on the plan.
#[test]
fn interleaved_batch_and_single_probes_share_one_deployed_plan_untouched() {
	let loaded = deploy(SEARCH_CORPORA[1]);
	let terminals = &loaded.plan().as_plan().dispatch.terminals;
	let owned_prefixes = enumerate_prefixes(terminals, 2);

	for owned in &owned_prefixes {
		let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
		let prefix: &[&str] = &refs;
		let reference: Vec<ProbeOutcome> = probe_all(loaded.plan(), prefix);
		let first = probe_batch_consumability(loaded.plan(), prefix).expect("valid plan");
		for _ in 0..3 {
			let repeat = probe_batch_consumability(loaded.plan(), prefix).expect("valid plan");
			assert_eq!(first, repeat, "batch answers moved across repeats at {prefix:?}");
		}
		assert_eq!(
			reference,
			probe_all(loaded.plan(), prefix),
			"the reference path answered differently after batch runs at {prefix:?}"
		);
		assert_eq!(
			reference,
			first.candidates.iter().map(|entry| entry.outcome.clone()).collect::<Vec<_>>(),
			"batch and reference disagree at {prefix:?}"
		);
	}
}

/// The reference route's answers for a prefix, one probe per atom, in batch order.
fn probe_all(plan: &pyglot::recognizer::ValidatedPlan, prefix: &[&str]) -> Vec<ProbeOutcome> {
	plan
		.as_plan()
		.dispatch
		.terminals
		.iter()
		.map(|name| RuntimeLookahead::Terminal(name.clone()))
		.chain([RuntimeLookahead::EndOfInput])
		.map(|atom| probe_consumability(plan, prefix, atom).expect("valid plan"))
		.collect()
}

/// The accounting half of the equivalence claim, over the corpus, checked against the
/// reference's own charge counter: each branch charges exactly what the reference
/// charges beyond its own prefix replay, so the batch's saving against `n` single
/// probes is `(n - 1) * prefix_charged` charge units — no more, and the identity is
/// asserted rather than claimed.
///
/// Gated because observing the reference's charge needs the crate's measured probe
/// entry, which is a `backend-bench` surface; the outcome equivalence above, which is
/// what a caller depends on, runs unconditionally.
#[cfg(feature = "backend-bench")]
#[test]
fn batch_branch_work_equals_the_reference_work_above_the_prefix_over_the_corpus() {
	use pyglot::recognizer::probe::probe_consumability_measured;

	let mut boundaries = 0usize;
	let mut mismatches: Vec<(usize, Vec<String>, String, String)> = Vec::new();

	for (grammar_index, source) in SEARCH_CORPORA.iter().enumerate() {
		let loaded = deploy(source);
		let terminals = &loaded.plan().as_plan().dispatch.terminals;
		for prefix in enumerate_prefixes(terminals, 3) {
			let prefix_refs: Vec<&str> = prefix.iter().map(String::as_str).collect();
			if parse(&loaded, &prefix_refs).is_ok() {
				continue;
			}
			let (consumed, _rejected, row) = failure_boundary(&loaded, &prefix_refs);
			if row.is_none() {
				continue;
			}
			let consumed_refs: Vec<&str> = consumed.iter().map(String::as_str).collect();
			boundaries += 1;
			let batch = probe_batch_consumability(loaded.plan(), &consumed_refs).expect("valid plan");

			let mut reference_total = 0usize;
			let mut single_total = 0usize;
			for entry in &batch.candidates {
				let (reference_outcome, charged) =
					probe_consumability_measured(loaded.plan(), &consumed_refs, entry.atom.clone());
				single_total += charged;
				// The reference replays the same prefix from the seed, so its charge
				// is the shared prefix replay plus exactly this atom's continuation.
				let above_prefix = charged
					.checked_sub(batch.work.prefix_charged)
					.unwrap_or_else(|| panic!("reference charged less than the shared prefix replay"));
				reference_total += above_prefix;
				if entry.charged != above_prefix || reference_outcome != entry.outcome {
					mismatches.push((
						grammar_index,
						consumed.clone(),
						format!("{:?}", entry.atom),
						format!(
							"branch {} vs reference {above_prefix} units / {reference_outcome:?} vs {:?}",
							entry.charged, entry.outcome
						),
					));
				}
			}
			assert_eq!(batch.work.branch_charged, reference_total);
			// The batch's whole charged work is what one prefix replay plus the
			// per-atom continuations cost, and the single route pays the prefix `n`
			// times more.
			assert_eq!(
				single_total,
				batch.work.prefix_charged * batch.candidates.len() + batch.work.branch_charged,
				"the batch saving is exactly the repeated prefix replay"
			);
		}
	}

	assert_eq!(boundaries, 258);
	assert!(mismatches.is_empty(), "batch/reference work accounting disagrees: {mismatches:?}");
}

/// Corpora for the discriminating-case search: small deterministic pilots
/// covering a plain sequence, alternatives with a shared subrule, a loop with
/// a nested rule, a quoted-literal sequence with a reduce-before-shift
/// boundary, and the rho-filtering counterexample the diagnostics contract
/// already carries.
const SEARCH_CORPORA: [&str; 5] = [
	"axiom Start;\nterminal A;\nterminal B;\nStart = A B;\n",
	"axiom Start;\nterminal A;\nterminal B;\nterminal C;\nStart = Item B | C;\nItem = A;\n",
	"axiom List\nterminal L\nterminal X\nterminal S\nterminal R\nList = L X (S X)* R\n",
	"axiom List;\nterminal NUMBER;\nList = \"[\" Item (\",\" Item)* \"]\";\nItem = NUMBER;\n",
	"axiom S;\nterminal A;\nterminal B;\nterminal X;\nS = A T | B;\nT = X;\n",
];

/// Every sequence over `alphabet` of length `0..=max_len`, in a deterministic
/// order. Prefix lengths stay small: the search is a boundary cross-check, not
/// an exhaustive language analysis, and the cost stays proportional to the
/// normal test cycle.
fn enumerate_prefixes(alphabet: &[String], max_len: usize) -> Vec<Vec<String>> {
	let mut all = vec![Vec::new()];
	for len in 1..=max_len {
		// All sequences of exactly `len` symbols: extend the previous length's
		// sequences once per alphabet symbol, keeping lexicographic order.
		let mut current = vec![Vec::new()];
		for _ in 0..len {
			let mut next = Vec::new();
			for prefix in &current {
				for symbol in alphabet {
					let mut extended = prefix.clone();
					extended.push(symbol.clone());
					next.push(extended);
				}
			}
			current = next;
		}
		all.extend(current);
	}
	all
}

#[test]
fn discriminating_case_search_over_generated_pilots() {
	// A discriminating case is a boundary where the static row admits an atom
	// but the executor rejects it before consuming it. The search collects
	// witnesses instead of asserting in-loop so one run reports the full
	// evidence of any violation.
	let mut witnesses: Vec<(usize, Vec<String>, String)> = Vec::new();
	let mut invariant_violations: Vec<(usize, Vec<String>, String)> = Vec::new();
	let mut unknown_outcomes: Vec<(usize, Vec<String>, String)> = Vec::new();
	let mut boundaries = 0usize;

	for (grammar_index, source) in SEARCH_CORPORA.iter().enumerate() {
		let loaded = deploy(source);
		let plan = loaded.plan().as_plan();
		let terminals = &plan.dispatch.terminals;
		let vocabulary: Vec<RuntimeLookahead> = terminals
			.iter()
			.map(|name| RuntimeLookahead::Terminal(name.clone()))
			.chain([RuntimeLookahead::EndOfInput])
			.collect();

		for prefix in enumerate_prefixes(terminals, 3) {
			let prefix_refs: Vec<&str> = prefix.iter().map(String::as_str).collect();
			if parse(&loaded, &prefix_refs).is_ok() {
				// An accepting input has no failing boundary to cross-check.
				continue;
			}
			let (consumed, rejected, row) = failure_boundary(&loaded, &prefix_refs);
			let Some(row) = row else {
				// A failure without a captured context carries no boundary row
				// to cross-check; none of these pilots produce one.
				continue;
			};
			boundaries += 1;
			let consumed_refs: Vec<&str> = consumed.iter().map(String::as_str).collect();

			// Agreement with the original execution: the atom the executor
			// actually rejected at this boundary must probe as not consumable.
			assert_eq!(
				probe_consumability(loaded.plan(), &consumed_refs, rejected.clone()).unwrap(),
				ProbeOutcome::NotConsumable,
				"grammar {grammar_index}: the probe must agree with the execution that \
				 rejected {rejected:?} after {consumed:?}"
			);

			for atom in &vocabulary {
				let outcome = probe_consumability(loaded.plan(), &consumed_refs, atom.clone()).unwrap();
				match &outcome {
					ProbeOutcome::Consumable => {
						// Invariant: consumption goes through a row-admitting
						// action code, so a consumable atom is always row-admitted.
						if !row.contains(atom) {
							invariant_violations.push((grammar_index, consumed.clone(), format!("{atom:?}")));
						}
					}
					ProbeOutcome::NotConsumable => {
						// The discriminating case itself: row admission without
						// consumability.
						if row.contains(atom) {
							witnesses.push((grammar_index, consumed.clone(), format!("{atom:?}")));
						}
					}
					ProbeOutcome::Unknown(reason) => {
						unknown_outcomes.push((
							grammar_index,
							consumed.clone(),
							format!("{atom:?}: {reason:?}"),
						));
					}
				}
			}
		}
	}

	assert_eq!(
		boundaries, 258,
		"the pinned corpus must keep reaching the same failing boundaries; a change \
		 means a corpus grammar or the executor's acceptance behaviour moved — review \
		 the change, then update this count"
	);
	assert!(
		witnesses.is_empty(),
		"discriminating case(s) found — static row admission without consumability: {witnesses:?}"
	);
	assert!(
		invariant_violations.is_empty(),
		"consumable atom absent from the static row: {invariant_violations:?}"
	);
	assert!(
		unknown_outcomes.is_empty(),
		"non-ordinary probe outcome over a generated pilot corpus: {unknown_outcomes:?}"
	);
}
