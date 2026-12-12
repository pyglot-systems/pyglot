//! Shared source-position component construction.
//!
//! This module is the common finite-component stage of the two authoring
//! frontends: it turns a structural expression tree into a canonically ordered
//! position component whose states, labelled transitions and final records each
//! carry the source-position causes that justify them. It is deliberately a
//! *construction* stage and not an execution stage — after construction the
//! domains link and execute through their own machinery (grammar components
//! feed the parser pipeline; lexical components will feed scanner-side
//! consumption), and this module makes no claim about either.
//!
//! # What is shared and what is domain-owned
//!
//! The shared part is the position algebra and the machine construction that
//! follows from it:
//!
//! * [`RelationCause`] and [`PositionRelations`] — nullable/FIRST/LAST/FOLLOW
//!   over authored occurrence identities, with every relation backed by an
//!   ordered, source-derived cause. Literal, reference and atom leaves are
//!   atomic positions: the algebra never looks inside a leaf, so a leaf's
//!   resolved meaning is a domain decision, not an algebra one.
//! * [`construct`] — one synthetic entry state, one state per authored
//!   position, entry edges into FIRST, labelled edges across FOLLOW, final
//!   records for LAST plus the nullable entry, in canonical order.
//!
//! The domain-owned parts are the label of a position (`L`), the source span
//! type (`S`) and the state-generation reason (`R`). The grammar instantiation
//! labels positions with terminal-or-call identities; a lexical instantiation
//! labels them with scalar-set atoms. The two label domains must not be
//! conflated: a grammar reference is an atomic recursive call whose callee
//! nullability belongs to parser analysis, while a lexical atom consumes one
//! scalar and a lexical fragment reference is an acyclic inlining, not a call.
//! Sharing the construction does not share those semantics.
//!
//! # Identity discipline
//!
//! [`OccurrenceId`] is authored source identity inside one source snapshot.
//! State numbering, transition order and final indices are snapshot-local
//! machine identities derived from it; they are not source identity and carry
//! no persistence across edits. A domain that generates additional positions
//! from one authored occurrence (scalar decomposition, per-occurrence fragment
//! instantiation) allocates its own generated occurrence identities and keeps
//! the origin/causes sidecar; by the time [`construct`] runs, every position
//! it receives is one position with one identity, exactly as an authored leaf
//! would be.
//!
//! # Staging
//!
//! Counted repetition (`X{n}`) is *not* part of this stage yet: its correct
//! position algebra needs one generated position per counted copy, which is a
//! domain expansion decision. [`PositionAlgebraError::CountedRepetition`]
//! refuses it as a typed result rather than approximating it or panicking.
//! Domain atoms are ordinary atomic positions here; what a domain atom means
//! (scalar set, terminal, …) is the label domain's business.

use crate::source_expr::{OccurrenceId, SourceExpr, SourceExprKind};
use std::collections::{BTreeMap, BTreeSet};

