use super::super::ast::ExpressionKind;
use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::semantics::SourceEntityKind;
use super::super::source_pilot::{PilotItemPosition, build_source_elr_0};
use super::super::source_pilot::{SourceConflictClass, recognize_source_elr0};
use super::super::span::SourceRuleId;
use crate::graph::symbol::Symbol;
use crate::pilot::driver::{
	RuntimeEventKind, RuntimeTrace, recognize_elr0, recognize_elr0_with_runtime_observer,
};
use crate::pilot::types::{ItemKey, ParseErrorKind, TokenSource};
use std::collections::BTreeSet;

struct EmptyTokens;

impl TokenSource for EmptyTokens {
	fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
		let symbol: Option<crate::graph::symbol::SimpleSymbol> = None;
		symbol.map(|symbol| {
			crate::pilot::token::TerminalSymbol::from_terminal(symbol)
				.expect("TokenSource fixture contains only authored terminals")
		})
	}
	fn bump(&mut self) {}
}

struct OneToken(Option<crate::graph::symbol::SimpleSymbol>);

impl TokenSource for OneToken {
	fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
		let symbol: Option<crate::graph::symbol::SimpleSymbol> = self.0.clone();
		symbol.map(|symbol| {
			crate::pilot::token::TerminalSymbol::from_terminal(symbol)
				.expect("TokenSource fixture contains only authored terminals")
		})
	}
	fn bump(&mut self) { self.0 = None }
}

struct Tokens(Vec<crate::graph::symbol::SimpleSymbol>, usize);

impl Tokens {
	fn new(names: &[&str]) -> Self {
		Self(names.iter().map(|name| crate::graph::symbol::SimpleSymbol::terminal(*name)).collect(), 0)
	}
}

impl TokenSource for Tokens {
	fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
		let symbol: Option<crate::graph::symbol::SimpleSymbol> = self.0.get(self.1).cloned();
		symbol.map(|symbol| {
			crate::pilot::token::TerminalSymbol::from_terminal(symbol)
				.expect("TokenSource fixture contains only authored terminals")
		})
	}
	fn bump(&mut self) { self.1 += 1; }
}

fn mapping(pilot: &super::super::source_pilot::SourcePilot, symbol: &str) -> (usize, usize) {
	pilot
		.graph
		.edges
		.iter()
		.enumerate()
		.find(|(_, edge)| edge.payload.symbol.name() == symbol)
		.map(|(edge, _)| (edge, 0))
		.unwrap()
}

fn trace_histories(trace: &RuntimeTrace) -> Vec<Vec<(usize, usize)>> {
	trace
		.snapshots
		.iter()
		.flat_map(|snapshot| snapshot.candidates.iter())
		.flat_map(|candidate| candidate.histories.iter().cloned())
		.collect()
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
	let branches = error
		.participants
		.iter()
		.map(|participant| {
			participant
				.alternatives
				.iter()
				.flat_map(|alternative| &alternative.entities)
				.filter_map(|entity| match entity.kind {
					SourceEntityKind::AlternativeBranch { branch } => Some(branch),
					_ => None,
				})
				.collect::<Vec<_>>()
		})
		.collect::<Vec<_>>();
	assert!(branches.iter().all(|branches| branches.len() == 1));
	assert_ne!(branches[0], branches[1], "participant histories must not borrow the other branch");
	let mut trace = RuntimeTrace::default();
	let mut tokens = Tokens::new(&["x"]);
	assert_eq!(
		recognize_elr0_with_runtime_observer(&pilot.graph, &mut tokens, None, Some(&mut trace))
			.unwrap_err()
			.kind,
		ParseErrorKind::ReduceReduceConflict
	);
	let conflict = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::ConflictCreated)
		.unwrap();
	let participants = &conflict.conflict.as_ref().unwrap().participants;
	assert_eq!(participants.len(), 2);
	assert!(participants.iter().all(|participant| participant.histories.len() == 1));
	assert_ne!(participants[0].histories, participants[1].histories);
}

