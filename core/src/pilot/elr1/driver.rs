//! ELR(1) runtime execution.
//!
//! Runs a canonical ELR(1) pilot over a token source with one-symbol lookahead.
//! The pilot is conflict-free by construction, so each configuration has a
//! deterministic action: shift the current terminal when a terminal transition
//! exists, otherwise reduce the final candidate whose lookahead set admits the
//! current token or genuine end-of-input.
//!
//! Pilot transitions are compiled into a dense, artifact-local dispatch during
//! construction. This only replaces logical transition lookup; the dynamic
//! vector stack remains responsible for candidate activity, `rho`, origins, and
//! restoration.
//!
//! Runtime candidates carry an origin-specific lookahead subset (`rho`): after a
//! conflict-free convergent transition, distinct origins that map to one grouped
//! pilot candidate keep their own `rho` and are not merged, matching Breveglieri's
//! stack-candidate `rho` being a subset of the grouped pilot `pi`. Each candidate
//! also carries the vector-stack index where its current handle began (Algorithm
//! 3.11's `elemid`), so closure cycles remain finite while variable-length handles
//! and caller configurations are restored exactly.
//!
//! This implementation is retained as a legacy differential/benchmark reference;
//! the production `ParserPlan` and JSON paths execute through the `runtime` module.
//! Runtime reduction observations identify the exact plan-local final node, and the
//! core projection inverse restores its canonical `ItemKey` for semantic folds.
//! This reference remains valuable because it independently exercises the ELR
//! candidate/stack algorithm; it is not the production executor for parser facades.

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::types::{
	NoTokenCause, ParseError, ParseErrorKind, ParseEvent, ParseObserver, TokenSource,
};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::Arc;

use super::analysis::InitialTerminalSets;
use super::dispatch::{ActionCode, LogicalAction};
use super::lookahead::{CanonicalLookaheadSet, LookaheadAtom};
use super::pilot::{ConflictFreeElr1Pilot, Elr1Pilot};

/// Diagnostic counters for the feature-gated parser harness.
///
/// Release non-test builds with `backend-bench-unprofiled` compile counter
/// updates out; profile values from that configuration are intentionally zero.
#[cfg(feature = "backend-bench")]
#[derive(Clone, Copy, Debug, Default)]
pub struct RuntimeProfile {
	pub iterations: u64,
	pub action_lookups: u64,
	pub goto_lookups: u64,
	pub closure_visits: u64,
	pub candidate_insertions: u64,
	pub candidate_filter_checks: u64,
	pub candidate_matches: u64,
	/// Compiled shifts with one active physical candidate (ordinary path).
	pub ordinary_shifts: u64,
	/// Compiled shifts retaining multiple candidates (exact fallback path).
	pub fallback_shifts: u64,
	pub shifts: u64,
	pub reductions: u64,
	pub no_progress_insertions: u64,
	pub no_progress_bucket_probes: u64,
	pub no_progress_stack_equality_tests: u64,
	pub no_progress_stack_entry_comparisons: u64,
	pub no_progress_duplicate_hits: u64,
	pub no_progress_buckets_created: u64,
	pub no_progress_bucket_capacity_grows: u64,
	pub no_progress_clears: u64,
	pub no_progress_insert_stack_depth_sum: u64,
	pub no_progress_unique_snapshots: u64,
	pub no_progress_snapshot_entries: u64,
	/// Exact `Vec<StackEntry>` payload bytes requested by `stack.to_vec()`.
	pub no_progress_snapshot_payload_bytes: u64,
	/// One Arc-backed candidate-slice handle is cloned per saved stack entry.
	pub no_progress_snapshot_candidate_handles: u64,
	pub no_progress_root_pushes: u64,
	pub no_progress_root_nodes: u64,
	pub no_progress_root_reuses: u64,
	/// Logical payload bytes for persistent root nodes/keys; excludes map capacity and allocator overhead.
	pub no_progress_root_payload_bytes: u64,
	pub no_progress_root_equality_checks: u64,
	pub closure_activations: u64,
	pub closure_steps: u64,
	pub candidate_flow_lookups: u64,
	pub rho_union_ops: u64,
	pub rho_union_atoms_added: u64,
	pub rho_union_input_atoms: u64,
	pub rho_membership_tests: u64,
	pub rho_clone_ops: u64,
	pub rho_clone_atoms: u64,
	pub candidate_cardinality_samples: u64,
	pub candidate_cardinality_total: u64,
	pub candidate_cardinality_max: u64,
	pub rho_cardinality_samples: u64,
	pub rho_cardinality_total: u64,
	pub rho_cardinality_max: u64,
	pub origin_restorations: u64,
	pub origin_candidates_restored: u64,
	pub origin_stack_entries_discarded: u64,
}

#[cfg(feature = "backend-bench")]
thread_local! {
	// Profiling is deliberately opt-in, but its counters sit on every compiled
	// hot-path operation when `backend-bench` is enabled. `UnsafeCell` is sound
	// here because TLS gives each thread exclusive access; unlike `RefCell`, it
	// removes a borrow flag check from every increment while retaining the same
	// per-thread isolation and reset/snapshot API.
	static PROFILE: std::cell::UnsafeCell<RuntimeProfile> = const {
		std::cell::UnsafeCell::new(RuntimeProfile {
			iterations: 0,
			action_lookups: 0,
			goto_lookups: 0,
			closure_visits: 0,
			candidate_insertions: 0,
			candidate_filter_checks: 0,
			candidate_matches: 0,
			ordinary_shifts: 0,
			fallback_shifts: 0,
			shifts: 0,
			reductions: 0,
			no_progress_insertions: 0,
			no_progress_bucket_probes: 0,
			no_progress_stack_equality_tests: 0,
			no_progress_stack_entry_comparisons: 0,
			no_progress_duplicate_hits: 0,
			no_progress_buckets_created: 0,
			no_progress_bucket_capacity_grows: 0,
			no_progress_clears: 0,
			no_progress_insert_stack_depth_sum: 0,
			no_progress_unique_snapshots: 0,
			no_progress_snapshot_entries: 0,
			no_progress_snapshot_payload_bytes: 0,
			no_progress_snapshot_candidate_handles: 0,
			no_progress_root_pushes: 0,
			no_progress_root_nodes: 0,
			no_progress_root_reuses: 0,
			no_progress_root_payload_bytes: 0,
			no_progress_root_equality_checks: 0,
			closure_activations: 0,
			closure_steps: 0,
			candidate_flow_lookups: 0,
			rho_union_ops: 0,
			rho_union_atoms_added: 0,
			rho_union_input_atoms: 0,
			rho_membership_tests: 0,
			rho_clone_ops: 0,
			rho_clone_atoms: 0,
			candidate_cardinality_samples: 0,
			candidate_cardinality_total: 0,
			candidate_cardinality_max: 0,
			rho_cardinality_samples: 0,
			rho_cardinality_total: 0,
			rho_cardinality_max: 0,
			origin_restorations: 0,
			origin_candidates_restored: 0,
			origin_stack_entries_discarded: 0,
		})
	};
}

#[cfg(feature = "backend-bench")]
pub(crate) fn reset_runtime_profile() {
	PROFILE.with(|profile| unsafe { *profile.get() = RuntimeProfile::default() });
}

#[cfg(feature = "backend-bench")]
pub(crate) fn runtime_profile() -> RuntimeProfile {
	PROFILE.with(|profile| unsafe { *profile.get() })
}

// In release benchmark builds, `backend-bench-unprofiled` compiles out every
// counter update; unit tests keep instrumentation enabled so profile assertions
// continue to validate the diagnostic path.
#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
macro_rules! profile_inc {
	($field:ident, $amount:expr) => {
		PROFILE.with(|profile| unsafe { (*profile.get()).$field += $amount });
	};
}

#[cfg(any(not(feature = "backend-bench"), all(feature = "backend-bench-unprofiled", not(test))))]
macro_rules! profile_inc {
	($field:ident, $amount:expr) => {};
}

#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
macro_rules! profile_max {
	($field:ident, $amount:expr) => {
		PROFILE.with(|profile| unsafe {
			let profile = &mut *profile.get();
			profile.$field = profile.$field.max($amount);
		});
	};
}

#[cfg(any(not(feature = "backend-bench"), all(feature = "backend-bench-unprofiled", not(test))))]
macro_rules! profile_max {
	($field:ident, $amount:expr) => {};
}

/// Commits counters accumulated by the parser's tight control loop once, at
/// function exit.  The benchmark profile is diagnostic only; paying a TLS
/// access for every shift/filter/reduction would distort the very execution it
/// is intended to measure.  Helper routines retain `profile_inc!` because they
/// are not inside this loop and their call boundaries are useful in profiles.
#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
struct HotProfileCommit {
	profile: RuntimeProfile,
}

#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
impl Drop for HotProfileCommit {
	fn drop(&mut self) {
		PROFILE.with(|profile| unsafe {
			let profile = &mut *profile.get();
			profile.iterations += self.profile.iterations;
			profile.action_lookups += self.profile.action_lookups;
			profile.goto_lookups += self.profile.goto_lookups;
			profile.candidate_filter_checks += self.profile.candidate_filter_checks;
			profile.candidate_matches += self.profile.candidate_matches;
			profile.rho_membership_tests += self.profile.rho_membership_tests;
			profile.ordinary_shifts += self.profile.ordinary_shifts;
			profile.fallback_shifts += self.profile.fallback_shifts;
			profile.shifts += self.profile.shifts;
			profile.reductions += self.profile.reductions;
			profile.candidate_cardinality_samples += self.profile.candidate_cardinality_samples;
			profile.candidate_cardinality_total += self.profile.candidate_cardinality_total;
			profile.candidate_cardinality_max =
				profile.candidate_cardinality_max.max(self.profile.candidate_cardinality_max);
			profile.rho_cardinality_samples += self.profile.rho_cardinality_samples;
			profile.rho_cardinality_total += self.profile.rho_cardinality_total;
			profile.rho_cardinality_max =
				profile.rho_cardinality_max.max(self.profile.rho_cardinality_max);
			profile.origin_restorations += self.profile.origin_restorations;
			profile.origin_candidates_restored += self.profile.origin_candidates_restored;
			profile.origin_stack_entries_discarded += self.profile.origin_stack_entries_discarded;
		});
	}
}

#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
macro_rules! hot_profile_inc {
	($profile:ident, $field:ident, $amount:expr) => {
		$profile.profile.$field += $amount;
	};
}

#[cfg(any(not(feature = "backend-bench"), all(feature = "backend-bench-unprofiled", not(test))))]
macro_rules! hot_profile_inc {
	($profile:ident, $field:ident, $amount:expr) => {};
}

#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
macro_rules! hot_profile_max {
	($profile:ident, $field:ident, $amount:expr) => {
		$profile.profile.$field = $profile.profile.$field.max($amount);
	};
}

#[cfg(any(not(feature = "backend-bench"), all(feature = "backend-bench-unprofiled", not(test))))]
macro_rules! hot_profile_max {
	($profile:ident, $field:ident, $amount:expr) => {};
}

/// One vector-stack candidate: physical node, origin-specific lookahead `rho`,
/// and the stack element containing the start of its current machine handle.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
struct RuntimeCandidate {
	node: GrammarNodeKey,
	rho: CanonicalLookaheadSet,
	origin: usize,
}

/// One immutable vector-stack machine-state configuration.
///
/// The complete entry participates in no-progress identity. In particular, do
/// not reduce this to a state ID or a digest: restoration origins and `rho`
/// determine which reduction is eligible.
#[derive(Clone, Debug)]
struct StackEntry {
	state: usize,
	/// Candidate vectors are immutable after entry; sharing them makes exact
	/// no-progress snapshots cheap without weakening configuration identity.
	candidates: Arc<[RuntimeCandidate]>,
	/// Cached hash of the immutable candidate vector. No-progress detection hashes
	/// the whole stack on every nullable step; caching this traversal preserves
	/// exact `Eq` identity while avoiding repeated rho/origin hashing.
	candidate_hash: u64,
}

impl StackEntry {
	#[inline(always)]
	fn new(state: usize, candidates: Arc<[RuntimeCandidate]>) -> Self {
		Self { state, candidate_hash: runtime_candidates_hash(&candidates), candidates }
	}
}

// Static specialization keeps the production no-trace path a no-op; the
// test-only sink clones exact stack candidates only when explicitly selected.
trait RuntimeTraceSink {
	const ENABLED: bool;
	fn capture(&mut self, stack: &[StackEntry]);
}

struct NoRuntimeTrace;

impl RuntimeTraceSink for NoRuntimeTrace {
	const ENABLED: bool = false;
	#[inline(always)]
	fn capture(&mut self, _stack: &[StackEntry]) {}
}

// This changes the state coordinate stored in stack frames and optionally
// supplies test-only logical actions; canonical members still key retained rows.
trait RuntimeStateProjection {
	const GROUPED: bool;
	fn encode(&self, canonical_state: usize) -> usize;
	fn decode(
		&self,
		stored_state: usize,
		candidates: &[RuntimeCandidate],
		pilot: &Elr1Pilot,
	) -> usize;
	fn profile_action(
		&self,
		_stored_state: usize,
		_canonical_state: usize,
		_atom: &LookaheadAtom,
		_terminal_id: Option<usize>,
		_action_width: usize,
		_pilot: &ConflictFreeElr1Pilot,
		_grammar: &BasicGrammar,
	) -> Option<LogicalAction> {
		None
	}
}

struct CanonicalStateProjection;

impl RuntimeStateProjection for CanonicalStateProjection {
	const GROUPED: bool = false;
	#[inline(always)]
	fn encode(&self, canonical_state: usize) -> usize { canonical_state }
	#[inline(always)]
	fn decode(
		&self,
		stored_state: usize,
		_candidates: &[RuntimeCandidate],
		_pilot: &Elr1Pilot,
	) -> usize {
		stored_state
	}
}

#[cfg(all(test, feature = "backend-bench"))]
pub(crate) type RuntimeStateTrace =
	Vec<Vec<(usize, Vec<(GrammarNodeKey, CanonicalLookaheadSet, usize)>)>>;

#[cfg(all(test, feature = "backend-bench"))]
struct RuntimeStateTraceSink<'a>(&'a mut RuntimeStateTrace);

#[cfg(all(test, feature = "backend-bench"))]
impl RuntimeTraceSink for RuntimeStateTraceSink<'_> {
	const ENABLED: bool = true;

	fn capture(&mut self, stack: &[StackEntry]) {
		self.0.push(
			stack
				.iter()
				.map(|entry| {
					(
						entry.state,
						entry
							.candidates
							.iter()
							.map(|candidate| (candidate.node, candidate.rho.clone(), candidate.origin))
							.collect(),
					)
				})
				.collect(),
		);
	}
}

/// Test-only group IDs with logical actions queried from the relation; canonical
/// flow/closure/goto coordinates are recovered from each member's candidate cue.
#[cfg(all(test, feature = "backend-bench"))]
struct GroupedStateProjection<'a> {
	relation: &'a crate::oracle::direct_compact::DirectCompactElr1,
	groups: &'a [Vec<usize>],
	member_groups: Vec<usize>,
	member_cues: Vec<Option<GrammarNodeKey>>,
	profiled_members: std::cell::RefCell<std::collections::BTreeSet<(usize, usize)>>,
}

