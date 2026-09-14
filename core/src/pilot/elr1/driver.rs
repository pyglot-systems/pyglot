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

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::types::{
	NoTokenCause, ParseError, ParseErrorKind, ParseEvent, ParseObserver, TokenSource,
};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::Arc;

use super::analysis::InitialTerminalSets;
use super::dispatch::LogicalAction;
use super::lookahead::{CanonicalLookaheadSet, LookaheadAtom};
use super::pilot::{ConflictFreeElr1Pilot, Elr1Pilot};

#[cfg(feature = "backend-bench")]
#[derive(Clone, Copy, Debug, Default)]
pub struct RuntimeProfile {
	pub iterations: u64,
	pub closure_visits: u64,
	pub candidate_insertions: u64,
	pub candidate_filter_checks: u64,
	pub candidate_matches: u64,
	pub shifts: u64,
	pub reductions: u64,
}

#[cfg(feature = "backend-bench")]
thread_local! {
	static PROFILE: std::cell::RefCell<RuntimeProfile> = const { std::cell::RefCell::new(RuntimeProfile {
		iterations: 0,
		closure_visits: 0,
		candidate_insertions: 0,
		candidate_filter_checks: 0,
		candidate_matches: 0,
		shifts: 0,
		reductions: 0,
	}) };
}

#[cfg(feature = "backend-bench")]
pub(crate) fn reset_runtime_profile() {
	PROFILE.with(|profile| *profile.borrow_mut() = RuntimeProfile::default());
}

#[cfg(feature = "backend-bench")]
pub(crate) fn runtime_profile() -> RuntimeProfile { PROFILE.with(|profile| *profile.borrow()) }

#[cfg(feature = "backend-bench")]
macro_rules! profile_inc {
	($field:ident, $amount:expr) => {
		PROFILE.with(|profile| profile.borrow_mut().$field += $amount);
	};
}

#[cfg(not(feature = "backend-bench"))]
macro_rules! profile_inc {
	($field:ident, $amount:expr) => {};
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
	fn mix_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
		for &byte in bytes {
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
		hash = mix(hash, candidate.rho.len() as u64);
		for atom in candidate.rho.iter() {
			match atom {
				LookaheadAtom::EndOfInput => hash = mix(hash, 0),
				LookaheadAtom::Terminal(terminal) => {
					hash = mix(hash, 1);
					hash = mix_bytes(hash, terminal.name().as_bytes());
					hash = mix(hash, 0xff);
				}
			}
		}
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
	}
}

