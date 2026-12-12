//! Runtime for the conflict-free convergent ELR(0) subset.
//!
//! ## Supported candidate and conflict semantics
//!
//! A selected edge with zero mappings returns [`ParseErrorKind::UnsupportedMapping`].
//! One or more mappings are validated, every active matching origin propagates,
//! and equivalent successors are deterministically deduplicated. Distinct active
//! reducible items return [`ParseErrorKind::ReduceReduceConflict`]; an active
//! final plus an active mapped terminal edge returns [`ParseErrorKind::ShiftReduceConflict`].
//! Multiple origins of one final reduce once only when they jointly form one
//! compatible completion: they must agree on one handle extent (so a single
//! well-defined arity can be reported) and restore one compatible caller action
//! (so the continuation / LHS goto is well-defined). Either disagreement is a
//! runtime reduction ambiguity and returns
//! [`ParseErrorKind::AmbiguousReduction`] with the active origins retained as
//! conflict participants. Structural finals without active provenance do not
//! select an action.
//!
//! This driver preserves the candidate origins carried by every VMS mapping on
//! a selected transition. It supports conflict-free convergent transitions when
//! all origins of a reduction agree on the handle extent and restore the same
//! caller candidate. General ELR(1), lookahead propagation, and incompatible
//! convergent reductions remain outside this runtime; the latter return
//! [`ParseErrorKind::AmbiguousReduction`].
//! During zero-consumption closure activation, a caller origin is not extended
//! when the same state-qualified closure position already occurs in that
//! origin's caller ancestry. This bounds the no-progress candidate fixed point.
//! After a terminal shift, recursive calls use deeper runtime stack frames, so
//! the same grammar call site may occur again after input progress; the tested
//! ELR(0) subset supports that growth without a parser depth cap. This concerns
//! ephemeral runtime provenance only: canonical grammar and pilot identities
//! remain grammar-local ID-based identities unchanged during one parse. It makes
//! no claim for all recursive or ambiguous ELR grammars.
//!
//! The builder guarantees one edge per `(state, symbol)`; manually constructed
//! pilots must preserve that invariant.
//!
//! ## Runtime algorithm
//!
//! ```text
//! pilot state -> active candidate origins -> mapped shift propagation
//!             -> closure activation -> active reducible selection
//!             -> caller restoration -> nonterminal goto
//! ```
//!
//! Nullability is a rule start node that is also final, never an ε-labelled
//! transition. A nullable reduction consumes no lookahead; a non-empty
//! reduction restores the mapping-derived caller boundary. Terminal shifts
//! consume one token only after every candidate has propagated. The axiom
//! reduces only at EOF; unread input is rejected without reduction or accept
//! callbacks. A reported `ParseEvent::ProductionReduced` means the semantic
//! reduction occurred, so later corrupt LHS/goto metadata may produce
//! reduce-then-error.
//!
//! Repeated exact nullable configurations, including the selected action and
//! canonically ordered active positions, caller ancestry, and stacks, return
//! [`ParseErrorKind::NullableReductionCycle`]. A nullable rule is an initial and
//! final node, not an ε edge: its nonterminal goto can change provenance and
//! restoration stacks without consuming input. This is runtime-cycle detection,
//! not grammar-level nullable-cycle analysis; malformed no-progress growth that
//! never repeats exactly is not necessarily detected.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};
use std::hash::{Hash, Hasher};

use crate::graph::macro_state::MacroStateItem;
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::elr0::pilot_graph::{PilotEdge, PilotGraph};
use crate::pilot::types::ItemKey;
use crate::pilot::types::{
	NoTokenCause, ParseError, ParseErrorKind, ParseEvent, ParseObserver, TokenSource,
};

/// A state-qualified item slot. `is_from_base_item` selects the base or closure
/// item vector indexed by `item_index`; `state_id` prevents equal local indices
/// in different pilot states from being conflated.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
struct CandidatePosition {
	/// Pilot state owning this local item slot.
	state_id: u32,
	/// Whether `item_index` selects the kernel/base rather than closure vector.
	is_from_base_item: bool,
	/// Index local to the selected item vector.
	item_index: usize,
}

/// The suspended candidate to which a closure candidate returns.
///
/// `caller` retains nested zero-progress closure calls, but is not extended when
/// its ancestry already contains the target state-qualified closure position.
/// This makes activation a finite fixed point. Terminal progress instead adds
/// stack frames, allowing the same call site to recur at greater depth; general
/// recursive or ambiguous ELR grammars remain outside this narrow subset.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
struct CallerOrigin {
	/// Exact suspended item restored when this closure call reduces.
	item: CandidatePosition,
	/// Earlier zero-progress closure caller, if any.
	caller: Option<Box<CallerOrigin>>,
}

/// One parser-stack transition used to recover a reduction caller.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
struct StackFrame {
	/// State restored before the reduction's LHS goto.
	predecessor_state: u32,
	/// The suspended caller: a closure shift returns its closure caller; every
	/// other shift returns the candidate that performed the shift.
	predecessor: CallerOrigin,
	/// Start of this candidate's RHS handle. Base mappings reuse their caller's
	/// boundary; closure mappings open a handle at the current stack end.
	base_start_index: usize,
}

/// The parser-configuration identity of a runtime candidate: its state-qualified
/// item, restoration stack, and suspended caller ancestry.
///
/// This is the part of [`RuntimeCandidate`] that determines control equivalence.
/// It is kept in its own type so the comparison/order/hash invariants are derived
/// from one field: a future addition that belongs to runtime control is added
/// here (and automatically participates in identity), while a future evidence
/// field added to [`RuntimeCandidate`] is excluded by construction rather than by
/// hand-written comparison code.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
struct RuntimeControl {
	/// Current base or closure item selected by transition provenance.
	item: CandidatePosition,
	/// Transition history used to restore a non-empty RHS handle.
	stack: Vec<StackFrame>,
	/// Present only for a closure item: the exact suspended caller restored by
	/// that item's reduction. Base candidates always leave this absent.
	caller: Option<CallerOrigin>,
}

/// One viable control candidate together with the exact mapping histories that reached it.
///
/// Only [`RuntimeControl`] participates in candidate control identity; the
/// `mappings` are evidence attached to a control-equivalent candidate and never
/// enter equality, ordering, or hashing. Control-equivalent candidates may
/// aggregate multiple mapping histories.
#[derive(Clone, Debug)]
struct RuntimeCandidate {
	/// Parser-control identity of this candidate.
	control: RuntimeControl,
	/// Exact mapping histories that reached this candidate (evidence, not control).
	mappings: BTreeSet<Vec<(usize, usize)>>,
}

impl PartialEq for RuntimeCandidate {
	fn eq(&self, other: &Self) -> bool { self.control == other.control }
}
impl Eq for RuntimeCandidate {}
impl PartialOrd for RuntimeCandidate {
	fn partial_cmp(&self, other: &Self) -> Option<Ordering> { Some(self.cmp(other)) }
}
impl Ord for RuntimeCandidate {
	fn cmp(&self, other: &Self) -> Ordering { self.control.cmp(&other.control) }
}
impl Hash for RuntimeCandidate {
	fn hash<H: Hasher>(&self, state: &mut H) { self.control.hash(state); }
}

fn merge_candidate(candidates: &mut BTreeSet<RuntimeCandidate>, candidate: RuntimeCandidate) {
	if let Some(mut existing) = candidates.take(&candidate) {
		existing.mappings.extend(candidate.mappings);
		candidates.insert(existing);
	} else {
		candidates.insert(candidate);
	}
}

fn merge_restored(
	restored: &mut Vec<(u32, RuntimeCandidate)>,
	state: u32,
	candidate: RuntimeCandidate,
) {
	if let Some((_, existing)) = restored
		.iter_mut()
		.find(|(existing_state, existing)| *existing_state == state && *existing == candidate)
	{
		existing.mappings.extend(candidate.mappings);
	} else {
		restored.push((state, candidate));
	}
}

fn extend_histories(
	histories: &BTreeSet<Vec<(usize, usize)>>,
	mapping: (usize, usize),
) -> BTreeSet<Vec<(usize, usize)>> {
	histories.iter().map(|history| history.iter().copied().chain([mapping]).collect()).collect()
}

/// An item that actively participated in a runtime conflict.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ActiveConflictItem {
	pub state: u32,
	pub is_from_base_item: bool,
	pub item_index: usize,
	pub key: ItemKey,
}

/// Active runtime conflict evidence exposed to observers and source-level projection.
#[derive(Clone, Debug, Default)]
pub struct RuntimeConflict {
	pub participants: Vec<RuntimeConflictParticipant>,
}

/// Runtime mapping histories retained for one active conflict participant.
///
/// Each `(edge_index, mapping_index)` identifies an edge in the supplied [`PilotGraph`] and one
/// mapping within that edge. The coordinates are local to this pilot/runtime snapshot, are not
/// source identities, and are not persistent or cross-rebuild identifiers. Histories remain
/// qualified by this participant and are never combined with another participant's histories.
#[derive(Clone, Debug)]
pub struct RuntimeConflictParticipant {
	pub item: ActiveConflictItem,
	pub histories: BTreeSet<Vec<(usize, usize)>>,
}

