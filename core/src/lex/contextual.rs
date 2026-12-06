//! Context-relative scanner-policy validation.
//!
//! For a caller-admitted rule set, recognition first chooses the greatest
//! positive endpoint accepted by participating rules; only candidates accepting
//! at that endpoint are passed to direct, non-transitive dominance. It never
//! filters a globally chosen longer winner after the fact. Every admitted set
//! must leave one undominated candidate at each reachable observable endpoint,
//! or plan construction returns a typed conflict. Conflict witnesses are
//! ordered by shortest byte length, then lexicographic bytes, then canonical
//! context ID: breadth-first byte-depth traversal finds the shortest witness,
//! sorted byte-class representatives make equal-length paths lexicographic, and
//! the plan-local context ID resolves a tie across contexts.
//!
//! This policy shares the anchored recognizer with `GlobalScannerPlan`, but
//! proves determinism only for its finite admitted rule-ID contexts. The
//! recognizer and DFA remain derived private machinery; public evidence is
//! expressed in lexical identities, context IDs, and exact witnesses. This is
//! scanner-side policy only: it does not acquire contexts from parser state or
//! implement PSLR. The six-layer public boundary is recorded in
//! `ARCHITECTURE.md#contextual-scanning-and-acquisition-boundaries`.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use regex_automata::dfa::Automaton;
use regex_automata::util::primitives::StateID;

use super::error::{ConflictRule, LexError};
use super::plan::undominated;
use super::recognizer::Limits;
use super::spec::{Disposition, LexicalRuleId, LexicalSpec};

pub(crate) use super::recognizer::RecognizerPlan;

/// Opaque identifier for one canonical context in one contextual plan.
///
/// Context IDs are plan-local derived identity, not stable IDs across builds and
/// not lexical-rule or emitted-terminal identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContextId(usize);

impl ContextId {
	/// Zero-based position in the plan's canonical context table.
	pub fn index(self) -> usize { self.0 }
}

/// A validated context handle bound to the exact immutable plan that created it.
///
/// A handle carries no caller-mutable participant list: membership is resolved
/// through its plan-local context ID, and a distinct plan rejects it as foreign
/// even when that plan happens to admit an equal rule set.
#[derive(Clone)]
pub struct ContextHandle {
	plan_identity: Arc<()>,
	context: ContextId,
}

impl ContextHandle {
	/// The plan-local identity of this admitted context.
	pub fn id(&self) -> ContextId { self.context }
}

impl fmt::Debug for ContextHandle {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("ContextHandle").field("context", &self.context).finish_non_exhaustive()
	}
}

impl PartialEq for ContextHandle {
	fn eq(&self, other: &Self) -> bool {
		self.context == other.context && Arc::ptr_eq(&self.plan_identity, &other.plan_identity)
	}
}

impl Eq for ContextHandle {}

/// Resource budgets for finite-context validation.
///
/// The product traversal stores only reachable `(DFA state, context)` pairs, but
/// its size is not bounded by the recognizer's DFA limit alone. These independent
/// caps bound both the admitted context table and the sparse BFS frontier/history.
#[derive(Clone, Debug)]
pub struct ContextualPlanLimits {
	/// Maximum number of distinct canonical contexts admitted by one plan.
	pub max_contexts: usize,
	/// Maximum number of reachable `(DFA state, context)` pairs explored.
	pub max_state_context_pairs: usize,
}

impl Default for ContextualPlanLimits {
	fn default() -> Self { Self { max_contexts: 4_096, max_state_context_pairs: 250_000 } }
}

/// A rule that participates in a context-relative never-selected report.
///
/// This evidence is intentionally distinct from the global plan's
/// [`crate::lex::error::NeverSelected`]: selection is relative to the named
/// admitted context, including its always-participating skip rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextualNeverSelected {
	/// The context in which this rule was accepted but never selected.
	pub context: ContextId,
	/// The authored rule identity.
	pub rule: LexicalRuleId,
}