/// A local, ordered explanation for a source-position relation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RelationCause<S> {
	RootFirst { occurrence: OccurrenceId, span: S },
	SequenceBoundary { operator: OccurrenceId, span: S, from: OccurrenceId, to: OccurrenceId },
	RepeatLoop { operator: OccurrenceId, span: S, from: OccurrenceId, to: OccurrenceId },
	OneOrMoreLoop { operator: OccurrenceId, span: S, from: OccurrenceId, to: OccurrenceId },
	RootLast { occurrence: OccurrenceId, span: S },
	RootNullable { occurrence: OccurrenceId, span: S },
	AlternativeBranch { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
	OptionalEnclosure { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
	GroupEnclosure { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
	RepeatEnclosure { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
	OneOrMoreEnclosure { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
}

/// Typed refusal of the position algebra for expression shapes it does not yet
/// construct positions for. This is a staging boundary, not an input error:
/// counted repetition requires per-copy generated positions, which is a domain
/// expansion decision (see the module documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PositionAlgebraError<S> {
	CountedRepetition { span: S },
}

/// Structural source-position relations with all deterministic causes.
///
/// Literal, reference and atom leaves are atomic positions. A reference remains atomic even when its
/// resolved callee is language-nullable; recursive call/return nullability belongs to parser
/// analysis and never bypasses the caller's authored reference position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PositionRelations<S> {
	pub(crate) position_nullable: bool,
	pub(crate) first_positions: BTreeSet<OccurrenceId>,
	pub(crate) last_positions: BTreeSet<OccurrenceId>,
	pub(crate) follow_positions: Vec<BTreeSet<OccurrenceId>>,
	pub(crate) first_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	pub(crate) last_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	pub(crate) follow_causes: BTreeMap<(OccurrenceId, OccurrenceId), BTreeSet<RelationCause<S>>>,
	pub(crate) nullable_causes: BTreeSet<RelationCause<S>>,
}

impl<S> PositionRelations<S> {
	/// Derives the full relation set for one authored expression tree.
	///
	/// `occurrence_count` must cover every [`OccurrenceId`] present in `root`:
	/// follow positions are indexed by occurrence number. The tree may come from
	/// either frontend's authored AST or from a domain expansion that has
	/// already generated one position per consuming occurrence; the algebra only
	/// requires leaf atomicity and dense, unique occurrence identities.
	pub(crate) fn derive<A, N>(
		root: &SourceExpr<S, A, N>,
		occurrence_count: usize,
	) -> Result<Self, PositionAlgebraError<S>>
	where
		S: Copy + Ord,
	{
		let mut relation = derive_node(root, occurrence_count)?;
		for position in &relation.first {
			relation
				.first_causes
				.entry(*position)
				.or_default()
				.insert(RelationCause::RootFirst { occurrence: *position, span: root.span });
		}
		for position in &relation.last {
			relation
				.last_causes
				.entry(*position)
				.or_default()
				.insert(RelationCause::RootLast { occurrence: *position, span: root.span });
		}
		if relation.nullable {
			relation
				.nullable_causes
				.insert(RelationCause::RootNullable { occurrence: root.id, span: root.span });
		}
		let mut follow_positions = vec![BTreeSet::new(); occurrence_count];
		for &(from, to) in relation.follow_causes.keys() {
			if let Some(destinations) = follow_positions.get_mut(from.0) {
				destinations.insert(to);
			}
		}
		Ok(Self {
			position_nullable: relation.nullable,
			first_positions: relation.first,
			last_positions: relation.last,
			follow_positions,
			first_causes: relation.first_causes,
			last_causes: relation.last_causes,
			follow_causes: relation.follow_causes,
			nullable_causes: relation.nullable_causes,
		})
	}
}

struct Derived<S> {
	nullable: bool,
	first: BTreeSet<OccurrenceId>,
	last: BTreeSet<OccurrenceId>,
	first_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	last_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	follow_causes: BTreeMap<(OccurrenceId, OccurrenceId), BTreeSet<RelationCause<S>>>,
	nullable_causes: BTreeSet<RelationCause<S>>,
}
/// Manual `Default`: the derived version would bound `S: Default`, which no
/// span type in either frontend implements and the empty relation set does not
/// need.
impl<S> Default for Derived<S> {
	fn default() -> Self {
		Self {
			nullable: false,
			first: BTreeSet::new(),
			last: BTreeSet::new(),
			first_causes: BTreeMap::new(),
			last_causes: BTreeMap::new(),
			follow_causes: BTreeMap::new(),
			nullable_causes: BTreeSet::new(),
		}
	}
}
fn add_enclosure<S>(
	causes: &mut BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	operator: OccurrenceId,
	span: S,
	kind: fn(OccurrenceId, S, OccurrenceId) -> RelationCause<S>,
) where
	S: Copy + Ord,
{
	for (&position, causes) in causes.iter_mut() {
		causes.insert(kind(operator, span, position));
	}
}
#[allow(clippy::only_used_in_recursion)]
fn derive_node<S, A, N>(
	expr: &SourceExpr<S, A, N>,
	count: usize,
) -> Result<Derived<S>, PositionAlgebraError<S>>
where
	S: Copy + Ord,
{
	Ok(match &expr.kind {
		SourceExprKind::Literal(_) | SourceExprKind::Reference { .. } | SourceExprKind::Atom(_) => {
			Derived {
				nullable: false,
				first: BTreeSet::from([expr.id]),
				last: BTreeSet::from([expr.id]),
				..Derived::default()
			}
		}
		SourceExprKind::Group(inner) => {
			let mut d = derive_node(inner, count)?;
			// Atomic leaves contribute positions even though their local cause maps start empty.
			// Seed first/last entries before attaching enclosure provenance.
			for &position in &d.first {
				d.first_causes.entry(position).or_default();
			}
			for &position in &d.last {
				d.last_causes.entry(position).or_default();
			}
			add_enclosure(&mut d.first_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::GroupEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::GroupEnclosure { operator, span, occurrence }
			});
			d
		}
		SourceExprKind::Optional(inner) => {
			let mut d = derive_node(inner, count)?;
			for &position in &d.first {
				d.first_causes.entry(position).or_default();
			}
			for &position in &d.last {
				d.last_causes.entry(position).or_default();
			}
			d.nullable = true;
			d.nullable_causes.insert(RelationCause::OptionalEnclosure {
				operator: expr.id,
				span: expr.span,
				occurrence: expr.id,
			});
			add_enclosure(&mut d.first_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::OptionalEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::OptionalEnclosure { operator, span, occurrence }
			});
			d
		}
		SourceExprKind::ZeroOrMore(inner) => {
			let mut d = derive_node(inner, count)?;
			for &position in &d.first {
				d.first_causes.entry(position).or_default();
			}
			for &position in &d.last {
				d.last_causes.entry(position).or_default();
			}
			for &from in &d.last {
				for &to in &d.first {
					d.follow_causes.entry((from, to)).or_default().insert(RelationCause::RepeatLoop {
						operator: expr.id,
						span: expr.span,
						from,
						to,
					});
				}
			}
			d.nullable = true;
			d.nullable_causes.insert(RelationCause::RepeatEnclosure {
				operator: expr.id,
				span: expr.span,
				occurrence: expr.id,
			});
			add_enclosure(&mut d.first_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::RepeatEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::RepeatEnclosure { operator, span, occurrence }
			});
			d
		}
		SourceExprKind::OneOrMore(inner) => {
			let mut d = derive_node(inner, count)?;
			for &position in &d.first {
				d.first_causes.entry(position).or_default();
			}
			for &position in &d.last {
				d.last_causes.entry(position).or_default();
			}
			for &from in &d.last {
				for &to in &d.first {
					d.follow_causes.entry((from, to)).or_default().insert(RelationCause::OneOrMoreLoop {
						operator: expr.id,
						span: expr.span,
						from,
						to,
					});
				}
			}
			// Nullability is inherited from the operand; one-or-more never forces
			// the empty word on its own.
			add_enclosure(&mut d.first_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::OneOrMoreEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::OneOrMoreEnclosure { operator, span, occurrence }
			});
			d
		}
		SourceExprKind::Alternation(parts) => {
			let mut out = Derived::default();
			for part in parts {
				let mut d = derive_node(part, count)?;
				for &p in &d.first {
					d.first_causes.entry(p).or_default().insert(RelationCause::AlternativeBranch {
						operator: expr.id,
						span: expr.span,
						occurrence: p,
					});
				}
				for &p in &d.last {
					d.last_causes.entry(p).or_default().insert(RelationCause::AlternativeBranch {
						operator: expr.id,
						span: expr.span,
						occurrence: p,
					});
				}
				out.nullable |= d.nullable;
				out.first.append(&mut d.first);
				out.last.append(&mut d.last);
				for (position, causes) in d.first_causes {
					out.first_causes.entry(position).or_default().extend(causes);
				}
				for (position, causes) in d.last_causes {
					out.last_causes.entry(position).or_default().extend(causes);
				}
				for (key, causes) in d.follow_causes {
					out.follow_causes.entry(key).or_default().extend(causes);
				}
				out.nullable_causes.extend(d.nullable_causes);
			}
			out
		}
		SourceExprKind::Sequence(parts) => {
			let ds: Vec<_> =
				parts.iter().map(|part| derive_node(part, count)).collect::<Result<_, _>>()?;
			let mut out = Derived { nullable: ds.iter().all(|d| d.nullable), ..Derived::default() };
			for d in &ds {
				out.first.extend(&d.first);
				if !d.nullable {
					break;
				}
			}
			for d in ds.iter().rev() {
				out.last.extend(&d.last);
				if !d.nullable {
					break;
				}
			}
			for d in &ds {
				for (p, causes) in &d.first_causes {
					if out.first.contains(p) {
						out.first_causes.entry(*p).or_default().extend(causes.iter().cloned());
					}
				}
				for (p, causes) in &d.last_causes {
					if out.last.contains(p) {
						out.last_causes.entry(*p).or_default().extend(causes.iter().cloned());
					}
				}
				for (key, causes) in &d.follow_causes {
					out.follow_causes.entry(*key).or_default().extend(causes.iter().cloned());
				}
				out.nullable_causes.extend(d.nullable_causes.iter().cloned());
			}
			// Rolling FOLLOW frontier over the child operands, replacing the
			// quadratic nested child-pair loop.
			//
			// Invariant at child j: `frontier` is exactly the union of LAST(i)
			// over every earlier child i < j whose operands up to j are all
			// nullable — the positions that can occur immediately before a
			// FIRST(j) position inside this sequence. The product
			// `frontier × FIRST(j)` emitted for child j is therefore exactly
			// the old child-pair edge set: the transitive closure of
			// consecutive operand pairs through nullable intermediates, with
			// identical SequenceBoundary cause fields (same sequence operator,
			// same span, same endpoints).
			//
			// Crossing a child: a non-nullable child cannot be passed through,
			// so every earlier LAST position leaves the frontier; LAST(j) is
			// then added in both cases, because the consecutive pair (j, j+1)
			// exists unconditionally. Stopping the scan at the first
			// non-nullable child would be the wrong simplification: it drops
			// exactly those consecutive boundaries that still exist after it.
			//
			// The frontier is a set of positions, never a list of pairs, so a
			// run of empty nullable carriers costs one O(1)-work step per
			// child instead of one scan per child pair. The set representation
			// is the same BTreeSet domain as the children's own FIRST/LAST
			// sets; the algebra only needs ordered, duplicate-free positions.
			let mut frontier = BTreeSet::new();
			for d in &ds {
				#[cfg(test)]
				record_frontier_child_visit();
				if !d.first.is_empty() {
					for &from in &frontier {
						for &to in &d.first {
							out.follow_causes.entry((from, to)).or_default().insert(
								RelationCause::SequenceBoundary { operator: expr.id, span: expr.span, from, to },
							);
						}
					}
				}
				if !d.nullable {
					frontier.clear();
				}
				frontier.extend(d.last.iter().copied());
			}
			out
		}
		// Counted repetition is a staging boundary of this stage: one authored
		// count denotes one or more generated copies, and generating those
		// copies (with definition/caller causes) is a domain expansion
		// decision. Refuse typed instead of approximating or panicking.
		SourceExprKind::Repeat { .. } => {
			return Err(PositionAlgebraError::CountedRepetition { span: expr.span });
		}
	})
}

