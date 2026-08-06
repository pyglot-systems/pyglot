use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::semantics::SourceEntityKind;
use super::super::source_pilot::build_source_elr_0;
use super::super::source_pilot::{SourceConflictClass, recognize_source_elr0};
use crate::graph::symbol::Symbol;
use crate::pilot::types::{ParseErrorKind, TokenSource};

struct EmptyTokens;

impl TokenSource for EmptyTokens {
	fn peek(&self) -> Option<crate::graph::symbol::SimpleSymbol> { None }
	fn bump(&mut self) {}
}

struct OneToken(Option<crate::graph::symbol::SimpleSymbol>);

impl TokenSource for OneToken {
	fn peek(&self) -> Option<crate::graph::symbol::SimpleSymbol> { self.0.clone() }
	fn bump(&mut self) { self.0 = None }
}

#[test]
fn source_pilot_keeps_two_nullable_actions_without_duplicate_control_items() {
	let lowered = lower(&parse_and_resolve("axiom A; A = \"a\"? | \"b\"?;").unwrap()).unwrap();
	let pilot = build_source_elr_0(&lowered);
	assert_eq!(pilot.graph.states[0].closure_items.items.len(), 1);
	assert!(!pilot.semantics.item_origins.is_empty());
	assert_eq!(pilot.semantics.action_origins.len(), 3);
	let entry =
		pilot.graph.states[0].closure_items.items.iter().find(|item| item.key.reducible).unwrap().key;
	let origin = pilot.semantics.action_origins[&entry];
	assert_eq!(pilot.semantics.justifications.alternatives(origin).len(), 2);
	assert_eq!(
		pilot
			.semantics
			.justifications
			.entities(origin)
			.iter()
			.filter(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
			.count(),
		2
	);
}

#[test]
fn source_pilot_maps_cross_component_terminal_mappings_to_call_origins() {
	let lowered =
		lower(&parse_and_resolve("axiom S; S = A | B; A = \"x\"; B = \"x\";").unwrap()).unwrap();
	let pilot = build_source_elr_0(&lowered);
	let edge = pilot.graph.edges.iter().position(|edge| edge.payload.symbol.name() == "x").unwrap();
	let origins = pilot
		.semantics
		.mapping_origins
		.iter()
		.filter(|((edge_index, _), _)| *edge_index == edge)
		.map(|(_, origin)| *origin)
		.collect::<Vec<_>>();
	assert_eq!(origins.len(), 2);
	assert_ne!(origins[0], origins[1]);
}

#[test]
fn source_runtime_projects_both_nullable_alternatives_without_control_duplication() {
	let lowered = lower(&parse_and_resolve("axiom A; A = \"a\"? | \"b\"?;").unwrap()).unwrap();
	let pilot = build_source_elr_0(&lowered);
	let error = recognize_source_elr0(&pilot, &mut EmptyTokens).unwrap_err();
	assert_eq!(error.parse.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(error.class, Some(SourceConflictClass::Unclassified));
	assert_eq!(error.participants.len(), 2);
	assert!(error.participants.iter().all(|participant| participant.alternatives.len() == 1));
	assert!(error.participants.iter().all(|participant| {
		let mut union = participant
			.alternatives
			.iter()
			.flat_map(|alternative| alternative.entities.iter().cloned())
			.collect::<Vec<_>>();
		union.sort();
		union.dedup();
		union == participant.entities
	}));
	assert!(error.participants.iter().all(|participant| {
		participant
			.entities
			.iter()
			.any(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
	}));
	assert!(error.participants.iter().all(|participant| {
		participant.alternatives[0]
			.entities
			.iter()
			.any(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
	}));
}

#[test]
fn source_runtime_keeps_one_optional_unclassified_without_invented_multiplicity() {
	let lowered = lower(&parse_and_resolve("axiom A; A = \"a\"?;").unwrap()).unwrap();
	let pilot = build_source_elr_0(&lowered);
	let error = recognize_source_elr0(&pilot, &mut EmptyTokens).unwrap_err();
	assert_eq!(error.parse.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(error.class, Some(SourceConflictClass::Unclassified));
	assert_eq!(error.participants.len(), 1);
}

#[test]
fn source_runtime_projects_cross_component_origins_without_claiming_a_category() {
	let lowered =
		lower(&parse_and_resolve("axiom S; S = A | B; A = \"x\"; B = \"x\";").unwrap()).unwrap();
	let pilot = build_source_elr_0(&lowered);
	let mut tokens = OneToken(Some(crate::graph::symbol::SimpleSymbol::terminal("x")));
	let error = recognize_source_elr0(&pilot, &mut tokens).unwrap_err();
	assert_eq!(error.parse.kind, ParseErrorKind::ReduceReduceConflict);
	assert_eq!(error.class, Some(SourceConflictClass::Unclassified));
	assert_eq!(error.participants.len(), 2);
	assert!(error.participants.iter().all(|participant| {
		participant
			.entities
			.iter()
			.any(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
	}));
}