/// Successful evidence for one validated context.
#[derive(Clone, Debug)]
pub struct ContextValidation {
	/// Plan-local canonical context identity.
	pub context: ContextId,
	/// Effective participants, including every implicitly participating skip rule.
	pub participating_rules: Vec<LexicalRuleId>,
	/// Number of distinct reachable anchored DFA states visited for this context.
	pub reachable_dfa_states: usize,
	/// Rules present in at least one reachable exact accepting set.
	pub accepted_rules: Vec<LexicalRuleId>,
	/// Rules that uniquely win at least one reachable exact accepting set.
	pub selected_rules: Vec<LexicalRuleId>,
	/// Accepted rules that never uniquely win in this context.
	pub never_selected: Vec<ContextualNeverSelected>,
}

/// Aggregate counts across all admitted contexts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextualValidationSummary {
	/// Number of distinct canonical contexts validated.
	pub context_count: usize,
	/// Number of reachable `(DFA state, context)` product nodes visited.
	pub reachable_state_context_pairs: usize,
	/// Number of distinct `(context, rule)` pairs accepted somewhere.
	pub accepted_rule_context_pairs: usize,
	/// Number of distinct `(context, rule)` pairs selected somewhere.
	pub selected_rule_context_pairs: usize,
	/// Number of accepted `(context, rule)` pairs never selected in that context.
	pub never_selected_rule_context_pairs: usize,
}

/// Successful static-validation evidence for a contextual scanner plan.
#[derive(Clone, Debug, Default)]
pub struct ContextualPlanValidation {
	/// Context-specific reports in canonical context-ID order.
	pub contexts: Vec<ContextValidation>,
	/// Counts that describe the complete finite-context validation pass.
	pub aggregate: ContextualValidationSummary,
}

/// A shortest observable conflict in one admitted context.
///
/// The witness is the exact accepted UTF-8 lexeme. If several conflicts are
/// observable, validation orders them by shortest byte length, then
/// lexicographic witness bytes, then canonical context ID. `candidates` retain
/// authored rule provenance, while `undominated` and `dominance_edges` show the
/// direct arbitration evidence. An empty `undominated` set denotes a dominance
/// cycle; more than one survivor denotes unresolved competition.
#[derive(Clone, Debug)]
pub struct ContextualConflict {
	/// Context identity within the rejected plan's canonical context table.
	pub context: ContextId,
	/// Effective participating rule IDs for this context, including skip rules.
	pub participating_rules: Vec<LexicalRuleId>,
	/// Shortest accepted UTF-8 lexeme exposing the conflict.
	pub witness: String,
	/// Rules accepting exactly the witness, with authored provenance.
	pub candidates: Vec<ConflictRule>,
	/// Rules left undominated by direct pairwise dominance.
	pub undominated: Vec<LexicalRuleId>,
	/// Explicit dominance edges among the candidates.
	pub dominance_edges: Vec<(LexicalRuleId, LexicalRuleId)>,
}

/// Failure to compile or validate a contextual scanner plan, or to resolve a
/// handle through the plan that owns it.
#[derive(Debug)]
pub enum ContextualPlanError {
	/// The shared regular recognizer could not be compiled.
	Recognizer(LexError),
	/// A context referenced an ID not present in the plan's lexical snapshot.
	InvalidRuleRef(LexicalRuleId),
	/// The handle was created by a different contextual plan.
	ForeignPlan,
	/// The referenced handle contains an ID outside its owning plan's table.
	InvalidContextHandle(ContextId),
	/// The valid participant set is not one of this plan's admitted contexts.
	ContextNotAdmitted { participating_rules: Vec<LexicalRuleId> },
	/// The distinct canonical context table exceeded its configured bound.
	TooManyContexts { count: usize, limit: usize },
	/// Reachable product-state storage exceeded its configured bound.
	TooManyStateContextPairs { context: ContextId, limit: usize },
	/// A context has an observable non-deterministic lexical competition.
	Conflict(ContextualConflict),
}