#[cfg(all(test, feature = "backend-bench"))]
impl<'a> GroupedStateProjection<'a> {
	fn new(
		relation: &'a crate::oracle::direct_compact::DirectCompactElr1,
		pilot: &Elr1Pilot,
	) -> Self {
		let mut member_groups = vec![usize::MAX; pilot.states.len()];
		let mut member_cues = vec![None; pilot.states.len()];
		for (group_id, members) in relation.groups.iter().enumerate() {
			for &member in members {
				member_groups[member] = group_id;
			}
			if members.len() > 1 {
				assert_eq!(members.len(), 2, "the grouped runtime fixture uses pairs");
				for &member in members {
					let other = members.iter().copied().find(|other| *other != member).unwrap();
					let cues = pilot.states[member]
						.candidates
						.keys()
						.filter(|node| !pilot.states[other].candidates.contains_key(*node))
						.copied()
						.collect::<Vec<_>>();
					assert_eq!(cues.len(), 1, "each grouped member needs one candidate cue");
					member_cues[member] = Some(cues[0]);
				}
			}
		}
		assert!(member_groups.iter().all(|group| *group != usize::MAX));
		assert!(
			relation
				.groups
				.iter()
				.filter(|members| members.len() > 1)
				.all(|members| !members.contains(&pilot.start_state))
		);
		Self {
			relation,
			groups: &relation.groups,
			member_groups,
			member_cues,
			profiled_members: std::cell::RefCell::new(std::collections::BTreeSet::new()),
		}
	}
}

#[cfg(all(test, feature = "backend-bench"))]
impl RuntimeStateProjection for GroupedStateProjection<'_> {
	const GROUPED: bool = true;

	fn encode(&self, canonical_state: usize) -> usize {
		*self.member_groups.get(canonical_state).expect("state relation covers pilot")
	}

	fn decode(
		&self,
		stored_state: usize,
		candidates: &[RuntimeCandidate],
		pilot: &Elr1Pilot,
	) -> usize {
		let members = self.groups.get(stored_state).expect("group coordinate is valid");
		let member = if let [member] = members.as_slice() {
			*member
		} else {
			let matching = members
				.iter()
				.copied()
				.filter(|member| {
					self.member_cues[*member]
						.is_some_and(|cue| candidates.iter().any(|candidate| candidate.node == cue))
				})
				.collect::<Vec<_>>();
			match matching.as_slice() {
				[member] => *member,
				[] => panic!("group member candidate cue is missing"),
				_ => panic!("group member candidate cues are ambiguous"),
			}
		};
		let static_candidates = &pilot.states[member].candidates;
		for candidate in candidates {
			let pi = static_candidates
				.get(&candidate.node)
				.expect("runtime candidate belongs to decoded canonical context");
			assert!(
				candidate.rho.iter().all(|atom| pi.contains(atom)),
				"runtime rho refines decoded canonical pi"
			);
		}
		member
	}

	fn profile_action(
		&self,
		stored_state: usize,
		canonical_state: usize,
		atom: &LookaheadAtom,
		terminal_id: Option<usize>,
		action_width: usize,
		pilot: &ConflictFreeElr1Pilot,
		grammar: &BasicGrammar,
	) -> Option<LogicalAction> {
		let lookahead = match atom {
			LookaheadAtom::Terminal(terminal) => Some(terminal.as_simple()),
			LookaheadAtom::EndOfInput => None,
		};
		self.profiled_members.borrow_mut().insert((stored_state, canonical_state));
		let profile_action = self.relation.action(pilot, grammar, stored_state, lookahead);
		// Profile output selects the action and group shift target. The canonical
		// row only cross-checks it and supplies reduction descriptor metadata.
		let inner = pilot.inner();
		let code = match atom {
			LookaheadAtom::Terminal(_) => terminal_id.map_or(ActionCode::MAX, |column| unsafe {
				inner.dispatch.action_code_by_id_unchecked(canonical_state, column, action_width)
			}),
			LookaheadAtom::EndOfInput => unsafe {
				inner.dispatch.action_code_by_id_unchecked(
					canonical_state,
					inner.dispatch.eof_column(),
					action_width,
				)
			},
		};
		let canonical_action = if code == 0 || code == ActionCode::MAX {
			LogicalAction::Error
		} else if (code as usize) <= inner.dispatch.state_count() {
			LogicalAction::Shift(code as usize - 1)
		} else {
			let reduction_id = code as usize - inner.dispatch.state_count() - 1;
			let (node, initial) = unsafe { inner.dispatch.reduction_descriptor_unchecked(reduction_id) };
			LogicalAction::Reduce(node, initial, reduction_id)
		};
		Some(match (profile_action, canonical_action) {
			(crate::oracle::direct_compact::DirectAction::Error, LogicalAction::Error) => {
				LogicalAction::Error
			}
			(
				crate::oracle::direct_compact::DirectAction::Shift(group_target),
				LogicalAction::Shift(canonical_target),
			) => {
				assert_eq!(self.encode(canonical_target), group_target);
				LogicalAction::Shift(group_target)
			}
			(
				crate::oracle::direct_compact::DirectAction::Reduce(profile_node),
				LogicalAction::Reduce(canonical_node, initial, reduction_id),
			) => {
				assert_eq!(profile_node, canonical_node);
				LogicalAction::Reduce(profile_node, initial, reduction_id)
			}
			(profile, canonical) => {
				panic!("group action {profile:?} disagrees with canonical action {canonical:?}")
			}
		})
	}
}

/// Computes the cached stack-entry digest without constructing a general-purpose
/// hasher. This is only a bucket selector: `StackEntry::eq` still compares the
/// complete candidate vectors, so collisions cannot alter nullable-cycle
/// semantics. Runtime candidates are created on every shift; avoiding SipHash's
/// setup and per-field dispatch here keeps that hot path cheap.
#[inline]
fn runtime_candidates_hash(candidates: &[RuntimeCandidate]) -> u64 {
	const OFFSET: u64 = 0xcbf29ce484222325;
	const PRIME: u64 = 0x100000001b3;
	fn mix(mut hash: u64, value: u64) -> u64 {
		for byte in value.to_le_bytes() {
			hash ^= u64::from(byte);
			hash = hash.wrapping_mul(PRIME);
		}
		hash
	}
	let mut hash = mix(OFFSET, candidates.len() as u64);
	for candidate in candidates {
		hash = mix(hash, candidate.node.rule.0 as u64);
		hash = mix(hash, candidate.node.node.0 as u64);
		hash = mix(hash, candidate.origin as u64);
		// Canonical rho caches its semantic digest, avoiding repeated traversal of
		// terminal spellings while retaining exact equality in the cycle table.
		hash = mix(hash, candidate.rho.digest_value());
	}
	hash
}

impl PartialEq for StackEntry {
	fn eq(&self, other: &Self) -> bool {
		self.state == other.state && self.candidates == other.candidates
	}
}

impl Eq for StackEntry {}

impl Hash for StackEntry {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.state.hash(state);
		self.candidate_hash.hash(state);
	}
}

/// Ordered candidate storage without a tree allocation per active set.
/// Candidate sets are usually small; keeping the same sorted order as
/// `BTreeSet` preserves deterministic reduction selection and makes the
/// representation's semantic equivalence straightforward to test.
type CandidateSet = Vec<RuntimeCandidate>;

#[inline(always)]
fn insert_candidate(candidates: &mut CandidateSet, candidate: RuntimeCandidate) -> Option<usize> {
	// Closure expansion commonly discovers candidates in ascending physical-node
	// order.  Preserve sorted storage, but avoid binary search plus a tail move
	// for that append case.  The equality check is still required because a
	// duplicate may be the current maximum.
	if let Some(last) = candidates.last() {
		if last < &candidate {
			candidates.push(candidate);
			return Some(candidates.len() - 1);
		}
		if last == &candidate {
			return None;
		}
	} else {
		candidates.push(candidate);
		return Some(0);
	}
	match candidates.binary_search(&candidate) {
		Ok(_) => None,
		Err(index) => {
			candidates.insert(index, candidate);
			Some(index)
		}
	}
}

/// Canonicalizes a batch of candidates after a transition. Unlike fixed-point
/// closure insertion, a shift has no dependencies between produced candidates,
/// so sorting once avoids one binary search and vector tail shift per output.
#[inline(always)]
fn finish_candidate_batch(candidates: &mut CandidateSet) {
	// The overwhelmingly common shift/closure result is a singleton. Avoid the
	// sort and adjacent-dedup scan in that case; the one-element representation
	// is already canonical by construction.
	if candidates.len() < 2 {
		return;
	}
	candidates.sort_unstable();
	candidates.dedup();
}

fn internal_error(state: usize, message: impl Into<String>) -> ParseError {
	ParseError {
		kind: ParseErrorKind::Internal(message.into()),
		span: None,
		state_id: state as u32,
		expected: Vec::new(),
		expected_atoms: Vec::new(),
	}
}

fn expected_terminals(pilot: &Elr1Pilot, state: usize) -> Vec<String> {
	pilot.dispatch.expected_terminals(state)
}

/// Typed expectation read-out for the failing coordinate; mirrors the runtime's
/// complete expected set (terminal atoms in vocabulary order, the end-of-input
/// control atom last when the dedicated column is actionable).
fn expected_atoms(pilot: &Elr1Pilot, state: usize) -> Vec<LookaheadAtom> {
	pilot.dispatch.expected_lookahead(state)
}

/// Hash builder for the already-digested nullable-cycle bucket key.
///
/// `NoProgressConfigurations` computes a deliberately non-cryptographic digest
/// before entering the table. Hashing that `u64` a second time with SipHash adds
/// setup and mixing cost to every nullable reduction without improving semantic
/// safety: the bucket still performs exact atom/stack equality. Keep the identity
/// hasher private to this table so ordinary hash maps retain their collision-
/// resistant defaults.
#[derive(Default)]
struct NoProgressHasher(u64);

impl Hasher for NoProgressHasher {
	#[inline]
	fn finish(&self) -> u64 { self.0 }

	#[inline]
	fn write(&mut self, bytes: &[u8]) {
		// HashMap<u64, _> uses `write_u64`; retain a harmless fallback so this
		// private builder remains a complete Hasher implementation if that key
		// representation changes.
		self.0 = bytes
			.iter()
			.fold(0xcbf29ce484222325, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3));
	}

	#[inline]
	fn write_u64(&mut self, value: u64) { self.0 = value; }
}

/// Exact identity of a complete no-progress runtime configuration.
///
/// Nullable reductions may legitimately perform many steps before the next
/// terminal read, so a global action budget is unsound: it rejects large valid
/// inputs and mislabels resource exhaustion as a nullable cycle. A repeated
/// complete configuration with the same lookahead, however, is an actual loop
/// because the runtime is deterministic. Keep the full stack rather than a
/// fixed-width digest: a hash is only a bucket selector for the cycle table,
/// and treating its output as identity could reject a valid parse on collision.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct NoProgressConfiguration {
	atom: LookaheadAtom,
	stack: Vec<StackEntry>,
}

/// Exact cycle set that avoids cloning the current stack on every visit.
///
/// The digest is only an allocation/filtering aid: each bucket retains complete
/// configurations and performs an exact comparison, so digest collisions cannot
/// change nullable-cycle semantics. Repeated configurations are common in
/// malformed nullable grammars; avoiding a throwaway `Vec` clone there keeps
/// diagnostics from dominating the reduction loop.
#[derive(Default)]
struct NoProgressConfigurations {
	buckets: HashMap<u64, Vec<NoProgressConfiguration>, BuildHasherDefault<NoProgressHasher>>,
	/// Test seam for the exact collision behavior of this table's inner bucket map.
	#[cfg(test)]
	forced_bucket_digest: Option<u64>,
}

/// Fast non-cryptographic digest used solely to select an exact-equality bucket.
///
/// `StackEntry::candidate_hash` already summarizes each immutable candidate
/// vector, so hashing a nullable stack need only mix state IDs and those cached
/// values. This is intentionally not used as configuration identity: every
/// bucket retains the full atom and stack snapshot and compares them exactly.
#[inline]
fn no_progress_atom_digest(atom: &LookaheadAtom) -> u64 {
	const OFFSET: u64 = 0xcbf29ce484222325;
	const PRIME: u64 = 0x100000001b3;
	#[inline]
	fn mix(mut hash: u64, value: u64) -> u64 {
		for byte in value.to_le_bytes() {
			hash ^= u64::from(byte);
			hash = hash.wrapping_mul(PRIME);
		}
		hash
	}
	#[inline]
	fn mix_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
		for &byte in bytes {
			hash ^= u64::from(byte);
			hash = hash.wrapping_mul(PRIME);
		}
		hash
	}

	match atom {
		LookaheadAtom::EndOfInput => mix(OFFSET, 0),
		LookaheadAtom::Terminal(terminal) => mix_bytes(mix(OFFSET, 1), terminal.name().as_bytes()),
	}
}

const NO_PROGRESS_HASH_OFFSET: u64 = 0xcbf29ce484222325;
const NO_PROGRESS_HASH_PRIME: u64 = 0x100000001b3;

#[inline]
fn no_progress_hash_mix(mut hash: u64, value: u64) -> u64 {
	for byte in value.to_le_bytes() {
		hash ^= u64::from(byte);
		hash = hash.wrapping_mul(NO_PROGRESS_HASH_PRIME);
	}
	hash
}

/// Extends the stack-only digest when a new vector-stack frame is pushed.
///
/// The digest is only a bucket selector; exact cycle identity still compares the
/// complete `StackEntry` sequence. Keeping it alongside the stack makes nullable
/// reductions O(1) in stack depth instead of rehashing every retained frame.
#[inline]
fn no_progress_stack_push(previous: u64, entry: &StackEntry) -> u64 {
	let hash = no_progress_hash_mix(previous, entry.state as u64);
	no_progress_hash_mix(hash, entry.candidate_hash)
}

#[inline]
fn no_progress_digest(atom_digest: u64, stack_len: usize, stack_digest: u64) -> u64 {
	let hash = no_progress_hash_mix(atom_digest, stack_len as u64);
	no_progress_hash_mix(hash, stack_digest)
}

impl NoProgressConfigurations {
	fn with_capacity(capacity: usize) -> Self {
		Self {
			buckets: HashMap::with_capacity_and_hasher(capacity, BuildHasherDefault::default()),
			#[cfg(test)]
			forced_bucket_digest: None,
		}
	}