/// A read-only, state-qualified position in a pilot item collection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct RuntimeItemPosition {
	pub state_id: u32,
	pub is_from_base_item: bool,
	pub item_index: usize,
}

/// The semantic lifecycle point represented by a [`RuntimeEvent`].
///
/// Events are synchronous and occur before the runtime continues. `ClosureCompleted`
/// is emitted after closure reaches its fixed point for a successfully propagated terminal
/// shift or nonterminal reduction goto. The initial startup closure has no
/// `ClosureCompleted` event. `TokenConsumed` follows the derivation-level
/// `ParseEvent::TerminalRead` for that shifted terminal; and `ReductionCommitted` follows the
/// derivation-level `ParseEvent::ProductionReduced`, so a later LHS/goto failure
/// can still make the overall parse fail after the semantic reduction was reported.
///
/// `ShiftSelected` names the source state and symbol before mapping. Mapping and
/// closure completion are separate because only the latter includes the closure
/// fixed point. Restoration events identify the selected action and exact matching
/// or restored candidates. `ReductionGotoCompleted` names both states after the
/// mapped nonterminal goto. `ConflictCreated` contains only active conflict
/// participants. The runtime `Accepted` event follows the derivation-level
/// `ParseEvent::Accepted`, and the runtime `Failed` event precedes the
/// derivation-level `ParseEvent::Failed`. No event consumes a token except the
/// already-completed `TokenConsumed` boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeEventKind {
	ShiftSelected,
	MappingPropagationCompleted,
	ClosureCompleted,
	TokenConsumed,
	ReductionSelected,
	CallerRestorationStarted,
	CallerRestorationCompleted,
	ReductionCommitted,
	ReductionGotoCompleted,
	ConflictCreated,
	Accepted,
	Failed,
}

/// Synchronous observation hook for semantic ELR runtime transitions.
///
/// Callbacks execute during recognition. Events borrow immutable runtime views and cannot be
/// retained directly; call [`RuntimeEvent::snapshot`] when owned deterministic data is needed.
/// Callback panics propagate as ordinary Rust panics. No reentrancy guarantee is provided.
/// With no runtime observer, the runtime does not construct [`RuntimeEventSnapshot`] values
/// solely for observation.
pub trait RuntimeObserver {
	fn on_event(&mut self, event: RuntimeEvent<'_>);
}

/// Immutable view of candidates active at one runtime lifecycle point.
pub struct RuntimeCandidates<'a>(&'a [RuntimeCandidate]);

impl<'a> RuntimeCandidates<'a> {
	pub fn iter(&self) -> impl ExactSizeIterator<Item = RuntimeCandidateView<'a>> + '_ {
		self.0.iter().map(RuntimeCandidateView)
	}
}

/// Immutable view of one control candidate.
pub struct RuntimeCandidateView<'a>(&'a RuntimeCandidate);

impl RuntimeCandidateView<'_> {
	pub fn control(&self) -> RuntimeControlSnapshot { snapshot_control(self.0) }

	/// Returns histories qualified by this candidate; histories from different candidates are
	/// never combined. Each `(edge_index, mapping_index)` identifies an edge in the supplied
	/// [`PilotGraph`] and one mapping within that edge. These coordinates are local to this
	/// pilot/runtime snapshot, are not source identities, and are not persistent or
	/// cross-rebuild identifiers.
	pub fn histories(
		&self,
	) -> impl ExactSizeIterator<Item = impl Iterator<Item = (usize, usize)> + '_> + '_ {
		self.0.mappings.iter().map(|history| history.iter().copied())
	}
}

/// A borrowed runtime lifecycle event.
///
/// The variants form the current public lifecycle-observation API. State IDs, item positions,
/// edge indices, and mapping indices are local to the supplied pilot/runtime snapshot; no
/// persistent or cross-rebuilt-pilot identity is promised. Implementation candidates and mutable
/// stacks stay private behind immutable views.
pub enum RuntimeEvent<'a> {
	ShiftSelected {
		state_id: u32,
		symbol: &'a SimpleSymbol,
		candidates: RuntimeCandidates<'a>,
	},
	MappingPropagationCompleted {
		source_state: u32,
		destination_state: u32,
		symbol: &'a SimpleSymbol,
		candidates: RuntimeCandidates<'a>,
	},
	ClosureCompleted {
		state_id: u32,
		candidates: RuntimeCandidates<'a>,
	},
	TokenConsumed {
		state_id: u32,
		symbol: &'a SimpleSymbol,
	},
	ReductionSelected {
		state_id: u32,
		action: ItemKey,
		candidates: RuntimeCandidates<'a>,
	},
	CallerRestorationStarted {
		state_id: u32,
		action: ItemKey,
		candidates: RuntimeCandidates<'a>,
	},
	CallerRestorationCompleted {
		state_id: u32,
		action: ItemKey,
		candidates: RuntimeCandidates<'a>,
	},
	/// A selected reduction committed after the derivation-level
	/// `ParseEvent::ProductionReduced`. For an axiom reduction,
	/// `state_id` is the state in which the reduction was selected and committed. For a non-axiom
	/// reduction, it is the restored caller state in which the reduction was committed before the
	/// LHS goto.
	ReductionCommitted {
		state_id: u32,
		action: ItemKey,
	},
	ReductionGotoCompleted {
		source_state: u32,
		destination_state: u32,
		action: ItemKey,
		candidates: RuntimeCandidates<'a>,
	},
	ConflictCreated {
		state_id: u32,
		conflict: &'a RuntimeConflict,
	},
	Accepted {
		state_id: u32,
		action: ItemKey,
	},
	Failed {
		error: &'a ParseError,
	},
}

impl RuntimeEvent<'_> {
	pub fn kind(&self) -> RuntimeEventKind {
		match self {
			Self::ShiftSelected { .. } => RuntimeEventKind::ShiftSelected,
			Self::MappingPropagationCompleted { .. } => RuntimeEventKind::MappingPropagationCompleted,
			Self::ClosureCompleted { .. } => RuntimeEventKind::ClosureCompleted,
			Self::TokenConsumed { .. } => RuntimeEventKind::TokenConsumed,
			Self::ReductionSelected { .. } => RuntimeEventKind::ReductionSelected,
			Self::CallerRestorationStarted { .. } => RuntimeEventKind::CallerRestorationStarted,
			Self::CallerRestorationCompleted { .. } => RuntimeEventKind::CallerRestorationCompleted,
			Self::ReductionCommitted { .. } => RuntimeEventKind::ReductionCommitted,
			Self::ReductionGotoCompleted { .. } => RuntimeEventKind::ReductionGotoCompleted,
			Self::ConflictCreated { .. } => RuntimeEventKind::ConflictCreated,
			Self::Accepted { .. } => RuntimeEventKind::Accepted,
			Self::Failed { .. } => RuntimeEventKind::Failed,
		}
	}

	/// Converts this borrowed event into deterministic owned data for storage.
	pub fn snapshot(&self) -> RuntimeEventSnapshot {
		let snapshot_candidates = |candidates: &RuntimeCandidates<'_>| {
			candidates
				.iter()
				.map(|candidate| RuntimeCandidateSnapshot {
					control: candidate.control(),
					histories: candidate.histories().map(|history| history.collect()).collect(),
				})
				.collect()
		};
		match self {
			Self::ShiftSelected { state_id, symbol, candidates } => RuntimeEventSnapshot {
				phase: self.kind(),
				state_id: *state_id,
				related_state_id: None,
				symbol: Some((*symbol).clone()),
				action: None,
				candidates: snapshot_candidates(candidates),
				conflict: None,
				error: None,
			},
			Self::MappingPropagationCompleted { source_state, destination_state, symbol, candidates } => {
				RuntimeEventSnapshot {
					phase: self.kind(),
					state_id: *source_state,
					related_state_id: Some(*destination_state),
					symbol: Some((*symbol).clone()),
					action: None,
					candidates: snapshot_candidates(candidates),
					conflict: None,
					error: None,
				}
			}
			Self::ClosureCompleted { state_id, candidates } => RuntimeEventSnapshot {
				phase: self.kind(),
				state_id: *state_id,
				related_state_id: None,
				symbol: None,
				action: None,
				candidates: snapshot_candidates(candidates),
				conflict: None,
				error: None,
			},
			Self::TokenConsumed { state_id, symbol } => RuntimeEventSnapshot {
				phase: self.kind(),
				state_id: *state_id,
				related_state_id: None,
				symbol: Some((*symbol).clone()),
				action: None,
				candidates: Vec::new(),
				conflict: None,
				error: None,
			},
			Self::ReductionSelected { state_id, action, candidates }
			| Self::CallerRestorationStarted { state_id, action, candidates }
			| Self::CallerRestorationCompleted { state_id, action, candidates } => RuntimeEventSnapshot {
				phase: self.kind(),
				state_id: *state_id,
				related_state_id: None,
				symbol: None,
				action: Some(*action),
				candidates: snapshot_candidates(candidates),
				conflict: None,
				error: None,
			},
			Self::ReductionCommitted { state_id, action } | Self::Accepted { state_id, action } => {
				RuntimeEventSnapshot {
					phase: self.kind(),
					state_id: *state_id,
					related_state_id: None,
					symbol: None,
					action: Some(*action),
					candidates: Vec::new(),
					conflict: None,
					error: None,
				}
			}
			Self::ReductionGotoCompleted { source_state, destination_state, action, candidates } => {
				RuntimeEventSnapshot {
					phase: self.kind(),
					state_id: *source_state,
					related_state_id: Some(*destination_state),
					symbol: None,
					action: Some(*action),
					candidates: snapshot_candidates(candidates),
					conflict: None,
					error: None,
				}
			}
			Self::ConflictCreated { state_id, conflict } => RuntimeEventSnapshot {
				phase: self.kind(),
				state_id: *state_id,
				related_state_id: None,
				symbol: None,
				action: None,
				candidates: Vec::new(),
				conflict: Some(snapshot_conflict(conflict)),
				error: None,
			},
			Self::Failed { error } => RuntimeEventSnapshot {
				phase: self.kind(),
				state_id: error.state_id,
				related_state_id: None,
				symbol: None,
				action: None,
				candidates: Vec::new(),
				conflict: None,
				error: Some((*error).clone()),
			},
		}
	}
}

