//! Derived global scanner policy (`GlobalScannerPlan`).
//!
//! `GlobalScannerPlan` adds the first scanner policy on top of a
//! [`RecognizerPlan`]: all rules participate, selection is maximal-munch then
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

use crate::lex::error::{LexError, LexicalConflict, NeverSelected};
use crate::lex::recognizer::RecognizerPlan;
use crate::lex::spec::{LexicalRuleId, LexicalSpec};

/// The set of authored rules that survive explicit dominance in a candidate set.
pub(crate) fn undominated(candidates: &[LexicalRuleId], spec: &LexicalSpec) -> Vec<LexicalRuleId> {
	candidates
		.iter()
		.copied()
		.filter(|rule| !candidates.iter().any(|other| *other != *rule && spec.dominates(*other, *rule)))
		.collect()
}

/// Successful static-validation evidence for a global scanner plan.
#[derive(Clone, Debug, Default)]
pub struct PlanValidation {
	/// Number of reachable distinct DFA states explored by the exact checker.
	pub reachable_state_count: usize,
	/// Number of reachable accepting (EOI) states examined.
	pub accepting_state_count: usize,
	/// Rules that can never be selected in any reachable accepting set.
	pub never_selected: Vec<NeverSelected>,
}

/// A validated deterministic global scanner plan.
#[derive(Debug)]
pub struct GlobalScannerPlan {
	recognizer: RecognizerPlan,
	spec: LexicalSpec,
	validation: PlanValidation,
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
		let validation = validate_global(&recognizer, spec)?;
		Ok(Self { recognizer, spec: spec.clone(), validation })
	}

	/// Convenience: build with default limits.
	pub fn build_default(spec: &LexicalSpec) -> Result<Self, LexError> {
		Self::build(spec, &crate::lex::recognizer::Limits::default())
	}

	/// The compiled recognition artifact.
	pub fn recognizer(&self) -> &RecognizerPlan { &self.recognizer }

	/// The authored specification.
	pub fn spec(&self) -> &LexicalSpec { &self.spec }

	/// The static-validation evidence.
	pub fn validation(&self) -> &PlanValidation { &self.validation }

	/// All lexical rule ids, in spec order (the global participation set).
	pub fn all_rule_ids(&self) -> Vec<LexicalRuleId> {
		self.spec.rules().iter().map(|rule| rule.id).collect()
	}
}

/// Applies dominance arbitration to a candidate set, returning the unique
/// selected rule id for a validated plan. Panics on non-singleton (which a
/// validated plan guarantees cannot occur at runtime).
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

fn reconstruct_witness(state: StateID, pred: &HashMap<StateID, (StateID, u8)>) -> String {
	let mut bytes: Vec<u8> = Vec::new();
	let mut current = state;
	// Walk predecessors back to the start state, collecting bytes in reverse.
	let mut chain = Vec::new();
	while let Some(&(parent, byte)) = pred.get(&current) {
		chain.push(byte);
		current = parent;
	}
	for byte in chain.iter().rev() {
		bytes.push(*byte);
	}
	// The accepted witness is UTF-8-safe by the first-scanner language boundary;
	// lossy conversion guards diagnostics against any unforeseen rendering issue.
	String::from_utf8_lossy(&bytes).into_owned()
}

/// Exact finite global-determinism validation over the dense DFA.
fn validate_global(
	recognizer: &RecognizerPlan,
	spec: &LexicalSpec,
) -> Result<PlanValidation, LexError> {
	let dfa = recognizer.dfa();
	let start = recognizer.start_state();

	let mut seen: HashSet<StateID> = HashSet::new();
	let mut queue: VecDeque<StateID> = VecDeque::new();
	let mut pred: HashMap<StateID, (StateID, u8)> = HashMap::new();

	// Rules that ever survive arbitration (appear as a unique winner).
	let mut ever_selected: HashSet<LexicalRuleId> = HashSet::new();
	// Rules that ever appear in any reachable accepting candidate set.
	let mut ever_accepted: HashSet<LexicalRuleId> = HashSet::new();

	let mut accepting_state_count = 0usize;
	let mut reachable_state_count = 0usize;

	seen.insert(start);
	queue.push_back(start);

	while let Some(state) = queue.pop_front() {
		reachable_state_count += 1;
		let eoi = dfa.next_eoi_state(state);
		if dfa.is_match_state(eoi) {
			accepting_state_count += 1;
			let candidates = collect_rule_ids(recognizer, eoi);
			ever_accepted.extend(candidates.iter().copied());
			let winners = undominated(&candidates, spec);
			if winners.len() != 1 {
				let dominance_edges = spec
					.dominance()
					.iter()
					.copied()
					.filter(|(a, b)| candidates.contains(a) && candidates.contains(b))
					.collect();
				let witness = reconstruct_witness(state, &pred);
				return Err(LexError::Conflict(LexicalConflict {
					witness,
					rules: candidates,
					undominated: winners,
					dominance_edges,
				}));
			}
			ever_selected.insert(winners[0]);
		}
		for unit in dfa.byte_classes().representatives(..) {
			// The EOI sentinel is not an ordinary byte; skip it (no byte
			// transition exists for it — it is handled via next_eoi_state).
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

	Ok(PlanValidation { reachable_state_count, accepting_state_count, never_selected })
}