	/// Returns false only for an exact repeated `(lookahead, stack)` snapshot.
	#[inline(always)]
	fn insert(
		&mut self,
		atom: &LookaheadAtom,
		atom_digest: u64,
		stack: &[StackEntry],
		stack_digest: u64,
	) -> bool {
		// This digest is deliberately only a bucket selector. The old
		// `DefaultHasher` path paid SipHash setup and virtual-looking trait work on
		// every nullable reduction, despite each stack entry already caching the
		// expensive candidate-vector digest. The lookahead spelling is immutable
		// until a shift, so its digest is computed once per token rather than on
		// every nullable reduction. Keep exact equality below so changing this
		// fast, non-cryptographic mixer cannot change cycle semantics.
		profile_inc!(no_progress_insertions, 1);
		profile_inc!(no_progress_insert_stack_depth_sum, stack.len() as u64);
		let computed_digest = no_progress_digest(atom_digest, stack.len(), stack_digest);
		#[cfg(test)]
		let digest = self.forced_bucket_digest.unwrap_or(computed_digest);
		#[cfg(not(test))]
		let digest = computed_digest;
		let bucket = match self.buckets.entry(digest) {
			std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
			std::collections::hash_map::Entry::Vacant(entry) => {
				profile_inc!(no_progress_buckets_created, 1);
				entry.insert(Vec::new())
			}
		};
		for previous in bucket.iter() {
			profile_inc!(no_progress_bucket_probes, 1);
			if previous.atom == *atom {
				profile_inc!(no_progress_stack_equality_tests, 1);
				if no_progress_stack_eq(&previous.stack, stack) {
					profile_inc!(no_progress_duplicate_hits, 1);
					return false;
				}
			}
		}
		profile_inc!(no_progress_unique_snapshots, 1);
		profile_inc!(no_progress_snapshot_entries, stack.len() as u64);
		profile_inc!(
			no_progress_snapshot_payload_bytes,
			(stack.len() * std::mem::size_of::<StackEntry>()) as u64
		);
		profile_inc!(no_progress_snapshot_candidate_handles, stack.len() as u64);
		#[cfg(feature = "backend-bench")]
		if bucket.len() == bucket.capacity() {
			profile_inc!(no_progress_bucket_capacity_grows, 1);
		}
		bucket.push(NoProgressConfiguration { atom: atom.clone(), stack: stack.to_vec() });
		true
	}

	fn clear(&mut self) {
		profile_inc!(no_progress_clears, 1);
		self.buckets.clear();
	}
}

/// Exact no-progress snapshot representation used only by backend benchmarks.
#[cfg(feature = "backend-bench")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeStackSnapshotMode {
	/// Clone the complete stack into each unique guard entry.
	Vector,
	/// Store persistent arena roots and compare colliding roots structurally.
	PersistentArena,
	/// Intern exact `(parent, entry)` keys and compare canonical IDs.
	HashConsedIds,
}

/// One immutable exact frame in a parse-local root chain.
#[cfg(feature = "backend-bench")]
struct StackRootNode {
	parent: Option<usize>,
	entry: StackEntry,
}

/// Parse-local persistent frame arena. Truncation rewinds only the active root
/// path: nodes are retained until parse completion so older guard entries and
/// shared ancestors remain valid. Retained-node count therefore follows total
/// pushes during the parse, not current stack depth.
#[cfg(feature = "backend-bench")]
#[derive(Default)]
struct StackRootArena {
	nodes: Vec<StackRootNode>,
	active_roots: Vec<usize>,
}

#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
#[derive(Default)]
struct RootProfileCounters {
	pushes: u64,
	nodes: u64,
	reuses: u64,
	logical_payload_bytes: u64,
	equality_checks: u64,
	entry_comparisons: u64,
}

#[cfg(all(feature = "backend-bench-unprofiled", not(test)))]
#[derive(Default)]
struct RootProfileCounters;

#[cfg(feature = "backend-bench")]
impl StackRootArena {
	fn push(&mut self, entry: &StackEntry) {
		let parent = self.active_roots.last().copied();
		self.nodes.push(StackRootNode { parent, entry: entry.clone() });
		let id = self.nodes.len() - 1;
		self.active_roots.push(id);
	}

	fn truncate(&mut self, depth: usize) { self.active_roots.truncate(depth); }

	fn current(&self) -> usize {
		*self.active_roots.last().expect("root follows nonempty runtime stack")
	}

	#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
	fn exact_eq(&self, left: usize, right: usize, comparisons: &mut u64) -> bool {
		Self::exact_eq_counted::<true>(self, left, right, comparisons)
	}

	#[cfg(all(feature = "backend-bench-unprofiled", not(test)))]
	fn exact_eq_without_profile(&self, left: usize, right: usize) -> bool {
		Self::exact_eq_counted::<false>(self, left, right, &mut 0)
	}

	fn exact_eq_counted<const COUNT: bool>(
		&self,
		mut left: usize,
		mut right: usize,
		comparisons: &mut u64,
	) -> bool {
		loop {
			let left_node = &self.nodes[left];
			let right_node = &self.nodes[right];
			if COUNT {
				*comparisons += 1;
			}
			if left_node.entry != right_node.entry {
				return false;
			}
			match (left_node.parent, right_node.parent) {
				(None, None) => return true,
				(Some(left_parent), Some(right_parent)) => {
					left = left_parent;
					right = right_parent;
				}
				_ => return false,
			}
		}
	}
}

#[cfg(feature = "backend-bench")]
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct InternedStackKey {
	parent: Option<usize>,
	entry: StackEntry,
}

/// Parse-local canonical IDs for exact `(parent, StackEntry)` prefixes. The
/// interner retains every key until parse completion; active-root truncation
/// does not reclaim IDs, so its storage follows distinct pushed prefixes rather
/// than current depth or current guard-table size.
#[cfg(feature = "backend-bench")]
#[derive(Default)]
struct InternedStackRoots {
	active_roots: Vec<usize>,
	interned: HashMap<InternedStackKey, usize>,
	next_id: usize,
}

#[cfg(feature = "backend-bench")]
impl InternedStackRoots {
	fn push(&mut self, entry: &StackEntry) -> bool {
		let parent = self.active_roots.last().copied();
		let key = InternedStackKey { parent, entry: entry.clone() };
		let (id, created) = if let Some(id) = self.interned.get(&key).copied() {
			(id, false)
		} else {
			let id = self.next_id;
			self.next_id += 1;
			self.interned.insert(key, id);
			(id, true)
		};
		self.active_roots.push(id);
		created
	}

	fn truncate(&mut self, depth: usize) { self.active_roots.truncate(depth); }

	fn current(&self) -> usize {
		*self.active_roots.last().expect("root follows nonempty runtime stack")
	}
}

#[cfg(feature = "backend-bench")]
enum StackRootStorage {
	PersistentArena(StackRootArena, RootProfileCounters),
	HashConsedIds(InternedStackRoots, RootProfileCounters),
}

#[cfg(feature = "backend-bench")]
impl StackRootStorage {
	fn new(mode: RuntimeStackSnapshotMode) -> Option<Self> {
		match mode {
			RuntimeStackSnapshotMode::Vector => None,
			RuntimeStackSnapshotMode::PersistentArena => {
				Some(Self::PersistentArena(Default::default(), Default::default()))
			}
			RuntimeStackSnapshotMode::HashConsedIds => {
				Some(Self::HashConsedIds(Default::default(), Default::default()))
			}
		}
	}

	fn push(&mut self, entry: &StackEntry) {
		#[cfg(all(
			feature = "backend-bench",
			not(all(feature = "backend-bench-unprofiled", not(test)))
		))]
		{
			let (created, payload_bytes, counters) = match self {
				Self::PersistentArena(arena, counters) => {
					arena.push(entry);
					(true, std::mem::size_of::<StackRootNode>(), counters)
				}
				Self::HashConsedIds(roots, counters) => {
					(roots.push(entry), std::mem::size_of::<InternedStackKey>(), counters)
				}
			};
			counters.pushes += 1;
			if created {
				counters.nodes += 1;
				counters.logical_payload_bytes += payload_bytes as u64;
			} else {
				counters.reuses += 1;
			}
		}
		#[cfg(all(feature = "backend-bench-unprofiled", not(test)))]
		match self {
			Self::PersistentArena(arena, _) => arena.push(entry),
			Self::HashConsedIds(roots, _) => {
				roots.push(entry);
			}
		}
	}

	fn truncate(&mut self, depth: usize) {
		match self {
			Self::PersistentArena(arena, _) => arena.truncate(depth),
			Self::HashConsedIds(roots, _) => roots.truncate(depth),
		}
	}

	fn current(&self) -> usize {
		match self {
			Self::PersistentArena(arena, _) => arena.current(),
			Self::HashConsedIds(roots, _) => roots.current(),
		}
	}

	fn exact_eq(&mut self, left: usize, right: usize) -> bool {
		#[cfg(all(
			feature = "backend-bench",
			not(all(feature = "backend-bench-unprofiled", not(test)))
		))]
		{
			match self {
				Self::PersistentArena(arena, counters) => {
					counters.equality_checks += 1;
					arena.exact_eq(left, right, &mut counters.entry_comparisons)
				}
				Self::HashConsedIds(_, counters) => {
					counters.equality_checks += 1;
					// IDs are canonical only because every key is interned with exact
					// StackEntry equality; the HashMap hash is never treated as identity.
					left == right
				}
			}
		}
		#[cfg(all(feature = "backend-bench-unprofiled", not(test)))]
		{
			match self {
				Self::PersistentArena(arena, _) => arena.exact_eq_without_profile(left, right),
				Self::HashConsedIds(_, _) => left == right,
			}
		}
	}
}

#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
impl Drop for StackRootStorage {
	fn drop(&mut self) {
		let counters = match self {
			Self::PersistentArena(_, counters) | Self::HashConsedIds(_, counters) => counters,
		};
		PROFILE.with(|profile| unsafe {
			let profile = &mut *profile.get();
			profile.no_progress_root_pushes += counters.pushes;
			profile.no_progress_root_nodes += counters.nodes;
			profile.no_progress_root_reuses += counters.reuses;
			profile.no_progress_root_payload_bytes += counters.logical_payload_bytes;
			profile.no_progress_root_equality_checks += counters.equality_checks;
			profile.no_progress_stack_entry_comparisons += counters.entry_comparisons;
		});
	}
}

#[cfg(feature = "backend-bench")]
struct PersistentNoProgressConfiguration {
	atom: LookaheadAtom,
	root: usize,
}

#[cfg(feature = "backend-bench")]
struct PersistentNoProgressConfigurations {
	buckets:
		HashMap<u64, Vec<PersistentNoProgressConfiguration>, BuildHasherDefault<NoProgressHasher>>,
	#[cfg(test)]
	forced_bucket_digest: Option<u64>,
}

#[cfg(feature = "backend-bench")]
impl PersistentNoProgressConfigurations {
	fn with_capacity(capacity: usize) -> Self {
		Self {
			buckets: HashMap::with_capacity_and_hasher(capacity, BuildHasherDefault::default()),
			#[cfg(test)]
			forced_bucket_digest: None,
		}
	}

	fn insert(
		&mut self,
		atom: &LookaheadAtom,
		atom_digest: u64,
		stack_depth: usize,
		stack_digest: u64,
		roots: &mut StackRootStorage,
	) -> bool {
		profile_inc!(no_progress_insertions, 1);
		profile_inc!(no_progress_insert_stack_depth_sum, stack_depth as u64);
		let computed_digest = no_progress_digest(atom_digest, stack_depth, stack_digest);
		#[cfg(test)]
		let digest = self.forced_bucket_digest.unwrap_or(computed_digest);
		#[cfg(not(test))]
		let digest = computed_digest;
		let root = roots.current();
		let bucket = match self.buckets.entry(digest) {
			std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
			std::collections::hash_map::Entry::Vacant(entry) => {
				profile_inc!(no_progress_buckets_created, 1);
				entry.insert(Vec::new())
			}
		};
		for previous in bucket.iter() {
			profile_inc!(no_progress_bucket_probes, 1);
			if previous.atom == *atom {
				profile_inc!(no_progress_stack_equality_tests, 1);
				if roots.exact_eq(previous.root, root) {
					profile_inc!(no_progress_duplicate_hits, 1);
					return false;
				}
			}
		}
		profile_inc!(no_progress_unique_snapshots, 1);
		#[cfg(feature = "backend-bench")]
		if bucket.len() == bucket.capacity() {
			profile_inc!(no_progress_bucket_capacity_grows, 1);
		}
		bucket.push(PersistentNoProgressConfiguration { atom: atom.clone(), root });
		true
	}

	fn clear(&mut self) {
		profile_inc!(no_progress_clears, 1);
		self.buckets.clear();
	}
}

#[inline(always)]
fn no_progress_stack_eq(left: &[StackEntry], right: &[StackEntry]) -> bool {
	#[cfg(feature = "backend-bench")]
	{
		if left.len() != right.len() {
			return false;
		}
		for (left, right) in left.iter().zip(right) {
			profile_inc!(no_progress_stack_entry_comparisons, 1);
			if left != right {
				return false;
			}
		}
		true
	}
	#[cfg(not(feature = "backend-bench"))]
	{
		left == right
	}
}

/// Expands nonterminal closure calls for active candidates, deriving each
/// called entry's `rho` from the exact caller-local edge. Closure candidates
/// begin at the current vector-stack element; repeated `(node, rho, origin)`
/// candidates deduplicate, including productive left-recursive cycles. The
/// grouped pilot `pi` is only the containing validation envelope.
fn activate_closure(
	grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
	ini: &InitialTerminalSets,
	state: usize,
	origin: usize,
	candidates: &mut CandidateSet,
) {
	// Closure is monotone over the finite runtime-candidate set. Processing only
	// newly inserted candidates avoids repeatedly rescanning the entire set for
	// each fixed-point round.
	// Move the initial batch while retaining one immutable queue snapshot per
	// seed. `candidates` is repopulated below and remains the canonical
	// deduplication set for the whole fixed point.
	let seed_len = candidates.len();
	// Entry/shift construction already canonicalizes the seed batch. Retain it
	// in place and clone only the worklist: moving each seed through the ordered
	// insertion routine adds needless binary searches and (for convergent sets)
	// tail movement before closure can do any useful work.
	let mut worklist = candidates.clone();
	candidates.reserve(seed_len);
	while let Some(candidate) = worklist.pop() {
		// Worklist entries are canonical snapshots. Newly discovered candidates
		// are inserted before being queued, so expansion never needs to retain a
		// borrow while insertion can move the destination vector. Each candidate
		// is cloned once for the queue instead of once for insertion and again for
		// expansion.
		let candidate_node = candidate.node;
		profile_inc!(closure_visits, 1);
		let node = grammar.node(candidate_node).expect("candidate node must resolve");
		for edge in node.out_edges() {
			if edge.symbol().is_terminal() {
				continue;
			}
			let callee_entry = grammar
				.start_node_key_of(edge.symbol())
				.expect("nonterminal edge must name a registered grammar rule");
			let Some(grouped_pi) = pilot.states.get(state).and_then(|s| s.candidates.get(&callee_entry))
			else {
				continue;
			};
			let return_node = edge.target();
			let mut seed_rho = CanonicalLookaheadSet::from_atoms(
				ini.ini(&return_node).iter().cloned().map(LookaheadAtom::Terminal),
			);
			if ini.nullable(return_node) {
				seed_rho.absorb(&candidate.rho);
			}
			if seed_rho.is_empty() {
				continue;
			}
			debug_assert!(
				seed_rho.iter().all(|atom| grouped_pi.contains(atom)),
				"caller-local closure rho must refine grouped pilot pi"
			);
			profile_inc!(candidate_insertions, 1);
			let next = RuntimeCandidate { node: callee_entry, rho: seed_rho, origin };
			if let Some(index) = insert_candidate(candidates, next) {
				// Clone only after proving the candidate is new. Duplicate closure
				// candidates are common in recursive machine nets and otherwise paid
				// for an unnecessary rho clone before binary-search rejection.
				worklist.push(candidates[index].clone());
			}
		}
	}
}