// Test-only observation point for the rolling frontier's child scan.
//
// Counts the children the Sequence case's frontier loop processes, so the
// linear-scan property is a deterministic operation-count assertion rather
// than a timing inference. The replaced nested pair loop had no external
// cost signal, and a run of empty carriers produces no output whose size
// would expose the scan cost, so this counter is the direct observable.
// Compiled only under `cfg(test)` — production builds contain neither the
// counter nor its increment — and thread-local, so each test thread's count
// is hermetic.
#[cfg(test)]
thread_local! {
	static SEQUENCE_FRONTIER_CHILD_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Test-only: records one child visit of the frontier loop.
#[cfg(test)]
fn record_frontier_child_visit() {
	SEQUENCE_FRONTIER_CHILD_VISITS.set(SEQUENCE_FRONTIER_CHILD_VISITS.get() + 1);
}

/// Source-position reason why a candidate state accepts the authored RHS.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FinalKind {
	/// An authored position belongs to LAST(root).
	PositionLast,
	/// The synthetic entry accepts because the complete RHS is structurally nullable.
	NullableEntry,
}
/// One final marker with its complete authored last-position or nullable-entry witness set.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FinalRecord<S> {
	pub(crate) state: usize,
	pub(crate) kind: FinalKind,
	pub(crate) occurrence: Option<OccurrenceId>,
	pub(crate) span: S,
	pub(crate) causes: Vec<RelationCause<S>>,
}
/// One state for each authored position, plus the unlabelled entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PositionState<S, L, R> {
	pub(crate) occurrence: Option<OccurrenceId>,
	pub(crate) span: S,
	pub(crate) symbol: Option<L>,
	pub(crate) reason: R,
}
/// Edge labelled by its destination position's semantic symbol.
///
/// `occurrence` is the authored destination occurrence, while `causes` are the complete
/// source-position first/follow witnesses that explain why the edge exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PositionTransition<S, L> {
	pub(crate) from: usize,
	pub(crate) to: usize,
	pub(crate) occurrence: OccurrenceId,
	pub(crate) symbol: L,
	pub(crate) causes: Vec<RelationCause<S>>,
}
/// Source identity carried by one non-entry component state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AuthoredPosition<S, L, R> {
	pub(crate) occurrence: OccurrenceId,
	pub(crate) span: S,
	pub(crate) symbol: L,
	pub(crate) reason: R,
}
/// Canonically ordered source-position component with dedicated entry state zero.
///
/// Same-symbol branching may still require a separate domain determinism gate;
/// canonical reproducibility and machine determinism are different invariants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PositionComponent<L, S, R> {
	pub(crate) states: Vec<PositionState<S, L, R>>,
	pub(crate) transitions: Vec<PositionTransition<S, L>>,
	pub(crate) finals: BTreeSet<usize>,
	pub(crate) final_records: Vec<FinalRecord<S>>,
}
/// Typed construction failure of [`construct`]. Candidate identities are snapshot-local.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConstructError {
	MissingState { occurrence: OccurrenceId },
	MissingSymbol { index: usize },
	MissingFinalCause { index: usize },
}
/// Returns the semantic label of a position state.
///
/// The dedicated entry intentionally has no symbol, so it cannot supply an edge label.
pub(crate) fn state_symbol<S, L, R>(
	states: &[PositionState<S, L, R>],
	index: usize,
) -> Result<L, ConstructError>
where
	L: Clone,
{
	states
		.get(index)
		.and_then(|state| state.symbol.clone())
		.ok_or(ConstructError::MissingSymbol { index })
}