/// Owned runtime data defining candidate control identity, safe to retain after an observer
/// callback returns. Mapping histories are deliberately excluded from control identity and remain
/// attached separately to candidate snapshots.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct RuntimeControlSnapshot {
	pub item: RuntimeItemPosition,
	pub stack: Vec<RuntimeStackFrameSnapshot>,
	pub caller: Option<RuntimeCallerSnapshot>,
}

/// Owned suspended zero-progress caller ancestry for a runtime candidate.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct RuntimeCallerSnapshot {
	pub item: RuntimeItemPosition,
	pub caller: Option<Box<RuntimeCallerSnapshot>>,
}

/// Owned stack frame whose predecessor and mapping-derived RHS boundary participate in candidate
/// control identity.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct RuntimeStackFrameSnapshot {
	pub predecessor_state: u32,
	pub predecessor: RuntimeCallerSnapshot,
	pub base_start_index: usize,
}

/// Owned mapping histories for one runtime candidate.
///
/// Control identity and mapping histories remain separate: control-equivalent candidates may
/// aggregate multiple exact histories without making those histories part of control equality.
///
/// Each `(edge_index, mapping_index)` identifies an edge in the supplied [`PilotGraph`] and one
/// mapping within that edge. The coordinates are local to this pilot/runtime snapshot, are not
/// source identities, and are not persistent or cross-rebuild identifiers. Histories remain
/// qualified by this candidate and are never combined with another candidate's histories.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeCandidateSnapshot {
	pub control: RuntimeControlSnapshot,
	pub histories: Vec<Vec<(usize, usize)>>,
}

/// Owned mapping histories for one runtime conflict participant.
///
/// Each `(edge_index, mapping_index)` identifies an edge in the supplied [`PilotGraph`] and one
/// mapping within that edge. The coordinates are local to this pilot/runtime snapshot, are not
/// source identities, and are not persistent or cross-rebuild identifiers. Histories remain
/// qualified by this participant and are never combined with another participant's histories.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeConflictParticipantSnapshot {
	pub item: ActiveConflictItem,
	pub histories: Vec<Vec<(usize, usize)>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeConflictSnapshot {
	pub participants: Vec<RuntimeConflictParticipantSnapshot>,
}

/// Owned deterministic representation of one [`RuntimeEvent`].
#[derive(Clone, Debug)]
pub struct RuntimeEventSnapshot {
	pub phase: RuntimeEventKind,
	/// The event's primary state. For `ReductionCommitted`, this is the selected reduction state
	/// for an axiom reduction and the restored caller state for a non-axiom reduction.
	pub state_id: u32,
	pub related_state_id: Option<u32>,
	pub symbol: Option<SimpleSymbol>,
	pub action: Option<ItemKey>,
	pub candidates: Vec<RuntimeCandidateSnapshot>,
	pub conflict: Option<RuntimeConflictSnapshot>,
	pub error: Option<ParseError>,
}

/// A deterministic event collector. It is only a [`RuntimeObserver`] consumer;
/// the parser core has no knowledge of its storage.
#[derive(Clone, Debug, Default)]
pub struct RuntimeTrace {
	pub snapshots: Vec<RuntimeEventSnapshot>,
}

impl RuntimeObserver for RuntimeTrace {
	fn on_event(&mut self, event: RuntimeEvent<'_>) { self.snapshots.push(event.snapshot()); }
}

fn snapshot_position(position: CandidatePosition) -> RuntimeItemPosition {
	RuntimeItemPosition {
		state_id: position.state_id,
		is_from_base_item: position.is_from_base_item,
		item_index: position.item_index,
	}
}

fn snapshot_caller(origin: &CallerOrigin) -> RuntimeCallerSnapshot {
	RuntimeCallerSnapshot {
		item: snapshot_position(origin.item),
		caller: origin.caller.as_deref().map(snapshot_caller).map(Box::new),
	}
}

fn snapshot_control(candidate: &RuntimeCandidate) -> RuntimeControlSnapshot {
	RuntimeControlSnapshot {
		item: snapshot_position(candidate.control.item),
		stack: candidate
			.control
			.stack
			.iter()
			.map(|frame| RuntimeStackFrameSnapshot {
				predecessor_state: frame.predecessor_state,
				predecessor: snapshot_caller(&frame.predecessor),
				base_start_index: frame.base_start_index,
			})
			.collect(),
		caller: candidate.control.caller.as_ref().map(snapshot_caller),
	}
}

fn snapshot_conflict(conflict: &RuntimeConflict) -> RuntimeConflictSnapshot {
	RuntimeConflictSnapshot {
		participants: conflict
			.participants
			.iter()
			.map(|participant| RuntimeConflictParticipantSnapshot {
				item: participant.item,
				histories: participant.histories.iter().cloned().collect(),
			})
			.collect(),
	}
}

fn emit_runtime_event(observer: &mut Option<&mut dyn RuntimeObserver>, event: RuntimeEvent<'_>) {
	if let Some(observer) = observer.as_deref_mut() {
		observer.on_event(event);
	}
}

/// Complete no-lookahead configuration recorded before a nullable reduction.
///
/// Its following nonterminal goto can change caller provenance and restoration
/// stacks without consuming input, so state and selected item are insufficient.
/// Repetition means the same no-progress action would recur.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct NullableConfiguration {
	/// Pilot state in which the nullable action is selected.
	state: u32,
	/// Ordered active provenance, including item positions, callers, and stacks;
	/// this prevents distinct nullable configurations from being conflated.
	candidates: Vec<RuntimeCandidate>,
	/// Reducible item selecting this nullable action.
	item: ItemKey,
}

fn report_error(
	observer: &mut Option<&mut dyn ParseObserver>,
	runtime_observer: &mut Option<&mut dyn RuntimeObserver>,
	error: &ParseError,
) {
	emit_runtime_event(runtime_observer, RuntimeEvent::Failed { error });
	if let Some(observer) = observer.as_deref_mut() {
		observer.on_event(ParseEvent::Failed { error });
	}
}

fn internal_error(state_id: u32, message: impl Into<String>) -> ParseError {
	ParseError {
		kind: ParseErrorKind::Internal(message.into()),
		span: None,
		state_id,
		expected: Vec::new(),
		expected_atoms: Vec::new(),
	}
}

fn unsupported_mapping_error(state_id: u32) -> ParseError {
	ParseError {
		kind: ParseErrorKind::UnsupportedMapping,
		span: None,
		state_id,
		expected: Vec::new(),
		expected_atoms: Vec::new(),
	}
}

/// Resolves a state-qualified runtime position to its physical pilot item.
///
/// Returns `None` for another state or an out-of-range base/closure slot.
fn candidate_item(
	pilot: &PilotGraph,
	state: u32,
	position: CandidatePosition,
) -> Option<&MacroStateItem> {
	if position.state_id != state {
		return None;
	}
	let items = if position.is_from_base_item {
		&pilot.states[state as usize].base_items.items
	} else {
		&pilot.states[state as usize].closure_items.items
	};
	items.get(position.item_index)
}

/// Projects a valid physical pilot position to canonical graph-node identity.
fn candidate_item_key(
	pilot: &PilotGraph,
	state: u32,
	position: CandidatePosition,
) -> Option<ItemKey> {
	candidate_item(pilot, state, position).map(|item| item.key)
}