/// Compiled closure activation uses the artifact-local callee/return rows; it
/// deliberately repeats the dynamic rho calculation from `activate_closure`.
fn activate_closure_compiled(
	pilot: &Elr1Pilot,
	state: usize,
	origin: usize,
	candidates: &mut CandidateSet,
) {
	profile_inc!(closure_activations, 1);
	// Closure is monotone over the finite runtime-candidate set. Processing only
	// newly inserted candidates avoids repeatedly rescanning the entire set for
	// each fixed-point round.
	// Move the initial batch while retaining one immutable queue snapshot per
	// seed. `candidates` is repopulated below and remains the canonical
	// deduplication set for the whole fixed point.
	// Entry/shift construction already canonicalizes the seed batch. Retain it
	// in place and clone only the worklist: moving each seed through the ordered
	// insertion routine adds needless binary searches and (for convergent sets)
	// tail movement before closure can do any useful work.
	let mut worklist = candidates.clone();
	// Entry construction reserves the pilot's static candidate envelope. Do not
	// reserve another full seed-sized block here: closure expansion grows the
	// canonical set on demand, and doubling an already-sized vector is a common
	// waste for singleton and small states.
	// Dense closure artifacts intern physical sources. Cache that coordinate while
	// visiting a run of equal nodes so recursive closure does not rehash the same
	// packed grammar identity for every origin-specific candidate.
	let dense = pilot.closure_flow.is_dense();
	let dense_state_source_base = dense.then(|| state * pilot.closure_flow.source_count());
	let mut cached_source = None;
	let mut cached_slot = None;
	while let Some(candidate) = worklist.pop() {
		// Worklist entries are canonical snapshots. Newly discovered candidates
		// are inserted before being queued, so expansion never retains a borrow
		// while insertion can move the destination vector. Each candidate is cloned
		// once for the queue instead of once for insertion and again for expansion.
		let candidate_node = candidate.node;
		profile_inc!(closure_visits, 1);
		profile_inc!(rho_cardinality_samples, 1);
		profile_inc!(rho_cardinality_total, candidate.rho.len() as u64);
		profile_max!(rho_cardinality_max, candidate.rho.len() as u64);
		let steps = if dense {
			if cached_source != Some(candidate_node) {
				cached_source = Some(candidate_node);
				cached_slot = pilot.closure_flow.source_slot(candidate_node);
			}
			cached_slot.map_or(&[][..], |slot| unsafe {
				pilot.closure_flow.steps_by_source_slot_base_unchecked(
					dense_state_source_base.expect("dense closure base"),
					slot,
				)
			})
		} else {
			pilot.closure_flow.steps(state, candidate_node)
		};
		for step in steps {
			profile_inc!(closure_steps, 1);
			let (ini, nullable) = unsafe { pilot.closure_flow.fact_unchecked(step.fact_id) };
			let mut seed_rho = ini.clone();
			profile_inc!(rho_clone_ops, 1);
			if nullable {
				profile_inc!(rho_union_ops, 1);
				profile_inc!(rho_union_input_atoms, seed_rho.len() as u64 + candidate.rho.len() as u64);
				let prior_len = seed_rho.len();
				seed_rho.absorb(&candidate.rho);
				profile_inc!(rho_union_atoms_added, seed_rho.len().saturating_sub(prior_len) as u64);
				let _ = prior_len;
			}
			if seed_rho.is_empty() {
				continue;
			}
			profile_inc!(candidate_insertions, 1);
			let next = RuntimeCandidate { node: step.callee, rho: seed_rho, origin };
			if let Some(index) = insert_candidate(candidates, next) {
				// Clone only after proving the candidate is new; recursive closure
				// often rediscovers an existing physical candidate.
				worklist.push(candidates[index].clone());
			}
		}
	}
}

/// Builds the initial active candidates: the axiom entry plus closure entries.
fn initial_candidates(
	grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
	ini: &InitialTerminalSets,
	compiled: bool,
) -> Result<Vec<RuntimeCandidate>, ParseError> {
	let axiom = pilot.axiom_rule.ok_or_else(|| internal_error(pilot.start_state, "no axiom rule"))?;
	let entry = grammar
		.start_node_key_of_rule(axiom)
		.ok_or_else(|| internal_error(pilot.start_state, "no axiom entry"))?;

	// Reserve the static pilot envelope up front. Runtime rho/origin splits can
	// still exceed it, but the common single-origin case now grows without a
	// sequence of reallocations during initial closure activation.
	let mut candidates = Vec::with_capacity(
		pilot.state_candidate_capacities.get(pilot.start_state).copied().unwrap_or(1).max(1),
	);
	insert_candidate(
		&mut candidates,
		RuntimeCandidate {
			node: entry,
			rho: CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput),
			origin: 0,
		},
	);
	if compiled {
		activate_closure_compiled(pilot, pilot.start_state, 0, &mut candidates);
	} else {
		activate_closure(grammar, pilot, ini, pilot.start_state, 0, &mut candidates);
	}
	Ok(candidates)
}

/// Completes the newly entered state: preserves each shifted/base candidate's
/// origin-specific `rho` (never widening it to the grouped pilot lookahead) and
/// activates closure candidates from their exact caller-local edges.
///
/// This keeps the two information sources distinct and hard to confuse:
/// - shifted/base origins carry their source `rho` (a subset of the target
///   pilot `pi`, possibly strict after conflict-free convergence);
/// - closure (initial-node) candidates are seeded from the canonical pilot
///   closure context.
fn enter_state(
	grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
	ini: &InitialTerminalSets,
	state: usize,
	origin: usize,
	base: Vec<RuntimeCandidate>,
) -> Vec<RuntimeCandidate> {
	let mut set: CandidateSet = base;
	set.reserve(
		pilot.state_candidate_capacities.get(state).copied().unwrap_or(0).saturating_sub(set.len()),
	);
	finish_candidate_batch(&mut set);
	activate_closure(grammar, pilot, ini, state, origin, &mut set);
	set
}

#[inline]
fn enter_state_compiled(
	_grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
	_ini: &InitialTerminalSets,
	state: usize,
	origin: usize,
	base: Vec<RuntimeCandidate>,
) -> Vec<RuntimeCandidate> {
	let mut set: CandidateSet = base;
	set.reserve(
		pilot.state_candidate_capacities.get(state).copied().unwrap_or(0).saturating_sub(set.len()),
	);
	finish_candidate_batch(&mut set);
	activate_closure_compiled(pilot, state, origin, &mut set);
	set
}

/// Shifts active candidates across `symbol`, producing base candidates that
/// preserve each origin's `rho` and handle-origin stack index.
fn shift(
	grammar: &BasicGrammar,
	candidates: &[RuntimeCandidate],
	state: usize,
	symbol: &SimpleSymbol,
) -> Result<Vec<RuntimeCandidate>, ParseError> {
	let mut out = Vec::with_capacity(candidates.len());
	for candidate in candidates {
		profile_inc!(candidate_filter_checks, 1);
		let node = grammar.node(candidate.node).expect("candidate node must resolve");
		for edge in node.out_edges().iter().filter(|edge| edge.symbol() == symbol) {
			out.push(RuntimeCandidate {
				node: edge.target(),
				rho: candidate.rho.clone(),
				origin: candidate.origin,
			});
		}
	}
	finish_candidate_batch(&mut out);
	if out.is_empty() {
		return Err(internal_error(state, format!("no active candidate shifts on {}", symbol.name())));
	}
	Ok(out)
}

#[inline(always)]
fn shift_compiled(
	candidates: &[RuntimeCandidate],
	flow: &super::dispatch::CandidateFlow,
	state: usize,
	symbol: &SimpleSymbol,
	symbol_id: Option<usize>,
) -> Result<Vec<RuntimeCandidate>, ParseError> {
	let Some(symbol_id) = symbol_id.or_else(|| flow.symbol_id(symbol)) else {
		return Err(internal_error(state, format!("no active candidate shifts on {}", symbol.name())));
	};
	let mut out = Vec::with_capacity(candidates.len());
	// A singleton active set is the ordinary RRPG-like case. We only classify it;
	// target multiplicity and all provenance remain exact in the same implementation.
	if candidates.len() == 1 {
		profile_inc!(ordinary_shifts, 1);
	} else {
		profile_inc!(fallback_shifts, 1);
	}
	// Convergent candidates are sorted by physical node, so their origins form
	// contiguous runs. Reuse the dense source coordinate across each run instead
	// of rehashing the same node identity for every origin. Sparse artifacts pass
	// `None` and retain their collision-safe composite lookup.
	let mut cached_source = None;
	let mut cached_slot = None;
	// The state/symbol coordinates are invariant across this whole shift. Dense
	// artifacts can therefore compute their row stride once rather than paying
	// the multiplication for every physical candidate origin. Keep the dense /
	// sparse choice outside the candidate loop: it is an artifact invariant, not
	// runtime candidate data, and branching on it for every origin showed up in
	// profiles of convergent shifts.
	if flow.is_dense() {
		// Validation proves every compiled state/symbol coordinate fits the dense
		// table. Hoist the checked coordinate construction out of the physical
		// candidate loop; the previous `(base, source)` match was repeated for
		// every convergent origin even though `base` is an artifact invariant.
		if let Some(state_symbol_base) = flow.state_symbol_base(state, symbol_id) {
			let state_source_base = state_symbol_base * flow.source_count();
			for candidate in candidates {
				profile_inc!(candidate_filter_checks, 1);
				if cached_source != Some(candidate.node) {
					cached_source = Some(candidate.node);
					cached_slot = flow.source_slot(candidate.node);
				}
				let Some(source) = cached_slot else { continue };
				profile_inc!(candidate_flow_lookups, 1);
				let targets = flow.steps_by_id_with_source_slot_base_source_fast(state_source_base, source);
				for &target in targets {
					profile_inc!(candidate_matches, 1);
					profile_inc!(rho_clone_ops, 1);
					out.push(RuntimeCandidate {
						node: target,
						rho: candidate.rho.clone(),
						origin: candidate.origin,
					});
				}
			}
		}
	} else {
		for candidate in candidates {
			profile_inc!(candidate_filter_checks, 1);
			if cached_source != Some(candidate.node) {
				cached_source = Some(candidate.node);
				cached_slot = flow.source_slot(candidate.node);
			}
			profile_inc!(candidate_flow_lookups, 1);
			for &target in
				flow.steps_by_id_with_source_slot(state, symbol_id, candidate.node, cached_slot)
			{
				profile_inc!(candidate_matches, 1);
				profile_inc!(rho_clone_ops, 1);
				out.push(RuntimeCandidate {
					node: target,
					rho: candidate.rho.clone(),
					origin: candidate.origin,
				});
			}
		}
	}
	finish_candidate_batch(&mut out);
	if out.is_empty() {
		return Err(internal_error(state, format!("no active candidate shifts on {}", symbol.name())));
	}
	Ok(out)
}

fn handle_arity(
	state: usize,
	current: usize,
	candidate: &RuntimeCandidate,
	is_initial: bool,
) -> Result<usize, ParseError> {
	if is_initial {
		if candidate.origin != current {
			return Err(internal_error(state, "initial reduction has a stale stack origin"));
		}
		return Ok(0);
	}
	current
		.checked_sub(candidate.origin)
		.filter(|arity| *arity > 0)
		.ok_or_else(|| internal_error(state, "non-nullable reduction has an invalid stack origin"))
}

/// Resolves every eligible physical origin for one logical completion. All
/// matching origins must name one vector-stack element: at a fixed top index,
/// differing origins imply differing handle arities. The saved element itself
/// retains every compatible caller candidate for the LHS goto.
#[allow(dead_code)]
fn restore_reduction_origins(
	state: usize,
	current: usize,
	matching: &[&RuntimeCandidate],
	is_initial: bool,
) -> Result<usize, ParseError> {
	let mut origin = None;
	for candidate in matching {
		let _ = handle_arity(state, current, candidate, is_initial)?;
		match origin {
			None => origin = Some(candidate.origin),
			Some(previous) if previous != candidate.origin => {
				return Err(ParseError {
					kind: ParseErrorKind::AmbiguousReduction,
					span: None,
					state_id: state as u32,
					expected: Vec::new(),
					expected_atoms: Vec::new(),
				});
			}
			_ => {}
		}
	}
	origin.ok_or_else(|| internal_error(state, "reduction restored no caller actions"))
}

/// Yields the active runtime origins eligible to reduce on `current`: a final
/// graph node whose origin-specific lookahead `rho` admits the atom.
///
/// Eligibility is resolved on the physical origin *before* any logical
/// projection or deduplication, so lookahead disambiguates convergent origins
/// that map to the same canonical node but with disjoint `rho` subsets.
#[allow(dead_code)]
fn eligible_reduction_origins<'a>(
	grammar: &BasicGrammar,
	candidates: &'a [RuntimeCandidate],
	current: &LookaheadAtom,
) -> Vec<&'a RuntimeCandidate> {
	candidates
		.iter()
		.filter(|c| {
			grammar.node(c.node).expect("candidate node must resolve").payload().is_reducible()
				&& c.rho.contains(current)
		})
		.collect()
}

/// Debug invariant: a runtime origin's lookahead is always a subset of the
/// grouped pilot lookahead at its node. It may be strict after conflict-free
/// convergence; it must never be a widening.
fn assert_runtime_refines_pilot(candidates: &[RuntimeCandidate], state: &super::pilot::Elr1State) {
	#[cfg(not(debug_assertions))]
	let _ = (candidates, state);
	#[cfg(debug_assertions)]
	for c in candidates {
		if let Some(pi) = state.candidates.get(&c.node) {
			debug_assert!(
				c.rho.iter().all(|atom| pi.contains(atom)),
				"runtime rho must refine pilot pi at node"
			);
		}
	}
}

/// Runs the legacy direct ELR(1) engine as an independent interpreted reference.
///
/// This is deliberately unavailable in default production builds. Production
/// recognition uses the prevalidated artifact through the `runtime` module; callers
/// needing reusable parsing should build a `ParserPlan` rather than paying to project
/// a runtime plan for each parse.
///
/// It runs the *interpreted* graph-propagation path (`COMPILED = false`), not the
/// compiled dense-dispatch path: the canonical executor lowers the pilot into a dense
/// artifact-local dispatch, so the reference keeps its value only by computing each
/// transition from the logical pilot graph. A differential that compares two engines
/// sharing the compiled lowering would certify the lowering, not the ELR(1) semantics;
/// the interpreted path is the independent counterpart.
#[cfg(any(test, feature = "legacy-elr1-reference", feature = "backend-bench"))]
pub fn recognize_elr1_reference(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	observer: Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	let mut observer = observer;
	let result = recognize_elr1_inner(pilot, grammar, tokens, &mut observer);
	if let Err(error) = &result {
		if let Some(observer) = observer {
			observer.on_event(ParseEvent::Failed { error });
		}
	}
	result
}

fn recognize_elr1_inner(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	observer: &mut Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	let mut trace = NoRuntimeTrace;
	let projection = CanonicalStateProjection;
	recognize_elr1_inner_mode::<false, 0, _, _>(
		pilot,
		grammar,
		tokens,
		observer,
		&mut trace,
		&projection,
	)
}

#[cfg(feature = "backend-bench")]
pub(crate) fn recognize_elr1_interpreted(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
) -> Result<(), ParseError> {
	let mut observer = None;
	let mut trace = NoRuntimeTrace;
	let projection = CanonicalStateProjection;
	recognize_elr1_inner_mode::<false, 0, _, _>(
		pilot,
		grammar,
		tokens,
		&mut observer,
		&mut trace,
		&projection,
	)
}

