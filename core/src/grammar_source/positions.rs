use std::collections::{BTreeMap, BTreeSet};

use super::ast::{Expression, ExpressionKind};
use super::span::{OccurrenceId, Span};

/// A local, ordered explanation for a source-position relation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum RelationCause {
	RootFirst { occurrence: OccurrenceId, span: Span },
	SequenceBoundary { operator: OccurrenceId, span: Span, from: OccurrenceId, to: OccurrenceId },
	RepeatLoop { operator: OccurrenceId, span: Span, from: OccurrenceId, to: OccurrenceId },
	OneOrMoreLoop { operator: OccurrenceId, span: Span, from: OccurrenceId, to: OccurrenceId },
	RootLast { occurrence: OccurrenceId, span: Span },
	RootNullable { occurrence: OccurrenceId, span: Span },
	AlternativeBranch { operator: OccurrenceId, span: Span, occurrence: OccurrenceId },
	OptionalEnclosure { operator: OccurrenceId, span: Span, occurrence: OccurrenceId },
	GroupEnclosure { operator: OccurrenceId, span: Span, occurrence: OccurrenceId },
	RepeatEnclosure { operator: OccurrenceId, span: Span, occurrence: OccurrenceId },
	OneOrMoreEnclosure { operator: OccurrenceId, span: Span, occurrence: OccurrenceId },
}

/// Structural source-position relations with all deterministic causes.
///
/// Literal and reference leaves are atomic positions. A reference remains atomic even when its
/// resolved callee is language-nullable; recursive call/return nullability belongs to parser
/// analysis and never bypasses the caller's authored reference position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PositionRelations {
	pub(super) position_nullable: bool,
	pub(super) first_positions: BTreeSet<OccurrenceId>,
	pub(super) last_positions: BTreeSet<OccurrenceId>,
	pub(super) follow_positions: Vec<BTreeSet<OccurrenceId>>,
	pub(super) first_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause>>,
	pub(super) last_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause>>,
	pub(super) follow_causes: BTreeMap<(OccurrenceId, OccurrenceId), BTreeSet<RelationCause>>,
	pub(super) nullable_causes: BTreeSet<RelationCause>,
}

impl PositionRelations {
	pub(super) fn derive(root: &Expression, occurrence_count: usize) -> Self {
		let mut relation = derive(root, occurrence_count);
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
		Self {
			position_nullable: relation.nullable,
			first_positions: relation.first,
			last_positions: relation.last,
			follow_positions,
			first_causes: relation.first_causes,
			last_causes: relation.last_causes,
			follow_causes: relation.follow_causes,
			nullable_causes: relation.nullable_causes,
		}
	}
}

#[derive(Default)]
struct Derived {
	nullable: bool,
	first: BTreeSet<OccurrenceId>,
	last: BTreeSet<OccurrenceId>,
	first_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause>>,
	last_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause>>,
	follow_causes: BTreeMap<(OccurrenceId, OccurrenceId), BTreeSet<RelationCause>>,
	nullable_causes: BTreeSet<RelationCause>,
}
fn add_enclosure(
	causes: &mut BTreeMap<OccurrenceId, BTreeSet<RelationCause>>,
	expr: &Expression,
	kind: fn(OccurrenceId, Span, OccurrenceId) -> RelationCause,
) {
	for (&position, causes) in causes.iter_mut() {
		causes.insert(kind(expr.id, expr.span, position));
	}
}
#[allow(clippy::only_used_in_recursion)]
fn derive(expr: &Expression, count: usize) -> Derived {
	match &expr.kind {
		ExpressionKind::Literal(_) | ExpressionKind::Reference { .. } => Derived {
			nullable: false,
			first: BTreeSet::from([expr.id]),
			last: BTreeSet::from([expr.id]),
			..Derived::default()
		},
		ExpressionKind::Group(inner) => {
			let mut d = derive(inner, count);
			// Atomic leaves contribute positions even though their local cause maps start empty.
			// Seed first/last entries before attaching enclosure provenance.
			for &position in &d.first {
				d.first_causes.entry(position).or_default();
			}
			for &position in &d.last {
				d.last_causes.entry(position).or_default();
			}
			add_enclosure(&mut d.first_causes, expr, |operator, span, occurrence| {
				RelationCause::GroupEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr, |operator, span, occurrence| {
				RelationCause::GroupEnclosure { operator, span, occurrence }
			});
			d
		}
		ExpressionKind::Optional(inner) => {
			let mut d = derive(inner, count);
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
			add_enclosure(&mut d.first_causes, expr, |operator, span, occurrence| {
				RelationCause::OptionalEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr, |operator, span, occurrence| {
				RelationCause::OptionalEnclosure { operator, span, occurrence }
			});
			d
		}
		ExpressionKind::ZeroOrMore(inner) => {
			let mut d = derive(inner, count);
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
			add_enclosure(&mut d.first_causes, expr, |operator, span, occurrence| {
				RelationCause::RepeatEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr, |operator, span, occurrence| {
				RelationCause::RepeatEnclosure { operator, span, occurrence }
			});
			d
		}
		ExpressionKind::OneOrMore(inner) => {
			let mut d = derive(inner, count);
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
			add_enclosure(&mut d.first_causes, expr, |operator, span, occurrence| {
				RelationCause::OneOrMoreEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr, |operator, span, occurrence| {
				RelationCause::OneOrMoreEnclosure { operator, span, occurrence }
			});
			d
		}
		ExpressionKind::Alternation(parts) => {
			let mut out = Derived::default();
			for part in parts {
				let mut d = derive(part, count);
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
		ExpressionKind::Sequence(parts) => {
			let ds: Vec<_> = parts.iter().map(|part| derive(part, count)).collect();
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
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}