/// Constructs the canonically ordered position component from derived relations
/// and one position descriptor per consuming occurrence.
///
/// The position order inside `positions` is irrelevant: construction sorts by
/// occurrence identity, so domains that generate positions during expansion
/// (scalar decomposition, per-occurrence fragment instantiation) may hand them
/// over in generation order. Every relation's endpoint must have a position
/// here; a relation referencing an unknown occurrence is a typed construction
/// failure, never a skipped edge.
///
/// The vector order of `transitions` is only the canonical publication and
/// construction order; it is not source-language meaning. It makes generated
/// snapshot-local identities and witnesses reproducible for identical
/// source/configuration.
pub(crate) fn construct<L, S, R>(
	entry_span: S,
	entry_reason: R,
	positions: Vec<AuthoredPosition<S, L, R>>,
	relations: &PositionRelations<S>,
) -> Result<PositionComponent<L, S, R>, ConstructError>
where
	L: Clone + Ord,
	S: Copy,
{
	let mut positions = positions;
	// Canonical occurrence order is used only to assign reproducible snapshot-local
	// state positions; the numeric order itself is not source-language semantics.
	positions.sort_by_key(|position| position.occurrence);
	let occurrences: Vec<OccurrenceId> =
		positions.iter().map(|position| position.occurrence).collect();

	// State zero is the synthetic component entry. Every subsequent state is
	// the snapshot-local machine representative of exactly one position, in
	// the canonical occurrence order used for reproducible construction.
	let mut states =
		vec![PositionState { occurrence: None, span: entry_span, symbol: None, reason: entry_reason }];
	states.extend(positions.into_iter().map(|position| PositionState {
		occurrence: Some(position.occurrence),
		span: position.span,
		symbol: Some(position.symbol),
		reason: position.reason,
	}));

	// OccurrenceId is source identity, not machine-state identity. This bridge
	// maps a position into this component's snapshot-local state numbering;
	// +1 accounts for the synthetic entry at state zero.
	let state_of = |id| {
		occurrences
			.binary_search(&id)
			.map(|x| x + 1)
			.map_err(|_| ConstructError::MissingState { occurrence: id })
	};

	// The position automaton has exactly two edge sources:
	//   entry -> every FIRST position
	//   position p -> every FOLLOW(p) position
	// Each edge is labelled by its destination position's semantic symbol and
	// carries the source relation causes that justify that edge.
	let mut transitions = Vec::new();
	for position in &relations.first_positions {
		let to = state_of(*position)?;
		let symbol = state_symbol(&states, to)?;
		transitions.push(PositionTransition {
			from: 0,
			to,
			occurrence: *position,
			symbol,
			causes: relations
				.first_causes
				.get(position)
				.into_iter()
				.flat_map(|causes| causes.iter().cloned())
				.collect(),
		});
	}
	for (from, destinations) in relations.follow_positions.iter().enumerate() {
		for destination in destinations {
			let to = state_of(*destination)?;
			let symbol = state_symbol(&states, to)?;
			transitions.push(PositionTransition {
				from: state_of(OccurrenceId(from))?,
				to,
				occurrence: *destination,
				symbol,
				causes: relations
					.follow_causes
					.get(&(OccurrenceId(from), *destination))
					.into_iter()
					.flat_map(|causes| causes.iter().cloned())
					.collect(),
			});
		}
	}

	// The vector order is only the canonical publication/construction order;
	// it is not source-language meaning. It makes generated snapshot-local
	// identities and witnesses reproducible for identical source/configuration.
	transitions.sort_by_key(|edge| (edge.from, edge.symbol.clone(), edge.to, edge.occurrence));

	// Acceptance is the source-position dual of transition construction:
	// every LAST position is final, and the synthetic entry is additionally
	// final exactly when the complete authored RHS is structurally nullable.
	let mut finals = BTreeSet::new();
	let mut final_records = Vec::new();
	for position in &relations.last_positions {
		let state = state_of(*position)?;
		let causes: Vec<_> = relations
			.last_causes
			.get(position)
			.into_iter()
			.flat_map(|causes| causes.iter().cloned())
			.collect();
		if causes.is_empty() {
			return Err(ConstructError::MissingFinalCause { index: state });
		}
		finals.insert(state);
		final_records.push(FinalRecord {
			state,
			kind: FinalKind::PositionLast,
			occurrence: Some(*position),
			span: states.get(state).ok_or(ConstructError::MissingState { occurrence: *position })?.span,
			causes,
		});
	}
	if relations.position_nullable {
		let causes: Vec<_> = relations.nullable_causes.iter().cloned().collect();
		if causes.is_empty() {
			return Err(ConstructError::MissingFinalCause { index: 0 });
		}
		finals.insert(0);
		final_records.push(FinalRecord {
			state: 0,
			kind: FinalKind::NullableEntry,
			occurrence: None,
			span: entry_span,
			causes,
		});
	}
	Ok(PositionComponent { states, transitions, finals, final_records })
}