#[cfg(feature = "backend-bench")]
#[allow(dead_code)]
pub(crate) fn recognize_elr1_interpreted_with_observer(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	observer: Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	let mut observer = observer;
	let mut trace = NoRuntimeTrace;
	let projection = CanonicalStateProjection;
	let result = recognize_elr1_inner_mode::<false, 0, _, _>(
		pilot,
		grammar,
		tokens,
		&mut observer,
		&mut trace,
		&projection,
	);
	if let Err(error) = &result {
		if let Some(observer) = observer {
			observer.on_event(ParseEvent::Failed { error });
		}
	}
	result
}

// The plain entry point serves the benchmark harness; the observer variant is
// the test/differential seam. Allow dead code so this revision stands alone
// when the harness does not (yet) reference the plain entry point.
#[cfg(feature = "backend-bench")]
#[allow(dead_code)]
pub(crate) fn recognize_elr1_with_snapshot_mode(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	mode: RuntimeStackSnapshotMode,
) -> Result<(), ParseError> {
	recognize_elr1_with_snapshot_mode_and_observer(pilot, grammar, tokens, mode, None)
}

/// Runs compiled direct ELR with a const-selected benchmark snapshot mode.
/// The const mode avoids a per-parse strategy dispatch in timing closures.
#[cfg(feature = "backend-bench")]
pub(crate) fn recognize_elr1_with_snapshot_root_mode<const ROOT_MODE: u8>(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
) -> Result<(), ParseError> {
	assert!(ROOT_MODE <= 2, "unknown runtime stack snapshot mode");
	let mut observer = None;
	let mut trace = NoRuntimeTrace;
	let projection = CanonicalStateProjection;
	recognize_elr1_inner_mode::<true, ROOT_MODE, _, _>(
		pilot,
		grammar,
		tokens,
		&mut observer,
		&mut trace,
		&projection,
	)
}

#[cfg(feature = "backend-bench")]
#[allow(dead_code)]
pub(crate) fn recognize_elr1_with_snapshot_mode_and_observer(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	mode: RuntimeStackSnapshotMode,
	observer: Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	let mut observer = observer;
	let mut trace = NoRuntimeTrace;
	let projection = CanonicalStateProjection;
	let result = match mode {
		RuntimeStackSnapshotMode::Vector => recognize_elr1_inner_mode::<true, 0, _, _>(
			pilot,
			grammar,
			tokens,
			&mut observer,
			&mut trace,
			&projection,
		),
		RuntimeStackSnapshotMode::PersistentArena => recognize_elr1_inner_mode::<true, 1, _, _>(
			pilot,
			grammar,
			tokens,
			&mut observer,
			&mut trace,
			&projection,
		),
		RuntimeStackSnapshotMode::HashConsedIds => recognize_elr1_inner_mode::<true, 2, _, _>(
			pilot,
			grammar,
			tokens,
			&mut observer,
			&mut trace,
			&projection,
		),
	};
	if let Err(error) = &result {
		if let Some(observer) = observer {
			observer.on_event(ParseEvent::Failed { error });
		}
	}
	result
}

/// Executes the canonical compiled driver while retaining test-only stack snapshots.
#[cfg(all(test, feature = "backend-bench"))]
pub(crate) fn recognize_elr1_with_state_trace(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
) -> (Result<(), ParseError>, RuntimeStateTrace) {
	let mut observer = None;
	let mut trace = Vec::new();
	let mut sink = RuntimeStateTraceSink(&mut trace);
	let projection = CanonicalStateProjection;
	let result = recognize_elr1_inner_mode::<true, 0, _, _>(
		pilot,
		grammar,
		tokens,
		&mut observer,
		&mut sink,
		&projection,
	);
	(result, trace)
}

/// Forwards a token source while counting the `bump` calls that actually reach
/// it, so a traced run can label each driver iteration with how many input
/// tokens have been consumed.
///
/// The driver has exactly one `bump` site (the terminal-shift path), so this
/// count is the consumed-token prefix length and is not reconstructed from stack
/// depth or from replaying shift decisions in the caller. Everything else
/// forwards unchanged, including the end-of-input cause, so wrapping cannot
/// change which action the loop selects.
#[cfg(feature = "elr-diagnostics")]
struct DiagnosticTokenCounter<'a> {
	inner: &'a mut dyn TokenSource,
	consumed: std::rc::Rc<std::cell::Cell<usize>>,
}

#[cfg(feature = "elr-diagnostics")]
impl TokenSource for DiagnosticTokenCounter<'_> {
	fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> { self.inner.peek() }

	fn bump(&mut self) {
		self.consumed.set(self.consumed.get() + 1);
		self.inner.bump();
	}

	fn token_span(&self) -> Option<crate::pilot::token::TargetSpan> { self.inner.token_span() }

	fn eof_location(&self) -> Option<crate::pilot::token::TargetSpan> { self.inner.eof_location() }

	fn no_token_cause(&self) -> NoTokenCause { self.inner.no_token_cause() }
}

/// Records one owned snapshot of the whole runtime stack per driver iteration.
///
/// The stored frame state is the *canonical* pilot state ID: this sink is only
/// ever paired with `CanonicalStateProjection`, whose `encode` is the identity,
/// so `StackEntry::state` is the canonical ID rather than a group coordinate. No
/// grouped projection is reachable through this seam; the trace therefore cannot
/// be read as evidence about a merged runtime.
#[cfg(feature = "elr-diagnostics")]
struct DiagnosticTraceSink<'a> {
	steps: &'a mut Vec<super::diagnostics::RuntimeStepSnapshot>,
	consumed: std::rc::Rc<std::cell::Cell<usize>>,
}

#[cfg(feature = "elr-diagnostics")]
impl RuntimeTraceSink for DiagnosticTraceSink<'_> {
	const ENABLED: bool = true;

	fn capture(&mut self, stack: &[StackEntry]) {
		self.steps.push(super::diagnostics::RuntimeStepSnapshot {
			step: self.steps.len(),
			tokens_consumed: self.consumed.get(),
			stack: stack
				.iter()
				.map(|entry| super::diagnostics::RuntimeFrameSnapshot {
					canonical_state: entry.state,
					candidates: entry
						.candidates
						.iter()
						.map(|candidate| super::diagnostics::RuntimeCandidateSnapshot {
							node: candidate.node,
							rho: candidate.rho.iter().cloned().collect(),
							origin: candidate.origin,
						})
						.collect(),
				})
				.collect(),
		});
	}
}

/// Runs the legacy direct engine and records its owned state snapshots.
///
/// This is reference-only diagnostic evidence, not the production parser trace.
/// Snapshots retain canonical state identities, dynamic candidate lookahead,
/// restoration origins and consumed-token count; they do not participate in
/// parser action selection.
#[cfg(all(feature = "elr-diagnostics", feature = "legacy-elr1-reference"))]
pub fn recognize_elr1_state_trace_reference(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	observer: Option<&mut dyn ParseObserver>,
) -> (Result<(), ParseError>, Vec<super::diagnostics::RuntimeStepSnapshot>) {
	let consumed = std::rc::Rc::new(std::cell::Cell::new(0usize));
	let mut counted =
		DiagnosticTokenCounter { inner: tokens, consumed: std::rc::Rc::clone(&consumed) };
	let mut steps = Vec::new();
	let mut observer = observer;
	let result = {
		let mut sink = DiagnosticTraceSink { steps: &mut steps, consumed };
		recognize_elr1_inner_mode::<true, 0, _, _>(
			pilot,
			grammar,
			&mut counted,
			&mut observer,
			&mut sink,
			&CanonicalStateProjection,
		)
	};
	if let Err(error) = &result {
		if let Some(observer) = observer {
			observer.on_event(ParseEvent::Failed { error });
		}
	}
	(result, steps)
}

/// Runs profile logical actions with group IDs stored in stack frames.
/// Canonical flow/closure/goto tables and reduction metadata remain in use.
#[cfg(all(test, feature = "backend-bench"))]
pub(crate) fn recognize_elr1_with_grouped_profile_actions(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	relation: &crate::oracle::direct_compact::DirectCompactElr1,
	observer: Option<&mut dyn ParseObserver>,
) -> (Result<(), ParseError>, std::collections::BTreeSet<(usize, usize)>) {
	let mut observer = observer;
	let mut trace = NoRuntimeTrace;
	let projection = GroupedStateProjection::new(relation, &pilot.inner);
	let result = recognize_elr1_inner_mode::<true, 0, _, _>(
		pilot,
		grammar,
		tokens,
		&mut observer,
		&mut trace,
		&projection,
	);
	if let Err(error) = &result {
		if let Some(observer) = observer {
			observer.on_event(ParseEvent::Failed { error });
		}
	}
	(result, projection.profiled_members.into_inner())
}

/// Const-specialize the compiled and oracle modes so the steady-state loop
/// contains no per-iteration mode branches. The two modes intentionally retain
/// separate lookup machinery and are instantiated independently at call sites.
fn recognize_elr1_inner_mode<
	const COMPILED: bool,
	const ROOT_MODE: u8,
	T: RuntimeTraceSink,
	P: RuntimeStateProjection,