/// Captures a candidate's state-qualified item and zero-token-progress caller
/// ancestry as a suspended restoration origin.
///
/// Its transition stack is deliberately not copied: it remains on the runtime
/// candidate and is restored or truncated separately.
///
/// ```text
/// RuntimeCandidate { item, caller, stack } --capture--> CallerOrigin { item, caller }
/// stack remains on RuntimeCandidate
/// ```
fn origin_from_candidate(candidate: &RuntimeCandidate) -> CallerOrigin {
	CallerOrigin {
		item: candidate.control.item,
		caller: candidate.control.caller.clone().map(Box::new),
	}
}

/// Reconstructs a candidate from a suspended origin and restored handle stack.
/// The origin item becomes active and its parent caller becomes the closure caller.
fn candidate_from_origin(
	origin: &CallerOrigin,
	stack: Vec<StackFrame>,
	mappings: BTreeSet<Vec<(usize, usize)>>,
) -> RuntimeCandidate {
	RuntimeCandidate {
		control: RuntimeControl { item: origin.item, stack, caller: origin.caller.as_deref().cloned() },
		mappings,
	}
}

/// Checks zero-progress caller ancestry for a state-qualified closure position.
/// This bounds closure activation, not recursive stack growth after terminal input.
fn origin_contains(origin: &CallerOrigin, position: CandidatePosition) -> bool {
	origin.item == position
		|| origin.caller.as_deref().is_some_and(|caller| origin_contains(caller, position))
}

/// Expands nonterminal closure calls for active candidates in one pilot state.
///
/// Each candidate/edge pair resolves the called rule and canonical start before
/// testing its VMS source mapping, so missing or ambiguous metadata fails
/// deterministically. A matching call adds that state-qualified start closure
/// item and captures its candidate as suspended origin, so a later closure
/// reduction restores that caller rather than the closure start item.
///
/// ```text
/// active candidate + nonterminal edge -> resolve rule/start -> require mapping
///                                      -> closure start + suspended caller
/// ```
///
/// The ordered set gives a deterministic fixed point. Caller ancestry never
/// extends a repeated state-qualified position, bounding zero-token-progress
/// activation; this function consumes no token or terminal-progress stack frame.
fn activate_closure_candidates(
	pilot: &PilotGraph,
	state: u32,
	candidates: &mut BTreeSet<RuntimeCandidate>,
) -> Result<(), ParseError> {
	loop {
		let snapshot: Vec<_> = candidates.iter().cloned().collect();
		let mut additions = BTreeSet::new();
		for candidate in snapshot {
			for (edge_index, edge) in pilot
				.edges
				.iter()
				.enumerate()
				.filter(|(_, edge)| edge.from == state as usize && !edge.payload.symbol.is_terminal())
			{
				let mut called_rules = pilot
					.rule_symbols
					.iter()
					.filter_map(|(rule, symbol)| (*symbol == edge.payload.symbol).then_some(*rule));
				let rule = called_rules.next().ok_or_else(|| {
					internal_error(
						state,
						format!("missing rule symbol metadata for {}", edge.payload.symbol.name()),
					)
				})?;
				if called_rules.next().is_some() {
					return Err(internal_error(
						state,
						format!("multiple rules use nonterminal symbol {}", edge.payload.symbol.name()),
					));
				}
				let start = *pilot.rule_start_nodes.get(&rule).ok_or_else(|| {
					internal_error(state, format!("missing start node for called rule {rule:?}"))
				})?;
				if !edge.payload.vms_surjunctive_mappings.iter().any(|mapping| {
					CandidatePosition {
						state_id: state,
						is_from_base_item: mapping.is_from_base_item,
						item_index: mapping.source_candidate_item_number,
					} == candidate.control.item
				}) {
					continue;
				}
				for (item_index, item) in
					pilot.states[state as usize].closure_items.items.iter().enumerate()
				{
					if item.key.rule == rule && item.key.node == start {
						let target =
							CandidatePosition { state_id: state, is_from_base_item: false, item_index };
						let origin = origin_from_candidate(&candidate);
						// A closure activation may not revisit a position already in its
						// caller chain. Thus every retained chain is a simple path through
						// the finite state-local closure item set.
						if !origin_contains(&origin, target) {
							for (mapping_index, _) in
								edge.payload.vms_surjunctive_mappings.iter().enumerate().filter(|(_, mapping)| {
									mapping.is_from_base_item == candidate.control.item.is_from_base_item
										&& mapping.source_candidate_item_number == candidate.control.item.item_index
								}) {
								merge_candidate(
									&mut additions,
									RuntimeCandidate {
										control: RuntimeControl {
											item: target,
											stack: candidate.control.stack.clone(),
											caller: Some(origin.clone()),
										},
										mappings: extend_histories(&candidate.mappings, (edge_index, mapping_index)),
									},
								);
							}
						}
					}
				}
			}
		}
		let before = candidates.clone();
		for addition in additions {
			merge_candidate(candidates, addition);
		}
		if candidates.iter().all(|candidate| {
			before.get(candidate).is_some_and(|prior| prior.mappings == candidate.mappings)
		}) {
			return Ok(());
		}
	}
}

/// Validates axiom/start metadata, selects every matching root closure candidate,
/// then expands the initial zero-token-progress closure fixed point.
///
/// Errors distinguish missing axiom/start metadata, no matching root, and
/// metadata corruption encountered during closure expansion.
fn initial_candidates(pilot: &PilotGraph, state: u32) -> Result<Vec<RuntimeCandidate>, ParseError> {
	let axiom = pilot.axiom_rule.ok_or_else(|| internal_error(state, "pilot has no axiom rule"))?;
	let start = *pilot
		.rule_start_nodes
		.get(&axiom)
		.ok_or_else(|| internal_error(state, "pilot axiom has no start node"))?;
	let mut candidates = BTreeSet::new();
	for (item_index, item) in pilot.states[state as usize].closure_items.items.iter().enumerate() {
		if item.key.rule == axiom && item.key.node == start {
			candidates.insert(RuntimeCandidate {
				control: RuntimeControl {
					item: CandidatePosition { state_id: state, is_from_base_item: false, item_index },
					stack: Vec::new(),
					caller: None,
				},
				mappings: BTreeSet::from([Vec::new()]),
			});
		}
	}
	if candidates.is_empty() {
		return Err(internal_error(state, "pilot root has no initial candidate"));
	}
	activate_closure_candidates(pilot, state, &mut candidates)?;
	Ok(candidates.into_iter().collect())
}

/// Follows one pilot edge, validating every mapping and propagating each active
/// candidate whose state-local source position matches a mapping. Mapping indices
/// are validated before propagation. Base mappings inherit the RHS boundary and
/// closure mappings open one at current stack length; equivalent successors are
/// deterministically deduplicated. State moves to the edge target before target
/// closure activation, while candidates replace only after activation succeeds.
/// This helper never consumes input. For terminal edges, `recognize_elr0` bumps
/// only after `Ok`; an LHS/nonterminal goto never bumps a token.
///
/// ```text
/// active source candidate -> matching VMS mapping -> successor + frame
///                                                  -> closure activation
/// ```
///
/// Zero mappings return [`ParseErrorKind::UnsupportedMapping`]. Invalid mapping
/// indices or a selected edge with no active source candidate matching its
/// mappings return an internal corruption error.
fn shift(
	pilot: &PilotGraph,
	candidates: &mut Vec<RuntimeCandidate>,
	state: &mut u32,
	symbol: &SimpleSymbol,
	runtime_observer: &mut Option<&mut dyn RuntimeObserver>,
	goto_action: Option<ItemKey>,
) -> Result<(), ParseError> {
	emit_runtime_event(
		runtime_observer,
		RuntimeEvent::ShiftSelected {
			state_id: *state,
			symbol,
			candidates: RuntimeCandidates(candidates),
		},
	);
	let (edge_index, edge) = pilot
		.edges
		.iter()
		.enumerate()
		.find(|(_, edge)| edge.from == *state as usize && edge.payload.symbol == *symbol)
		.ok_or_else(|| {
			internal_error(*state, format!("missing pilot transition for {}", symbol.name()))
		})?;
	if edge.payload.vms_surjunctive_mappings.is_empty() {
		return Err(unsupported_mapping_error(*state));
	}
	for mapping in &edge.payload.vms_surjunctive_mappings {
		let source_items = if mapping.is_from_base_item {
			&pilot.states[*state as usize].base_items.items
		} else {
			&pilot.states[*state as usize].closure_items.items
		};
		if source_items.get(mapping.source_candidate_item_number).is_none()
			|| pilot.states[edge.to].base_items.items.get(mapping.target_candidate_item_id).is_none()
		{
			return Err(internal_error(*state, "pilot transition has an invalid candidate mapping"));
		}
	}

	let mut propagated = BTreeSet::new();
	for (mapping_index, mapping) in edge.payload.vms_surjunctive_mappings.iter().enumerate() {
		let source = CandidatePosition {
			state_id: *state,
			is_from_base_item: mapping.is_from_base_item,
			item_index: mapping.source_candidate_item_number,
		};
		for candidate in candidates.iter().filter(|candidate| candidate.control.item == source) {
			let base_start_index =
				if mapping.is_from_base_item {
					candidate.control.stack.last().map(|frame| frame.base_start_index).ok_or_else(|| {
						internal_error(*state, "base-item transition has no caller stack frame")
					})?
				} else {
					candidate.control.stack.len()
				};
			let mut stack = candidate.control.stack.clone();
			stack.push(StackFrame {
				predecessor_state: *state,
				predecessor: candidate
					.control
					.caller
					.clone()
					.unwrap_or_else(|| origin_from_candidate(candidate)),
				base_start_index,
			});
			merge_candidate(
				&mut propagated,
				RuntimeCandidate {
					control: RuntimeControl {
						item: CandidatePosition {
							state_id: edge.to as u32,
							is_from_base_item: true,
							item_index: mapping.target_candidate_item_id,
						},
						stack,
						caller: None,
					},
					mappings: extend_histories(&candidate.mappings, (edge_index, mapping_index)),
				},
			);
		}
	}
	if propagated.is_empty() {
		return Err(internal_error(
			*state,
			"pilot transition has no active candidate matching its mappings",
		));
	}
	if runtime_observer.is_some() {
		let mapped = propagated.iter().cloned().collect::<Vec<_>>();
		emit_runtime_event(
			runtime_observer,
			RuntimeEvent::MappingPropagationCompleted {
				source_state: *state,
				destination_state: edge.to as u32,
				symbol,
				candidates: RuntimeCandidates(&mapped),
			},
		);
	}
	let source_state = *state;
	*state = edge.to as u32;
	activate_closure_candidates(pilot, *state, &mut propagated)?;
	*candidates = propagated.into_iter().collect();
	emit_runtime_event(
		runtime_observer,
		RuntimeEvent::ClosureCompleted { state_id: *state, candidates: RuntimeCandidates(candidates) },
	);
	if let Some(action) = goto_action {
		emit_runtime_event(
			runtime_observer,
			RuntimeEvent::ReductionGotoCompleted {
				source_state,
				destination_state: *state,
				action,
				candidates: RuntimeCandidates(candidates),
			},
		);
	}
	Ok(())
}