#[cfg(test)]
mod tests {
	//! Differential and complexity evidence for the Sequence case's rolling
	//! FOLLOW frontier.
	//!
	//! The oracle below encodes the exact semantics of the replaced nested
	//! child-pair loop: for every ordered child pair (i, j) with i < j, every
	//! LAST(i) position is followed by every FIRST(j) position, and the right
	//! scan stops after the first non-nullable child — equivalently, a
	//! boundary edge (i, j) exists iff every child strictly between i and j is
	//! nullable. The frontier must reproduce that edge set and the exact cause
	//! fields: it is a construction-internal optimization, and the relation
	//! semantics are the contract these tests pin.

	use super::*;

	/// Ordered span stand-in. Cause equality is asserted on these values, so
	/// every node gets its own span.
	#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
	struct TestSpan(usize);

	type TestExpr = SourceExpr<TestSpan, (), ()>;

	/// One boundary witness: the (from, to) follow key together with the full
	/// cause value, so operator id, span and endpoints are all pinned.
	type Witness = (OccurrenceId, OccurrenceId, RelationCause<TestSpan>);

	/// Id allocator for hand-crafted trees.
	///
	/// The algebra treats [`OccurrenceId`] as opaque source identity and only
	/// needs dense, unique ids, so allocation order carries no meaning; each
	/// node records its own id as its span, keeping cause fields
	/// distinguishable.
	struct Builder {
		next: usize,
	}

	impl Builder {
		fn new() -> Self { Self { next: 0 } }

		fn node(&mut self, kind: SourceExprKind<TestSpan, (), ()>) -> TestExpr {
			let expr =
				TestExpr { id: OccurrenceId(self.next), span: TestSpan(self.next), annotation: None, kind };
			self.next += 1;
			expr
		}

		/// Consuming atomic leaf: first = last = {id}, non-nullable.
		fn leaf(&mut self) -> TestExpr { self.node(SourceExprKind::Literal("x".to_owned())) }

		/// Empty nullable carrier: nullable with empty FIRST/LAST — the shape
		/// an empty literal expands to in the lexical instantiation, and the
		/// shape that made the nested pair loop quadratic.
		fn empty_nullable(&mut self) -> TestExpr { self.node(SourceExprKind::Sequence(Vec::new())) }

		/// Non-nullable with empty FIRST/LAST: an alternation with no
		/// alternatives denotes the empty language. Both frontends' parsers
		/// reject empty alternatives, so this shape is unreachable from
		/// authored source — but the algebra accepts it, and it is a boundary
		/// the frontier must cut (a non-nullable child severs every earlier
		/// boundary) rather than pass through.
		fn empty_language(&mut self) -> TestExpr { self.node(SourceExprKind::Alternation(Vec::new())) }

		/// Optional consuming position: nullable, first = last = {inner}.
		/// Returns the Optional node together with its consuming position —
		/// the position that participates in FIRST/LAST is the inner leaf's,
		/// not the Optional wrapper's.
		fn optional_leaf(&mut self) -> (TestExpr, OccurrenceId) {
			let inner = self.leaf();
			let position = inner.id;
			let node = self.node(SourceExprKind::Optional(Box::new(inner)));
			(node, position)
		}