fn expected_terminals(pilot: &Elr1Pilot, state: usize) -> Vec<String> {
	pilot.dispatch.expected_terminals(state)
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

#[inline]
fn no_progress_digest(atom_digest: u64, stack: &[StackEntry]) -> u64 {
	const PRIME: u64 = 0x100000001b3;
	#[inline]
	fn mix(mut hash: u64, value: u64) -> u64 {
		for byte in value.to_le_bytes() {
			hash ^= u64::from(byte);
			hash = hash.wrapping_mul(PRIME);
		}
		hash
	}

	let mut hash = atom_digest;
	hash = mix(hash, stack.len() as u64);
	for entry in stack {
		hash = mix(hash, entry.state as u64);
		hash = mix(hash, entry.candidate_hash);
	}
	hash
}

impl NoProgressConfigurations {
	fn with_capacity(capacity: usize) -> Self {
		Self { buckets: HashMap::with_capacity_and_hasher(capacity, BuildHasherDefault::default()) }
	}

	/// Returns false only for an exact repeated `(lookahead, stack)` snapshot.
	#[inline(always)]
	fn insert(&mut self, atom: &LookaheadAtom, atom_digest: u64, stack: &[StackEntry]) -> bool {
		// This digest is deliberately only a bucket selector. The old
		// `DefaultHasher` path paid SipHash setup and virtual-looking trait work on
		// every nullable reduction, despite each stack entry already caching the
		// expensive candidate-vector digest. The lookahead spelling is immutable
		// until a shift, so its digest is computed once per token rather than on
		// every nullable reduction. Keep exact equality below so changing this
		// fast, non-cryptographic mixer cannot change cycle semantics.
		let digest = no_progress_digest(atom_digest, stack);
		let bucket = self.buckets.entry(digest).or_default();
		if bucket.iter().any(|previous| previous.atom == *atom && previous.stack.as_slice() == stack) {
			return false;
		}
		bucket.push(NoProgressConfiguration { atom: atom.clone(), stack: stack.to_vec() });
		true
	}

	fn clear(&mut self) { self.buckets.clear(); }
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
	// Move the initial batch into the worklist instead of cloning every
	// candidate and its lookahead set. `candidates` is repopulated below and
	// remains the canonical deduplication set for the whole fixed point.
	let seed_len = candidates.len();
	let mut worklist = std::mem::take(candidates);
	candidates.reserve(seed_len);
	while let Some(candidate) = worklist.pop() {
		// Reinsert the work item before expanding it. The destination set is the
		// complete fixed-point membership set, so this makes self-recursive edges
		// observe the seed immediately and avoids a second duplicate probe (and a
		// possible rho comparison) after expansion. The worklist retains its own
		// owned copy because candidate insertion may move the canonical vector.
		insert_candidate(candidates, candidate.clone());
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
	// Closure is monotone over the finite runtime-candidate set. Processing only
	// newly inserted candidates avoids repeatedly rescanning the entire set for
	// each fixed-point round.
	// Move the initial batch into the worklist instead of cloning every
	// candidate and its lookahead set. `candidates` is repopulated below and
	// remains the canonical deduplication set for the whole fixed point.
	let seed_len = candidates.len();
	let mut worklist = std::mem::take(candidates);
	candidates.reserve(seed_len);
	while let Some(candidate) = worklist.pop() {
		// Keep the work item in the fixed-point set while expanding it. This
		// prevents self-recursive closure edges from requiring a later duplicate
		// probe and keeps membership canonical throughout the walk. The worklist
		// retains its own copy because insertion may move the canonical vector.
		insert_candidate(candidates, candidate.clone());
		let candidate_node = candidate.node;
		profile_inc!(closure_visits, 1);
		for step in pilot.closure_flow.steps(state, candidate_node) {
			let (ini, nullable) = pilot.closure_flow.fact(step.fact_id);
			let mut seed_rho = ini.clone();
			if nullable {
				seed_rho.absorb(&candidate.rho);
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
		pilot.states.get(pilot.start_state).map_or(1, |state| state.candidates.len()).max(1),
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
		pilot.states.get(state).map_or(0, |entry| entry.candidates.len()).saturating_sub(set.len()),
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
		pilot.states.get(state).map_or(0, |entry| entry.candidates.len()).saturating_sub(set.len()),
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
) -> Result<Vec<RuntimeCandidate>, ParseError> {
	let Some(symbol_id) = flow.symbol_id(symbol) else {
		return Err(internal_error(state, format!("no active candidate shifts on {}", symbol.name())));
	};
	let mut out = Vec::with_capacity(candidates.len());
	for candidate in candidates {
		profile_inc!(candidate_filter_checks, 1);
		for &target in flow.steps_by_id(state, symbol_id, candidate.node) {
			profile_inc!(candidate_matches, 1);
			out.push(RuntimeCandidate {
				node: target,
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

/// Runs the canonical ELR(1) driver over `tokens`.
///
/// Accepts only a [`ConflictFreeElr1Pilot`] whose construction established
/// deterministic ELR(1), so a conflicted grammar cannot be executed.
pub fn recognize_elr1(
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
	recognize_elr1_inner_mode::<true>(pilot, grammar, tokens, observer)
}

#[cfg(feature = "backend-bench")]
pub(crate) fn recognize_elr1_interpreted(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
) -> Result<(), ParseError> {
	let mut observer = None;
	recognize_elr1_inner_mode::<false>(pilot, grammar, tokens, &mut observer)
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
	let result = recognize_elr1_inner_mode::<false>(pilot, grammar, tokens, &mut observer);
	if let Err(error) = &result {
		if let Some(observer) = observer {
			observer.on_event(ParseEvent::Failed { error });
		}
	}
	result
}

/// Const-specialize the compiled and oracle modes so the steady-state loop
/// contains no per-iteration mode branches. The two modes intentionally retain
/// separate lookup machinery and are instantiated independently at call sites.
fn recognize_elr1_inner_mode<const COMPILED: bool>(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	observer: &mut Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	let pilot = &pilot.inner;
	if !grammar.matches_snapshot(&pilot.grammar_snapshot) {
		return Err(internal_error(
			pilot.start_state,
			"ELR(1) pilot and grammar snapshot do not match",
		));
	}
	let ini = &pilot.initial_terminals;
	let candidates = initial_candidates(grammar, pilot, ini, COMPILED)?;
	let mut stack = vec![StackEntry::new(pilot.start_state, candidates.into())];

	// Keep only configurations since the last token read. This is an exact
	// deterministic-cycle guard rather than a fuel limit: arbitrarily large
	// valid inputs remain valid, while a nullable reduction loop terminates with
	// the cycle error at the first repeated configuration.
	// Most nullable paths revisit only a handful of configurations. Reserve a
	// small table up front so the guard itself does not trigger a rehash during
	// the reduction-heavy prefix of a parse; this remains bounded by the exact
	// configuration set rather than by an action/fuel limit.
	let mut no_progress_configurations = NoProgressConfigurations::with_capacity(8);
	// `TokenSource::peek` returns an owned symbol for object-safe streaming
	// sources. Cache the parser-control atom across nullable reductions so a
	// reduction-heavy lookahead does not repeatedly clone its terminal spelling.
	let mut lookahead: Option<LookaheadAtom> = None;
	let mut lookahead_digest = None;
	loop {
		profile_inc!(iterations, 1);
		let current = stack.len() - 1;
		let state = stack[current].state;
		let candidates = &stack[current].candidates;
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
						});
					}
				},
			};
			lookahead_digest = Some(no_progress_atom_digest(&atom));
			lookahead = Some(atom);
		}
		let atom = lookahead.as_ref().expect("lookahead initialized");
		// The compiled action table selects logical control. Physical candidate
		// eligibility remains below because rho/origin are runtime facts.
		let compiled_terminal_id = match atom {
			LookaheadAtom::Terminal(token) if COMPILED => pilot.dispatch.terminal_id(token.as_simple()),
			_ => None,
		};
		let logical_action = if COMPILED {
			match atom {
				LookaheadAtom::Terminal(_) => compiled_terminal_id
					.map_or(LogicalAction::Error, |id| pilot.dispatch.action_by_id(state, id)),
				LookaheadAtom::EndOfInput => {
					pilot.dispatch.action_by_id(state, pilot.dispatch.eof_column())
				}
			}
		} else {
			LogicalAction::Error
		};

		// Shift when the logical action admits the current terminal. The compiled
		// action already carries the validated target state; retain it instead of
		// re-indexing the dense terminal table after the shift.
		let compiled_shift_target = match &logical_action {
			LogicalAction::Shift(target) => Some(*target),
			_ => None,
		};
		if let LookaheadAtom::Terminal(t) = atom {
			if (COMPILED && compiled_shift_target.is_some())
				|| (!COMPILED && pilot.transition(state, t.as_simple()).is_some())
			{
				profile_inc!(shifts, 1);
				let symbol = t.as_simple();
				// The compiled path changes only edge lookup; retain the interpreted
				// path as an executable differential reference for measurements.
				let next = if COMPILED {
					shift_compiled(candidates, &pilot.candidate_flow, state, symbol)?
				} else {
					shift(grammar, candidates, state, symbol)?
				};
				let next_state = if COMPILED {
					compiled_shift_target.expect("compiled shift action carries target")
				} else {
					pilot.transition(state, symbol).expect("checked above").to
				};
				if let Some(o) = observer.as_deref_mut() {
					o.on_event(ParseEvent::TerminalRead { terminal: symbol, span: tokens.token_span() });
				}
				tokens.bump();
				lookahead = None;
				lookahead_digest = None;
				no_progress_configurations.clear();
				let next_index = stack.len();
				let next = if COMPILED {
					enter_state_compiled(grammar, pilot, ini, next_state, next_index, next)
				} else {
					enter_state(grammar, pilot, ini, next_state, next_index, next)
				};
				stack.push(StackEntry::new(next_state, next.into()));
				continue;
			}
		}

		// No terminal was shifted, so this iteration must make progress by
		// changing the nullable/reduction configuration. Detect only repeated
		// no-progress configurations; shifts clear the set below.
		if !no_progress_configurations.insert(
			atom,
			lookahead_digest.expect("lookahead digest initialized"),
			&stack,
		) {
			return Err(ParseError {
				kind: ParseErrorKind::NullableReductionCycle,
				span: None,
				state_id: state as u32,
				expected: expected_terminals(pilot, state),
			});
		}

		// Otherwise reduce. Scan the physical candidate set directly instead of
		// allocating a temporary `Vec<&RuntimeCandidate>` on every reduction.
		// Eligibility is still resolved per physical origin before logical
		// projection, preserving rho/origin semantics for convergent candidates.
		let compiled_node = match &logical_action {
			LogicalAction::Reduce(node) if COMPILED => Some(*node),
			_ => None,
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
			let end = candidates.partition_point(|candidate| candidate.node <= node);
			&candidates[start..end]
		} else {
			&candidates[..]
		};
		for candidate in eligible_candidates {
			// A compiled reduction names the exact final node, so the artifact's
			// validated action table already proves reducibility. Avoid resolving
			// every candidate through the grammar graph on this hot path. The
			// interpreted path retains the independent payload check as its oracle.
			let eligible = match compiled_node {
				// `eligible_candidates` is the exact contiguous node range above;
				// avoid repeating the key comparison for every physical origin.
				Some(_) => candidate.rho.contains(atom),
				None => {
					grammar
						.node(candidate.node)
						.expect("candidate node must resolve")
						.payload()
						.is_reducible()
						&& candidate.rho.contains(atom)
				}
			};
			if !eligible {
				continue;
			}
			matching_count += 1;
			let is_initial = if let Some(node) = matching_node {
				if node != candidate.node {
					return Err(ParseError {
						kind: ParseErrorKind::Internal("unexpected R/R at runtime".to_string()),
						span: None,
						state_id: state as u32,
						expected: Vec::new(),
					});
				}
				// All physical candidates for one logical node share its initial-node
				// status. Do not infer this from `selected`: that is always the first
				// candidate and would incorrectly classify later convergent origins.
				matching_initial.expect("matching node has initial-node classification")
			} else {
				matching_node = Some(candidate.node);
				selected = Some(candidate);
				let start = pilot.rule_start_nodes.get(&candidate.node.rule).ok_or_else(|| {
					internal_error(state, format!("missing start node for rule {:?}", candidate.node.rule))
				})?;
				let initial = *start == candidate.node.node;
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
			});
		};

		let selected_node = selected.node;
		let rule = selected_node.rule;
		profile_inc!(reductions, 1);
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

		let lhs = pilot
			.rule_symbols
			.get(&rule)
			.ok_or_else(|| internal_error(state, "missing LHS symbol for reduced rule"))?;
		let restored_state = stack[restored].state;
		let goto_target = if COMPILED {
			pilot
				.dispatch
				.nonterminal_id(lhs)
				.and_then(|id| pilot.dispatch.nonterminal_target_by_id(restored_state, id))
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
			shift_compiled(&stack[restored].candidates, &pilot.candidate_flow, restored_state, lhs)?
		} else {
			shift(grammar, &stack[restored].candidates, restored_state, lhs)?
		};

		if let Some(o) = observer.as_deref_mut() {
			o.on_event(ParseEvent::ProductionReduced { node: selected_node, arity });
		}
		stack.truncate(restored + 1);
		let next_index = stack.len();
		let next = if COMPILED {
			enter_state_compiled(grammar, pilot, ini, goto_target, next_index, next)
		} else {
			enter_state(grammar, pilot, ini, goto_target, next_index, next)
		};
		stack.push(StackEntry::new(goto_target, next.into()));
	}
}

#[cfg(test)]
mod tests {
	use super::{
		NoProgressConfiguration, RuntimeCandidate, StackEntry, recognize_elr1,
		recognize_elr1_inner_mode,
	};
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;
	use crate::pilot::elr1::lookahead::{CanonicalLookaheadSet, LookaheadAtom};
	use crate::pilot::elr1::pilot::build_elr_1;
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
		recognize_elr1(pilot, grammar, &mut src, None).map(|_| ()).map_err(|e| e.kind)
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

		for input in ["", "a", "()", "(a)", "((a))", "(())", "()()", "(()a)", ")", "(a"] {
			let mut interpreted = Scanned(tokens(input), 0);
			let mut interpreted_observer = None;
			let interpreted_result =
				recognize_elr1_inner_mode::<false>(pilot, &g, &mut interpreted, &mut interpreted_observer);

			let mut compiled = Scanned(tokens(input), 0);
			let mut compiled_observer = None;
			let compiled_result =
				recognize_elr1_inner_mode::<true>(pilot, &g, &mut compiled, &mut compiled_observer);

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
			shift_compiled(&candidates, &pilot.candidate_flow, pilot.start_state, &a).unwrap();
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
