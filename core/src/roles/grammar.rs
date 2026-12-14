//! Optional compilation of authored role labels against one lowered source-position net.
//!
//! This file owns the source-to-projection bridge. It reuses the already validated
//! lowering transitions rather than reconstructing roles from target text or from
//! parser event order; each runtime child kind must select one source-correlated edge.
//!
//! This module sits outside the grammar frontend it reads, so the frontend items it needs
//! (resolved references and targets, candidate position symbols, the lowered rule and edge
//! tables, the source rule and occurrence identifiers they are keyed by) are `pub(crate)`
//! rather than `pub(super)`. That widening stops at `pub(crate)` on purpose: an item the
//! projection happens to read must not become a supported public API, and the frontend keeps
//! the freedom to change its representation without a semver question.

use std::collections::BTreeMap;

use crate::graph::grammar::{GrammarNode, GrammarNodePayload};
use crate::roles::{
	AuthoredOccurrenceId, AuthoredRoleDescriptor, RoleCardinality, RoleChildKind, RoleId,
	RoleOwnerProgram, RoleOwnerSchema, RoleProjectionPlan, RoleTransition,
};

use crate::syntax::grammar::ast::{Expression, ExpressionKind};
use crate::syntax::grammar::candidate::PositionSymbol;
use crate::syntax::grammar::publish::LoweredGrammar;
use crate::syntax::grammar::resolve::{ReferenceTarget, ValidatedGrammarSource};
use crate::syntax::grammar::span::{OccurrenceId, SourceRuleId};

/// Prepares role projection from the same validated snapshot and lowering used by
/// the parser plan. Unsupported source-correspondence is retained as unavailable
/// role evidence; it never becomes a parser-generation or target-input error.
pub(crate) fn prepare(
	source: &ValidatedGrammarSource,
	lowered: &LoweredGrammar,
) -> RoleProjectionPlan {
	let mut plan = RoleProjectionPlan::default();
	for (rule_index, rule) in source.rules.iter().enumerate() {
		let mut annotated = Vec::new();
		collect_annotated(&rule.expression, &mut annotated);
		if annotated.is_empty() {
			continue;
		}

		let owner_id = SourceRuleId(rule_index);
		let mut owner_role_ids = Vec::with_capacity(annotated.len());
		let mut occurrence_roles = BTreeMap::new();
		for expression in annotated {
			let role = expression.annotation.as_ref().expect("collector yields annotated atoms");
			let role_id = RoleId::new(plan.descriptors.len());
			let target_kind = target_kind(source, expression)
				.expect("validated atomic reference has a resolved child kind");
			let cardinality = cardinality(&rule.expression, expression.id);
			plan.descriptors.push(AuthoredRoleDescriptor {
				id: role_id,
				owner: rule.name.clone(),
				name: role.name.clone(),
				allowed_target_kinds: vec![target_kind],
				cardinality,
				declaration_span: role.span,
				target_span: expression.span,
			});
			owner_role_ids.push(role_id);
			occurrence_roles.insert(AuthoredOccurrenceId::new(expression.id.0), role_id);
		}

		let program = compile_owner_program(source, lowered, owner_id, occurrence_roles);
		plan.owners.insert(rule.name.clone(), RoleOwnerSchema { role_ids: owner_role_ids, program });
	}
	plan
}

fn collect_annotated<'a>(expression: &'a Expression, out: &mut Vec<&'a Expression>) {
	if expression.annotation.is_some() {
		out.push(expression);
	}
	match &expression.kind {
		ExpressionKind::Group(inner)
		| ExpressionKind::Optional(inner)
		| ExpressionKind::ZeroOrMore(inner)
		| ExpressionKind::OneOrMore(inner) => collect_annotated(inner, out),
		ExpressionKind::Sequence(parts) | ExpressionKind::Alternation(parts) => {
			for part in parts {
				collect_annotated(part, out);
			}
		}
		ExpressionKind::Reference { .. } | ExpressionKind::Literal(_) => {}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}

fn target_kind(source: &ValidatedGrammarSource, expression: &Expression) -> Option<RoleChildKind> {
	match &expression.kind {
		ExpressionKind::Literal(value) => Some(RoleChildKind::terminal(value.clone())),
		ExpressionKind::Reference { name, .. } => {
			match source.references.get(expression.id.0).and_then(|target| *target) {
				Some(ReferenceTarget::Rule(target)) => {
					source.rules.get(target.0).map(|rule| RoleChildKind::component(rule.name.clone()))
				}
				Some(ReferenceTarget::Terminal) => Some(RoleChildKind::terminal(name.clone())),
				None => None,
			}
		}
		_ => None,
	}
}