		/// Two-position non-nullable sequence: first = {first}, last = {second}.
		fn pair(&mut self) -> TestExpr {
			let (a, b) = (self.leaf(), self.leaf());
			self.node(SourceExprKind::Sequence(vec![a, b]))
		}

		/// Optional two-position sequence: nullable, first = {first},
		/// last = {second} — distinct FIRST/LAST with nullable.
		fn optional_pair(&mut self) -> TestExpr {
			let inner = self.pair();
			self.node(SourceExprKind::Optional(Box::new(inner)))
		}
	}

	/// The replaced nested child-pair loop, as a test oracle.
	///
	/// Returns the exact set of boundary witnesses the old control flow
	/// produced — (from, to, cause) with the sequence operator's own identity
	/// fields — plus the number of child-pair visits it made, the complexity
	/// metric the rolling frontier replaces. The input is the per-child
	/// derived relations: the same input the production loop consumed.
	fn nested_pair_oracle(seq: &TestExpr, ds: &[Derived<TestSpan>]) -> (BTreeSet<Witness>, usize) {
		let mut edges = BTreeSet::new();
		let mut visits = 0usize;
		for left in 0..ds.len() {
			for right in left + 1..ds.len() {
				visits += 1;
				for &from in &ds[left].last {
					for &to in &ds[right].first {
						edges.insert((
							from,
							to,
							RelationCause::SequenceBoundary { operator: seq.id, span: seq.span, from, to },
						));
					}
				}
				if !ds[right].nullable {
					break;
				}
			}
		}
		(edges, visits)
	}

	/// All SequenceBoundary witnesses of one sequence operator inside a
	/// derived relation, as (from, to, cause).
	///
	/// Nested sequences contribute their own boundary causes with their own
	/// operator ids; filtering by operator is what isolates this sequence's
	/// contribution (a child's internal RepeatLoop causes sharing a key are
	/// skipped by the same filter). The key/cause agreement asserted here is
	/// the invariant machine construction relies on: `construct` attributes
	/// edges by the follow_causes key, so a cause's endpoints must equal its
	/// key.
	fn sequence_boundary_witnesses(
		d: &Derived<TestSpan>,
		operator: OccurrenceId,
	) -> BTreeSet<Witness> {
		let mut witnesses = BTreeSet::new();
		for (&(from, to), causes) in &d.follow_causes {
			for cause in causes {
				let RelationCause::SequenceBoundary {
					operator: cause_operator,
					from: cause_from,
					to: cause_to,
					..
				} = cause
				else {
					continue;
				};
				if *cause_operator != operator {
					continue;
				}
				assert_eq!(
					(from, to),
					(*cause_from, *cause_to),
					"boundary cause endpoints must match their follow_causes key"
				);
				witnesses.insert((from, to, cause.clone()));
			}
		}
		witnesses
	}

	/// One differential fixture: derive one sequence over the given children
	/// and assert its boundary witnesses equal the nested-pair oracle's.
	/// Returns the sequence node and the witnesses so callers can also pin
	/// hand-computed expectations.
	fn check_frontier(
		builder: &mut Builder,
		children: Vec<TestExpr>,
	) -> (TestExpr, BTreeSet<Witness>) {
		let seq = builder.node(SourceExprKind::Sequence(children));
		let count = builder.next;
		let derived =
			derive_node(&seq, count).expect("hand-crafted fixtures carry no counted repetition");
		// The oracle's input: each child's derived relations, derived
		// independently — the same per-child relations the production loop
		// consumed.
		let parts = match &seq.kind {
			SourceExprKind::Sequence(parts) => parts,
			_ => unreachable!("fixture is a sequence node"),
		};
		let ds: Vec<Derived<TestSpan>> = parts
			.iter()
			.map(|part| derive_node(part, count))
			.collect::<Result<_, PositionAlgebraError<TestSpan>>>()
			.expect("hand-crafted fixtures carry no counted repetition");
		let (expected, _old_visits) = nested_pair_oracle(&seq, &ds);
		let actual = sequence_boundary_witnesses(&derived, seq.id);
		assert_eq!(actual, expected, "rolling frontier must equal the nested-pair relation");
		(seq, actual)
	}

	fn boundary(seq: &TestExpr, from: OccurrenceId, to: OccurrenceId) -> Witness {
		(from, to, RelationCause::SequenceBoundary { operator: seq.id, span: seq.span, from, to })
	}