impl fmt::Display for ContextualPlanError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Recognizer(error) => write!(f, "contextual recognizer compilation failed: {error}"),
			Self::InvalidRuleRef(rule) => write!(f, "context references unknown lexical rule {rule:?}"),
			Self::ForeignPlan => write!(f, "context handle belongs to a different contextual plan"),
			Self::InvalidContextHandle(context) => {
				write!(f, "context handle {context:?} is invalid for its owning plan")
			}
			Self::ContextNotAdmitted { participating_rules } => write!(
				f,
				"participant set {participating_rules:?} was not admitted by this contextual plan"
			),
			Self::TooManyContexts { count, limit } => {
				write!(f, "context count {count} exceeds configured limit {limit}")
			}
			Self::TooManyStateContextPairs { context, limit } => write!(
				f,
				"context validation exceeded {limit} reachable state-context pairs at {context:?}"
			),
			Self::Conflict(conflict) => write!(
				f,
				"context {:?} has lexical conflict on {:?} among {:?}",
				conflict.context, conflict.witness, conflict.undominated
			),
		}
	}
}

impl Error for ContextualPlanError {
	fn source(&self) -> Option<&(dyn Error + 'static)> {
		match self {
			Self::Recognizer(error) => Some(error),
			_ => None,
		}
	}
}

#[derive(Clone, Debug)]
struct ContextEntry {
	id: ContextId,
	participants: Vec<LexicalRuleId>,
}

/// A compiled recognizer plus a finite collection of independently validated
/// lexical participation contexts.
///
/// Unlike [`super::plan::GlobalScannerPlan`], this plan does not require the
/// entire specification to be globally deterministic. Each admitted context is
/// validated independently, with all skip rules participating in every context.
/// This type owns the context table and its determinism proof; cursor transactions
/// remain a separate runtime concern.
#[derive(Debug)]
pub struct ContextualScannerPlan {
	// Runtime construction must use this exact validated automaton rather than
	// recompiling a second recognizer from the same specification.
	recognizer: RecognizerPlan,
	spec: LexicalSpec,
	contexts: Vec<ContextEntry>,
	plan_identity: Arc<()>,
	validation: ContextualPlanValidation,
}

impl ContextualScannerPlan {
	/// Compiles and validates `contexts` using the regular recognizer limits and
	/// default contextual-validation budgets.
	///
	/// Each supplied vector lists context-selectable rule IDs. IDs are
	/// canonicalized as a sorted set (duplicate IDs are deduplicated), and every
	/// skip rule is added to every effective set whether or not it was listed. A
	/// legal empty emitting set is distinct from an invalid rule reference. Context
	/// IDs follow lexicographic order of these canonical effective sets.
	pub fn build(
		spec: &LexicalSpec,
		contexts: &[Vec<LexicalRuleId>],
		recognizer_limits: &Limits,
	) -> Result<Self, ContextualPlanError> {
		Self::build_with_limits(spec, contexts, recognizer_limits, &ContextualPlanLimits::default())
	}

	/// Convenience: compile and validate with default recognizer and context limits.
	pub fn build_default(
		spec: &LexicalSpec,
		contexts: &[Vec<LexicalRuleId>],
	) -> Result<Self, ContextualPlanError> {
		Self::build(spec, contexts, &Limits::default())
	}

