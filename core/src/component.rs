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
			for left in 0..ds.len() {
				for right in left + 1..ds.len() {
					for &from in &ds[left].last {
						for &to in &ds[right].first {
							out.follow_causes.entry((from, to)).or_default().insert(
								RelationCause::SequenceBoundary { operator: expr.id, span: expr.span, from, to },
							);
						}
					}
					if !ds[right].nullable {
						break;
					}
				}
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