	#[test]
	fn focused_cases_match_hand_computed_and_oracle_relations() {
		// The oracle is pinned against hand-computed expectations on
		// discriminating shapes first, so it cannot drift as an unnoticed
		// reference.

		// [leaf, optional leaf, leaf] — nullable middle position. The old
		// scan passes the optional and reaches the far leaf: boundaries
		// a->o, a->c, o->c, and nothing else.
		let mut b = Builder::new();
		let a = b.leaf();
		let (opt, opt_id) = b.optional_leaf();
		let c = b.leaf();
		let (a_id, c_id) = (a.id, c.id);
		let (seq, witnesses) = check_frontier(&mut b, vec![a, opt, c]);
		assert_eq!(
			witnesses,
			BTreeSet::from([
				boundary(&seq, a_id, opt_id),
				boundary(&seq, a_id, c_id),
				boundary(&seq, opt_id, c_id),
			])
		);

		// [leaf, empty nullable carrier, leaf] — the frontier carries the
		// boundary across the empty carrier; the carrier has empty FIRST/LAST
		// and contributes no witness of its own.
		let mut b = Builder::new();
		let (a, empty, c) = (b.leaf(), b.empty_nullable(), b.leaf());
		let (a_id, c_id) = (a.id, c.id);
		let (seq, witnesses) = check_frontier(&mut b, vec![a, empty, c]);
		assert_eq!(witnesses, BTreeSet::from([boundary(&seq, a_id, c_id)]));

		// [leaf, empty-language alternation, leaf] — a non-nullable child with
		// empty FIRST severs the boundary: the sequence denotes the empty
		// language, no accepting run exists, and no witness remains.
		let mut b = Builder::new();
		let (a, never, c) = (b.leaf(), b.empty_language(), b.leaf());
		let (_seq, witnesses) = check_frontier(&mut b, vec![a, never, c]);
		assert!(witnesses.is_empty());

		// All-nullable run [optional, empty carrier, optional] — every earlier
		// LAST is kept: exactly one boundary between the two consuming
		// positions, across the empty carrier.
		let mut b = Builder::new();
		let (o1, o1_id) = b.optional_leaf();
		let empty = b.empty_nullable();
		let (o2, o2_id) = b.optional_leaf();
		let (seq, witnesses) = check_frontier(&mut b, vec![o1, empty, o2]);
		assert_eq!(witnesses, BTreeSet::from([boundary(&seq, o1_id, o2_id)]));

		// Multi-position children — [pair, optional pair, pair]: FIRST/LAST
		// are proper sets and the old cross-products must appear in full:
		// p1b->p2a, p1b->p3a, p2b->p3a.
		let mut b = Builder::new();
		let p1 = b.pair();
		let p2 = b.optional_pair();
		let p3 = b.pair();
		// Endpoint positions of the children, read from the built subtrees:
		// a pair's last is its second leaf, its first its first leaf.
		let (p1b, p2a, p2b, p3a) = match (&p1.kind, &p2.kind, &p3.kind) {
			(
				SourceExprKind::Sequence(p1parts),
				SourceExprKind::Optional(inner),
				SourceExprKind::Sequence(p3parts),
			) => {
				let SourceExprKind::Sequence(p2parts) = &inner.kind else { panic!() };
				(p1parts[1].id, p2parts[0].id, p2parts[1].id, p3parts[0].id)
			}
			_ => panic!(),
		};
		let (seq, witnesses) = check_frontier(&mut b, vec![p1, p2, p3]);
		assert_eq!(
			witnesses,
			BTreeSet::from([
				boundary(&seq, p1b, p2a),
				boundary(&seq, p1b, p3a),
				boundary(&seq, p2b, p3a),
			])
		);

		// Nested sequences attribute their own operator: the inner boundary
		// carries the inner sequence's id/span, the outer boundaries the
		// outer's — the identity domain of SequenceBoundary causes.
		let mut b = Builder::new();
		let outer_left = b.leaf();
		let outer_left_id = outer_left.id;
		let i1 = b.leaf();
		let i1_id = i1.id;
		let (i2, i2_id) = b.optional_leaf();
		let inner = b.node(SourceExprKind::Sequence(vec![i1, i2]));
		let inner_id = inner.id;
		let inner_derived = derive_node(&inner, b.next).expect("no counted repetition");
		let inner_witnesses = sequence_boundary_witnesses(&inner_derived, inner_id);
		assert_eq!(
			inner_witnesses,
			BTreeSet::from([boundary(&inner, i1_id, i2_id)]),
			"the inner sequence owns its own boundary cause"
		);
		let outer_right = b.leaf();
		let outer_right_id = outer_right.id;
		let (seq, witnesses) = check_frontier(&mut b, vec![outer_left, inner, outer_right]);
		// The inner sequence consumes i1, so it is non-nullable and cuts the
		// scan: the outer-left boundary stops at the inner sequence's FIRST
		// and never reaches outer-right. The outer boundaries carry the outer
		// operator; the inner witness stays attributed to the inner sequence.
		assert_eq!(
			witnesses,
			BTreeSet::from([
				boundary(&seq, outer_left_id, i1_id),
				boundary(&seq, i1_id, outer_right_id),
				boundary(&seq, i2_id, outer_right_id),
			]),
			"outer boundaries carry the outer operator; the inner witness stays attributed to the inner sequence"
		);
	}

	#[test]
	fn degenerate_sequence_shapes_have_no_boundaries() {
		// A sequence with no children is nullable and carries no boundary; a
		// one-child sequence has no ordered pair to emit.
		let mut b = Builder::new();
		let (_seq, witnesses) = check_frontier(&mut b, vec![]);
		assert!(witnesses.is_empty());

		let mut b = Builder::new();
		let only = b.leaf();
		let (_seq, witnesses) = check_frontier(&mut b, vec![only]);
		assert!(witnesses.is_empty());
	}