	/// Compiles and validates using explicit recognizer and product-BFS budgets.
	pub fn build_with_limits(
		spec: &LexicalSpec,
		requested_contexts: &[Vec<LexicalRuleId>],
		recognizer_limits: &Limits,
		context_limits: &ContextualPlanLimits,
	) -> Result<Self, ContextualPlanError> {
		let mut canonical_contexts = BTreeSet::new();
		for requested in requested_contexts {
			canonical_contexts.insert(canonical_participants(spec, requested)?);
		}
		if canonical_contexts.len() > context_limits.max_contexts {
			return Err(ContextualPlanError::TooManyContexts {
				count: canonical_contexts.len(),
				limit: context_limits.max_contexts,
			});
		}
		let contexts: Vec<_> = canonical_contexts
			.into_iter()
			.enumerate()
			.map(|(index, participants)| ContextEntry { id: ContextId(index), participants })
			.collect();

		let recognizer =
			RecognizerPlan::compile(spec, recognizer_limits).map_err(ContextualPlanError::Recognizer)?;
		let validation = validate_contexts(&recognizer, spec, &contexts, context_limits)?;
		Ok(Self { recognizer, spec: spec.clone(), contexts, plan_identity: Arc::new(()), validation })
	}

	/// Returns a bound handle for a context admitted during plan construction.
	///
	/// The same set semantics and implicit skip participation used by `build`
	/// apply here. A valid but unadmitted set is rejected rather than being
	/// dynamically added to a plan whose determinism proof did not cover it.
	pub fn context(&self, requested: &[LexicalRuleId]) -> Result<ContextHandle, ContextualPlanError> {
		let participants = canonical_participants(&self.spec, requested)?;
		let index =
			self.contexts.binary_search_by(|context| context.participants.cmp(&participants)).map_err(
				|_| ContextualPlanError::ContextNotAdmitted { participating_rules: participants },
			)?;
		Ok(ContextHandle {
			plan_identity: Arc::clone(&self.plan_identity),
			context: self.contexts[index].id,
		})
	}

	/// Resolves a handle to its effective participants, rejecting foreign or
	/// malformed handles before any policy result is used.
	pub fn context_rules(
		&self,
		handle: &ContextHandle,
	) -> Result<&[LexicalRuleId], ContextualPlanError> {
		let entry = self.entry_for(handle)?;
		Ok(&entry.participants)
	}

	/// Returns successful per-context and aggregate validation evidence.
	pub fn validation(&self) -> &ContextualPlanValidation { &self.validation }

	/// Returns validation evidence for a handle owned by this plan.
	pub fn context_validation(
		&self,
		handle: &ContextHandle,
	) -> Result<&ContextValidation, ContextualPlanError> {
		let entry = self.entry_for(handle)?;
		self
			.validation
			.contexts
			.get(entry.id.0)
			.ok_or(ContextualPlanError::InvalidContextHandle(entry.id))
	}

	pub(super) fn resolve_context(
		&self,
		handle: &ContextHandle,
	) -> Result<(ContextId, &[LexicalRuleId]), ContextualPlanError> {
		let entry = self.entry_for(handle)?;
		Ok((entry.id, &entry.participants))
	}

	pub(super) fn recognizer(&self) -> &RecognizerPlan { &self.recognizer }

	pub(super) fn spec(&self) -> &LexicalSpec { &self.spec }

	pub(super) fn identity(&self) -> &Arc<()> { &self.plan_identity }

	fn entry_for(&self, handle: &ContextHandle) -> Result<&ContextEntry, ContextualPlanError> {
		if !Arc::ptr_eq(&self.plan_identity, &handle.plan_identity) {
			return Err(ContextualPlanError::ForeignPlan);
		}
		self
			.contexts
			.get(handle.context.0)
			.filter(|entry| entry.id == handle.context)
			.ok_or(ContextualPlanError::InvalidContextHandle(handle.context))
	}
}

fn canonical_participants(
	spec: &LexicalSpec,
	requested: &[LexicalRuleId],
) -> Result<Vec<LexicalRuleId>, ContextualPlanError> {
	let mut participants = BTreeSet::new();
	for rule in requested {
		if spec.rule(*rule).is_none() {
			return Err(ContextualPlanError::InvalidRuleRef(*rule));
		}
		participants.insert(*rule);
	}
	// Skip rules are a policy-wide participant set. Adding them before context
	// interning means a skip rule cannot accidentally become disabled by an
	// otherwise-empty lexical mode or be selected under a different context
	// during speculative skip processing.
	participants.extend(
		spec
			.rules()
			.iter()
			.filter_map(|rule| matches!(&rule.disposition, Disposition::Skip).then_some(rule.id)),
	);
	Ok(participants.into_iter().collect())
}