/// Computes the handle arity of a selected reduction from its matching origins.
///
/// An initial (nullable-rule start) reduction has no RHS handle (arity 0). A
/// non-initial reduction spans the handle frames from `base_start_index` (where
/// the current rule's handle opened) to the top of the candidate stack.
///
/// The arity of one rule completion is **not** globally fixed by the grammar:
/// a variable-length machine handle (e.g. the repetition shape `E = T*`) lets
/// the same rule complete with different arities on different executions. What
/// must be unique is the arity of a single selected reduction occurrence, and
/// that is exactly what the runtime reports as one
/// [`ParseEvent::ProductionReduced`]. All origins that jointly participate in
/// one deterministic reduction therefore must derive one common extent; the
/// previous `.max()` over them silently chose a representative when the origins
/// disagreed. Enforce the compatibility condition explicitly: if the matching
/// origins of one selected reduction disagree on the handle extent, they are
/// not one compatible completion, and the reduction is reported as ambiguous
/// (the same family of runtime ambiguity as incompatible restored callers).
fn handle_arity(
	state: u32,
	is_initial: bool,
	candidates: &[RuntimeCandidate],
) -> Result<usize, ParseError> {
	if is_initial {
		return Ok(0);
	}
	let mut extents = BTreeSet::new();
	for c in candidates {
		let base = c.control.stack.last().map(|f| f.base_start_index).unwrap_or(0);
		extents.insert(c.control.stack.len().saturating_sub(base));
	}
	match extents.len() {
		0 | 1 => Ok(extents.into_iter().next().unwrap_or(0)),
		_ => Err(ParseError {
			kind: ParseErrorKind::AmbiguousReduction,
			span: None,
			state_id: state,
			expected: Vec::new(),
			expected_atoms: Vec::new(),
		}),
	}
}

fn active_reducible_items(
	pilot: &PilotGraph,
	state: u32,
	candidates: &[RuntimeCandidate],
) -> Result<Vec<ItemKey>, ParseError> {
	let mut items = BTreeSet::new();
	for candidate in candidates {
		let item = candidate_item(pilot, state, candidate.control.item)
			.ok_or_else(|| internal_error(state, "active candidate has an invalid item position"))?;
		if item.reducible {
			items.insert(item.key);
		}
	}
	Ok(items.into_iter().collect())
}

/// A structural terminal edge is a runtime action only when one of its VMS
/// mapping sources names an active candidate in the current state.
fn edge_has_active_mapping_source(
	state: u32,
	edge: &PilotEdge,
	candidates: &[RuntimeCandidate],
) -> bool {
	edge.payload.vms_surjunctive_mappings.iter().any(|mapping| {
		let source = CandidatePosition {
			state_id: state,
			is_from_base_item: mapping.is_from_base_item,
			item_index: mapping.source_candidate_item_number,
		};
		candidates.iter().any(|candidate| candidate.control.item == source)
	})
}

/// Run the conflict-free convergent ELR(0) subset.
///
/// Terminal shifts consume one token only after all mapped candidates propagate
/// successfully. A non-initial final restores the VMS-derived handle boundary; an
/// initial-and-final item is a nullable reduction and consumes no lookahead.
/// The axiom reduces only at genuine end-of-input, performs no LHS goto, and is
/// not entered into nullable-cycle tracking. Unread input therefore produces
/// neither `ParseEvent::ProductionReduced` nor `ParseEvent::Accepted`.
/// `ParseEvent::ProductionReduced` means the semantic reduction occurred, so a
/// later corrupt LHS/goto can still produce that event followed by
/// `ParseEvent::Failed`. A reduction requires the active origins of its final
/// item to jointly form one compatible completion: they must agree on one
/// handle extent (so a single arity is reported) and restore the same caller
/// candidate (so the continuation / LHS goto is well-defined). Either
/// disagreement is reported as `ParseErrorKind::AmbiguousReduction`, with the
/// active origins retained as conflict participants, before
/// `ParseEvent::ProductionReduced`.
pub fn recognize_elr0(
	pilot: &PilotGraph,
	tokens: &mut dyn TokenSource,
	observer: Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	recognize_elr0_with_runtime_observer(pilot, tokens, observer, None)
}

/// Runs ELR(0) while synchronously publishing runtime mechanism events.
///
/// `ParseObserver` remains the compact derivation/semantic callback API;
/// `RuntimeObserver` exposes the richer execution/provenance lifecycle through
/// one shared runtime path. The two streams are ordered relative to each other:
/// terminal mapping and closure events precede the derivation
/// `ParseEvent::TerminalRead`; a committed mechanism reduction event follows the
/// derivation `ParseEvent::ProductionReduced`; and the mechanism `Accepted`
/// event follows the derivation `ParseEvent::Accepted`. The mechanism `Failed`
/// event is emitted immediately before the derivation `ParseEvent::Failed`.
/// Passing `None` preserves ordinary recognition without observation work.
pub fn recognize_elr0_with_runtime_observer(
	pilot: &PilotGraph,
	tokens: &mut dyn TokenSource,
	parser_observer: Option<&mut dyn ParseObserver>,
	runtime_observer: Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	let mut conflict = None;
	let mut runtime_observer = runtime_observer;
	recognize_elr0_core(pilot, tokens, parser_observer, &mut conflict, &mut runtime_observer)
}

/// Runs the generic runtime while retaining active conflict evidence for a
/// crate-private source projection. The parser's public error contract remains
/// `recognize_elr0` above.
///
/// The error pairs the parse failure with the active conflict evidence instead
/// of discarding either: the source-aware projection downstream consumes both.
/// This is a cold failure path — the tuple is only ever constructed when the
/// recognition actually fails — so the retained evidence is worth its size.
#[allow(clippy::result_large_err)]
pub(crate) fn recognize_elr0_with_conflict(
	pilot: &PilotGraph,
	tokens: &mut dyn TokenSource,
	observer: Option<&mut dyn ParseObserver>,
) -> Result<(), (ParseError, Option<RuntimeConflict>)> {
	let mut conflict = None;
	recognize_elr0_core(pilot, tokens, observer, &mut conflict, &mut None)
		.map_err(|error| (error, conflict))
}