>(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	observer: &mut Option<&mut dyn ParseObserver>,
	trace: &mut T,
	projection: &P,
) -> Result<(), ParseError> {
	let conflict_free_pilot = pilot;
	let pilot = &pilot.inner;
	assert!(!P::GROUPED || COMPILED, "profile-action experiment requires compiled metadata");
	#[cfg(all(feature = "backend-bench", not(all(feature = "backend-bench-unprofiled", not(test)))))]
	let mut hot_profile = HotProfileCommit { profile: RuntimeProfile::default() };
	// Action rows are immutable for the artifact. Cache the stride once rather
	// than recomputing the terminal vocabulary width on every nullable step.
	let compiled_action_width = pilot.dispatch.action_width();
	if !grammar.matches_snapshot(&pilot.grammar_snapshot) {
		return Err(internal_error(
			pilot.start_state,
			"ELR(1) pilot and grammar snapshot do not match",
		));
	}
	let ini = &pilot.initial_terminals;
	let candidates = initial_candidates(grammar, pilot, ini, COMPILED)?;
	let initial_entry = StackEntry::new(projection.encode(pilot.start_state), candidates.into());
	// Compute the digest before moving the entry into the stack. The initial frame
	// is immutable for the parse, so cloning it here only duplicated its Arc-backed
	// candidate handle and added no semantic value.
	let initial_digest = no_progress_stack_push(NO_PROGRESS_HASH_OFFSET, &initial_entry);
	let mut stack = vec![initial_entry];
	// One digest per stack length lets reductions restore the prior value after
	// truncation; unlike a digest-only cycle identity this remains paired with the
	// exact stack snapshots retained by `NoProgressConfigurations`.
	let mut stack_digests = vec![initial_digest];
	#[cfg(feature = "backend-bench")]
	let mut root_storage = StackRootStorage::new(match ROOT_MODE {
		0 => RuntimeStackSnapshotMode::Vector,
		1 => RuntimeStackSnapshotMode::PersistentArena,
		2 => RuntimeStackSnapshotMode::HashConsedIds,
		_ => panic!("unknown runtime stack snapshot mode"),
	});
	#[cfg(feature = "backend-bench")]
	if let Some(roots) = root_storage.as_mut() {
		roots.push(stack.last().expect("initial stack entry exists"));
	}

	// Keep only configurations since the last token read. This is an exact
	// deterministic-cycle guard rather than a fuel limit: arbitrarily large
	// valid inputs remain valid, while a nullable reduction loop terminates with
	// the cycle error at the first repeated configuration.
	// Most nullable paths revisit only a handful of configurations. Reserve a
	// small table up front so the guard itself does not trigger a rehash during
	// the reduction-heavy prefix of a parse; this remains bounded by the exact
	// configuration set rather than by an action/fuel limit.
	#[cfg(feature = "backend-bench")]
	let mut no_progress_configurations =
		(ROOT_MODE == 0).then(|| NoProgressConfigurations::with_capacity(8));
	#[cfg(feature = "backend-bench")]
	let mut persistent_no_progress_configurations =
		(ROOT_MODE != 0).then(|| PersistentNoProgressConfigurations::with_capacity(8));
	#[cfg(not(feature = "backend-bench"))]
	let mut no_progress_configurations = NoProgressConfigurations::with_capacity(8);
	// `TokenSource::peek` returns an owned symbol for object-safe streaming
	// sources. Cache the parser-control atom across nullable reductions so a
	// reduction-heavy lookahead does not repeatedly clone its terminal spelling.
	let mut lookahead: Option<LookaheadAtom> = None;
	let mut lookahead_digest = None;
	// Terminal-column lookup is invariant until the token is consumed. Cache it
	// beside the owned lookahead so nullable reductions do not repeatedly hash
	// the same spelling through the dispatch map.
	let mut lookahead_terminal_id = None;
	// Candidate-flow symbol ids use a separate dense domain from action-table
	// terminal columns. Cache that second lookup too: a token can be shifted
	// only after many nullable reductions have reused the same lookahead.
	let mut lookahead_flow_symbol_id = None;
	// Token sources return owned symbols, while both compiled tables use ordered
	// symbol maps. Keep the last terminal's two coordinates together: repeated
	// terminals (common in lists and recursive leaves) then pay one equality check
	// instead of two tree walks. Unknown terminals are cached as well, so malformed
	// repeated input does not repeatedly traverse either map.
	let mut last_terminal_ids: Option<(SimpleSymbol, Option<usize>, Option<usize>)> = None;
	loop {
		hot_profile_inc!(hot_profile, iterations, 1);
		hot_profile_inc!(hot_profile, action_lookups, 1);
		let current = stack.len() - 1;
		let stored_state = stack[current].state;
		let candidates = &stack[current].candidates;
		hot_profile_inc!(hot_profile, candidate_cardinality_samples, 1);
		hot_profile_inc!(hot_profile, candidate_cardinality_total, candidates.len() as u64);
		hot_profile_max!(hot_profile, candidate_cardinality_max, candidates.len() as u64);
		let state =
			if P::GROUPED { projection.decode(stored_state, candidates, pilot) } else { stored_state };
		if T::ENABLED {
			trace.capture(&stack);
		}
		if lookahead.is_none() {
			let atom = match tokens.peek() {
				Some(token) => LookaheadAtom::Terminal(token),
				None => match tokens.no_token_cause() {
					NoTokenCause::EndOfInput => LookaheadAtom::EndOfInput,
					NoTokenCause::LexicalFailure { span } => {
						return Err(ParseError {
							kind: ParseErrorKind::LexicalFailure,
							span,
							state_id: state as u32,
							expected: Vec::new(),
							expected_atoms: Vec::new(),
						});
					}
				},
			};
			// Most iterations consume a terminal immediately. Defer the digest
			// calculation until the no-progress guard is actually needed; hashing
			// the token spelling on every successful shift only feeds a nullable
			// cycle table that the shift path clears below.
			lookahead_digest = None;
			match &atom {
				LookaheadAtom::Terminal(token) if COMPILED => {
					let symbol = token.as_simple();
					if let Some((_cached, action_id, flow_id)) =
						last_terminal_ids.as_ref().filter(|(cached, _, _)| cached == symbol)
					{
						lookahead_terminal_id = *action_id;
						lookahead_flow_symbol_id = *flow_id;
					} else {
						let action_id = pilot.dispatch.terminal_id(symbol);
						let flow_id = pilot.candidate_flow.symbol_id(symbol);
						last_terminal_ids = Some((symbol.clone(), action_id, flow_id));
						lookahead_terminal_id = action_id;
						lookahead_flow_symbol_id = flow_id;
					}
				}
				_ => {
					lookahead_terminal_id = None;
					lookahead_flow_symbol_id = None;
				}
			}
			lookahead = Some(atom);
		}
		let atom = lookahead.as_ref().expect("lookahead initialized");
		// Canonical compiled mode selects from its action table; the grouped test
		// mode selects from the relation. Physical candidate eligibility remains
		// below because rho/origin are runtime facts.
		let compiled_terminal_id = lookahead_terminal_id;
		let logical_action = if P::GROUPED {
			projection
				.profile_action(
					stored_state,
					state,
					atom,
					compiled_terminal_id,
					compiled_action_width,
					conflict_free_pilot,
					grammar,
				)
				.expect("grouped projection supplies profile actions")
		} else if COMPILED {
			let code = match atom {
				LookaheadAtom::Terminal(_) => compiled_terminal_id.map_or(ActionCode::MAX, |id| unsafe {
					pilot.dispatch.action_code_by_id_unchecked(state, id, compiled_action_width)
				}),
				LookaheadAtom::EndOfInput => unsafe {
					pilot.dispatch.action_code_by_id_unchecked(
						state,
						pilot.dispatch.eof_column(),
						compiled_action_width,
					)
				},
			};
			if code == 0 || code == ActionCode::MAX {
				LogicalAction::Error
			} else if (code as usize) <= pilot.dispatch.state_count() {
				LogicalAction::Shift(code as usize - 1)
			} else {
				let reduction_id = code as usize - pilot.dispatch.state_count() - 1;
				// Action validation proves this descriptor index is in range. Keep the
				// checked accessor for external/diagnostic decoding, but do not repeat
				// its bounds checks for every nullable reduction in the hot loop.
				let (node, initial) =
					unsafe { pilot.dispatch.reduction_descriptor_unchecked(reduction_id) };
				LogicalAction::Reduce(node, initial, reduction_id)
			}
		} else {
			LogicalAction::Error
		};

		// Shift when the logical action admits the current terminal. A grouped
		// target is decoded from the dynamic shift candidates before canonical
		// closure entry; canonical mode already carries its target state.
		let compiled_shift_target = match &logical_action {
			LogicalAction::Shift(target) => Some(*target),
			_ => None,
		};
		if let LookaheadAtom::Terminal(t) = atom {
			if (COMPILED && compiled_shift_target.is_some())
				|| (!COMPILED && pilot.transition(state, t.as_simple()).is_some())
			{
				hot_profile_inc!(hot_profile, shifts, 1);
				let symbol = t.as_simple();
				// The compiled path changes only edge lookup; retain the interpreted
				// path as an executable differential reference for measurements.
				let next = if COMPILED {
					shift_compiled(
						candidates,
						&pilot.candidate_flow,
						state,
						symbol,
						lookahead_flow_symbol_id,
					)?
				} else {
					shift(grammar, candidates, state, symbol)?
				};
				let (next_state, stored_next_state) = if P::GROUPED {
					let group_target =
						compiled_shift_target.expect("profile shift action carries target group");
					(projection.decode(group_target, &next, pilot), group_target)
				} else {
					let canonical_target = if COMPILED {
						compiled_shift_target.expect("compiled shift action carries target")
					} else {
						pilot.transition(state, symbol).expect("checked above").to
					};
					(canonical_target, projection.encode(canonical_target))
				};
				if let Some(o) = observer.as_deref_mut() {
					o.on_event(ParseEvent::TerminalRead { terminal: symbol, span: tokens.token_span() });
				}
				tokens.bump();
				lookahead = None;
				lookahead_digest = None;
				lookahead_terminal_id = None;
				lookahead_flow_symbol_id = None;
				#[cfg(feature = "backend-bench")]
				if ROOT_MODE == 0 {
					no_progress_configurations.as_mut().expect("vector table selected").clear();
				} else {
					persistent_no_progress_configurations
						.as_mut()
						.expect("persistent table selected")
						.clear();
				}
				#[cfg(not(feature = "backend-bench"))]
				no_progress_configurations.clear();
				let next_index = stack.len();
				let next = if COMPILED {
					enter_state_compiled(grammar, pilot, ini, next_state, next_index, next)
				} else {
					enter_state(grammar, pilot, ini, next_state, next_index, next)
				};
				let next_entry = StackEntry::new(stored_next_state, next.into());
				let next_digest = no_progress_stack_push(
					*stack_digests.last().expect("stack digest matches stack"),
					&next_entry,
				);
				#[cfg(feature = "backend-bench")]
				if let Some(roots) = root_storage.as_mut() {
					roots.push(&next_entry);
				}
				stack.push(next_entry);
				stack_digests.push(next_digest);
				continue;
			}
		}

		// No terminal was shifted, so this iteration must make progress by
		// changing the nullable/reduction configuration. Detect only repeated
		// no-progress configurations; shifts clear the set below.
		let lookahead_digest = *lookahead_digest.get_or_insert_with(|| no_progress_atom_digest(atom));
		let stack_digest = *stack_digests.last().expect("stack digest matches stack");
		#[cfg(feature = "backend-bench")]
		let novel_configuration = if ROOT_MODE == 0 {
			no_progress_configurations.as_mut().expect("vector snapshot table selected").insert(
				atom,
				lookahead_digest,
				&stack,
				stack_digest,
			)
		} else {
			persistent_no_progress_configurations
				.as_mut()
				.expect("persistent root table selected")
				.insert(
					atom,
					lookahead_digest,
					stack.len(),
					stack_digest,
					root_storage.as_mut().expect("persistent root store selected"),
				)
		};
		#[cfg(not(feature = "backend-bench"))]
		let novel_configuration =
			no_progress_configurations.insert(atom, lookahead_digest, &stack, stack_digest);
		if !novel_configuration {
			return Err(ParseError {
				kind: ParseErrorKind::NullableReductionCycle,
				span: None,
				state_id: state as u32,
				expected: expected_terminals(pilot, state),
				expected_atoms: expected_atoms(pilot, state),
			});
		}

		// Otherwise reduce. Scan the physical candidate set directly instead of
		// allocating a temporary `Vec<&RuntimeCandidate>` on every reduction.
		// Eligibility is still resolved per physical origin before logical
		// projection, preserving rho/origin semantics for convergent candidates.
		let (compiled_node, compiled_initial, compiled_reduction_id) = match &logical_action {
			LogicalAction::Reduce(node, initial, id) if COMPILED => {
				(Some(*node), Some(*initial), Some(*id))
			}
			_ => (None, None, None),
		};
		let mut selected: Option<&RuntimeCandidate> = None;
		let mut matching_count = 0usize;
		let mut matching_node = None;
		let mut matching_initial = None;
		let mut arity = None;
		let mut restored = None;
		let mut at_root = true;
		// Runtime candidates are canonically ordered by node before rho/origin.
		// A compiled reduction identifies its final node, so narrow the physical
		// eligibility scan to that contiguous node range. This preserves the
		// origin/rho checks while avoiding work for convergent candidate sets that
		// contain several unrelated reducible nodes.
		let eligible_candidates = if let Some(node) = compiled_node {
			let start = candidates.partition_point(|candidate| candidate.node < node);
			// The matching run is typically one or a few origin-specific entries.
			// Find its end linearly after the lower-bound search: this replaces a
			// second binary search whose logarithmic overhead dominates the tiny
			// convergent run, while preserving the sorted-range invariant.
			let mut end = start;
			while end < candidates.len() && candidates[end].node == node {
				end += 1;
			}
			&candidates[start..end]
		} else {
			&candidates[..]
		};
		for candidate in eligible_candidates {
			// Count the physical checks, including candidates rejected by rho. This
			// keeps backend-bench profiles honest about the residual dynamic work in
			// compiled reductions (the action table only selects the logical node).
			hot_profile_inc!(hot_profile, candidate_filter_checks, 1);
			hot_profile_inc!(hot_profile, rho_cardinality_samples, 1);
			hot_profile_inc!(hot_profile, rho_cardinality_total, candidate.rho.len() as u64);
			hot_profile_max!(hot_profile, rho_cardinality_max, candidate.rho.len() as u64);
			// A compiled reduction names the exact final node, so the artifact's
			// validated action table already proves reducibility. Avoid resolving
			// every candidate through the grammar graph on this hot path. The
			// interpreted path retains the independent payload check as its oracle.
			let eligible = match compiled_node {
				// `eligible_candidates` is the exact contiguous node range above;
				// avoid repeating the key comparison for every physical origin.
				Some(_) => {
					hot_profile_inc!(hot_profile, rho_membership_tests, 1);
					candidate.rho.contains(atom)
				}
				None => {
					let reducible = grammar
						.node(candidate.node)
						.expect("candidate node must resolve")
						.payload()
						.is_reducible();
					if reducible {
						hot_profile_inc!(hot_profile, rho_membership_tests, 1);
						candidate.rho.contains(atom)
					} else {
						false
					}
				}
			};
			if !eligible {
				continue;
			}
			hot_profile_inc!(hot_profile, candidate_matches, 1);
			matching_count += 1;
			let is_initial = if let Some(node) = matching_node {
				if node != candidate.node {
					return Err(ParseError {
						kind: ParseErrorKind::Internal("unexpected R/R at runtime".to_string()),
						span: None,
						state_id: state as u32,
						expected: Vec::new(),
						expected_atoms: Vec::new(),
					});
				}
				// All physical candidates for one logical node share its initial-node
				// status. Do not infer this from `selected`: that is always the first
				// candidate and would incorrectly classify later convergent origins.
				matching_initial.expect("matching node has initial-node classification")
			} else {
				matching_node = Some(candidate.node);
				selected = Some(candidate);
				let initial = if COMPILED {
					compiled_initial.expect("compiled reduction carries initial-node metadata")
				} else {
					*pilot.rule_start_nodes.get(&candidate.node.rule).ok_or_else(|| {
						internal_error(state, format!("missing start node for rule {:?}", candidate.node.rule))
					})? == candidate.node.node
				};
				matching_initial = Some(initial);
				initial
			};
			let candidate_arity = handle_arity(state, current, candidate, is_initial)?;
			match arity {
				None => arity = Some(candidate_arity),
				Some(previous) if previous != candidate_arity => {
					return Err(ParseError {
						kind: ParseErrorKind::AmbiguousReduction,
						span: None,
						state_id: state as u32,
						expected: expected_terminals(pilot, state),
						expected_atoms: expected_atoms(pilot, state),
					});
				}
				_ => {}
			}
			if candidate.origin != 0 {
				at_root = false;
			}
			match restored {
				None => restored = Some(candidate.origin),
				Some(previous) if previous != candidate.origin => {
					return Err(ParseError {
						kind: ParseErrorKind::AmbiguousReduction,
						span: None,
						state_id: state as u32,
						expected: Vec::new(),
						expected_atoms: Vec::new(),
					});
				}
				Some(_) => {}
			}
		}
		assert_runtime_refines_pilot(candidates, &pilot.states[state]);
		let Some(selected) = selected else {
			let (kind, span) = match atom {
				LookaheadAtom::Terminal(_) => (ParseErrorKind::UnexpectedToken, tokens.token_span()),
				LookaheadAtom::EndOfInput => (ParseErrorKind::EarlyEof, tokens.eof_location()),
			};
			return Err(ParseError {
				kind,
				span,
				state_id: state as u32,
				expected: expected_terminals(pilot, state),
				expected_atoms: expected_atoms(pilot, state),
			});
		};

		let selected_node = selected.node;
		let rule = selected_node.rule;
		hot_profile_inc!(hot_profile, reductions, 1);
		debug_assert!(matching_count > 0);
		let arity = arity.expect("matching reduction has one arity");
		let restored = restored.expect("matching reduction has one origin");

		// Acceptance: the axiom reduces at genuine end-of-input when its handle
		// starts at the root (no suspended outer context).
		if Some(rule) == pilot.axiom_rule && atom == &LookaheadAtom::EndOfInput && at_root {
			if let Some(o) = observer.as_deref_mut() {
				o.on_event(ParseEvent::ProductionReduced { node: selected_node, arity });
				o.on_event(ParseEvent::Accepted);
			}
			return Ok(());
		}

		let (lhs, compiled_lhs_id, compiled_flow_lhs_id) = if COMPILED {
			let reduction_id = compiled_reduction_id.expect("compiled reduction carries descriptor id");
			// The same validated action descriptor supplies all parallel metadata;
			// bypass repeated Option/bounds checks on this reduction hot path.
			unsafe { pilot.dispatch.reduction_metadata_unchecked(reduction_id) }
		} else {
			(
				pilot
					.rule_symbols
					.get(&rule)
					.ok_or_else(|| internal_error(state, "missing LHS symbol for reduced rule"))?,
				None,
				None,
			)
		};
		let restored_stored_state = stack[restored].state;
		let restored_candidates = &stack[restored].candidates;
		let restored_state = if P::GROUPED {
			projection.decode(restored_stored_state, restored_candidates, pilot)
		} else {
			restored_stored_state
		};
		// The compiled rule projection combines both static symbol coordinates;
		// the dispatch and candidate-flow domains remain intentionally distinct.
		hot_profile_inc!(hot_profile, goto_lookups, 1);
		let goto_target = if COMPILED {
			compiled_lhs_id.and_then(|id| unsafe {
				pilot.dispatch.nonterminal_target_by_id_unchecked(restored_state, id)
			})
		} else {
			pilot.transition(restored_state, lhs).map(|transition| transition.to)
		}
		.ok_or_else(|| internal_error(restored_state, format!("missing goto on {}", lhs.name())))?;
		// The restored entry remains a caller frame for subsequent reductions, so
		// its candidate set must stay intact while this reduction derives a goto.
		// Both shift implementations only borrow their input and clone rho into
		// the newly produced candidates; cloning the entire restored candidate
		// vector here would duplicate that work and allocate once per reduction.
		let next = if COMPILED {
			shift_compiled(
				&stack[restored].candidates,
				&pilot.candidate_flow,
				restored_state,
				lhs,
				compiled_flow_lhs_id,
			)?
		} else {
			shift(grammar, &stack[restored].candidates, restored_state, lhs)?
		};
		hot_profile_inc!(hot_profile, origin_restorations, 1);
		hot_profile_inc!(hot_profile, origin_candidates_restored, matching_count as u64);
		hot_profile_inc!(
			hot_profile,
			origin_stack_entries_discarded,
			current.saturating_sub(restored) as u64
		);

		if let Some(o) = observer.as_deref_mut() {
			o.on_event(ParseEvent::ProductionReduced { node: selected_node, arity });
		}
		stack.truncate(restored + 1);
		stack_digests.truncate(restored + 1);
		#[cfg(feature = "backend-bench")]
		if let Some(roots) = root_storage.as_mut() {
			roots.truncate(restored + 1);
		}
		let next_index = stack.len();
		let next = if COMPILED {
			enter_state_compiled(grammar, pilot, ini, goto_target, next_index, next)
		} else {
			enter_state(grammar, pilot, ini, goto_target, next_index, next)
		};
		let next_entry = StackEntry::new(projection.encode(goto_target), next.into());
		let next_digest = no_progress_stack_push(
			*stack_digests.last().expect("stack digest matches stack"),
			&next_entry,
		);
		#[cfg(feature = "backend-bench")]
		if let Some(roots) = root_storage.as_mut() {
			roots.push(&next_entry);
		}
		stack.push(next_entry);
		stack_digests.push(next_digest);
	}
}