/// Source-position cardinality follows the authored expression tree. A callee
/// reference contributes one caller child regardless of whether that callee can
/// recognize an empty word; no recursive walk into the callee definition occurs.
fn cardinality(expression: &Expression, target: OccurrenceId) -> RoleCardinality {
	let zero = || RoleCardinality::new(0, Some(0));
	let one = || RoleCardinality::new(1, Some(1));
	match &expression.kind {
		ExpressionKind::Literal(_) | ExpressionKind::Reference { .. } => {
			if expression.id == target {
				one()
			} else {
				zero()
			}
		}
		ExpressionKind::Group(inner) => cardinality(inner, target),
		ExpressionKind::Optional(inner) => {
			let inner = cardinality(inner, target);
			RoleCardinality::new(0, inner.maximum())
		}
		ExpressionKind::ZeroOrMore(inner) => {
			let inner = cardinality(inner, target);
			RoleCardinality::new(0, if inner.maximum() == Some(0) { Some(0) } else { None })
		}
		ExpressionKind::OneOrMore(inner) => {
			let inner = cardinality(inner, target);
			RoleCardinality::new(inner.minimum(), if inner.maximum() == Some(0) { Some(0) } else { None })
		}
		ExpressionKind::Sequence(parts) => parts.iter().fold(zero(), |total, part| {
			let next = cardinality(part, target);
			let minimum = total
				.minimum()
				.checked_add(next.minimum())
				.expect("one unique role annotation bounds the structural minimum");
			let maximum = match (total.maximum(), next.maximum()) {
				(Some(a), Some(b)) => a.checked_add(b),
				_ => None,
			};
			RoleCardinality::new(minimum, maximum)
		}),
		ExpressionKind::Alternation(branches) => {
			let mut branches = branches.iter().map(|branch| cardinality(branch, target));
			let Some(first) = branches.next() else { return zero() };
			branches.fold(first, |bounds, branch| {
				let minimum = bounds.minimum().min(branch.minimum());
				let maximum = match (bounds.maximum(), branch.maximum()) {
					(Some(a), Some(b)) => Some(a.max(b)),
					_ => None,
				};
				RoleCardinality::new(minimum, maximum)
			})
		}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}

fn compile_owner_program(
	source: &ValidatedGrammarSource,
	lowered: &LoweredGrammar,
	owner: SourceRuleId,
	occurrence_roles: BTreeMap<AuthoredOccurrenceId, RoleId>,
) -> Option<RoleOwnerProgram> {
	let grammar_rule = *lowered.source_to_rule.get(&owner)?;
	let entry = lowered.entries.get(&owner)?.node.0 as usize;
	let state_count = lowered.grammar.node_keys().filter(|key| key.rule == grammar_rule).count();
	if state_count == 0 || entry >= state_count {
		return None;
	}

	// The lowered graph retains the exact source occurrence for every non-entry
	// state. Inverting that snapshot-local bridge lets each replay edge carry the
	// authored destination occurrence rather than relying on numeric state order.
	let occurrence_by_state: BTreeMap<_, _> = lowered
		.states
		.iter()
		.map(|(occurrence, key)| (*key, AuthoredOccurrenceId::new(occurrence.0)))
		.collect();
	let mut transitions: Vec<BTreeMap<RoleChildKind, Vec<RoleTransition>>> =
		vec![BTreeMap::new(); state_count];
	for ((from, symbol, to), _) in &lowered.transitions {
		if from.rule != grammar_rule {
			continue;
		}
		let from_state = from.node.0 as usize;
		let destination = to.node.0 as usize;
		let occurrence = *occurrence_by_state.get(to)?;
		let child_kind = lowered_symbol_kind(source, symbol)?;
		let row = transitions.get_mut(from_state)?;
		let transition = RoleTransition { destination, occurrence };
		// Same-kind outgoing edges are kept distinct. The bounded product
		// projector later determines which source positions lie on complete
		// accepting paths and whether their role membership is unique.
		row.entry(child_kind).or_default().push(transition);
	}

	let mut accepting = vec![false; state_count];
	for key in lowered.grammar.node_keys().filter(|key| key.rule == grammar_rule) {
		let state = key.node.0 as usize;
		let reducible = lowered.grammar.node(key)?.payload().is_reducible();
		*accepting.get_mut(state)? = reducible;
	}
	Some(RoleOwnerProgram { entry, transitions, accepting, occurrence_roles })
}

fn lowered_symbol_kind(
	source: &ValidatedGrammarSource,
	symbol: &PositionSymbol,
) -> Option<RoleChildKind> {
	match symbol {
		PositionSymbol::Terminal(name) => Some(RoleChildKind::terminal(name.clone())),
		PositionSymbol::Nonterminal { target, .. } => {
			source.rules.get(target.0).map(|rule| RoleChildKind::component(rule.name.clone()))
		}
	}
}