fn recognize_elr0_core(
	pilot: &PilotGraph,
	tokens: &mut dyn TokenSource,
	mut observer: Option<&mut dyn ParseObserver>,
	conflict: &mut Option<RuntimeConflict>,
	runtime_observer: &mut Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	let mut state = pilot.start_state_id();
	let mut candidates = match initial_candidates(pilot, state) {
		Ok(candidates) => candidates,
		Err(error) => {
			report_error(&mut observer, runtime_observer, &error);
			return Err(error);
		}
	};
	let mut nullable_configurations: HashSet<NullableConfiguration> = HashSet::new();

	loop {
		// Action conflicts are selected from active runtime provenance. Two distinct
		// active final items request different reductions, so narrow ELR(0) reports
		// a semantic reduce/reduce conflict. Inactive structural finals and terminal
		// edges are filtered out; multiple origins of one final are handled separately.
		let reducible_items = match active_reducible_items(pilot, state, &candidates) {
			Ok(items) => items,
			Err(error) => {
				report_error(&mut observer, runtime_observer, &error);
				return Err(error);
			}
		};
		if reducible_items.len() > 1 {
			*conflict = Some(active_conflict(pilot, state, &candidates, &reducible_items));
			emit_runtime_event(
				runtime_observer,
				RuntimeEvent::ConflictCreated { state_id: state, conflict: conflict.as_ref().unwrap() },
			);
			let error = ParseError {
				kind: ParseErrorKind::ReduceReduceConflict,
				span: None,
				state_id: state,
				expected: Vec::new(),
				expected_atoms: Vec::new(),
			};
			report_error(&mut observer, runtime_observer, &error);
			return Err(error);
		}
		let has_active_terminal = pilot
			.terminal_edges_from(state)
			.any(|edge| edge_has_active_mapping_source(state, edge, &candidates));
		if !reducible_items.is_empty() && has_active_terminal {
			*conflict = Some(active_conflict(pilot, state, &candidates, &reducible_items));
			emit_runtime_event(
				runtime_observer,
				RuntimeEvent::ConflictCreated { state_id: state, conflict: conflict.as_ref().unwrap() },
			);
			let error = ParseError {
				kind: ParseErrorKind::ShiftReduceConflict,
				span: tokens.token_span(),
				state_id: state,
				expected: pilot.expected_terminals(state),
				expected_atoms: pilot.expected_lookahead(state),
			};
			report_error(&mut observer, runtime_observer, &error);
			return Err(error);
		}
		if let Some(reducible_item) = reducible_items.first() {
			emit_runtime_event(
				runtime_observer,
				RuntimeEvent::ReductionSelected {
					state_id: state,
					action: *reducible_item,
					candidates: RuntimeCandidates(&candidates),
				},
			);
			let rule = reducible_item.rule;
			// Candidates matching THIS selected reduction (the action actually
			// being performed), not any other active candidate/origin.
			let matching: Vec<_> = candidates
				.iter()
				.filter(|candidate| {
					candidate_item_key(pilot, state, candidate.control.item) == Some(*reducible_item)
				})
				.cloned()
				.collect();
			// Semantic invariant: whole-parse acceptance occurs only when the
			// original/root axiom activation completes with complete target input
			// (the axiom reduced at genuine end-of-input).
			//
			// The current runtime witnesses that condition through the stack/base
			// information of the candidates matching THIS selected reduction: every
			// matched candidate's handle starts at the bottom of its stack
			// (`base_start_index == 0`, no suspended outer context). That is a
			// representation criterion, not the definition; it is how this
			// implementation recognizes the root completing, and other witnesses
			// could satisfy the invariant independently.
			//
			// When the axiom rule is also used recursively (as in the calculator
			// grammar `E = NUMBER | "(" E Op E ")"`, evidenced by the nested-axiom
			// vertical test), the encompassed sub-reduction restores a caller and
			// takes the ordinary restoration/goto path below instead. This is a
			// specific covered case, not a claim about every nested activation.
			let at_root = !matching.is_empty()
				&& matching.iter().all(|candidate| {
					candidate.control.stack.last().map(|frame| frame.base_start_index).unwrap_or(0) == 0
				});
			if Some(rule) == pilot.axiom_rule {
				if at_root && tokens.peek().is_none() {
					// End of input reached while the root axiom is complete. A token
					// source that returns `None` from `peek` may have failed
					// lexically rather than reaching genuine end-of-input. Only
					// `EndOfInput` may accept; a lexical failure is never mistaken
					// for a successful end-of-parse, with or without a span.
					match tokens.no_token_cause() {
						NoTokenCause::EndOfInput => {
							// Axiom reduction: its handle is the whole remaining
							// sentential.
							let arity = match handle_arity(state, false, &matching) {
								Ok(arity) => arity,
								Err(_) => {
									return Err(report_ambiguous_reduction(
										pilot,
										state,
										&matching,
										*reducible_item,
										&mut observer,
										runtime_observer,
										conflict,
									));
								}
							};
							if let Some(observer) = observer.as_deref_mut() {
								observer.on_event(ParseEvent::ProductionReduced { node: *reducible_item, arity });
							}
							emit_runtime_event(
								runtime_observer,
								RuntimeEvent::ReductionCommitted { state_id: state, action: *reducible_item },
							);
							if let Some(observer) = observer.as_deref_mut() {
								observer.on_event(ParseEvent::Accepted);
							}
							emit_runtime_event(
								runtime_observer,
								RuntimeEvent::Accepted { state_id: state, action: *reducible_item },
							);
							return Ok(());
						}
						NoTokenCause::LexicalFailure { span } => {
							let error = ParseError {
								kind: ParseErrorKind::LexicalFailure,
								span,
								state_id: state,
								expected: Vec::new(),
								expected_atoms: Vec::new(),
							};
							report_error(&mut observer, runtime_observer, &error);
							return Err(error);
						}
					}
				}
				if at_root {
					// A top-level axiom reduction with unread input: reject.
					let error = ParseError {
						kind: ParseErrorKind::UnexpectedToken,
						span: tokens.token_span(),
						state_id: state,
						expected: Vec::new(),
						expected_atoms: Vec::new(),
					};
					report_error(&mut observer, runtime_observer, &error);
					return Err(error);
				}
				// Else: the axiom rule is reduced as a sub-constituent within a
				// call (e.g. the inner `E` of `"(" E Op E ")"`). Fall through to
				// the ordinary reduction path and do not treat it as acceptance.
			}

			let is_initial = match pilot.rule_start_nodes.get(&rule) {
				Some(start) => *start == reducible_item.node,
				None => {
					let error = internal_error(state, format!("missing start node for rule {rule:?}"));
					report_error(&mut observer, runtime_observer, &error);
					return Err(error);
				}
			};
			// Record before the semantic reduction. A later corrupt LHS/goto exits
			// immediately, so this entry cannot affect another action while keeping
			// the reduction-then-error observer contract intact.
			if is_initial
				&& !nullable_configurations.insert(NullableConfiguration {
					state,
					candidates: candidates.clone(),
					item: *reducible_item,
				}) {
				let error = ParseError {
					kind: ParseErrorKind::NullableReductionCycle,
					span: None,
					state_id: state,
					expected: Vec::new(),
					expected_atoms: Vec::new(),
				};
				report_error(&mut observer, runtime_observer, &error);
				return Err(error);
			}

			// non-empty non-axiom: final origins -> restored caller state/RHS boundary
			// -> one equivalent (state, candidate) -> ProductionReduced -> LHS goto.
			// nullable non-axiom: recorded full zero-progress configuration -> suspended
			// caller without input -> one equivalent action -> ProductionReduced -> LHS goto.
			// Distinct finals were rejected as RR; incompatible origins become ambiguity
			// before ProductionReduced. `matching` was computed above for the selected action.
			// Number of child symbols in the RHS handle being reduced (0 when the
			// reduction is of an empty/nullable handle). Arity agreement (all
			// matching origins share one handle extent) and the restored-caller
			// uniqueness check below are two distinct obligations: the former
			// fixes the reported RHS extent, the latter the continuation after
			// the reduction. Each disagreement is a runtime reduction ambiguity
			// reported through the same conflict-evidence contract, before any
			// semantic reduction callback.
			let arity = match handle_arity(state, is_initial, &matching) {
				Ok(arity) => arity,
				Err(_) => {
					return Err(report_ambiguous_reduction(
						pilot,
						state,
						&matching,
						*reducible_item,
						&mut observer,
						runtime_observer,
						conflict,
					));
				}
			};
			emit_runtime_event(
				runtime_observer,
				RuntimeEvent::CallerRestorationStarted {
					state_id: state,
					action: *reducible_item,
					candidates: RuntimeCandidates(&matching),
				},
			);
			let mut restored = Vec::new();
			for candidate in matching.iter().cloned() {
				if is_initial {
					let Some(origin) = candidate.control.caller.as_ref() else {
						let error =
							internal_error(state, "non-axiom nullable reduction has no caller candidate");
						report_error(&mut observer, runtime_observer, &error);
						return Err(error);
					};
					let mappings = candidate.mappings.clone();
					merge_restored(
						&mut restored,
						state,
						candidate_from_origin(origin, candidate.control.stack, mappings),
					);
				} else {
					let Some(last) = candidate.control.stack.last() else {
						let error = internal_error(state, "cannot reduce an empty parser stack");
						report_error(&mut observer, runtime_observer, &error);
						return Err(error);
					};
					let first_rhs = last.base_start_index;
					let Some(frame) = candidate.control.stack.get(first_rhs) else {
						let error = internal_error(state, "reduction boundary is outside the parser stack");
						report_error(&mut observer, runtime_observer, &error);
						return Err(error);
					};
					let caller_state = frame.predecessor_state;
					let predecessor = frame.predecessor.clone();
					let mappings = candidate.mappings.clone();
					let mut stack = candidate.control.stack;
					stack.truncate(first_rhs);
					merge_restored(
						&mut restored,
						caller_state,
						candidate_from_origin(&predecessor, stack, mappings),
					);
				}
			}
			if restored.len() != 1 {
				return Err(report_ambiguous_reduction(
					pilot,
					state,
					&matching,
					*reducible_item,
					&mut observer,
					runtime_observer,
					conflict,
				));
			}
			let (caller_state, caller_candidate) =
				restored.pop().ok_or_else(|| internal_error(state, "missing restored candidate"))?;
			state = caller_state;
			candidates = vec![caller_candidate];
			emit_runtime_event(
				runtime_observer,
				RuntimeEvent::CallerRestorationCompleted {
					state_id: state,
					action: *reducible_item,
					candidates: RuntimeCandidates(&candidates),
				},
			);
			if let Some(observer) = observer.as_deref_mut() {
				observer.on_event(ParseEvent::ProductionReduced { node: *reducible_item, arity });
			}
			emit_runtime_event(
				runtime_observer,
				RuntimeEvent::ReductionCommitted { state_id: state, action: *reducible_item },
			);
			let lhs = match pilot.rule_symbols.get(&rule) {
				Some(symbol) => symbol,
				None => {
					let error = internal_error(state, format!("missing LHS symbol for rule {rule:?}"));
					report_error(&mut observer, runtime_observer, &error);
					return Err(error);
				}
			};
			if let Err(error) =
				shift(pilot, &mut candidates, &mut state, lhs, runtime_observer, Some(*reducible_item))
			{
				report_error(&mut observer, runtime_observer, &error);
				return Err(error);
			}
			continue;
		}

		match tokens.peek() {
			Some(token) => {
				let token = token.as_simple();
				match shift(pilot, &mut candidates, &mut state, token, runtime_observer, None) {
					Ok(()) => {
						if let Some(observer) = observer.as_deref_mut() {
							observer
								.on_event(ParseEvent::TerminalRead { terminal: token, span: tokens.token_span() });
						}
						tokens.bump();
						emit_runtime_event(
							runtime_observer,
							RuntimeEvent::TokenConsumed { state_id: state, symbol: token },
						);
						nullable_configurations.clear();
					}
					Err(_) if pilot.transition_edge(state, token).is_none() => {
						let error = ParseError {
							kind: ParseErrorKind::UnexpectedToken,
							span: tokens.token_span(),
							state_id: state,
							expected: pilot.expected_terminals(state),
							expected_atoms: pilot.expected_lookahead(state),
						};
						report_error(&mut observer, runtime_observer, &error);
						return Err(error);
					}
					Err(error) => {
						report_error(&mut observer, runtime_observer, &error);
						return Err(error);
					}
				}
			}
			None => {
				// A `None` from `peek` is genuine end-of-input only when the source
				// says so; a lexical failure must be surfaced as a lexical error
				// rather than reported as an end-of-input (`EarlyEof`).
				match tokens.no_token_cause() {
					NoTokenCause::EndOfInput => {
						let error = ParseError {
							kind: ParseErrorKind::EarlyEof,
							span: tokens.eof_location(),
							state_id: state,
							expected: pilot.expected_terminals(state),
							expected_atoms: pilot.expected_lookahead(state),
						};
						report_error(&mut observer, runtime_observer, &error);
						return Err(error);
					}
					NoTokenCause::LexicalFailure { span } => {
						let error = ParseError {
							kind: ParseErrorKind::LexicalFailure,
							span,
							state_id: state,
							expected: Vec::new(),
							expected_atoms: Vec::new(),
						};
						report_error(&mut observer, runtime_observer, &error);
						return Err(error);
					}
				}
			}
		}
	}
}