#[cfg(test)]
mod tests {
	use super::{
		CanonicalStateProjection, NoProgressConfiguration, NoProgressConfigurations, NoRuntimeTrace,
		RuntimeCandidate, StackEntry, recognize_elr1_inner_mode, recognize_elr1_reference,
	};
	#[cfg(feature = "backend-bench")]
	use super::{
		PersistentNoProgressConfigurations, RuntimeStackSnapshotMode, StackRootStorage,
		recognize_elr1_with_snapshot_mode_and_observer,
	};
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;
	use crate::pilot::elr1::lookahead::{CanonicalLookaheadSet, LookaheadAtom};
	use crate::pilot::elr1::pilot::build_elr_1;
	use crate::pilot::token::TerminalSymbol;
	#[cfg(feature = "backend-bench")]
	use crate::pilot::types::{ParseError, ParseEvent, ParseObserver};
	use crate::pilot::types::{ParseErrorKind, TokenSource};
	use std::collections::HashSet;

	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}

	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }

	fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
		g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
	}

	#[test]
	fn no_progress_guard_retains_exact_stack_identity() {
		let node = key(RuleId(1), 0);
		let candidate = RuntimeCandidate {
			node,
			rho: CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput),
			origin: 0,
		};
		let first = NoProgressConfiguration {
			atom: LookaheadAtom::EndOfInput,
			stack: vec![StackEntry::new(0, vec![candidate.clone()].into())],
		};
		let second = NoProgressConfiguration {
			atom: LookaheadAtom::EndOfInput,
			stack: vec![
				StackEntry::new(0, vec![candidate].into()),
				StackEntry::new(1, Vec::new().into()),
			],
		};
		let mut seen = HashSet::new();
		assert!(seen.insert(first));
		assert!(seen.insert(second), "distinct restoration stacks must not be treated as a cycle");
		assert_eq!(seen.len(), 2);
	}

	#[test]
	fn no_progress_guard_hash_collisions_still_use_exact_equality() {
		// Hashes are only HashSet bucket selectors. A deliberately constant hasher
		// protects this invariant against the tempting but unsound digest-only guard.
		#[derive(Default)]
		struct ConstantHasher;
		impl std::hash::Hasher for ConstantHasher {
			fn finish(&self) -> u64 { 0 }
			fn write(&mut self, _bytes: &[u8]) {}
		}
		let node = key(RuleId(1), 0);
		let candidate = RuntimeCandidate {
			node,
			rho: CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput),
			origin: 0,
		};
		let first = NoProgressConfiguration {
			atom: LookaheadAtom::EndOfInput,
			stack: vec![StackEntry::new(0, vec![candidate].into())],
		};
		let second = NoProgressConfiguration {
			atom: LookaheadAtom::EndOfInput,
			stack: vec![StackEntry::new(1, Vec::new().into())],
		};
		let mut seen: std::collections::HashSet<_, std::hash::BuildHasherDefault<ConstantHasher>> =
			std::collections::HashSet::default();
		assert!(seen.insert(first));
		assert!(seen.insert(second), "a hash collision must not report a false cycle");
		assert_eq!(seen.len(), 2);
	}

	#[test]
	fn no_progress_table_uses_exact_identity_inside_its_forced_digest_bucket() {
		let mut table = NoProgressConfigurations {
			forced_bucket_digest: Some(0x55),
			..NoProgressConfigurations::default()
		};
		let eof = LookaheadAtom::EndOfInput;
		let terminal_eof_spelling = LookaheadAtom::terminal(TerminalSymbol::terminal("EOF"));
		let rho_eof = CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput);
		let base_candidate =
			RuntimeCandidate { node: key(RuleId(1), 0), rho: rho_eof.clone(), origin: 0 };
		let base = vec![
			StackEntry::new(0, Vec::new().into()),
			StackEntry::new(1, vec![base_candidate.clone()].into()),
		];

		assert!(table.insert(&eof, 0, &base, 0));
		assert!(!table.insert(&eof, 0, &base, 1), "an exact stack/atom repeat remains a cycle");
		assert!(table.insert(&terminal_eof_spelling, 0, &base, 0), "terminal spelling is not EOF");

		let different_state = vec![StackEntry::new(2, Vec::new().into()), base[1].clone()];
		assert!(table.insert(&eof, 0, &different_state, 0), "lower stack frame state participates");

		let different_node = vec![
			base[0].clone(),
			StackEntry::new(
				1,
				vec![RuntimeCandidate { node: key(RuleId(1), 1), ..base_candidate.clone() }].into(),
			),
		];
		assert!(table.insert(&eof, 0, &different_node, 0), "physical candidate node participates");

		let different_rho = vec![
			base[0].clone(),
			StackEntry::new(
				1,
				vec![RuntimeCandidate {
					rho: CanonicalLookaheadSet::single(terminal_eof_spelling.clone()),
					..base_candidate.clone()
				}]
				.into(),
			),
		];
		assert!(table.insert(&eof, 0, &different_rho, 0), "exact candidate rho participates");

		let different_origin = vec![
			base[0].clone(),
			StackEntry::new(1, vec![RuntimeCandidate { origin: 1, ..base_candidate }].into()),
		];
		assert!(table.insert(&eof, 0, &different_origin, 0), "restoration origin participates");

		let deeper = vec![base[0].clone(), base[1].clone(), StackEntry::new(2, Vec::new().into())];
		assert!(table.insert(&eof, 0, &deeper, 0), "stack depth and lower frames participate");
		assert_eq!(table.buckets[&0x55].len(), 7, "all unequal exact keys survive one digest bucket");
	}

	#[cfg(feature = "backend-bench")]
	#[test]
	fn persistent_root_tables_keep_exact_equality_under_forced_digest_collisions() {
		for mode in [RuntimeStackSnapshotMode::PersistentArena, RuntimeStackSnapshotMode::HashConsedIds]
		{
			let mut roots = StackRootStorage::new(mode).expect("persistent mode must create roots");
			let root_frame = StackEntry::new(0, Vec::new().into());
			let candidate = RuntimeCandidate {
				node: key(RuleId(1), 0),
				rho: CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput),
				origin: 0,
			};
			let base_frame = StackEntry::new(1, vec![candidate.clone()].into());
			roots.push(&root_frame);
			roots.push(&base_frame);
			let original_root = roots.current();
			let mut table = PersistentNoProgressConfigurations {
				forced_bucket_digest: Some(0x99),
				..PersistentNoProgressConfigurations::with_capacity(2)
			};
			let eof = LookaheadAtom::EndOfInput;
			assert!(table.insert(&eof, 0, 2, 0, &mut roots));

			let different_frame = StackEntry::new(2, vec![candidate].into());
			roots.push(&different_frame);
			assert!(table.insert(&eof, 0, 3, 0, &mut roots), "unequal roots survive a digest collision");

			roots.truncate(1);
			roots.push(&base_frame);
			let repeated_root = roots.current();
			assert!(roots.exact_eq(original_root, repeated_root));
			if mode == RuntimeStackSnapshotMode::HashConsedIds {
				assert_eq!(original_root, repeated_root, "exactly interned stacks reuse their ID");
			} else {
				assert_ne!(original_root, repeated_root, "arena roots preserve separate histories");
			}
			assert!(!table.insert(&eof, 0, 2, 0, &mut roots), "exact repeated root remains a cycle");

			let authored_eof = LookaheadAtom::terminal(TerminalSymbol::terminal("EOF"));
			assert!(table.insert(&authored_eof, 0, 2, 0, &mut roots), "authored terminal is not EOF");
			assert_eq!(table.buckets[&0x99].len(), 3);
		}
	}

	#[cfg(feature = "backend-bench")]
	#[test]
	fn persistent_snapshot_modes_match_vector_results_on_runtime_witnesses() {
		let grammar = running_example();
		let build = build_elr_1(&grammar).expect("fixture must be a valid normalized net");
		assert!(!build.has_conflicts(), "fixture must be canonical ELR(1)");
		let pilot = build.ready().expect("conflict-free pilot available");
		let deep = format!("{}a{}", "(".repeat(32), ")".repeat(32));
		for input in ["", "a", "a a", "()", "(a)", "((a))", "(())", ")", "a)", "(", "(a", "a(", &deep] {
			let mut expected_events = EventLog::default();
			let mut expected_source = Scanned(tokens(input), 0);
			let expected =
				recognize_elr1_reference(pilot, &grammar, &mut expected_source, Some(&mut expected_events));
			let expected = parse_result_key(expected);
			let expected_position = expected_source.1;
			for mode in
				[RuntimeStackSnapshotMode::PersistentArena, RuntimeStackSnapshotMode::HashConsedIds]
			{
				let mut actual_events = EventLog::default();
				let mut source = Scanned(tokens(input), 0);
				let actual = recognize_elr1_with_snapshot_mode_and_observer(
					pilot,
					&grammar,
					&mut source,
					mode,
					Some(&mut actual_events),
				);
				assert_eq!(
					parse_result_key(actual),
					expected,
					"snapshot mode {mode:?} diverged for {input:?}"
				);
				assert_eq!(actual_events.0, expected_events.0, "event trace changed for {input:?}");
				assert_eq!(source.1, expected_position, "token consumption changed for {input:?}");
			}
		}
	}

	#[cfg(feature = "backend-bench")]
	#[test]
	fn nullable_self_recursion_does_not_spuriously_cycle_across_snapshot_modes() {
		// This is a no-false-positive control, not a witness for the cycle error.
		let a = SimpleSymbol::non_terminal("A");
		let mut grammar = BasicGrammar::new();
		let mut rule = BasicGrammarRule::new(a.clone(), node(0, true)).unwrap();
		rule.add_node(node(1, true)).unwrap();
		let rule = grammar.add_rule(rule).unwrap();
		grammar.set_axiom(&a).unwrap();
		edge(&mut grammar, rule, 0, &a, 1);
		let build = build_elr_1(&grammar).expect("nullable recursive grammar is a valid net");
		assert!(!build.has_conflicts(), "fixture must be canonical ELR(1)");
		let pilot = build.ready().expect("conflict-free pilot available");

		let mut expected_events = None;
		for mode in [
			RuntimeStackSnapshotMode::Vector,
			RuntimeStackSnapshotMode::PersistentArena,
			RuntimeStackSnapshotMode::HashConsedIds,
		] {
			let mut source = Scanned(Vec::new(), 0);
			let mut events = EventLog::default();
			let result = recognize_elr1_with_snapshot_mode_and_observer(
				pilot,
				&grammar,
				&mut source,
				mode,
				Some(&mut events),
			);
			assert!(result.is_ok(), "nullable self-recursion spuriously cycled in {mode:?}");
			assert_eq!(source.1, 0, "empty input consumption changed in {mode:?}");
			if let Some(expected) = &expected_events {
				assert_eq!(&events.0, expected, "observer trace changed in {mode:?}");
			} else {
				expected_events = Some(events.0);
			}
		}
	}

	fn running_example() -> BasicGrammar {
		let e_nt = SimpleSymbol::non_terminal("E");
		let t_nt = SimpleSymbol::non_terminal("T");
		let a = SimpleSymbol::terminal("a");
		let lp = SimpleSymbol::terminal("(");
		let rp = SimpleSymbol::terminal(")");
		let mut g = BasicGrammar::new();
		let mut e_rule = BasicGrammarRule::new(e_nt.clone(), node(0, true)).unwrap();
		e_rule.add_node(node(1, true)).unwrap();
		let e_rule = g.add_rule(e_rule).unwrap();
		g.set_axiom(&e_nt).unwrap();
		edge(&mut g, e_rule, 0, &t_nt, 1);
		edge(&mut g, e_rule, 1, &t_nt, 1);
		let mut t_rule = BasicGrammarRule::new(t_nt.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			t_rule.add_node(node(id, id == 3)).unwrap();
		}
		let t_rule = g.add_rule(t_rule).unwrap();
		edge(&mut g, t_rule, 0, &a, 3);
		edge(&mut g, t_rule, 0, &lp, 1);
		edge(&mut g, t_rule, 1, &e_nt, 2);
		edge(&mut g, t_rule, 2, &rp, 3);
		g
	}

	struct Scanned(Vec<SimpleSymbol>, usize);

	impl TokenSource for Scanned {
		fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
			self.0.get(self.1).cloned().map(|s| {
				crate::pilot::token::TerminalSymbol::from_terminal(s).expect("terminal fixture token")
			})
		}
		fn bump(&mut self) {
			if self.1 < self.0.len() {
				self.1 += 1;
			}
		}
	}

	fn tokens(input: &str) -> Vec<SimpleSymbol> {
		input
			.chars()
			.filter(|c| !c.is_whitespace())
			.map(|c| SimpleSymbol::terminal(c.to_string()))
			.collect()
	}

	fn outcome(grammar: &BasicGrammar, input: &str) -> Result<(), ParseErrorKind> {
		let build = build_elr_1(grammar).expect("fixture must be a valid normalized net");
		assert!(!build.has_conflicts(), "fixture must be canonical ELR(1)");
		let pilot = build.ready().expect("conflict-free pilot available");
		let mut src = Scanned(tokens(input), 0);
		recognize_elr1_reference(pilot, grammar, &mut src, None).map(|_| ()).map_err(|e| e.kind)
	}

	#[cfg(feature = "backend-bench")]
	#[derive(Default)]
	struct EventLog(Vec<String>);

	#[cfg(feature = "backend-bench")]
	impl ParseObserver for EventLog {
		fn on_event(&mut self, event: ParseEvent<'_>) { self.0.push(format!("{event:?}")); }
	}

	#[cfg(feature = "backend-bench")]
	fn parse_result_key(
		result: Result<(), ParseError>,
	) -> Result<(), (ParseErrorKind, Option<crate::pilot::token::TargetSpan>, u32, Vec<String>)> {
		result.map_err(|error| (error.kind, error.span, error.state_id, error.expected))
	}

	#[test]
	fn running_example_executes_under_elr1() {
		let g = running_example();
		for input in ["", "a", "a a", "()", "(a)", "((a))", "(())", "()()", "(()a)"] {
			assert!(outcome(&g, input).is_ok(), "should accept {input:?}");
		}
		for input in [")", "a)"] {
			assert!(
				matches!(outcome(&g, input), Err(ParseErrorKind::UnexpectedToken)),
				"should reject {input:?}"
			);
		}
		for input in ["(", "(a", "a("] {
			assert!(
				matches!(outcome(&g, input), Err(ParseErrorKind::EarlyEof)),
				"should reject incomplete {input:?} at EOF"
			);
		}
	}

	#[test]
	fn running_example_accepts_the_paper_parse_trace() {
		// The paper parses ( ( ) a ) successfully.
		let g = running_example();
		assert!(outcome(&g, "(() a)").is_ok(), "paper trace (()a) must parse");
	}

	#[test]
	fn compiled_closure_flow_matches_interpreted_closure_activation() {
		let g = running_example();
		let build = build_elr_1(&g).expect("fixture must be a valid normalized net");
		let pilot = build.ready().expect("conflict-free pilot available");
		let projection = CanonicalStateProjection;

		for input in ["", "a", "()", "(a)", "((a))", "(())", "()()", "(()a)", ")", "(a"] {
			let mut interpreted = Scanned(tokens(input), 0);
			let mut interpreted_observer = None;
			let mut interpreted_trace = NoRuntimeTrace;
			let interpreted_result = recognize_elr1_inner_mode::<false, 0, _, _>(
				pilot,
				&g,
				&mut interpreted,
				&mut interpreted_observer,
				&mut interpreted_trace,
				&projection,
			);

			let mut compiled = Scanned(tokens(input), 0);
			let mut compiled_observer = None;
			let mut compiled_trace = NoRuntimeTrace;
			let compiled_result = recognize_elr1_inner_mode::<true, 0, _, _>(
				pilot,
				&g,
				&mut compiled,
				&mut compiled_observer,
				&mut compiled_trace,
				&projection,
			);

			assert_eq!(
				compiled_result.map(|_| ()).map_err(|error| error.kind),
				interpreted_result.map(|_| ()).map_err(|error| error.kind),
				"compiled closure flow differs for {input:?}"
			);
		}
	}
}