#[test]
fn shared_runtime_trace_keeps_non_empty_and_nullable_restoration_histories() {
	let non_empty = build_source_elr_0(
		&lower(&parse_and_resolve("axiom S; S = A \"b\"; A = \"a\";").unwrap()).unwrap(),
	);
	let call = mapping(&non_empty, "A");
	let terminal = mapping(&non_empty, "a");
	let mut ordinary_tokens = Tokens::new(&["a", "b"]);
	assert!(recognize_elr0(&non_empty.graph, &mut ordinary_tokens, None).is_ok());
	let mut trace = RuntimeTrace::default();
	let mut tokens = Tokens::new(&["a", "b"]);
	assert!(
		recognize_elr0_with_runtime_observer(&non_empty.graph, &mut tokens, None, Some(&mut trace),)
			.is_ok()
	);
	assert_eq!(tokens.1, ordinary_tokens.1, "trace must not affect consumption");
	assert!(trace_histories(&trace).contains(&vec![call, terminal, call]));
	let before = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::ReductionSelected)
		.unwrap();
	assert_eq!(before.candidates[0].histories, vec![vec![call, terminal]]);
	let restored = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::CallerRestorationCompleted)
		.unwrap();
	assert_eq!(restored.candidates[0].histories, vec![vec![call, terminal]]);
	let after_goto = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::ReductionGotoCompleted)
		.unwrap();
	assert_eq!(after_goto.candidates[0].histories, vec![vec![call, terminal, call]]);
	let before = trace
		.snapshots
		.iter()
		.find(|snapshot| {
			snapshot.phase == RuntimeEventKind::ReductionSelected
				&& snapshot
					.candidates
					.iter()
					.any(|candidate| candidate.histories == vec![vec![call, terminal]])
		})
		.unwrap();
	assert_eq!(before.candidates.len(), 1);
	assert!(trace.snapshots.iter().any(|snapshot| {
		snapshot.phase == RuntimeEventKind::CallerRestorationCompleted
			&& snapshot.candidates[0].histories == vec![vec![call, terminal]]
	}));
	assert!(trace.snapshots.iter().any(|snapshot| {
		snapshot.phase == RuntimeEventKind::ReductionGotoCompleted
			&& snapshot.candidates[0].histories == vec![vec![call, terminal, call]]
	}));

	let mut nullable =
		build_source_elr_0(&lower(&parse_and_resolve("axiom S; S = A; A = \"a\"?;").unwrap()).unwrap());
	let call = mapping(&nullable, "A");
	// Isolate nullable restoration from ELR(0)'s intentional shift/reduce
	// rejection of the optional present branch.
	nullable.graph.edges.retain(|edge| edge.payload.symbol.name() != "a");
	let mut trace = RuntimeTrace::default();
	let mut tokens = EmptyTokens;
	assert!(
		recognize_elr0_with_runtime_observer(&nullable.graph, &mut tokens, None, Some(&mut trace),)
			.is_ok()
	);
	assert!(trace_histories(&trace).contains(&vec![call, call]));
	assert!(trace.snapshots.iter().any(|snapshot| {
		snapshot.phase == RuntimeEventKind::ReductionSelected
			&& snapshot.candidates.iter().any(|candidate| candidate.histories == vec![vec![call]])
	}));
	assert!(trace.snapshots.iter().any(|snapshot| {
		snapshot.phase == RuntimeEventKind::CallerRestorationCompleted
			&& snapshot.candidates[0].histories == vec![vec![call]]
	}));
	assert!(trace.snapshots.iter().any(|snapshot| {
		snapshot.phase == RuntimeEventKind::ReductionGotoCompleted
			&& snapshot.candidates[0].histories == vec![vec![call, call]]
	}));
}