/// Reports an ambiguous reduction: the matching origins of the selected final
/// item do not jointly form one compatible completion.
///
/// This covers two distinct compatibility conditions, both of which must hold
/// for one deterministic reduction: (1) all matching origins agree on one handle
/// extent (a single well-defined arity can be reported), and (2) they restore
/// one compatible caller action (a single continuation / LHS goto). These
/// constrain different observations and are checked separately; agreement on
/// one must not be assumed to establish agreement on the other.
///
/// Because this is a genuine runtime reduction ambiguity (the grouped pilot
/// conflict-freedom does not rule out origin-level disagreement, as the
/// incompatible-caller case already demonstrates), it is reported through the
/// same conflict-evidence contract as other conflicts: the active matching
/// candidates are retained as [`RuntimeConflict`] participants (with their
/// mapping histories) and `ConflictCreated` is emitted, so the source-aware
/// projection is not provenance-poor. The error is reported before any semantic
/// reduction callback.
fn report_ambiguous_reduction(
	pilot: &PilotGraph,
	state: u32,
	matching: &[RuntimeCandidate],
	reducible_item: ItemKey,
	observer: &mut Option<&mut dyn ParseObserver>,
	runtime_observer: &mut Option<&mut dyn RuntimeObserver>,
	conflict: &mut Option<RuntimeConflict>,
) -> ParseError {
	*conflict = Some(active_conflict(pilot, state, matching, &[reducible_item]));
	emit_runtime_event(
		runtime_observer,
		RuntimeEvent::ConflictCreated { state_id: state, conflict: conflict.as_ref().unwrap() },
	);
	let error = ParseError {
		kind: ParseErrorKind::AmbiguousReduction,
		span: None,
		state_id: state,
		expected: Vec::new(),
		expected_atoms: Vec::new(),
	};
	report_error(observer, runtime_observer, &error);
	error
}

fn active_conflict(
	pilot: &PilotGraph,
	state: u32,
	candidates: &[RuntimeCandidate],
	items: &[ItemKey],
) -> RuntimeConflict {
	let mut participants = candidates
		.iter()
		.filter_map(|candidate| {
			let key = candidate_item_key(pilot, state, candidate.control.item)?;
			items.contains(&key).then_some(RuntimeConflictParticipant {
				item: ActiveConflictItem {
					state,
					is_from_base_item: candidate.control.item.is_from_base_item,
					item_index: candidate.control.item.item_index,
					key,
				},
				histories: candidate.mappings.clone(),
			})
		})
		.collect::<Vec<_>>();
	participants.sort_by_key(|participant| participant.item);
	RuntimeConflict { participants }
}

#[cfg(test)]
mod tests {
	use super::{
		CallerOrigin, CandidatePosition, NullableConfiguration, RuntimeCandidate, RuntimeControl,
		RuntimeEventKind, RuntimeTrace, StackFrame, handle_arity, merge_candidate,
		report_ambiguous_reduction,
	};
	use crate::graph::grammar::{NodeId, RuleId};
	use crate::graph::macro_state::{MacroState, MacroStateItem};
	use crate::pilot::elr0::pilot_graph::PilotGraph;
	use crate::pilot::types::{ItemKey, ParseError, ParseErrorKind};
	use std::collections::{BTreeMap, BTreeSet};

	#[test]
	fn nullable_configuration_distinguishes_equal_local_positions_in_different_states() {
		let item = ItemKey { rule: RuleId(1), node: NodeId(2) };
		let first = NullableConfiguration {
			state: 3,
			candidates: vec![RuntimeCandidate {
				control: RuntimeControl {
					item: CandidatePosition { state_id: 3, is_from_base_item: false, item_index: 0 },
					stack: vec![StackFrame {
						predecessor_state: 4,
						predecessor: CallerOrigin {
							item: CandidatePosition { state_id: 4, is_from_base_item: true, item_index: 0 },
							caller: None,
						},
						base_start_index: 0,
					}],
					caller: None,
				},
				mappings: BTreeSet::from([Vec::new()]),
			}],
			item,
		};
		let with_a_different_state_local_origin = NullableConfiguration {
			candidates: vec![RuntimeCandidate {
				control: RuntimeControl {
					item: CandidatePosition { state_id: 4, is_from_base_item: false, item_index: 0 },
					..first.candidates[0].control.clone()
				},
				..first.candidates[0].clone()
			}],
			..first.clone()
		};

		assert_ne!(first, with_a_different_state_local_origin);
	}

	// Same state, selected item, candidate position, and caller ancestry; only
	// restoration stack differs, so later reduction restores another predecessor/
	// handle boundary.
	#[test]
	fn nullable_configuration_distinguishes_different_restoration_stacks() {
		let item = ItemKey { rule: RuleId(1), node: NodeId(2) };
		let candidate = RuntimeCandidate {
			control: RuntimeControl {
				item: CandidatePosition { state_id: 3, is_from_base_item: false, item_index: 0 },
				stack: vec![StackFrame {
					predecessor_state: 4,
					predecessor: CallerOrigin {
						item: CandidatePosition { state_id: 4, is_from_base_item: true, item_index: 0 },
						caller: None,
					},
					base_start_index: 0,
				}],
				caller: None,
			},
			mappings: BTreeSet::from([Vec::new()]),
		};
		let first = NullableConfiguration { state: 3, candidates: vec![candidate.clone()], item };
		let with_an_additional_frame = NullableConfiguration {
			candidates: vec![RuntimeCandidate {
				control: RuntimeControl {
					stack: [
						candidate.control.stack[0].clone(),
						StackFrame {
							predecessor_state: 3,
							predecessor: CallerOrigin { item: candidate.control.item, caller: None },
							base_start_index: 1,
						},
					]
					.into(),
					..candidate.control
				},
				..candidate
			}],
			..first.clone()
		};
		assert_ne!(first, with_an_additional_frame);
	}

