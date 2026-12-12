//! Derived global scanner policy (`GlobalScannerPlan`).
//!
//! `GlobalScannerPlan` adds the first scanner policy on top of a
//! `RecognizerPlan`: all rules participate, selection is maximal-munch then
//! explicit lexical dominance, and the whole plan is statically validated to be
//! deterministic. Validation produces either a successful plan or a
//! **shortest source-attributed conflict witness**.
//!
//! Because the first regex dialect is anchored, positive-length, look-free and
//! UTF-8 safe, any exact accepted byte string `w` is observable as a maximal
//! lexeme by providing input that ends immediately after `w`. Therefore the plan
//! is deterministic iff every reachable exact accepting candidate set has exactly
//! one undominated rule. The fully compiled dense DFA plus `ByteClasses`
//! representative bytes make this an exact finite BFS.

use std::collections::{HashMap, HashSet, VecDeque};

use regex_automata::dfa::Automaton;
use regex_automata::util::primitives::StateID;

use super::contextual::RecognizerPlan;
use crate::lex::error::{ConflictRule, LexError, LexicalConflict, NeverSelected};
use crate::lex::spec::{LexicalRuleId, LexicalSpec};

/// Applies dominance arbitration to a candidate set: the **undominated** subset
/// `W = { r in C | no s in C with s > r }`.
///
/// Length is decided *before* dominance, so callers invoke this only over the
/// candidate set at the maximal extent. Dominance is explicit and
/// non-transitive, so `W` is computed from direct pairwise relations only.
pub(crate) fn undominated(candidates: &[LexicalRuleId], spec: &LexicalSpec) -> Vec<LexicalRuleId> {
	candidates
		.iter()
		.copied()
		.filter(|rule| !candidates.iter().any(|other| *other != *rule && spec.dominates(*other, *rule)))
		.collect()
}

/// Successful static-validation evidence for a global scanner plan.
///
/// The public semantic evidence is [`never_selected`](Self::never_selected);
/// backend-derived measurables about the exact checker (e.g. DFA state counts)
/// are deliberately not part of the public contract.
#[derive(Clone, Debug, Default)]
pub struct PlanValidation {
	/// Rules that can never be selected in any reachable accepting set.
	pub never_selected: Vec<NeverSelected>,
}

/// A validated deterministic global scanner plan.
#[derive(Debug)]
pub struct GlobalScannerPlan {
	recognizer: RecognizerPlan,
	spec: LexicalSpec,
	validation: PlanValidation,
	arbitration: HashMap<StateID, LexicalRuleId>,
}

impl GlobalScannerPlan {
	/// Compiles the recognizer and validates global determinism for `spec`.
	///
	/// Returns [`LexError::Conflict`] with a shortest witness when an observable
	/// lexical competition is unresolved.
	pub fn build(
		spec: &LexicalSpec,
		limits: &crate::lex::recognizer::Limits,
	) -> Result<Self, LexError> {
		let recognizer = RecognizerPlan::compile(spec, limits)?;
		let (validation, arbitration) = validate_global(&recognizer, spec)?;
		Ok(Self { recognizer, spec: spec.clone(), validation, arbitration })
	}

	/// Convenience: build with default limits.
	pub fn build_default(spec: &LexicalSpec) -> Result<Self, LexError> {
		Self::build(spec, &crate::lex::recognizer::Limits::default())
	}

	/// Test-only artifact seam: validates an externally constructed backend
	/// artifact (the experimental scanner bridge's candidate DFA) with the
	/// *same* global-determinism validation and arbitration the production
	/// plan uses, so a candidate recognition backend is compared under the
	/// production scanner policy rather than a mirrored one. Not a production
	/// path: the bridge never replaces [`GlobalScannerPlan::build`].
	#[cfg(test)]
	pub(crate) fn from_backend_dfa(
		spec: &LexicalSpec,
		dfa: regex_automata::dfa::dense::DFA<Vec<u32>>,
		pattern_to_rule: Vec<LexicalRuleId>,
		start: StateID,
		nfa_memory_usage: usize,
	) -> Result<Self, LexError> {
		let recognizer =
			RecognizerPlan::from_backend_dfa(dfa, pattern_to_rule, start, nfa_memory_usage);
		let (validation, arbitration) = validate_global(&recognizer, spec)?;
		Ok(Self { recognizer, spec: spec.clone(), validation, arbitration })
	}

