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
use crate::lexer::error::{ConflictRule, LexError, LexicalConflict, NeverSelected};
use crate::lexer::spec::{LexicalRuleId, LexicalSpec};
use crate::recognizer::scanner::{
	ScannerArtifact, ScannerArtifactError, ScannerPolicy, ScannerRow, encode_scanner_table,
};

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
		limits: &crate::lexer::recognizer::Limits,
	) -> Result<Self, LexError> {
		let recognizer = RecognizerPlan::compile(spec, limits)?;
		let (validation, arbitration) = validate_global(&recognizer, spec)?;
		Ok(Self { recognizer, spec: spec.clone(), validation, arbitration })
	}

	/// Convenience: build with default limits.
	pub fn build_default(spec: &LexicalSpec) -> Result<Self, LexError> {
		Self::build(spec, &crate::lexer::recognizer::Limits::default())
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

	/// Extracts this plan's scan-time tables into a deployable [`ScannerArtifact`].
	///
	/// This is the scanner side of artifact deployment: everything a token-acquisition loop
	/// consults, as validated data a generator-free host can decode and execute. It carries
	/// what the walk reads — the transition function over byte equivalence classes plus the
	/// end-of-input column, which states accept and with which candidates, the dominance
	/// relation those candidates are filtered by, and each rule's disposition — and nothing
	/// that only construction or validation consults: no pattern text, no expression tree,
	/// no automaton-library state, no conflict witnesses. See the
	/// [`scanner`](crate::recognizer::scanner) module for the format, the deployable policy and
	/// the declared limitation to global arbitration.
	///
	/// Cost: this walks the compiled automaton once, over one representative byte per
	/// equivalence class per reachable state, which is the same traversal
	/// `validate_global` already performed at build time. It is preparation work, and the
	/// artifact it produces is what a deployment ships.
	pub fn runtime_artifact(&self) -> Result<ScannerArtifact, ScannerArtifactError> {
		self.extract_deployment()
	}

	/// Encodes `runtime_artifact` into scanner envelope bytes.
	///
	/// A scanner artifact is a *separate* document from a parser artifact, not a section
	/// appended to one: the two tables are produced by different owners, are validated
	/// against different invariants, and are versioned independently. Their pairing is a
	/// claim about terminal spellings, checked by
	/// [`ScannerArtifact::matches_parser_vocabulary`](crate::recognizer::scanner::ScannerArtifact::matches_parser_vocabulary),
	/// never a shared file format.
	pub fn runtime_artifact_bytes(&self) -> Result<Vec<u8>, ScannerArtifactError> {
		self.runtime_artifact()?.to_bytes()
	}

	/// Extracts the tables this plan's scanner actually consults while scanning.
	///
	/// The traversal is the same reachable-state walk [`validate_global`] performed, but it
	/// answers a different question: not *is this scanner deterministic* — proven at build
	/// time — but *what does a scan read*. Three representation decisions are made here, and
	/// they are why this is a deployment rather than a table dump:
	///
	/// * **Byte equivalence classes, not bytes.** The automaton indexes transitions by byte
	///   *class*, so the artifact ships a byte-to-class map plus one column per class. The
	///   numbering is re-derived in first-appearance order, because the artifact's canonical
	///   form — and with it its byte-identical re-encode — must not depend on a backend's
	///   internal class assignment.
	/// * **Every alphabet symbol is followed, end-of-input included.** Validation can prove an
	///   accepting state's winner without ever queueing that state, because an acceptance at
	///   end of input is reached by the end-of-input transition: a lexeme ending exactly at the
	///   end of the input is recognized only by taking it. A deployment that copied
	///   validation's visit set would ship an accepting state its own table does not contain,
	///   and would truncate exactly those lexemes. So end-of-input successors are visited as
	///   ordinary states here.
	/// * **The dead state becomes one self-looping row.** A transition into the dead state is
	///   how a maximal-munch attempt stops consuming bytes without failing, so the deployed
	///   table needs a row for it, while the backend exposes it as a sentinel it never expands.
	///   Writing its row without consulting the backend is sound only because a dead state is
	///   never also a match state and is closed under the alphabet; both are verified rather
	///   than assumed, and a backend that stopped behaving this way is refused instead of
	///   silently misrepresented.
	///
	/// Arbitration is deliberately *not* copied. The artifact carries each accepting state's
	/// candidate group and the authored dominance relation, and the decoder derives the winner
	/// from those; what is checked here is that the derived answer is the same winner this
	/// plan's validated arbitration computed, so a deployed table cannot tokenize by a
	/// different policy than the scanner it was extracted from.
	fn extract_deployment(&self) -> Result<ScannerArtifact, ScannerArtifactError> {
		let dfa = self.recognizer.dfa();
		let start = self.recognizer.start_state();

		// Byte classes in the artifact's canonical numbering: scan bytes in order and give a
		// new class id only to the first byte carrying a backend class not seen yet. Bytes
		// therefore share a class exactly when the backend shares them, which is what makes one
		// representative per class sufficient below, and the result is the dense
		// first-appearance numbering the decoder requires.
		let classes = dfa.byte_classes();
		let mut byte_class = [0u8; 256];
		let mut representative: Vec<u8> = Vec::new();
		let mut local_of_class: [Option<u8>; 256] = [None; 256];
		for byte in 0..=u8::MAX {
			let class = usize::from(classes.get(byte));
			let local = match local_of_class[class] {
				Some(local) => local,
				None => {
					let local =
						u8::try_from(representative.len()).map_err(|_| ScannerArtifactError::TooLarge)?;
					local_of_class[class] = Some(local);
					representative.push(byte);
					local
				}
			};
			byte_class[usize::from(byte)] = local;
		}
		let byte_class_count =
			u32::try_from(representative.len()).map_err(|_| ScannerArtifactError::TooLarge)?;

		// Rule coordinates are the specification's declaration order, which is also the order
		// `LexicalSpec::rules` iterates, so an artifact-local rule id is an ordinal of this
		// plan's own rule domain — never an authored name or a backend pattern id.
		let rules =
			u32::try_from(self.spec.rules().len()).map_err(|_| ScannerArtifactError::TooLarge)?;
		let rule_local = |id: LexicalRuleId| -> Result<u32, ScannerArtifactError> {
			let ordinal = u32::try_from(id.index()).map_err(|_| {
				ScannerArtifactError::ProducerRejected("rule ordinal exceeds the deployable rule domain")
			})?;
			if ordinal >= rules {
				return Err(ScannerArtifactError::ProducerRejected(
					"rule ordinal is outside the specification's rule domain",
				));
			}
			Ok(ordinal)
		};

		// Dispositions and terminal spellings are language facts a scan needs: `Skip` decides
		// whether the selected lexeme is trivia, and an emitted terminal's spelling is what a
		// generator-free host hands the parser. Pattern text is not shipped.
		let mut terminal_of_rule = Vec::with_capacity(self.spec.rules().len());
		for rule in self.spec.rules() {
			terminal_of_rule.push(rule.disposition.name().map(str::to_owned));
		}

		// Authored dominance, mapped to artifact-local rule coordinates. Self-pairs are dropped
		// because dominance compares two *different* candidates: in the artifact's strictly
		// ascending pair order a self-pair would be malformed, and it is semantically inert
		// either way. The pair order is already ascending because `LexicalSpec` keys its
		// dominance set by rule ordinal.
		let mut dominance = Vec::new();
		for (dominant, dominated) in self.spec.dominance() {
			if dominant == dominated {
				continue;
			}
			dominance.push((rule_local(*dominant)?, rule_local(*dominated)?));
		}

		// Reachable-state extraction. Artifact-local state ids are assigned in discovery order
		// and rows are emitted in that same order, which the check below pins so the implicit
		// row indexing can never drift from the coordinate map.
		let mut local: HashMap<StateID, u32> = HashMap::new();
		local.insert(start, 0);
		let mut queue: VecDeque<StateID> = VecDeque::new();
		queue.push_back(start);
		let mut states: Vec<ScannerRow> = Vec::new();
		let mut dead: Option<u32> = None;
		while let Some(state) = queue.pop_front() {
			let index = local[&state];
			if index as usize != states.len() {
				return Err(ScannerArtifactError::ProducerRejected(
					"state discovery order does not match the extracted row order",
				));
			}
			let is_dead = dfa.is_dead_state(state);
			let is_match = dfa.is_match_state(state);
			let width = representative.len() + 1;
			let row = if is_dead {
				// Soundness of the synthesized self-loop row, verified rather than assumed: the
				// backend reports a dead state as never accepting and closed under the alphabet.
				// If either stopped holding, a self-loop row would silently change which lexemes
				// this table accepts.
				if is_match {
					return Err(ScannerArtifactError::ProducerRejected(
						"the dead state reports an acceptance, which no deployed table can represent",
					));
				}
				for &byte in &representative {
					if !dfa.is_dead_state(dfa.next_state(state, byte)) {
						return Err(ScannerArtifactError::ProducerRejected(
							"the dead state is not closed under the byte alphabet",
						));
					}
				}
				if !dfa.is_dead_state(dfa.next_eoi_state(state)) {
					return Err(ScannerArtifactError::ProducerRejected(
						"the dead state is not closed under end of input",
					));
				}
				vec![index; width]
			} else {
				let mut row = Vec::with_capacity(width);
				for &byte in &representative {
					row.push(visit_target(
						dfa.next_state(state, byte),
						dfa,
						&mut local,
						&mut queue,
						&mut dead,
					)?);
				}
				// End of input is the last column of every row, so a lexeme ending at the end of
				// the input needs no special case in the deployed walk.
				row.push(visit_target(dfa.next_eoi_state(state), dfa, &mut local, &mut queue, &mut dead)?);
				row
			};

			let mut candidates = Vec::new();
			if is_match {
				let accepted = collect_rule_ids(&self.recognizer, state);
				let mut ordered: Vec<u32> = Vec::with_capacity(accepted.len());
				for rule in &accepted {
					ordered.push(rule_local(*rule)?);
				}
				ordered.sort_unstable();
				if ordered.windows(2).any(|pair| pair[0] == pair[1]) {
					return Err(ScannerArtifactError::ProducerRejected(
						"an accepting state reports the same rule twice",
					));
				}
				candidates = ordered;
				// Cross-check with the plan's validated arbitration. The decoder derives this
				// winner from the shipped candidates and dominance and refuses any accepting
				// state without exactly one survivor, so agreeing with `self.arbitration` on
				// every accepting state proves both scanners select the same rule.
				let expected =
					self.arbitration.get(&state).ok_or(ScannerArtifactError::ProducerRejected(
						"an accepting state has no validated arbitration entry",
					))?;
				let survivor = undominated(&accepted, &self.spec).into_iter().next().ok_or(
					ScannerArtifactError::ProducerRejected(
						"dominance leaves no survivor at an accepting state",
					),
				)?;
				if survivor != *expected {
					return Err(ScannerArtifactError::ProducerRejected(
						"deployed dominance disagrees with the validated arbitration",
					));
				}
			}
			states.push(ScannerRow::new(row, candidates, is_dead, is_match));
		}

		// The hand-over point between the two domains: the lexical extractor has produced
		// what it observed (rows in artifact-local coordinates, one terminal spelling per
		// authored rule, dominance pairs in artifact-local rule coordinates), and the
		// recognizer's producer route alone turns that into deployed bytes, canonicalizes the
		// vocabulary and proves the result by decoding it. Nothing here builds artifact
		// fields, so no wire invariant is restated on this side of the boundary.
		encode_scanner_table(
			ScannerPolicy::Global,
			terminal_of_rule,
			byte_class,
			byte_class_count,
			states,
			dominance,
		)
	}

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

/// Assigns an artifact-local state coordinate to a transition target, queueing it for
/// extraction.
///
/// The dead state is the single exception to expansion, not to numbering: it is numbered on
/// first sight like any other target so every transition can name it, but its deployed row is
/// the uniform self-loop the extraction loop writes after verifying the sentinel's closure,
/// because the backend describes the dead state only as a sentinel it never expands.
fn visit_target<A: Automaton>(
	target: StateID,
	dfa: &A,
	local: &mut HashMap<StateID, u32>,
	queue: &mut VecDeque<StateID>,
	dead: &mut Option<u32>,
) -> Result<u32, ScannerArtifactError> {
	if let Some(&index) = local.get(&target) {
		return Ok(index);
	}
	if dfa.is_dead_state(target) {
		if let Some(index) = *dead {
			return Ok(index);
		}
	}
	let index = u32::try_from(local.len())
		.map_err(|_| ScannerArtifactError::ProducerRejected("state domain exceeds u32"))?;
	local.insert(target, index);
	if dfa.is_dead_state(target) {
		*dead = Some(index);
	}
	queue.push_back(target);
	Ok(index)
}