#[test]
fn source_aware_convergent_execution_aggregates_mapping_histories() {
	let lowered = lower(&parse_and_resolve("axiom S; S = A; A = \"a\";").unwrap()).unwrap();
	let mut pilot = build_source_elr_0(&lowered);
	let call = mapping(&pilot, "A");
	let edge = pilot.graph.edges.iter().position(|edge| edge.payload.symbol.name() == "a").unwrap();
	let duplicate = pilot.graph.edges[edge].payload.vms_surjunctive_mappings[0].clone();
	pilot.graph.edges[edge].payload.vms_surjunctive_mappings.push(duplicate);
	let origin = pilot.semantics.mapping_origins[&(edge, 0)];
	pilot.semantics.mapping_origins.insert((edge, 1), origin);

	let mut trace = RuntimeTrace::default();
	let mut tokens = Tokens::new(&["a"]);
	let mut generic_tokens = Tokens::new(&["a"]);
	assert!(recognize_elr0(&pilot.graph, &mut generic_tokens, None).is_ok());
	assert!(
		recognize_elr0_with_runtime_observer(&pilot.graph, &mut tokens, None, Some(&mut trace),)
			.is_ok()
	);
	let convergence = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::ClosureCompleted)
		.unwrap();
	assert_eq!(convergence.candidates.len(), 1);
	assert_eq!(convergence.candidates[0].histories.len(), 2);
	assert_eq!(
		convergence.candidates[0]
			.histories
			.iter()
			.map(|history| *history.last().unwrap())
			.collect::<Vec<_>>(),
		vec![(edge, 0), (edge, 1)]
	);
	let expected_before_goto = vec![vec![call, (edge, 0)], vec![call, (edge, 1)]];
	let restored = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::CallerRestorationCompleted)
		.unwrap();
	assert_eq!(restored.candidates.len(), 1, "equivalent controls merge after restoration");
	assert_eq!(restored.candidates[0].histories, expected_before_goto);
	let after_goto = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::ReductionGotoCompleted)
		.unwrap();
	assert_eq!(after_goto.candidates.len(), 1, "one control candidate reaches the LHS goto");
	assert_eq!(
		after_goto.candidates[0].histories,
		vec![vec![call, (edge, 0), call], vec![call, (edge, 1), call]],
		"restoration and goto extend each exact history without cross-products"
	);
	let mut tokens = Tokens::new(&["a"]);
	assert!(recognize_source_elr0(&pilot, &mut tokens).is_ok());
}

#[test]
fn source_runtime_merges_equal_ambiguous_actions_without_crossing_histories() {
	let lowered =
		lower(&parse_and_resolve("axiom S; S = A | B; A = C; B = C; C = \"a\";").unwrap()).unwrap();
	let pilot = build_source_elr_0(&lowered);
	let mut trace = RuntimeTrace::default();
	let mut tokens = Tokens::new(&["a"]);
	let error =
		recognize_elr0_with_runtime_observer(&pilot.graph, &mut tokens, None, Some(&mut trace))
			.unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::AmbiguousReduction);
	let mut tokens = Tokens::new(&["a"]);
	let error = recognize_source_elr0(&pilot, &mut tokens).unwrap_err();
	assert_eq!(error.parse.kind, ParseErrorKind::AmbiguousReduction);
	assert_eq!(error.class, Some(SourceConflictClass::Unclassified));
	assert_eq!(error.participants.len(), 1, "equal C actions must merge");
	let participant = &error.participants[0];
	assert_eq!(participant.alternatives.len(), 2);
	assert_ne!(participant.alternatives[0], participant.alternatives[1]);
	assert!(participant.alternatives.windows(2).all(|pair| pair[0].entities < pair[1].entities));
	let mut union = participant
		.alternatives
		.iter()
		.flat_map(|alternative| alternative.entities.iter().cloned())
		.collect::<Vec<_>>();
	union.sort();
	union.dedup();
	assert_eq!(participant.entities, union);
	assert!(participant.alternatives.iter().all(|alternative| {
		alternative
			.entities
			.iter()
			.filter(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
			.count()
			== 1
	}));
	let conflict = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::ConflictCreated)
		.unwrap();
	let participants = &conflict.conflict.as_ref().unwrap().participants;
	assert_eq!(participants.len(), 2);
	assert!(participants.iter().all(|participant| participant.histories.len() == 1));
	assert_ne!(
		participants[0].histories, participants[1].histories,
		"the two caller paths remain isolated until ambiguous restoration"
	);
}