	/// The compiled recognition artifact.
	pub(crate) fn recognizer(&self) -> &RecognizerPlan { &self.recognizer }

	/// The authored specification.
	pub(crate) fn spec(&self) -> &LexicalSpec { &self.spec }

	/// The static-validation evidence.
	pub fn validation(&self) -> &PlanValidation { &self.validation }

	/// Unique selected rule precomputed for each reachable accepting DFA state.
	pub(crate) fn arbitration(&self) -> &HashMap<StateID, LexicalRuleId> { &self.arbitration }
}

/// Applies dominance arbitration and returns the unique selected rule id.
///
/// A validated global plan guarantees that every runtime candidate set has
/// exactly one undominated rule, so this never sees a non-singleton in a
/// correct program. The assertion documents that invariant: the scanner is only
/// ever constructed from a plan that passed [`validate_global`], so reaching a
/// non-singleton here would indicate an internal contradiction, not a
/// user-recoverable condition.
#[cfg(test)]
pub(crate) fn select_winner(candidates: &[LexicalRuleId], spec: &LexicalSpec) -> LexicalRuleId {
	let winners = undominated(candidates, spec);
	assert!(
		winners.len() == 1,
		"validated global plan reached ambiguous selection among {candidates:?}"
	);
	winners[0]
}

fn collect_rule_ids(recognizer: &RecognizerPlan, state: StateID) -> Vec<LexicalRuleId> {
	let dfa = recognizer.dfa();
	let mut rules = Vec::new();
	for index in 0..dfa.match_len(state) {
		let pattern = dfa.match_pattern(state, index);
		rules.push(recognizer.rule_of_pattern(pattern));
	}
	rules
}

/// Reconstructs the byte string reaching `state` by walking BFS predecessors.
///
/// Under the scanner's UTF-8-safe language boundary the reconstructed witness is
/// guaranteed valid UTF-8 — it is the actual accepted lexeme (semantic
/// evidence). If `from_utf8` ever fails here, that is an internal invariant
/// violation (a pattern matched invalid UTF-8 despite validation), not a
/// condition to silently mask with lossy replacement: masking would present a
/// fabricated witness as the accepted one.
fn reconstruct_witness(state: StateID, pred: &HashMap<StateID, (StateID, u8)>) -> String {
	let mut bytes: Vec<u8> = Vec::new();
	let mut current = state;
	// Predecessors form a chain back to the start state; collect bytes in
	// reverse (from the state back toward the start).
	let mut chain = Vec::new();
	while let Some(&(parent, byte)) = pred.get(&current) {
		chain.push(byte);
		current = parent;
	}
	for byte in chain.iter().rev() {
		bytes.push(*byte);
	}
	String::from_utf8(bytes).expect("reconstructed witness is valid UTF-8 by scanner invariant")
}