	#[test]
	fn equivalent_control_candidates_merge_distinct_mapping_histories() {
		let control = CandidatePosition { state_id: 3, is_from_base_item: true, item_index: 1 };
		let candidate = |mapping| RuntimeCandidate {
			control: RuntimeControl { item: control, stack: Vec::new(), caller: None },
			mappings: BTreeSet::from([vec![mapping]]),
		};
		let mut candidates = BTreeSet::new();
		merge_candidate(&mut candidates, candidate((2, 0)));
		merge_candidate(&mut candidates, candidate((3, 1)));
		assert_eq!(candidates.len(), 1);
		let Some(merged) = candidates.first() else { panic!("merged candidate missing") };
		assert_eq!(merged.mappings, BTreeSet::from([vec![(2, 0)], vec![(3, 1)]]));
	}

	#[test]
	fn runtime_candidate_control_identity_excludes_mapping_evidence() {
		// The control/evidence split is structural: candidates that differ only in
		// mapping history are equal, ordered-equal, and hash-equal, while changing a
		// control field distinguishes them. This pins the invariant at the type
		// level rather than relying on hand-written comparison code.
		use std::cmp::Ordering;
		use std::hash::{Hash, Hasher};

		fn hash_of(value: &impl Hash) -> u64 {
			let mut hasher = std::collections::hash_map::DefaultHasher::new();
			value.hash(&mut hasher);
			hasher.finish()
		}

		let control = RuntimeControl {
			item: CandidatePosition { state_id: 3, is_from_base_item: true, item_index: 1 },
			stack: Vec::new(),
			caller: None,
		};
		let a = RuntimeCandidate { control: control.clone(), mappings: BTreeSet::from([vec![(1, 0)]]) };
		let b = RuntimeCandidate {
			control: control.clone(),
			mappings: BTreeSet::from([vec![(2, 1), (0, 0)]]),
		};
		assert_eq!(a, b, "mapping evidence must not participate in control equality");
		assert_eq!(a.cmp(&b), Ordering::Equal);
		assert_eq!(hash_of(&a), hash_of(&b));

		let c = RuntimeCandidate {
			control: RuntimeControl {
				item: CandidatePosition { state_id: 9, ..control.item },
				..control
			},
			mappings: a.mappings.clone(),
		};
		assert_ne!(a, c, "a differing control item must distinguish candidates");
	}

	#[test]
	fn selected_reduction_arity_derives_from_its_matching_origins() {
		// The runtime narrows active candidates to `matching` for the selected
		// reduction before deriving its handle arity. A semantically unrelated
		// active candidate with a deeper stack must not inflate the selected
		// reduction's arity.
		let origin = CallerOrigin {
			item: CandidatePosition { state_id: 0, is_from_base_item: false, item_index: 0 },
			caller: None,
		};
		let frame = |base| StackFrame {
			predecessor_state: 0,
			predecessor: origin.clone(),
			base_start_index: base,
		};
		// The selected axiom reduction: two frames whose handle starts at the
		// bottom (base 0), so arity is 2.
		let matching = RuntimeCandidate {
			control: RuntimeControl {
				item: CandidatePosition { state_id: 1, is_from_base_item: true, item_index: 0 },
				stack: vec![frame(0), frame(0)],
				caller: None,
			},
			mappings: BTreeSet::from([Vec::new()]),
		};
		// An unrelated active candidate (different item) with a deeper stack
		// that is not part of the selected reduction.
		let unrelated = RuntimeCandidate {
			control: RuntimeControl {
				item: CandidatePosition { state_id: 1, is_from_base_item: true, item_index: 3 },
				stack: vec![frame(0), frame(0), frame(0), frame(0), frame(0)],
				caller: None,
			},
			mappings: BTreeSet::from([Vec::new()]),
		};
		let matching_set = vec![matching.clone()];
		let all_candidates = vec![matching, unrelated];
		assert_eq!(handle_arity(1, false, &matching_set).unwrap(), 2);
		// Passing the unrelated candidate too makes the slice disagree (extents
		// 2 and 5), so it is reported as ambiguous rather than silently
		// over-reporting arity 5 — the runtime must scope arity to `matching`.
		assert!(matches!(
			handle_arity(1, false, &all_candidates),
			Err(ParseError { kind: ParseErrorKind::AmbiguousReduction, .. })
		));
	}

	#[test]
	fn matching_origins_must_agree_on_handle_extent() {
		// One selected reduction occurrence is reported with a single arity, so
		// every origin that jointly participates in it must derive one common
		// handle extent. (The arity itself is not globally fixed per rule: a
		// variable-length handle like `E = T*` completes with different arities
		// on different occurrences.) If two matching origins disagree on the
		// extent, the reduction is not one compatible completion and must be
		// reported rather than silently selecting the larger extent.
		let origin = CallerOrigin {
			item: CandidatePosition { state_id: 0, is_from_base_item: false, item_index: 0 },
			caller: None,
		};
		let frame = |base| StackFrame {
			predecessor_state: 0,
			predecessor: origin.clone(),
			base_start_index: base,
		};
		let short = RuntimeCandidate {
			control: RuntimeControl {
				item: CandidatePosition { state_id: 1, is_from_base_item: true, item_index: 0 },
				stack: vec![frame(0), frame(0)],
				caller: None,
			},
			mappings: BTreeSet::from([Vec::new()]),
		};
		let long = RuntimeCandidate {
			control: RuntimeControl {
				item: CandidatePosition { state_id: 1, is_from_base_item: true, item_index: 0 },
				stack: vec![frame(0), frame(0), frame(0), frame(0)],
				caller: None,
			},
			mappings: BTreeSet::from([Vec::new()]),
		};
		// Same final item, but handle extents 2 and 4 disagree.
		let err = handle_arity(1, false, &[short.clone(), long]).unwrap_err();
		assert_eq!(err.kind, ParseErrorKind::AmbiguousReduction);
		// Agreement yields the unique extent.
		assert_eq!(handle_arity(1, false, &[short]).unwrap(), 2);
	}

	#[test]
	fn ambiguous_reduction_reporting_retains_conflict_evidence() {
		// The shared ambiguous-reduction reporter retains the active matching
		// candidates as RuntimeConflict participants (with their mapping
		// histories) and emits ConflictCreated before failure. Arity-disagreement
		// and restored-caller-disagreement paths both use this reporting contract.
		let item = ItemKey { rule: RuleId(0), node: NodeId(1) };
		let mut state = MacroState::new(0);
		state.base_items.push(MacroStateItem {
			key: item,
			reducible: true,
			lookaheads: Default::default(),
		});
		let pilot = PilotGraph {
			states: vec![state],
			edges: Vec::new(),
			axiom_rule: Some(RuleId(0)),
			rule_symbols: BTreeMap::new(),
			rule_start_nodes: BTreeMap::new(),
		};
		let origin = CallerOrigin {
			item: CandidatePosition { state_id: 0, is_from_base_item: false, item_index: 0 },
			caller: None,
		};
		let frame = |base| StackFrame {
			predecessor_state: 0,
			predecessor: origin.clone(),
			base_start_index: base,
		};
		let candidate = |stack| RuntimeCandidate {
			control: RuntimeControl {
				item: CandidatePosition { state_id: 0, is_from_base_item: true, item_index: 0 },
				stack,
				caller: None,
			},
			mappings: BTreeSet::from([Vec::new()]),
		};
		let matching = vec![candidate(vec![frame(0)]), candidate(vec![frame(0), frame(0), frame(0)])];

		let mut conflict = None;
		let mut trace = RuntimeTrace::default();
		let err = report_ambiguous_reduction(
			&pilot,
			0,
			&matching,
			item,
			&mut None,
			&mut Some(&mut trace),
			&mut conflict,
		);
		assert_eq!(err.kind, ParseErrorKind::AmbiguousReduction);
		let conflict = conflict.expect("arity disagreement must retain conflict evidence");
		assert_eq!(conflict.participants.len(), 2, "both matching origins are conflict participants");
		let kinds: Vec<RuntimeEventKind> =
			trace.snapshots.iter().map(|snapshot| snapshot.phase).collect();
		assert!(kinds.contains(&RuntimeEventKind::ConflictCreated), "ConflictCreated must be emitted");
		assert!(kinds.contains(&RuntimeEventKind::Failed));
	}
}