#[derive(Default)]
struct ContextAccumulator {
	reachable_dfa_states: usize,
	accepted: BTreeSet<LexicalRuleId>,
	selected: BTreeSet<LexicalRuleId>,
}

/// Proves each admitted policy deterministic by exploring the sparse product of
/// anchored DFA states and context IDs. For any accepted lexeme `w`, the input
/// ending at `w` makes its EOI candidate set observable as the maximal token, so
/// checking every reachable EOI state is exact; an in-stream delayed match alone
/// is only prefix evidence and is not arbitrated here.
///
/// The BFS keeps the shortest path to each product node. Contexts are seeded in
/// canonical ID order and byte-class representatives are sorted, so equal-length
/// conflicts are resolved by byte sequence and then context ID, independent of
/// hash iteration order. Each context gets its own acceptance and selection
/// evidence; the product key prevents a state visited under one participant mask
/// from standing in for another.
fn validate_contexts(
	recognizer: &RecognizerPlan,
	spec: &LexicalSpec,
	contexts: &[ContextEntry],
	limits: &ContextualPlanLimits,
) -> Result<ContextualPlanValidation, ContextualPlanError> {
	let dfa = recognizer.dfa();
	let start = recognizer.start_state();
	let mut representatives: Vec<u8> =
		dfa.byte_classes().representatives(..).filter_map(|unit| unit.as_u8()).collect();
	// Byte-class iteration is backend-derived. Sorting its representatives makes
	// equal-length witness selection explicit and stable across backend changes.
	representatives.sort_unstable();
	representatives.dedup();

	let mut queue = VecDeque::new();
	let mut seen = HashSet::new();
	let mut predecessor: HashMap<(StateID, ContextId), ((StateID, ContextId), u8)> = HashMap::new();
	let mut accumulators: Vec<_> =
		(0..contexts.len()).map(|_| ContextAccumulator::default()).collect();

	for context in contexts {
		let node = (start, context.id);
		if seen.len() >= limits.max_state_context_pairs {
			return Err(ContextualPlanError::TooManyStateContextPairs {
				context: context.id,
				limit: limits.max_state_context_pairs,
			});
		}
		seen.insert(node);
		queue.push_back((node, 0usize));
	}

	while let Some((_, depth)) = queue.front().copied() {
		// Check every product node at one byte depth before expanding the next
		// level. That makes the first rejected witness globally shortest across
		// contexts; conflicts at that depth are then tied by representative-byte
		// order and finally canonical context ID. FIFO discovery plus sorted byte
		// representatives also gives each state its lexicographically first path.
		let mut level = Vec::new();
		while queue.front().is_some_and(|(_, node_depth)| *node_depth == depth) {
			level.push(queue.pop_front().expect("front was checked").0);
		}

		let mut conflicts = Vec::new();
		for &(state, context_id) in &level {
			let context = &contexts[context_id.0];
			let accumulator = &mut accumulators[context_id.0];
			accumulator.reachable_dfa_states += 1;

			// EOI asks which patterns accept the exact prefix represented by this
			// DFA path. Delayed in-stream match states are not exact endpoint
			// evidence and must not shift a witness by one byte.
			let eoi = dfa.next_eoi_state(state);
			if !dfa.is_match_state(eoi) {
				continue;
			}
			let candidates = collect_context_candidates(recognizer, eoi, context);
			if candidates.is_empty() {
				continue;
			}
			accumulator.accepted.extend(candidates.iter().copied());
			let winners = undominated(&candidates, spec);
			if winners.len() != 1 {
				let witness = reconstruct_witness((state, context_id), &predecessor);
				let dominance_edges = spec
					.dominance()
					.iter()
					.copied()
					.filter(|(dominant, submissive)| {
						candidates.contains(dominant) && candidates.contains(submissive)
					})
					.collect();
				let rules = candidates
					.iter()
					.map(|id| ConflictRule {
						rule: *id,
						provenance: spec.rule(*id).and_then(|rule| rule.provenance.clone()),
					})
					.collect();
				conflicts.push(ContextualConflict {
					context: context_id,
					participating_rules: context.participants.clone(),
					witness,
					candidates: rules,
					undominated: winners,
					dominance_edges,
				});
			} else {
				accumulator.selected.insert(winners[0]);
			}
		}
		if !conflicts.is_empty() {
			let conflict = conflicts
				.into_iter()
				.min_by(|left, right| {
					left
						.witness
						.as_bytes()
						.cmp(right.witness.as_bytes())
						.then_with(|| left.context.cmp(&right.context))
				})
				.expect("non-empty conflict level");
			return Err(ContextualPlanError::Conflict(conflict));
		}

		for (state, context_id) in level {
			for &byte in &representatives {
				let next = dfa.next_state(state, byte);
				if dfa.is_dead_state(next) {
					continue;
				}
				let next_node = (next, context_id);
				if seen.contains(&next_node) {
					continue;
				}
				if seen.len() >= limits.max_state_context_pairs {
					return Err(ContextualPlanError::TooManyStateContextPairs {
						context: context_id,
						limit: limits.max_state_context_pairs,
					});
				}
				seen.insert(next_node);
				predecessor.insert(next_node, ((state, context_id), byte));
				queue.push_back((next_node, depth + 1));
			}
		}
	}

	let mut reports = Vec::with_capacity(contexts.len());
	let mut summary = ContextualValidationSummary {
		context_count: contexts.len(),
		reachable_state_context_pairs: seen.len(),
		..ContextualValidationSummary::default()
	};
	for (context, accumulator) in contexts.iter().zip(accumulators) {
		let accepted_rules: Vec<_> = accumulator.accepted.into_iter().collect();
		let selected_rules: Vec<_> = accumulator.selected.into_iter().collect();
		let never_selected: Vec<_> = accepted_rules
			.iter()
			.copied()
			.filter(|rule| !selected_rules.contains(rule))
			.map(|rule| ContextualNeverSelected { context: context.id, rule })
			.collect();
		summary.accepted_rule_context_pairs += accepted_rules.len();
		summary.selected_rule_context_pairs += selected_rules.len();
		summary.never_selected_rule_context_pairs += never_selected.len();
		reports.push(ContextValidation {
			context: context.id,
			participating_rules: context.participants.clone(),
			reachable_dfa_states: accumulator.reachable_dfa_states,
			accepted_rules,
			selected_rules,
			never_selected,
		});
	}
	Ok(ContextualPlanValidation { contexts: reports, aggregate: summary })
}

fn collect_context_candidates(
	recognizer: &RecognizerPlan,
	state: StateID,
	context: &ContextEntry,
) -> Vec<LexicalRuleId> {
	let dfa = recognizer.dfa();
	let mut candidates = Vec::new();
	for index in 0..dfa.match_len(state) {
		let rule = recognizer.rule_of_pattern(dfa.match_pattern(state, index));
		if context.participants.binary_search(&rule).is_ok() {
			candidates.push(rule);
		}
	}
	candidates.sort_unstable();
	candidates.dedup();
	candidates
}

fn reconstruct_witness(
	mut node: (StateID, ContextId),
	predecessor: &HashMap<(StateID, ContextId), ((StateID, ContextId), u8)>,
) -> String {
	let mut reversed = Vec::new();
	while let Some(&(parent, byte)) = predecessor.get(&node) {
		reversed.push(byte);
		node = parent;
	}
	reversed.reverse();
	String::from_utf8(reversed)
		.expect("UTF-8-safe lexical patterns make every accepted conflict witness valid UTF-8")
}