	#[test]
	fn public_derive_wrapper_carries_the_frontier_relation() {
		// End-to-end through the public wrapper: follow_positions rows are
		// built from the cause map, so the frontier's boundary must appear
		// there with the same endpoints, and FIRST/LAST/nullable must be the
		// sequence semantics over the operands.
		let mut b = Builder::new();
		let (a, empty, c) = (b.leaf(), b.empty_nullable(), b.leaf());
		let (a_id, c_id) = (a.id, c.id);
		let seq = b.node(SourceExprKind::Sequence(vec![a, empty, c]));
		let relations =
			PositionRelations::derive(&seq, b.next).expect("fixture carries no counted repetition");
		assert!(!relations.position_nullable);
		assert_eq!(relations.first_positions, BTreeSet::from([a_id]));
		assert_eq!(relations.last_positions, BTreeSet::from([c_id]));
		// follow_positions rows are indexed by occurrence number.
		assert!(relations.follow_positions[a_id.0].contains(&c_id));
		assert!(relations.follow_causes.get(&(a_id, c_id)).is_some_and(|causes| causes.iter().any(
			|cause| matches!(cause, RelationCause::SequenceBoundary { operator, .. } if *operator == seq.id)
		)));
	}

	/// Deterministic splitmix64: the differential evidence must be
	/// reproducible across runs and machines, never a random flake source.
	struct Rng(u64);

	impl Rng {
		fn next(&mut self) -> u64 {
			self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
			let mut z = self.0;
			z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
			z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
			z ^ (z >> 31)
		}

		fn below(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize }
	}

	#[test]
	fn randomized_differential_matches_the_nested_pair_semantics() {
		// Mirrors the executed Python reference (10,000 random set/nullable
		// comparisons with exact edge-set equality): random children drawn
		// from shapes covering every discriminating combination — nullable
		// and empty carriers, a non-nullable empty-language child, optional
		// and repeated positions, multi-position children with distinct
		// FIRST/LAST, and nested sequences.
		let mut rng = Rng(0x67);
		for _ in 0..10_000 {
			let mut b = Builder::new();
			let child_count = rng.below(10);
			let children: Vec<TestExpr> = (0..child_count)
				.map(|_| match rng.below(8) {
					0 => b.leaf(),
					1 => b.optional_leaf().0,
					2 => b.empty_nullable(),
					3 => b.empty_language(),
					4 => b.pair(),
					5 => b.optional_pair(),
					6 => {
						let inner = b.leaf();
						b.node(SourceExprKind::ZeroOrMore(Box::new(inner)))
					}
					_ => {
						// Optional leaf followed by leaf: non-nullable with a
						// two-position FIRST and a single-position LAST.
						let (head, _head_position) = b.optional_leaf();
						let tail = b.leaf();
						b.node(SourceExprKind::Sequence(vec![head, tail]))
					}
				})
				.collect();
			check_frontier(&mut b, children);
		}
	}

	#[test]
	fn long_run_of_empty_operands_stays_linear_in_children() {
		// Mirrors the executed Python reference fixture: one consuming
		// operand, a long run of empty nullable carriers, one consuming
		// operand. The old nested loop's child-pair visits grow quadratically
		// with the run — (k+1) + k(k+1)/2, exactly the Python evidence's
		// 8,394,753 pair visits at k = 4096 — while the rolling frontier
		// visits each child once and still produces the single boundary edge
		// across the run.
		//
		// The visit counter is test-only instrumentation: a cfg(test)
		// thread-local incremented once per child of the frontier loop (see
		// SEQUENCE_FRONTIER_CHILD_VISITS). The replaced pair loop had no
		// external cost signal and the empty-carrier run produces no output
		// whose size would expose the scan cost, so the counter is the direct
		// observable for the linear-scan claim.
		const CARRIERS: usize = 4_096;
		let mut b = Builder::new();
		let left = b.leaf();
		let left_id = left.id;
		let mut children = vec![left];
		children.extend((0..CARRIERS).map(|_| b.empty_nullable()));
		let right = b.leaf();
		let right_id = right.id;
		children.push(right);
		let seq = b.node(SourceExprKind::Sequence(children));
		let count = b.next;

		SEQUENCE_FRONTIER_CHILD_VISITS.with(|visits| visits.set(0));
		let derived = derive_node(&seq, count).expect("fixture carries no counted repetition");
		let visits = SEQUENCE_FRONTIER_CHILD_VISITS.with(|visits| visits.get());
		assert_eq!(visits, CARRIERS + 2, "the frontier visits each child exactly once");

		// The single boundary edge across the whole run, with the sequence
		// operator's own identity fields.
		assert_eq!(
			sequence_boundary_witnesses(&derived, seq.id),
			BTreeSet::from([boundary(&seq, left_id, right_id)])
		);

		// Contrast: the old pair loop's visit count on the same shape, from
		// the oracle encoding of its control flow — quadratic, and exactly
		// the Python evidence's number at this run length.
		let ds: Vec<Derived<TestSpan>> = match &seq.kind {
			SourceExprKind::Sequence(parts) => parts
				.iter()
				.map(|part| derive_node(part, count))
				.collect::<Result<_, PositionAlgebraError<TestSpan>>>()
				.expect("fixture carries no counted repetition"),
			_ => unreachable!("fixture is a sequence node"),
		};
		let (edges, old_visits) = nested_pair_oracle(&seq, &ds);
		assert_eq!(old_visits, (CARRIERS + 1) + CARRIERS * (CARRIERS + 1) / 2);
		assert_eq!(old_visits, 8_394_753, "parity with the executed Python reference");
		assert_eq!(edges.len(), 1);
	}
}