#[test]
fn source_runtime_reports_terminal_one_or_more_fixture_as_shift_reduce_conflict() {
	// For this terminal fixture, the bounded ELR(0) slice reaches a state that
	// is both reducible and can shift the one-or-more loop terminal. With no
	// lookahead/precedence rule to choose between them, the driver must report a
	// shift/reduce conflict rather than guess how many repetitions to consume.
	// The source projection must still retain the authored `+` provenance.
	let lowered = lower(&parse_and_resolve("axiom S; S = \"a\"+;").unwrap()).unwrap();
	let pilot = build_source_elr_0(&lowered);
	let error = recognize_source_elr0(&pilot, &mut Tokens::new(&["a"])).unwrap_err();
	assert_eq!(error.parse.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(error.class, Some(SourceConflictClass::Unclassified));
	assert!(
		error
			.participants
			.iter()
			.flat_map(|participant| &participant.entities)
			.any(|entity| matches!(entity.kind, SourceEntityKind::OneOrMoreEnclosure { .. }))
	);
	assert!(
		error
			.participants
			.iter()
			.flat_map(|participant| &participant.entities)
			.all(|entity| entity.source_rule == SourceRuleId(0))
	);
}

#[test]
fn source_runtime_excludes_inactive_structural_actions() {
	let lowered = lower(&parse_and_resolve("axiom S; S = \"a\"?; A = \"b\"?;").unwrap()).unwrap();
	let mut pilot = build_source_elr_0(&lowered);
	let a_rule = lowered.source_to_rule[&SourceRuleId(1)];
	let a_entry = lowered.entries[&SourceRuleId(1)];
	let inactive_index = pilot.graph.states[0].base_items.items.len();
	let mut inactive = pilot.graph.states[0].closure_items.items[0].clone();
	inactive.key.rule = a_rule;
	inactive.key.node = a_entry.node;
	inactive.key.reducible = true;
	pilot.graph.states[0].base_items.items.push(inactive);
	pilot.semantics.item_origins.insert(
		PilotItemPosition { state: 0, base: true, item: inactive_index },
		lowered.semantics.entries[&a_entry],
	);
	pilot.semantics.action_origins.insert(
		ItemKey { rule: a_rule, node: a_entry.node, reducible: true },
		lowered.semantics.finals[&a_entry],
	);

	let mut trace = RuntimeTrace::default();
	let runtime_error =
		recognize_elr0_with_runtime_observer(&pilot.graph, &mut EmptyTokens, None, Some(&mut trace))
			.unwrap_err();
	assert_eq!(runtime_error.kind, ParseErrorKind::ShiftReduceConflict);
	let conflict = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::ConflictCreated)
		.unwrap();
	let participants = &conflict.conflict.as_ref().unwrap().participants;
	assert_eq!(participants.len(), 1);
	assert!(participants.iter().all(|participant| {
		!(participant.item.state == 0
			&& participant.item.is_from_base_item
			&& participant.item.item_index == inactive_index)
	}));

	let error = recognize_source_elr0(&pilot, &mut EmptyTokens).unwrap_err();
	assert_eq!(error.parse.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(error.participants.len(), 1);
	assert!(
		error.participants[0].entities.iter().all(|entity| entity.source_rule == SourceRuleId(0))
	);
	assert!(error.participants[0].alternatives.iter().all(|alternative| {
		alternative.entities.iter().all(|entity| entity.source_rule == SourceRuleId(0))
	}));
}

#[test]
fn generated_pilot_prefers_base_coordinate_for_kernel_item_duplicated_in_closure_storage() {
	let lowered =
		lower(&parse_and_resolve("axiom S; S = \"x\" A \"b\"; A = \"a\";").unwrap()).unwrap();
	let pilot = build_source_elr_0(&lowered);
	let mut trace = RuntimeTrace::default();
	let mut tokens = Tokens::new(&["x", "a", "b"]);
	assert!(
		recognize_elr0_with_runtime_observer(&pilot.graph, &mut tokens, None, Some(&mut trace)).is_ok()
	);
	assert_eq!(tokens.1, 3);

	// Startup closure is deliberately not observed, so the first completed
	// closure is the state reached by the first terminal shift ("x").
	let closure = trace
		.snapshots
		.iter()
		.find(|snapshot| snapshot.phase == RuntimeEventKind::ClosureCompleted)
		.unwrap();
	let state = closure.state_id as usize;
	let macro_state = &pilot.graph.states[state];
	let overlaps = macro_state
		.base_items
		.items
		.iter()
		.enumerate()
		.filter_map(|(base_index, base_item)| {
			macro_state
				.closure_items
				.items
				.iter()
				.position(|closure_item| closure_item.key == base_item.key)
				.map(|closure_index| (base_index, closure_index))
		})
		.collect::<Vec<_>>();
	assert!(!overlaps.is_empty(), "fixture must expose physical base/closure duplication");

	for (base_index, closure_index) in overlaps {
		assert!(closure.candidates.iter().any(|candidate| {
			candidate.control.item.state_id == closure.state_id
				&& candidate.control.item.is_from_base_item
				&& candidate.control.item.item_index == base_index
		}));
		assert!(closure.candidates.iter().all(|candidate| {
			!(candidate.control.item.state_id == closure.state_id
				&& !candidate.control.item.is_from_base_item
				&& candidate.control.item.item_index == closure_index)
		}));
	}
}

#[test]
fn source_shift_reduce_projection_factorizes_nullable_actions_over_caller_histories() {
	let source = parse_and_resolve("axiom S; S = P | Q; P = A; Q = A; A = \"a\"? | \"b\"?;").unwrap();
	let ExpressionKind::Alternative(s_parts) = &source.rules[0].expression.kind else { panic!() };
	let ExpressionKind::Alternative(a_parts) = &source.rules[3].expression.kind else { panic!() };
	let s_branches = s_parts.iter().map(|part| part.id).collect::<BTreeSet<_>>();
	let a_branches = a_parts.iter().map(|part| part.id).collect::<BTreeSet<_>>();

	let pilot = build_source_elr_0(&lower(&source).unwrap());
	let error = recognize_source_elr0(&pilot, &mut EmptyTokens).unwrap_err();

	// ELR(0) encounters the nullable A reduction while A still has terminal
	// alternatives, so this fixture reaches the projection boundary as a
	// shift/reduce conflict rather than caller-restoration ambiguity.
	assert_eq!(error.parse.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(error.class, Some(SourceConflictClass::Unclassified));
	assert_eq!(
		error.participants.len(),
		2,
		"the two authored nullable A alternatives must remain distinct source actions"
	);

	let mut observed_local_branches = BTreeSet::new();
	for participant in &error.participants {
		assert_eq!(
			participant.alternatives.len(),
			2,
			"each local nullable action must retain both independent caller histories"
		);

		let mut observed_callers = BTreeSet::new();
		let mut participant_local_branches = BTreeSet::new();

		for alternative in &participant.alternatives {
			let caller_branches = alternative
				.entities
				.iter()
				.filter_map(|entity| {
					if entity.source_rule != SourceRuleId(0) {
						return None;
					}
					match entity.kind {
						SourceEntityKind::AlternativeBranch { branch } => Some(branch),
						_ => None,
					}
				})
				.collect::<Vec<_>>();

			let local_branches = alternative
				.entities
				.iter()
				.filter_map(|entity| {
					if entity.source_rule != SourceRuleId(3) {
						return None;
					}
					match entity.kind {
						SourceEntityKind::AlternativeBranch { branch } => Some(branch),
						_ => None,
					}
				})
				.collect::<Vec<_>>();

			assert_eq!(
				caller_branches.len(),
				1,
				"one projected history must name exactly one S caller branch"
			);
			assert_eq!(
				local_branches.len(),
				1,
				"one projected source action must name exactly one A nullable branch"
			);
			assert!(s_branches.contains(&caller_branches[0]));
			assert!(a_branches.contains(&local_branches[0]));

			observed_callers.insert(caller_branches[0]);
			participant_local_branches.insert(local_branches[0]);
		}

		assert_eq!(
			observed_callers, s_branches,
			"neither caller history may be lost while projecting one nullable action"
		);
		assert_eq!(
			participant_local_branches.len(),
			1,
			"one source conflict participant must remain one local nullable action"
		);
		observed_local_branches.extend(participant_local_branches);
	}

	assert_eq!(
		observed_local_branches, a_branches,
		"both authored nullable alternatives must survive source projection"
	);
}

// S and D are two authored callers of C. Only S is activated from the axiom;
// C's optional present edge supplies the competing terminal action. D remains
// structurally present in the source pilot but is not a runtime participant.
#[test]
fn source_conflict_excludes_the_unrelated_same_callee_occurrence_and_span() {
	let source = parse_and_resolve("axiom S; S = C; D = C; C = \"a\"?;").unwrap();
	let active_call = &source.rules[0].expression;
	let unrelated_call = &source.rules[1].expression;
	let pilot = build_source_elr_0(&lower(&source).unwrap());
	let error = recognize_source_elr0(&pilot, &mut EmptyTokens).unwrap_err();

	assert_eq!(error.parse.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(error.participants.len(), 1);
	let participant = &error.participants[0];
	assert!(participant.alternatives.iter().all(|alternative| {
		alternative.entities.iter().any(|entity| {
			entity.kind == SourceEntityKind::Reference
				&& entity.occurrence == active_call.id
				&& entity.span == active_call.span
		})
	}));
	assert!(participant.alternatives.iter().all(|alternative| {
		alternative
			.entities
			.iter()
			.all(|entity| entity.occurrence != unrelated_call.id && entity.span != unrelated_call.span)
	}));
	assert!(
		participant
			.entities
			.iter()
			.all(|entity| entity.occurrence != unrelated_call.id && entity.span != unrelated_call.span)
	);
}