#[cfg(test)]
mod semantics_tests {
	use super::{
		RuntimeCandidate, eligible_reduction_origins, enter_state, initial_candidates,
		restore_reduction_origins, shift, shift_compiled,
	};
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;
	use crate::pilot::elr1::lookahead::{CanonicalLookaheadSet, LookaheadAtom};
	use crate::pilot::elr1::pilot::build_elr_1;
	use crate::pilot::token::TerminalSymbol;
	use std::collections::BTreeSet;

	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}

	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }

	fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
		g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
	}

	fn rhos(names: &[&str]) -> CanonicalLookaheadSet {
		names.iter().map(|n| LookaheadAtom::Terminal(TerminalSymbol::terminal(*n))).collect()
	}

	fn eof() -> CanonicalLookaheadSet { CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput) }

	/// R = "a" "b": a simple two-terminal rule.
	fn simple_rule() -> (BasicGrammar, RuleId, SimpleSymbol, SimpleSymbol) {
		let r = SimpleSymbol::non_terminal("R");
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");
		let mut g = BasicGrammar::new();
		let mut rr = BasicGrammarRule::new(r, node(0, false)).unwrap();
		rr.add_node(node(1, false)).unwrap();
		rr.add_node(node(2, true)).unwrap();
		let rr = g.add_rule(rr).unwrap();
		edge(&mut g, rr, 0, &a, 1);
		edge(&mut g, rr, 1, &b, 2);
		(g, rr, a, b)
	}

	#[test]
	fn shift_preserves_exact_rho_and_remains_below_pilot_pi() {
		// source q --"a"--> R1; the shifted successor must keep the source rho
		// exactly, and it must refine (be a subset of) the pilot lookahead at the
		// target. In the strict-subset witness the target pi = {d, EOF} while the
		// surviving origin rho = {d}.
		let (g, rr, a, _b) = simple_rule();
		let source = RuntimeCandidate { node: key(rr, 0), rho: rhos(&["d"]), origin: 0 };
		let shifted = shift(&g, &[source], 0, &a).unwrap();
		assert_eq!(shifted.len(), 1);
		assert_eq!(shifted[0].node, key(rr, 1));
		// Exact preservation of the origin's runtime lookahead.
		assert_eq!(shifted[0].rho, rhos(&["d"]));
		// In a strict-subset convergence witness the target pilot pi is {d, EOF};
		// the surviving origin rho must stay a proper subset, never widened to the
		// union.
		let target_pi = rhos(&["d", "e"]);
		assert!(shifted[0].rho.iter().all(|x| target_pi.contains(x)));
		assert_ne!(shifted[0].rho, target_pi, "rho must not be widened to pilot pi");
	}

	#[test]
	fn eligibility_is_rho_sensitive_per_origin() {
		// Two distinct origins at the same reducible node r with disjoint rho:
		// only the origin admitting the current atom is eligible.
		let (g, rr, _a, _b) = simple_rule();
		let r = key(rr, 2); // reducible node
		let origin_a = RuntimeCandidate { node: r, rho: rhos(&["d"]), origin: 0 };
		let mut origin_b = origin_a.clone();
		origin_b.rho = eof();

		let both: Vec<RuntimeCandidate> = vec![origin_a.clone(), origin_b.clone()];
		let d_atom = LookaheadAtom::Terminal(TerminalSymbol::terminal("d"));
		let eligible_d = eligible_reduction_origins(&g, &both, &d_atom);
		assert_eq!(eligible_d.len(), 1, "only the {{d}} origin is eligible on d");
		assert_eq!(eligible_d[0].rho, rhos(&["d"]));

		let eligible_eof = eligible_reduction_origins(&g, &both, &LookaheadAtom::EndOfInput);
		assert_eq!(eligible_eof.len(), 1, "only the {{EOF}} origin is eligible on EOF");
		assert_eq!(eligible_eof[0].rho, eof());
	}

	#[test]
	fn converged_origins_remain_distinct_through_shift() {
		// Deterministic converging net: R0 --x--> q1, R0 --y--> q2, q1 --a--> r,
		// q2 --a--> r. Two distinct active source candidates q1, q2 both shift "a"
		// to the same target r with disjoint runtime rho. The shift must produce
		// two distinct same-node origins (rho={d} and rho={EOF}), never merged or
		// widened to {d, EOF}.
		let r_nt = SimpleSymbol::non_terminal("R");
		let x = SimpleSymbol::terminal("x");
		let y = SimpleSymbol::terminal("y");
		let a = SimpleSymbol::terminal("a");
		let mut g = BasicGrammar::new();
		let mut rr = BasicGrammarRule::new(r_nt, node(0, false)).unwrap();
		for id in 1..=4 {
			// node 1 = q1, node 2 = q2, node 3 = r, node 4 = final
			rr.add_node(node(id, id == 4)).unwrap();
		}
		let rr = g.add_rule(rr).unwrap();
		edge(&mut g, rr, 0, &x, 1);
		edge(&mut g, rr, 0, &y, 2);
		edge(&mut g, rr, 1, &a, 3);
		edge(&mut g, rr, 2, &a, 3);
		edge(&mut g, rr, 3, &x, 4);

		let q1 = RuntimeCandidate { node: key(rr, 1), rho: rhos(&["d"]), origin: 1 };
		let q2 = RuntimeCandidate { node: key(rr, 2), rho: eof(), origin: 2 };
		let shifted = shift(&g, &[q1, q2], 0, &a).unwrap();
		assert_eq!(shifted.len(), 2, "two distinct same-target origins survive convergence");
		for origin in &shifted {
			assert_eq!(origin.node, key(rr, 3), "both converge to the same target node");
			assert!(
				origin.rho == rhos(&["d"]) || origin.rho == eof(),
				"each origin keeps exactly its own disjoint rho subset"
			);
			assert_ne!(origin.rho, rhos(&["d", "e"]), "no widening to the grouped union");
		}
	}

	// Order/permutation invariance (semantic obligation I1/I3, campaign §8).
	// Deterministic BTree iteration is reproducibility, not a proof that origin
	// selection is semantically order-independent. Permuting the candidate slice
	// handed to eligible_reduction_origins must not change which origin is
	// selected for the current lookahead (a hidden .first()/smallest-id selection
	// would fail this).
	#[test]
	fn eligible_origin_selection_is_permutation_independent() {
		let (g, rr, _a, _b) = simple_rule();
		let r = key(rr, 2); // reducible node
		let origin_d = RuntimeCandidate { node: r, rho: rhos(&["d"]), origin: 0 };
		let mut origin_eof = origin_d.clone();
		origin_eof.rho = eof();

		let forward = vec![origin_d.clone(), origin_eof.clone()];
		let reversed = vec![origin_eof.clone(), origin_d.clone()];

		let d_atom = LookaheadAtom::Terminal(TerminalSymbol::terminal("d"));
		let eof_atom = LookaheadAtom::EndOfInput;

		let sel_fwd_d: Vec<&CanonicalLookaheadSet> =
			eligible_reduction_origins(&g, &forward, &d_atom).iter().map(|c| &c.rho).collect();
		let sel_rev_d: Vec<&CanonicalLookaheadSet> =
			eligible_reduction_origins(&g, &reversed, &d_atom).iter().map(|c| &c.rho).collect();
		// Only the {d} origin is eligible on 'd', in either ordering.
		assert_eq!(sel_fwd_d.len(), 1);
		assert_eq!(sel_fwd_d, sel_rev_d, "lookahead selection must be order-independent");
		assert_eq!(sel_fwd_d[0], &rhos(&["d"]));

		let sel_fwd_eof: Vec<&CanonicalLookaheadSet> =
			eligible_reduction_origins(&g, &forward, &eof_atom).iter().map(|c| &c.rho).collect();
		let sel_rev_eof: Vec<&CanonicalLookaheadSet> =
			eligible_reduction_origins(&g, &reversed, &eof_atom).iter().map(|c| &c.rho).collect();
		assert_eq!(sel_fwd_eof.len(), 1);
		assert_eq!(sel_fwd_eof, sel_rev_eof, "EOF selection must be order-independent");
		assert_eq!(sel_fwd_eof[0], &eof());
	}

	#[test]
	fn one_reduction_cannot_restore_distinct_stack_origins() {
		let (_g, rr, _a, _b) = simple_rule();
		let completed = key(rr, 2);
		let first = RuntimeCandidate { node: completed, rho: rhos(&["d"]), origin: 1 };
		let second = RuntimeCandidate { origin: 2, ..first.clone() };

		let forward = restore_reduction_origins(7, 3, &[&first, &second], false).unwrap_err();
		let reverse = restore_reduction_origins(7, 3, &[&second, &first], false).unwrap_err();
		assert_eq!(forward.kind, crate::pilot::types::ParseErrorKind::AmbiguousReduction);
		assert_eq!(forward.kind, reverse.kind, "restoration must not depend on candidate order");
	}

	#[test]
	fn productive_left_recursive_closure_reaches_a_finite_fixed_point() {
		let s = SimpleSymbol::non_terminal("S");
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");
		let mut grammar = BasicGrammar::new();
		let mut rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		rule.add_node(node(1, false)).unwrap();
		rule.add_node(node(2, true)).unwrap();
		let rule = grammar.add_rule(rule).unwrap();
		grammar.set_axiom(&s).unwrap();
		edge(&mut grammar, rule, 0, &s, 1);
		edge(&mut grammar, rule, 1, &a, 2);
		edge(&mut grammar, rule, 0, &b, 2);

		let build = build_elr_1(&grammar).unwrap();
		let pilot = build.ready().expect("productive left recursion is canonical ELR(1)").inner();
		let candidates = initial_candidates(&grammar, pilot, &pilot.initial_terminals, false).unwrap();
		let entry = key(rule, 0);
		assert_eq!(candidates.len(), 2, "closure contains the root and recursive contexts once");
		assert!(candidates.contains(&RuntimeCandidate { node: entry, rho: eof(), origin: 0 }));
		assert!(candidates.contains(&RuntimeCandidate { node: entry, rho: rhos(&["a"]), origin: 0 }));
	}

	#[test]
	fn compiled_candidate_flow_matches_graph_edge_propagation() {
		let s = SimpleSymbol::non_terminal("S");
		let a = SimpleSymbol::terminal("a");
		let mut grammar = BasicGrammar::new();
		let mut rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		rule.add_node(node(1, true)).unwrap();
		let rule = grammar.add_rule(rule).unwrap();
		grammar.set_axiom(&s).unwrap();
		edge(&mut grammar, rule, 0, &a, 1);

		let build = build_elr_1(&grammar).unwrap();
		let pilot = build.ready().expect("simple grammar is canonical ELR(1)").inner();
		let candidates = initial_candidates(&grammar, pilot, &pilot.initial_terminals, false).unwrap();
		let interpreted = shift(&grammar, &candidates, pilot.start_state, &a).unwrap();
		let compiled =
			shift_compiled(&candidates, &pilot.candidate_flow, pilot.start_state, &a, None).unwrap();
		assert_eq!(compiled, interpreted);
	}

	#[test]
	fn figure7_distinct_stack_origins_are_disjointly_eligible() {
		let s = SimpleSymbol::non_terminal("S");
		let a_nt = SimpleSymbol::non_terminal("A");
		let (a, b, d, e) = (
			SimpleSymbol::terminal("a"),
			SimpleSymbol::terminal("b"),
			SimpleSymbol::terminal("d"),
			SimpleSymbol::terminal("e"),
		);
		let mut grammar = BasicGrammar::new();
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		for id in 1..=4 {
			s_rule.add_node(node(id, id == 4)).unwrap();
		}
		let s_rule = grammar.add_rule(s_rule).unwrap();
		grammar.set_axiom(&s).unwrap();
		edge(&mut grammar, s_rule, 0, &a, 1);
		edge(&mut grammar, s_rule, 1, &a_nt, 2);
		edge(&mut grammar, s_rule, 2, &d, 4);
		edge(&mut grammar, s_rule, 1, &b, 3);
		edge(&mut grammar, s_rule, 3, &a_nt, 4);
		let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		a_rule.add_node(node(1, false)).unwrap();
		a_rule.add_node(node(2, true)).unwrap();
		let a_rule = grammar.add_rule(a_rule).unwrap();
		edge(&mut grammar, a_rule, 0, &b, 1);
		edge(&mut grammar, a_rule, 1, &e, 2);
		edge(&mut grammar, a_rule, 0, &e, 2);

		let build = build_elr_1(&grammar).unwrap();
		let pilot = build.ready().expect("Figure 7 is conflict-free").inner();
		let mut state = pilot.start_state;
		let mut candidates =
			initial_candidates(&grammar, pilot, &pilot.initial_terminals, false).unwrap();
		let mut predecessor_states = Vec::new();
		for (symbol, stack_index) in [(&a, 1), (&b, 2), (&e, 3)] {
			let next = shift(&grammar, &candidates, state, symbol).unwrap();
			state = pilot.transition(state, symbol).unwrap().to;
			candidates = enter_state(&grammar, pilot, &pilot.initial_terminals, state, stack_index, next);
			predecessor_states.push(state);
		}

		let completed = key(a_rule, 2);
		let physical =
			candidates.iter().filter(|candidate| candidate.node == completed).collect::<Vec<_>>();
		assert_eq!(physical.len(), 2, "both convergent physical origins reach A's final");
		assert_eq!(
			physical.iter().map(|candidate| candidate.origin).collect::<BTreeSet<_>>(),
			BTreeSet::from([1, 2])
		);

		let d_atom = LookaheadAtom::Terminal(TerminalSymbol::terminal("d"));
		let on_d = eligible_reduction_origins(&grammar, &candidates, &d_atom);
		let on_eof = eligible_reduction_origins(&grammar, &candidates, &LookaheadAtom::EndOfInput);
		assert_eq!(restore_reduction_origins(state, 3, &on_d, false).unwrap(), 1);
		assert_eq!(restore_reduction_origins(state, 3, &on_eof, false).unwrap(), 2);

		let after_a = predecessor_states[0];
		let after_ab = predecessor_states[1];
		assert_ne!(
			pilot.transition(after_a, &a_nt).unwrap().to,
			pilot.transition(after_ab, &a_nt).unwrap().to,
			"the two real predecessor origins have divergent A gotos, but are never jointly eligible"
		);
	}
}