/// Exact finite global-determinism validation over the dense DFA.
///
/// The supported regex dialect is anchored, positive-length, look-free and UTF-8
/// safe, so any exact accepted byte string `w` is observable as a maximal lexeme
/// (feed input that ends immediately after `w`). The plan is therefore
/// deterministic iff every reachable exact accepting candidate set has exactly
/// one undominated rule.
///
/// A breadth-first walk from the universal anchored start state, following one
/// representative byte per `ByteClasses` equivalence class, visits every
/// behaviorally distinct reachable path. For each reached state `q` (reached by
/// bytes `w`), the EOI transition exposes the exact candidate set for the
/// maximal lexeme `w`; applying [`undominated`] detects a conflict. Because BFS
/// visits states by increasing distance and stores the shortest path to each,
/// the first conflict encountered is a shortest byte-length witness for that
/// state.
///
/// The same traversal records which rules ever appear as a unique winner, so
/// rules that are accepted somewhere but never selected are reported as
/// `never_selected`.
fn validate_global(
	recognizer: &RecognizerPlan,
	spec: &LexicalSpec,
) -> Result<(PlanValidation, HashMap<StateID, LexicalRuleId>), LexError> {
	let dfa = recognizer.dfa();
	let start = recognizer.start_state();

	let mut seen: HashSet<StateID> = HashSet::new();
	let mut queue: VecDeque<StateID> = VecDeque::new();
	let mut pred: HashMap<StateID, (StateID, u8)> = HashMap::new();

	// Rules that ever survive arbitration (appear as a unique winner).
	let mut ever_selected: HashSet<LexicalRuleId> = HashSet::new();
	// Rules that ever appear in any reachable accepting candidate set.
	let mut ever_accepted: HashSet<LexicalRuleId> = HashSet::new();
	// Runtime arbitration cache, kept derived and plan-local rather than exposed
	// as scanner identity or public validation evidence.
	let mut arbitration = HashMap::new();

	seen.insert(start);
	queue.push_back(start);

	while let Some(state) = queue.pop_front() {
		// The runtime scanner observes these delayed matches after consuming one
		// byte beyond their lexeme; pre-resolve the winner now so tokenization does
		// not allocate a candidate vector or repeat dominance traversal.
		if dfa.is_match_state(state) {
			let candidates = collect_rule_ids(recognizer, state);
			let winners = undominated(&candidates, spec);
			assert_eq!(winners.len(), 1, "validated accepting DFA state must have one winner");
			arbitration.insert(state, winners[0]);
		}

		// The candidate set for the exact lexeme reaching `state`.
		let eoi = dfa.next_eoi_state(state);
		if dfa.is_match_state(eoi) {
			let candidates = collect_rule_ids(recognizer, eoi);
			ever_accepted.extend(candidates.iter().copied());
			let winners = undominated(&candidates, spec);
			if winners.len() != 1 {
				// Either unresolved competition (|W| > 1) or a contradictory
				// dominance cycle (|W| == 0): both are observable on `witness`.
				let dominance_edges = spec
					.dominance()
					.iter()
					.copied()
					.filter(|(a, b)| candidates.contains(a) && candidates.contains(b))
					.collect();
				let witness = reconstruct_witness(state, &pred);
				let rules = candidates
					.iter()
					.map(|id| ConflictRule {
						rule: *id,
						// Authored provenance, when the spec carries it, is
						// surfaced for diagnostics; it never becomes rule
						// identity.
						provenance: spec.rule(*id).and_then(|r| r.provenance.clone()),
					})
					.collect();
				return Err(LexError::Conflict(LexicalConflict {
					witness,
					rules,
					undominated: winners,
					dominance_edges,
				}));
			}
			ever_selected.insert(winners[0]);
			arbitration.insert(eoi, winners[0]);
		}
		// Expand one representative byte per equivalence class; the EOI sentinel
		// is not an ordinary byte (there is no byte transition for it), so skip
		// units that are not real bytes.
		for unit in dfa.byte_classes().representatives(..) {
			let Some(byte) = unit.as_u8() else { continue };
			let next = dfa.next_state(state, byte);
			if dfa.is_dead_state(next) {
				continue;
			}
			if seen.insert(next) {
				pred.insert(next, (state, byte));
				queue.push_back(next);
			}
		}
	}

	let never_selected = spec
		.rules()
		.iter()
		.map(|rule| rule.id)
		.filter(|rule| ever_accepted.contains(rule) && !ever_selected.contains(rule))
		.map(|rule| NeverSelected { rule })
		.collect();

	Ok((PlanValidation { never_selected }, arbitration))
}
