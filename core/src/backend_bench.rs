//! Experimental parser-backend benchmark access.
//!
//! This feature is intentionally separate from the stable parser API. It makes
//! prebuilt internal artifacts measurable without exposing backend coordinates or
//! adding a production backend selector.

use crate::grammar_source::{LoweredGrammar, lower, parse_and_resolve};
use crate::graph::grammar::BasicGrammar;
use crate::lexer::vec_token_source::VecTokenSource;
use crate::oracle::defaulted::DefaultedLr1;
use crate::oracle::dense::{DenseLr1, DenseLrProfile};
use crate::oracle::direct_compact::DirectCompactElr1;
use crate::oracle::displaced::DisplacedLr1;
use crate::oracle::ielr::Ielr1;
use crate::oracle::lr1::{self, Lr1};
use crate::oracle::packed::PackedLr1;
use crate::oracle::right_linear::right_linearize;
use crate::pilot::elr1::dispatch::DenseCandidateFlow;
use crate::pilot::elr1::driver::{
	RuntimeStackSnapshotMode, recognize_elr1_interpreted, recognize_elr1_reference,
	recognize_elr1_with_snapshot_mode, recognize_elr1_with_snapshot_root_mode,
};
use crate::pilot::elr1::pilot::{CompiledElr1Artifact, ConflictFreeElr1Pilot, Elr1Build};
use crate::pilot::token::TerminalSymbol;
use std::collections::BTreeMap;

const LIBTEST_GRAMMAR: &str = include_str!("../tests/fixtures/libtest/libtest.pyglot");
const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");
const RECURSIVE_GRAMMAR: &str = "axiom E\n\nE = T*\nT = \"a\" | \"(\" E \")\"\n";
// Public, synthetic expression grammar: precedence-shaped call/return and
// repeated tails without JSON's object/member vocabulary.
const EXPRESSION_GRAMMAR: &str = "axiom Expr\n\nExpr = Term ((\"+\" | \"-\") Term)*\nTerm = Factor ((\"*\" | \"/\") Factor)*\nFactor = \"n\" | \"(\" Expr \")\"\n";

/// Prebuilt direct-ELR JSON workload for steady-state backend measurements.
pub struct ElrBenchmarkPlan {
	grammar: LoweredGrammar,
	pilot: ConflictFreeElr1Pilot,
	compact: DirectCompactElr1,
	dense_flow: DenseCandidateFlow,
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
	use super::{
		ElrBenchmarkPlan, JSON_GRAMMAR, build_elr_canonical_json, build_elr_compact_json,
		build_lr_canonical_json, build_lr_derived_json,
	};
	use crate::grammar_source::{lower, parse_and_resolve};
	use crate::graph::grammar::{GrammarNode, GrammarNodeKey, GrammarNodePayload};
	use crate::graph::symbol::Symbol;
	use crate::lexer::vec_token_source::VecTokenSource;
	use crate::pilot::elr1::driver::{
		RuntimeStackSnapshotMode, recognize_elr1_interpreted_with_observer, recognize_elr1_reference,
	};
	use crate::pilot::elr1::lookahead::CanonicalLookaheadSet;
	use crate::pilot::elr1::pilot::Elr1Build;
	use crate::pilot::token::TerminalSymbol;
	use crate::pilot::types::{ParseErrorKind, ParseEvent, ParseObserver};

	struct Events(Vec<String>);
	impl ParseObserver for Events {
		fn on_event(&mut self, event: ParseEvent<'_>) { self.0.push(format!("{event:?}")); }
	}

	type CandidateSnapshot = (GrammarNodeKey, CanonicalLookaheadSet, usize);
	type ProjectedStackKey = Vec<(usize, Vec<CandidateSnapshot>)>;
	type CanonicalStateStack = Vec<usize>;
	type ProjectedStackOwners = std::collections::BTreeMap<ProjectedStackKey, CanonicalStateStack>;

	fn state_group_map(
		relation: &super::DirectCompactElr1,
		canonical_state_count: usize,
	) -> Vec<usize> {
		let mut state_group = vec![usize::MAX; canonical_state_count];
		for (group_id, members) in relation.groups.iter().enumerate() {
			for &state_id in members {
				state_group[state_id] = group_id;
			}
		}
		assert!(state_group.iter().all(|group_id| *group_id != usize::MAX));
		state_group
	}

	fn audit_projected_trace(
		trace: crate::pilot::elr1::driver::RuntimeStateTrace,
		state_group: &[usize],
		projected_stacks: &mut ProjectedStackOwners,
		observed_members: &mut std::collections::BTreeSet<(usize, usize)>,
		input: &[&str],
	) {
		for stack in trace {
			let projected_stack = stack
				.iter()
				.map(|(state, candidates)| (state_group[*state], candidates.clone()))
				.collect::<ProjectedStackKey>();
			let canonical_stack = stack.iter().map(|(state, _)| *state).collect::<Vec<_>>();
			for (state, _) in &stack {
				observed_members.insert((state_group[*state], *state));
			}
			// The projection omits canonical member IDs; a repeated key must not
			// name a different canonical state stack anywhere in the bounded traces.
			if let Some(previous) = projected_stacks.get(&projected_stack) {
				assert_eq!(previous, &canonical_stack, "ambiguous grouped stack on {input:?}");
			} else {
				projected_stacks.insert(projected_stack, canonical_stack);
			}
		}
	}

	fn error_kind_name(kind: &ParseErrorKind) -> &'static str {
		match kind {
			ParseErrorKind::UnexpectedToken => "UnexpectedToken",
			ParseErrorKind::EarlyEof => "EarlyEof",
			ParseErrorKind::ShiftReduceConflict => "ShiftReduceConflict",
			ParseErrorKind::ReduceReduceConflict => "ReduceReduceConflict",
			ParseErrorKind::AmbiguousReduction => "AmbiguousReduction",
			ParseErrorKind::UnsupportedMapping => "UnsupportedMapping",
			ParseErrorKind::NullableReductionCycle => "NullableReductionCycle",
			ParseErrorKind::LexicalFailure => "LexicalFailure",
			ParseErrorKind::Internal(_) => "Internal",
		}
	}

	fn expression_member_recovery_inputs() -> [(Vec<&'static str>, bool); 14] {
		[
			(vec!["n", "+", "n"], true),
			(vec!["n", "-", "n"], true),
			(vec!["n", "*", "n"], true),
			(vec!["n", "/", "n"], true),
			(vec!["(", "n", "+", "n", ")"], true),
			(vec!["(", "n", "-", "n", ")"], true),
			(vec!["(", "n", "*", "n", ")"], true),
			(vec!["(", "n", "/", "n", ")"], true),
			(vec!["(", "n", "+", "n", ")", "*", "n"], true),
			(vec!["(", "n", "-", "n", ")", "/", "n"], true),
			(vec!["n", "+"], false),
			(vec!["(", "n", "-", "n"], false),
			(vec!["(", "n", "*"], false),
			(vec!["n", "/", "+", "n"], false),
		]
	}

	#[test]
	fn compiled_and_interpreted_json_have_matching_acceptance_matrix() {
		let plan = ElrBenchmarkPlan::json();
		for input in [
			vec!["true"],
			vec!["[", "]"],
			vec!["[", "true", ",", "false", "]"],
			vec!["{", "STRING", ":", "[", "NUMBER", ",", "true", "]", "}"],
			vec!["[", "true", ","],
			vec!["UNKNOWN"],
		] {
			assert_eq!(plan.recognizes(&input, false), plan.recognizes(&input, true), "input {input:?}");
		}
	}

	#[test]
	fn const_snapshot_mode_entry_matches_runtime_mode_dispatch() {
		let plan = ElrBenchmarkPlan::json();
		let modes = [
			(RuntimeStackSnapshotMode::Vector, 0),
			(RuntimeStackSnapshotMode::PersistentArena, 1),
			(RuntimeStackSnapshotMode::HashConsedIds, 2),
		];
		for input in
			[vec!["true"], vec!["[", "true", ",", "false", "]"], vec!["[", "true", ","], vec!["UNKNOWN"]]
		{
			for (mode, root_mode) in modes {
				let make_source =
					|| VecTokenSource::new(input.iter().copied().map(TerminalSymbol::terminal).collect());
				let mut dispatched_source = make_source();
				let mut const_source = make_source();
				let dispatched = plan.recognizes_source_snapshot_mode(&mut dispatched_source, mode);
				let specialized = match root_mode {
					0 => plan.recognizes_source_snapshot_root_mode::<0>(&mut const_source),
					1 => plan.recognizes_source_snapshot_root_mode::<1>(&mut const_source),
					2 => plan.recognizes_source_snapshot_root_mode::<2>(&mut const_source),
					_ => unreachable!(),
				};
				assert_eq!(specialized, dispatched, "input {input:?}, mode {mode:?}");
			}
		}
	}

	#[test]
	fn construction_phase_helpers_keep_canonical_and_derived_work_distinct() {
		assert!(!build_lr_canonical_json().states.is_empty());
		assert!(build_lr_derived_json() > 0);
		assert!(!build_elr_canonical_json().inner().states.is_empty());
		assert!(build_elr_compact_json() > 0);
	}

	#[test]
	fn direct_action_profile_relation_merges_expression_states_with_matching_outputs() {
		for (plan, expected_counts, expects_merge) in [
			(ElrBenchmarkPlan::json(), (49, 40, 49), false),
			(ElrBenchmarkPlan::recursive(), (11, 9, 11), false),
			(ElrBenchmarkPlan::expression(), (25, 15, 21), true),
		] {
			let relation =
				super::DirectCompactElr1::build_action_profile(&plan.pilot, &plan.grammar.grammar);
			let pilot = plan.pilot.inner();
			assert_eq!(relation.canonical_state_count(), pilot.states.len());
			assert_eq!(
				(pilot.states.len(), relation.coarse_counts().0, relation.compact_state_count()),
				expected_counts,
			);
			assert_eq!(relation.compact_state_count() < pilot.states.len(), expects_merge);
			if expects_merge {
				// The fixture's operator alternatives carry distinct non-reducible
				// source nodes; equal continuation shape is control evidence only.
				let merged_groups =
					relation.groups.iter().filter(|members| members.len() > 1).collect::<Vec<_>>();
				assert_eq!(
					merged_groups.len(),
					4,
					"the expression witness has four branch-continuation pairs"
				);
				assert!(merged_groups.iter().all(|members| members.len() == 2));
				assert!(merged_groups.iter().all(|members| !members.contains(&pilot.start_state)));
				let incoming_symbols_for_cue =
					|state_id: usize, cue: crate::graph::grammar::GrammarNodeKey| {
						let mut symbols = std::collections::BTreeSet::new();
						for transition in
							pilot.transitions.iter().filter(|transition| transition.to == state_id)
						{
							assert!(transition.symbol.is_terminal());
							let targets = pilot.states[transition.from]
								.candidates
								.keys()
								.flat_map(|source| {
									plan
										.grammar
										.grammar
										.node(*source)
										.expect("source candidate resolves")
										.out_edges()
										.iter()
										.filter(|edge| edge.symbol() == &transition.symbol)
										.map(|edge| edge.target())
								})
								.collect::<std::collections::BTreeSet<_>>();
							assert_eq!(targets, std::collections::BTreeSet::from([cue]));
							let symbol_id = pilot.candidate_flow.symbol_id(&transition.symbol).unwrap();
							for &source in pilot.states[transition.from].candidates.keys() {
								let grammar_targets = plan
									.grammar
									.grammar
									.node(source)
									.expect("source candidate resolves")
									.out_edges()
									.iter()
									.filter(|edge| edge.symbol() == &transition.symbol)
									.map(|edge| edge.target())
									.collect::<std::collections::BTreeSet<_>>()
									.into_iter()
									.collect::<Vec<_>>();
								assert_eq!(
									pilot.candidate_flow.steps_by_id(transition.from, symbol_id, source),
									grammar_targets
								);
							}
							symbols.insert(transition.symbol.clone());
						}
						assert!(!symbols.is_empty(), "merged member must have an incoming edge");
						symbols
					};
				let closure_signature = |state: usize, source: crate::graph::grammar::GrammarNodeKey| {
					pilot
						.closure_flow
						.steps(state, source)
						.iter()
						.map(|step| {
							let (ini, nullable) = pilot.closure_flow.fact(step.fact_id);
							(step.callee, ini.clone(), nullable)
						})
						.collect::<Vec<_>>()
				};
				for members in merged_groups {
					for &state_id in &members[1..] {
						let left = &pilot.states[members[0]].candidates;
						let right = &pilot.states[state_id].candidates;
						let left_only =
							left.iter().filter(|(key, value)| right.get(key) != Some(*value)).collect::<Vec<_>>();
						let right_only =
							right.iter().filter(|(key, value)| left.get(key) != Some(*value)).collect::<Vec<_>>();
						assert_eq!((left_only.len(), right_only.len()), (1, 1));
						assert_ne!(left_only[0].0, right_only[0].0);
						assert_eq!(left_only[0].1, right_only[0].1);
						let left_node = plan.grammar.grammar.node(*left_only[0].0).unwrap();
						let right_node = plan.grammar.grammar.node(*right_only[0].0).unwrap();
						assert!(!left_node.payload().is_reducible());
						assert!(!right_node.payload().is_reducible());
						let edge_signature = |node: &crate::graph::grammar::BasicGrammarNode| {
							let mut edges = node
								.out_edges()
								.iter()
								.map(|edge| (edge.symbol().clone(), edge.target()))
								.collect::<Vec<_>>();
							edges.sort();
							edges
						};
						assert_eq!(edge_signature(left_node), edge_signature(right_node));
						// Every entry to these context states is a terminal shift into the
						// unique branch node; the runtime preserves that target candidate
						// in the immutable stack entry. This is fixture-local evidence.
						let left_incoming = incoming_symbols_for_cue(members[0], *left_only[0].0);
						let right_incoming = incoming_symbols_for_cue(state_id, *right_only[0].0);
						assert!(left_incoming.is_disjoint(&right_incoming));
						for edge in left_node.out_edges() {
							let symbol_id = pilot.candidate_flow.symbol_id(edge.symbol()).unwrap();
							assert_eq!(
								pilot.candidate_flow.steps_by_id(members[0], symbol_id, *left_only[0].0,),
								pilot.candidate_flow.steps_by_id(state_id, symbol_id, *right_only[0].0,),
							);
						}
						// These static closure recipes agree; runtime rho/origin are not
						// part of ClosureStep and remain untested by this projection.
						assert_eq!(
							closure_signature(members[0], *left_only[0].0),
							closure_signature(state_id, *right_only[0].0),
						);
						for &source in left.keys().filter(|source| right.contains_key(*source)) {
							assert_eq!(
								closure_signature(members[0], source),
								closure_signature(state_id, source),
							);
							for edge in plan.grammar.grammar.node(source).unwrap().out_edges() {
								let symbol_id = pilot.candidate_flow.symbol_id(edge.symbol()).unwrap();
								assert_eq!(
									pilot.candidate_flow.steps_by_id(members[0], symbol_id, source),
									pilot.candidate_flow.steps_by_id(state_id, symbol_id, source),
								);
							}
						}
					}
				}
			}

			let target_group = |state_id: usize| {
				relation.groups.iter().position(|members| members.contains(&state_id)).unwrap()
			};
			let outgoing_profile = |state_id: usize| {
				let mut profile = pilot
					.transitions
					.iter()
					.filter(|transition| transition.from == state_id)
					.map(|transition| (transition.symbol.clone(), target_group(transition.to)))
					.collect::<Vec<_>>();
				profile.sort();
				profile
			};
			let mut terminals = std::collections::BTreeSet::new();
			for transition in &pilot.transitions {
				if transition.symbol.is_terminal() {
					terminals.insert(transition.symbol.clone());
				}
			}
			for state in &pilot.states {
				for atom in state.candidates.values().flat_map(|set| set.iter()) {
					if let crate::pilot::elr1::lookahead::LookaheadAtom::Terminal(terminal) = atom {
						terminals.insert(terminal.as_simple().clone());
					}
				}
			}
			for (group_id, members) in relation.groups.iter().enumerate() {
				for &state_id in members {
					assert_eq!(outgoing_profile(members[0]), outgoing_profile(state_id));
					for terminal in &terminals {
						assert_eq!(
							relation.action(&plan.pilot, &plan.grammar.grammar, group_id, Some(terminal)),
							relation.action_at_state(
								&plan.pilot,
								&plan.grammar.grammar,
								state_id,
								Some(terminal),
							),
						);
					}
					assert_eq!(
						relation.action(&plan.pilot, &plan.grammar.grammar, group_id, None),
						relation.action_at_state(&plan.pilot, &plan.grammar.grammar, state_id, None),
					);
				}
			}
		}
	}

	#[test]
	fn bounded_runtime_trace_audits_action_group_member_recovery() {
		let plan = ElrBenchmarkPlan::expression();
		let relation =
			super::DirectCompactElr1::build_action_profile(&plan.pilot, &plan.grammar.grammar);
		let pilot = plan.pilot.inner();
		let state_group = state_group_map(&relation, pilot.states.len());
		let mut projected_stacks = ProjectedStackOwners::new();
		let mut observed_members = std::collections::BTreeSet::new();
		for (input, accepted) in expression_member_recovery_inputs() {
			let tokens = input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
			let mut source = VecTokenSource::new(tokens);
			let (result, trace) = crate::pilot::elr1::driver::recognize_elr1_with_state_trace(
				&plan.pilot,
				&plan.grammar.grammar,
				&mut source,
			);
			assert_eq!(result.is_ok(), accepted, "canonical runtime on {input:?}");
			audit_projected_trace(
				trace,
				&state_group,
				&mut projected_stacks,
				&mut observed_members,
				&input,
			);
		}
		for (group_id, members) in
			relation.groups.iter().enumerate().filter(|(_, group)| group.len() > 1)
		{
			for &state_id in members {
				assert!(
					observed_members.contains(&(group_id, state_id)),
					"bounded inputs did not exercise merged member {state_id} in group {group_id}"
				);
			}
		}
	}

	fn expression_streams_up_to(max_len: usize) -> Vec<Vec<&'static str>> {
		fn visit(
			prefix: &mut Vec<&'static str>,
			remaining: usize,
			output: &mut Vec<Vec<&'static str>>,
		) {
			const ALPHABET: [&str; 7] = ["n", "+", "-", "*", "/", "(", ")"];
			output.push(prefix.clone());
			if remaining == 0 {
				return;
			}
			for token in ALPHABET {
				prefix.push(token);
				visit(prefix, remaining - 1, output);
				prefix.pop();
			}
		}

		let mut output = Vec::new();
		visit(&mut Vec::new(), max_len, &mut output);
		output
	}

	// The practical falsifier is grouped-vs-canonical outcome/error comparison,
	// plus panic-on-disagreement checks in per-frame member decoding and the stack
	// projection audit. Passing only rules out this fixture's finite bound, not a quotient.
	#[test]
	fn exhaustive_short_expression_streams_preserve_grouped_control_and_recovery() {
		const MAX_TOKENS: usize = 5;
		let inputs = expression_streams_up_to(MAX_TOKENS);
		assert_eq!(inputs.len(), 19_608, "all strings through length five");

		let plan = ElrBenchmarkPlan::expression();
		let relation =
			super::DirectCompactElr1::build_action_profile(&plan.pilot, &plan.grammar.grammar);
		let pilot = plan.pilot.inner();
		let state_group = state_group_map(&relation, pilot.states.len());
		let mut projected_stacks = ProjectedStackOwners::new();
		let mut observed_members = std::collections::BTreeSet::new();
		let mut profiled_members = std::collections::BTreeSet::new();
		let mut accepted_by_len = [0usize; MAX_TOKENS + 1];
		let mut rejected_by_kind = std::collections::BTreeMap::new();
		for input in inputs {
			let tokens = input.iter().map(|token| TerminalSymbol::terminal(*token)).collect::<Vec<_>>();
			let mut canonical_source = VecTokenSource::new(tokens.clone());
			let (canonical_result, trace) = crate::pilot::elr1::driver::recognize_elr1_with_state_trace(
				&plan.pilot,
				&plan.grammar.grammar,
				&mut canonical_source,
			);
			let mut grouped_source = VecTokenSource::new(tokens);
			let (grouped_result, exercised) =
				crate::pilot::elr1::driver::recognize_elr1_with_grouped_profile_actions(
					&plan.pilot,
					&plan.grammar.grammar,
					&mut grouped_source,
					&relation,
					None,
				);
			profiled_members.extend(exercised);
			if canonical_result.is_ok() {
				accepted_by_len[input.len()] += 1;
			} else if let Err(error) = &canonical_result {
				*rejected_by_kind.entry(error_kind_name(&error.kind)).or_insert(0usize) += 1;
			}
			assert_eq!(grouped_result.is_ok(), canonical_result.is_ok(), "acceptance on {input:?}");
			match (&canonical_result, &grouped_result) {
				(Ok(()), Ok(())) => {}
				(Err(canonical), Err(grouped)) => {
					assert_eq!(canonical.kind, grouped.kind, "error kind on {input:?}");
					assert_eq!(canonical.span, grouped.span, "error span on {input:?}");
					assert_eq!(canonical.state_id, grouped.state_id, "error state on {input:?}");
					assert_eq!(canonical.expected, grouped.expected, "expected terminals on {input:?}");
				}
				_ => panic!("grouped and canonical outcomes differ on {input:?}"),
			}

			audit_projected_trace(
				trace,
				&state_group,
				&mut projected_stacks,
				&mut observed_members,
				&input,
			);
		}
		assert_eq!(accepted_by_len, [0, 1, 0, 5, 0, 29]);
		assert_eq!(
			rejected_by_kind,
			std::collections::BTreeMap::from([("EarlyEof", 148), ("UnexpectedToken", 19_425),])
		);

		for (group_id, members) in
			relation.groups.iter().enumerate().filter(|(_, group)| group.len() > 1)
		{
			for &state_id in members {
				assert!(
					observed_members.contains(&(group_id, state_id)),
					"bounded enumeration missed member {state_id} in group {group_id}"
				);
				assert!(
					profiled_members.contains(&(group_id, state_id)),
					"grouped execution missed member {state_id} in group {group_id}"
				);
			}
		}
	}

	#[test]
	fn grouped_stack_profile_action_source_matches_canonical_events_and_errors() {
		let plan = ElrBenchmarkPlan::expression();
		let relation =
			super::DirectCompactElr1::build_action_profile(&plan.pilot, &plan.grammar.grammar);
		let mut profiled_members = std::collections::BTreeSet::new();
		for (input, accepted) in expression_member_recovery_inputs() {
			let tokens = || input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
			let mut canonical_source = VecTokenSource::new(tokens());
			let mut grouped_source = VecTokenSource::new(tokens());
			let mut canonical_events = Events(Vec::new());
			let mut grouped_events = Events(Vec::new());
			let canonical_result = recognize_elr1_reference(
				&plan.pilot,
				&plan.grammar.grammar,
				&mut canonical_source,
				Some(&mut canonical_events),
			);
			let (grouped_result, exercised) =
				crate::pilot::elr1::driver::recognize_elr1_with_grouped_profile_actions(
					&plan.pilot,
					&plan.grammar.grammar,
					&mut grouped_source,
					&relation,
					Some(&mut grouped_events),
				);
			profiled_members.extend(exercised);
			assert_eq!(canonical_result.is_ok(), accepted, "canonical result for {input:?}");
			assert_eq!(grouped_result.is_ok(), accepted, "grouped result for {input:?}");
			assert_eq!(canonical_events.0, grouped_events.0, "event trace for {input:?}");
			match (&canonical_result, &grouped_result) {
				(Ok(()), Ok(())) => {}
				(Err(canonical), Err(grouped)) => {
					assert_eq!(canonical.kind, grouped.kind, "error kind for {input:?}");
					assert_eq!(canonical.span, grouped.span, "error span for {input:?}");
					assert_eq!(canonical.state_id, grouped.state_id, "error state for {input:?}");
					assert_eq!(canonical.expected, grouped.expected, "expected terminals for {input:?}");
				}
				_ => panic!("grouped profile-action result differs for {input:?}"),
			}
		}
		for (group_id, members) in
			relation.groups.iter().enumerate().filter(|(_, group)| group.len() > 1)
		{
			for &member in members {
				assert!(
					profiled_members.contains(&(group_id, member)),
					"bounded inputs did not use profile actions for merged member {member}"
				);
			}
		}
	}

	#[test]
	fn direct_compact_relation_exposes_coarse_reuse_before_refinement() {
		for plan in [ElrBenchmarkPlan::json(), ElrBenchmarkPlan::recursive()] {
			let canonical_states = plan.artifact_counts().0;
			let (coarse_groups, initially_merged_states) = plan.compact_coarse_counts();
			let refined_groups = plan.artifact_counts().5;
			assert!(coarse_groups < canonical_states, "fixture must expose a coarse reuse opportunity");
			assert!(initially_merged_states > 0, "coarse relation must actually merge states");
			assert_eq!(refined_groups, canonical_states, "current logical refinement is conservative");
		}
	}

	#[test]
	fn compiled_and_interpreted_valid_json_emit_matching_events() {
		let source = parse_and_resolve(JSON_GRAMMAR).unwrap();
		let grammar = lower(&source).unwrap();
		let pilot = match crate::grammar_source::build_source_elr_1(&grammar) {
			Ok(Elr1Build::Ready(pilot)) => pilot,
			_ => panic!("JSON must be conflict-free ELR(1)"),
		};
		let input = ["{", "STRING", ":", "[", "NUMBER", ",", "true", "]", "}"];
		let tokens = || input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut compiled_source = VecTokenSource::new(tokens());
		let mut interpreted_source = VecTokenSource::new(tokens());
		let mut compiled = Events(Vec::new());
		let mut interpreted = Events(Vec::new());
		assert!(
			crate::pilot::elr1::driver::recognize_elr1_with_snapshot_mode_and_observer(
				&pilot,
				&grammar.grammar,
				&mut compiled_source,
				RuntimeStackSnapshotMode::Vector,
				Some(&mut compiled),
			)
			.is_ok()
		);
		assert!(
			recognize_elr1_interpreted_with_observer(
				&pilot,
				&grammar.grammar,
				&mut interpreted_source,
				Some(&mut interpreted),
			)
			.is_ok()
		);
		assert_eq!(compiled.0, interpreted.0);
	}

	#[test]
	fn canonical_recognition_hook_matches_compiled_execution() {
		for (plan, inputs) in [
			(ElrBenchmarkPlan::json(), vec![vec!["true"], vec!["[", "true", "]"], vec!["UNKNOWN"]]),
			(ElrBenchmarkPlan::recursive(), vec![vec![], vec!["a"], vec!["(", "a", ")"], vec!["(", "a"]]),
		] {
			for input in inputs {
				assert_eq!(
					plan.recognizes(&input, true),
					plan.recognizes_canonical_reference(&input),
					"canonical recognition differs for {input:?}"
				);
			}
		}
	}

	#[test]
	fn canonical_recognition_hook_matches_compiled_recursive_bounded_language() {
		let plan = ElrBenchmarkPlan::recursive();
		fn visit(plan: &ElrBenchmarkPlan, prefix: &mut Vec<&str>, depth: usize) {
			assert_eq!(
				plan.recognizes(prefix, true),
				plan.recognizes_canonical_reference(prefix),
				"canonical recognition differs for {prefix:?}"
			);
			if depth == 4 {
				return;
			}
			for token in ["a", "(", ")"] {
				prefix.push(token);
				visit(plan, prefix, depth + 1);
				prefix.pop();
			}
		}
		visit(&plan, &mut Vec::new(), 0);
	}

	#[test]
	fn compiled_and_interpreted_agree_on_bounded_token_enumeration() {
		let plan = ElrBenchmarkPlan::json();
		let alphabet = ["true", "false", "[", "]"];
		fn visit<'a>(
			plan: &ElrBenchmarkPlan,
			alphabet: &[&'a str],
			prefix: &mut Vec<&'a str>,
			depth: usize,
		) {
			assert_eq!(plan.recognizes(prefix, false), plan.recognizes(prefix, true), "input {prefix:?}");
			if depth == 4 {
				return;
			}
			for token in alphabet {
				prefix.push(token);
				visit(plan, alphabet, prefix, depth + 1);
				prefix.pop();
			}
		}
		visit(&plan, &alphabet, &mut Vec::new(), 0);
	}

	#[test]
	fn compiled_and_interpreted_cover_distinct_call_return_witnesses() {
		let plan = ElrBenchmarkPlan::recursive();
		for input in [
			vec![],
			vec!["a", "a", "a"],
			vec!["(", "a", ")", "(", "a", ")"],
			vec!["(", "(", "(", "a", ")", ")", ")"],
			vec!["(", "a"],
			vec!["a", ")"],
		] {
			assert_eq!(
				plan.recognizes(&input, false),
				plan.recognizes(&input, true),
				"call/return witness differs for {input:?}"
			);
		}
	}

	#[test]
	fn libtest_workload_preserves_expected_recognition() {
		let plan = ElrBenchmarkPlan::libtest();
		for (input, expected) in [
			(vec!["RUNNING", "RESULT"], true),
			(vec!["RUNNING", "TEST_OK", "RESULT", "RUNNING", "TEST_IGNORED", "RESULT"], true),
			(vec!["RUNNING", "TEST_FAILED", "FAILURES", "BLOCK", "FAILURES", "BODY", "RESULT"], true),
			(vec![], false),
			(vec!["RUNNING"], false),
			(vec!["RESULT"], false),
			(vec!["RUNNING", "TEST_OK"], false),
		] {
			assert_eq!(plan.recognizes(&input, false), expected);
			assert_eq!(plan.recognizes(&input, true), expected);
			assert_eq!(plan.recognizes_canonical_reference(&input), expected);
		}
	}

	#[test]
	fn expression_workload_covers_nested_precedence_tails() {
		let plan = ElrBenchmarkPlan::expression();
		for (input, expected) in [
			(vec!["n"], true),
			(vec!["n", "+", "n", "*", "n"], true),
			(vec!["(", "n", "+", "n", ")", "/", "n"], true),
			(vec!["n", "+"], false),
			(vec!["(", "n", ")", ")"], false),
		] {
			assert_eq!(plan.recognizes(&input, false), expected, "interpreted input {input:?}");
			assert_eq!(plan.recognizes(&input, true), expected, "compiled input {input:?}");
		}
	}

	#[test]
	fn expression_workload_keeps_compiled_event_trace_independent() {
		let plan = ElrBenchmarkPlan::expression();
		let input = ["(", "n", "+", "n", ")", "*", "n"];
		let tokens = || input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut compiled_source = VecTokenSource::new(tokens());
		let mut interpreted_source = VecTokenSource::new(tokens());
		let mut compiled = Events(Vec::new());
		let mut interpreted = Events(Vec::new());
		assert!(
			crate::pilot::elr1::driver::recognize_elr1_with_snapshot_mode_and_observer(
				&plan.pilot,
				&plan.grammar.grammar,
				&mut compiled_source,
				RuntimeStackSnapshotMode::Vector,
				Some(&mut compiled),
			)
			.is_ok()
		);
		assert!(
			recognize_elr1_interpreted_with_observer(
				&plan.pilot,
				&plan.grammar.grammar,
				&mut interpreted_source,
				Some(&mut interpreted),
			)
			.is_ok()
		);
		assert_eq!(compiled.0, interpreted.0);
	}

	#[test]
	fn expression_workload_has_bounded_compiled_interpreted_canonical_agreement() {
		let plan = ElrBenchmarkPlan::expression();
		let alphabet = ["n", "+", "*", "(", ")"];
		fn visit<'a>(
			plan: &ElrBenchmarkPlan,
			alphabet: &[&'a str],
			prefix: &mut Vec<&'a str>,
			depth: usize,
		) {
			let interpreted = plan.recognizes(prefix, false);
			assert_eq!(interpreted, plan.recognizes(prefix, true), "compiled input {prefix:?}");
			assert_eq!(
				interpreted,
				plan.recognizes_canonical_reference(prefix),
				"canonical reference input {prefix:?}"
			);
			if depth == 4 {
				return;
			}
			for token in alphabet {
				prefix.push(token);
				visit(plan, alphabet, prefix, depth + 1);
				prefix.pop();
			}
		}
		visit(&plan, &alphabet, &mut Vec::new(), 0);
	}

	#[test]
	fn dense_candidate_flow_preserves_packed_targets() {
		for plan in [ElrBenchmarkPlan::json(), ElrBenchmarkPlan::recursive()] {
			assert_eq!(
				plan.candidate_flow_lookup_checksum(false),
				plan.candidate_flow_lookup_checksum(true)
			);
			let (packed, dense) = plan.candidate_flow_layout_bytes();
			assert!(dense > packed, "dense comparator must expose its slot cost");
		}
	}

	#[test]
	fn compiled_profile_preserves_control_work_for_recursive_input() {
		let plan = ElrBenchmarkPlan::recursive();
		let input = ["(", "a", ")", "(", "a", ")", "a"];
		let tokens = || input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut compiled_source = VecTokenSource::new(tokens());
		let mut interpreted_source = VecTokenSource::new(tokens());
		let compiled = plan.profile_source(&mut compiled_source, true);
		let interpreted = plan.profile_source(&mut interpreted_source, false);
		assert_eq!(compiled.shifts, interpreted.shifts);
		assert_eq!(compiled.reductions, interpreted.reductions);
		assert_eq!(compiled.closure_visits, interpreted.closure_visits);
		// Physical candidate filtering is intentionally not asserted equal: the
		// compiled action projection may retain more convergent origins before
		// runtime rho selection, while the logical control trace remains identical.
		assert!(compiled.candidate_matches >= compiled.shifts);
		// The hybrid boundary is exercised in both directions: singleton ordinary
		// shifts and convergent multi-candidate exact fallback are both observed.
		assert!(compiled.ordinary_shifts > 0);
		assert!(compiled.fallback_shifts > 0);
	}
}

impl ElrBenchmarkPlan {
	/// Builds the checked-in nontrivial EBNF JSON workload.
	pub fn json() -> Self { Self::from_source(JSON_GRAMMAR) }

	/// Builds a recursive nullable/call-return workload independent of JSON's
	/// object and array vocabulary.
	pub fn recursive() -> Self { Self::from_source(RECURSIVE_GRAMMAR) }

	/// Builds a precedence-shaped expression workload with nested calls and
	/// repeated nullable tails. It is synthetic and selected for parser
	/// semantics, not application resemblance.
	pub fn expression() -> Self { Self::from_source(EXPRESSION_GRAMMAR) }

	/// Builds a feature-gated diagnostic plan for an additional grammar workload.
	/// This benchmark-only constructor does not expand the stable parser API.
	pub fn from_grammar_source(source_text: &str) -> Self { Self::from_source(source_text) }

	/// Builds a tokenized libtest-output benchmark workload.
	pub fn libtest() -> Self { Self::from_source(LIBTEST_GRAMMAR) }

	fn from_source(source_text: &str) -> Self {
		// This is a complete benchmark-plan build, not the cost of one parser
		// generator: lowering is followed by canonical ELR construction, compact
		// relation construction, and retention of both artifacts for later
		// comparisons. The separate LR plan below likewise builds several storage
		// representations from one canonical map so their runtime costs can be
		// compared without rebuilding the grammar per sample.
		let (grammar, pilot) = build_elr_canonical(source_text);
		let compact = DirectCompactElr1::build(pilot.inner());
		let dense_flow = DenseCandidateFlow::build(&pilot.inner().candidate_flow);
		Self { grammar, pilot, compact, dense_flow }
	}

	/// Runs one pretokenized input through either interpreted or compiled ELR.
	pub fn recognizes(&self, tokens: &[&str], compiled: bool) -> bool {
		let input = tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(input);
		self.recognizes_source(&mut source, compiled)
	}

	/// Runs canonical direct recognition as a baseline for compact research.
	/// This does not execute or validate the experimental compact relation.
	pub fn recognizes_canonical_reference(&self, tokens: &[&str]) -> bool {
		let input = tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(input);
		recognize_elr1_reference(&self.pilot, &self.grammar.grammar, &mut source, None).is_ok()
	}

	/// Runs one parse using caller-owned reusable token-source storage.
	pub fn recognizes_source(&self, source: &mut VecTokenSource, compiled: bool) -> bool {
		source.reset();
		let result = if compiled {
			// The explicit compiled dense-dispatch path (`COMPILED = true`, vector
			// storage). `recognize_elr1_reference` is now the independent *interpreted*
			// reference, so the compiled side of every comparison must name the compiled
			// entry directly — otherwise these compiled-vs-interpreted witnesses would
			// silently compare the interpreted engine against itself and its compiled-only
			// phase counters (ordinary/fallback shifts) would read zero.
			crate::pilot::elr1::driver::recognize_elr1_with_snapshot_mode(
				&self.pilot,
				&self.grammar.grammar,
				source,
				RuntimeStackSnapshotMode::Vector,
			)
		} else {
			recognize_elr1_interpreted(&self.pilot, &self.grammar.grammar, source)
		};
		result.is_ok()
	}

	/// Resets `source` and runs compiled direct ELR with a benchmark-only guard representation.
	///
	/// The mode changes only how exact no-progress stack snapshots are retained;
	/// it does not change parser actions or cycle identity. Returns whether the
	/// complete input is accepted.
	pub fn recognizes_source_snapshot_mode(
		&self,
		source: &mut VecTokenSource,
		mode: RuntimeStackSnapshotMode,
	) -> bool {
		source.reset();
		recognize_elr1_with_snapshot_mode(&self.pilot, &self.grammar.grammar, source, mode).is_ok()
	}

	/// Resets `source` and runs compiled direct ELR with a const-selected guard mode.
	///
	/// `ROOT_MODE` is 0 for vector, 1 for persistent arena, or 2 for hash-consed
	/// IDs. This benchmark-only entry point avoids a per-parse mode match in a
	/// timing closure. Returns whether the complete input is accepted.
	#[inline]
	pub fn recognizes_source_snapshot_root_mode<const ROOT_MODE: u8>(
		&self,
		source: &mut VecTokenSource,
	) -> bool {
		assert!(ROOT_MODE <= 2, "unknown runtime stack snapshot mode");
		source.reset();
		recognize_elr1_with_snapshot_root_mode::<ROOT_MODE>(&self.pilot, &self.grammar.grammar, source)
			.is_ok()
	}

	/// Profiles one pretokenized parse under an alternate exact snapshot design.
	///
	/// Resets the source and panics if the workload is rejected; profiles are only
	/// meaningful for the accepted benchmark fixtures.
	pub fn profile_source_snapshot_mode(
		&self,
		source: &mut VecTokenSource,
		mode: RuntimeStackSnapshotMode,
	) -> crate::pilot::elr1::driver::RuntimeProfile {
		crate::pilot::elr1::driver::reset_runtime_profile();
		assert!(
			self.recognizes_source_snapshot_mode(source, mode),
			"profile workload must be accepted"
		);
		crate::pilot::elr1::driver::runtime_profile()
	}

	/// Collects bounded phase counters for one pretokenized execution.
	///
	/// Counters are benchmark-only; the source is reset and this panics if the
	/// accepted benchmark workload is rejected.
	pub fn profile_source(
		&self,
		source: &mut VecTokenSource,
		compiled: bool,
	) -> crate::pilot::elr1::driver::RuntimeProfile {
		crate::pilot::elr1::driver::reset_runtime_profile();
		assert!(self.recognizes_source(source, compiled), "profile workload must be accepted");
		crate::pilot::elr1::driver::runtime_profile()
	}

	/// Artifact-local counts useful for interpreting benchmark results.
	///
	/// The final two direct-ELR fields are the compact relation's refined group
	/// count and split-witness count; they are logical research evidence, not a
	/// claim that the production runtime executes a physical quotient.
	pub fn artifact_counts(&self) -> (usize, usize, usize, usize, usize, usize, usize) {
		let transitions = self.pilot.inner().transitions.len();
		let flow_edges = self.pilot.inner().candidate_flow.edge_count();
		(
			self.pilot.inner().states.len(),
			self.pilot.inner().dispatch.action_count(),
			transitions,
			flow_edges,
			self.grammar.grammar.node_keys().count(),
			self.compact.compact_state_count(),
			self.compact.split_witnesses.len(),
		)
	}

	/// Returns `(coarse groups, states in initially merged groups)` for the
	/// direct-ELR relation before contribution refinement.
	pub fn compact_coarse_counts(&self) -> (usize, usize) { self.compact.coarse_counts() }

	/// Approximate payload bytes for the compiled dispatch and candidate flow.
	pub fn artifact_bytes(&self) -> (usize, usize, usize, usize) {
		(
			self.pilot.inner().dispatch.retained_bytes(),
			self.pilot.inner().candidate_flow.retained_bytes(),
			self.pilot.inner().closure_flow.retained_bytes(),
			self.pilot.inner().dispatch.action_slots(),
		)
	}

	/// Logical retained payload for the complete production ELR artifact,
	/// including canonical control data still read by dynamic rho/origin/runtime
	/// selection. This is not an allocator/RSS measurement.
	pub fn full_artifact_bytes(&self) -> usize {
		self.grammar.grammar.retained_bytes() + self.pilot.inner().retained_bytes()
	}

	/// Number of retained target cells used to derive the `Option<u32>` ABI
	/// counterfactual for the compactness experiment.
	pub fn dispatch_target_slots(&self) -> usize { self.pilot.inner().dispatch.target_slots() }

	/// Deterministic canonical grammar artifact size for persistence measurements.
	pub fn canonical_grammar_bytes(&self) -> Vec<u8> { self.grammar.grammar.to_bytes() }

	/// Imports the canonical grammar artifact and returns its content fingerprint.
	pub fn import_canonical_grammar(&self) -> u64 {
		let grammar =
			BasicGrammar::from_bytes(&self.canonical_grammar_bytes()).expect("grammar imports");
		std::hint::black_box(grammar.content_fingerprint())
	}

	/// Returns `(packed, dense-indexed)` candidate-flow payload estimates.
	pub fn candidate_flow_layout_bytes(&self) -> (usize, usize) {
		(self.pilot.inner().candidate_flow.retained_bytes(), self.dense_flow.retained_bytes())
	}

	/// Exercises every compiled flow row through the selected physical layout.
	/// This is a lookup benchmark, not a parser execution mode.
	pub fn candidate_flow_lookup_checksum(&self, dense: bool) -> usize {
		let flow = &self.pilot.inner().candidate_flow;
		flow.lookup_checksum(&self.dense_flow, dense)
	}
}

fn build_elr_canonical(source_text: &str) -> (LoweredGrammar, ConflictFreeElr1Pilot) {
	let source = parse_and_resolve(source_text).expect("benchmark grammar resolves");
	let grammar = lower(&source).expect("benchmark grammar lowers");
	let pilot = match crate::grammar_source::build_source_elr_1(&grammar) {
		Ok(Elr1Build::Ready(pilot)) => pilot,
		_ => panic!("benchmark grammar must build a conflict-free ELR(1) pilot"),
	};
	(grammar, pilot)
}

/// Builds only the canonical direct-ELR pilot for construction benchmarks.
pub fn build_elr_canonical_json() -> ConflictFreeElr1Pilot { build_elr_canonical(JSON_GRAMMAR).1 }

/// Measures construction of the immutable compiled-artifact boundary after
/// canonical pilot generation, including its one-time validation/fingerprint.
pub fn build_elr_artifact_json() -> usize {
	let (grammar, pilot) = build_elr_canonical(JSON_GRAMMAR);
	let artifact =
		CompiledElr1Artifact::new(grammar.grammar, pilot).expect("canonical artifact must validate");
	let bytes = artifact.grammar().retained_bytes() + artifact.pilot().inner().retained_bytes();
	std::hint::black_box(artifact);
	bytes
}

/// Builds and retains all derived LR artifacts after canonical construction.
pub fn build_lr_derived_json() -> usize {
	let canonical = build_lr_canonical_json();
	let derived = (
		DenseLr1::build(&canonical),
		PackedLr1::build(&canonical),
		DisplacedLr1::build(&canonical),
		DefaultedLr1::build(&canonical),
		Ielr1::build(&canonical),
	);
	let count = canonical.states.len();
	std::hint::black_box(derived);
	count
}

/// Builds and retains the direct compact relation after canonical construction.
pub fn build_elr_compact_json() -> usize {
	let (_, pilot) = build_elr_canonical(JSON_GRAMMAR);
	let compact = DirectCompactElr1::build(pilot.inner());
	let count = compact.compact_state_count();
	std::hint::black_box(compact);
	count
}

/// Prebuilt canonical LR artifacts for map-vs-dense execution measurements.
pub struct LrBenchmarkPlan {
	map: Lr1,
	dense: DenseLr1,
	packed: PackedLr1,
	displaced: DisplacedLr1,
	defaulted: DefaultedLr1,
	ielr: Ielr1,
	term_ids: BTreeMap<String, u32>,
	sample: Vec<u32>,
}

impl LrBenchmarkPlan {
	/// Builds the right-linearized JSON LR(1) reference and dense artifact.
	pub fn json() -> Self {
		// The LR benchmark intentionally constructs the right-linear reference
		// once, then derives dense, packed, displaced, defaulted, and IELR views
		// from that same canonical map. These are competing measurement artifacts,
		// not six independent parser-generator workloads or production backend
		// selections.
		let source = parse_and_resolve(JSON_GRAMMAR).expect("benchmark grammar resolves");
		let grammar = lower(&source).expect("benchmark grammar lowers");
		let right_linear = right_linearize(&grammar.grammar);
		let map = lr1::build(&right_linear.cfg);
		let dense = DenseLr1::build(&map);
		let packed = PackedLr1::build(&map);
		let displaced = DisplacedLr1::build(&map);
		let defaulted = DefaultedLr1::build(&map);
		let ielr = Ielr1::build(&map);
		let sample = vec![*right_linear.term_id.get("true").expect("JSON true terminal")];
		let term_ids = right_linear.term_id.into_iter().collect();
		Self { map, dense, packed, displaced, defaulted, ielr, term_ids, sample }
	}

	/// Runs one terminal-id stream through the selected LR representation.
	pub fn recognizes(&self, tokens: &[u32], dense: bool) -> bool {
		if dense {
			self.dense.recognizes(tokens)
		} else {
			crate::oracle::runtime::recognizes(&self.map, tokens)
		}
	}

	pub fn recognizes_packed(&self, tokens: &[u32]) -> bool { self.packed.recognizes(tokens) }

	pub fn recognizes_displaced(&self, tokens: &[u32]) -> bool { self.displaced.recognizes(tokens) }

	pub fn recognizes_defaulted(&self, tokens: &[u32]) -> bool { self.defaulted.recognizes(tokens) }

	/// Converts the shared named-token workload into this LR artifact's IDs.
	pub fn tokens(&self, names: &[&str]) -> Vec<u32> {
		names.iter().map(|name| self.term_ids[*name]).collect()
	}

	pub fn packed_bytes(&self) -> usize { self.packed.retained_bytes() }

	pub fn displaced_bytes(&self) -> usize { self.displaced.retained_bytes() }

	pub fn defaulted_bytes(&self) -> usize { self.defaulted.retained_bytes() }

	pub fn ielr_counts(&self) -> (usize, usize, usize) {
		(self.map.states.len(), self.ielr.groups.len(), self.ielr.split_witnesses.len())
	}

	/// A small accepted stream used to keep execution benchmarks meaningful.
	pub fn sample(&self) -> &[u32] { &self.sample }

	/// Returns `(states, action slots, populated actions, goto slots)`.
	pub fn artifact_counts(&self) -> (usize, usize, usize, usize) {
		(
			self.map.states.len(),
			self.dense.action_slots(),
			self.map.action.len(),
			self.dense.goto_slots(),
		)
	}
}

/// Builds only canonical right-linear LR(1) state/action data for benchmarks.
pub fn build_lr_canonical_json() -> Lr1 {
	let source = parse_and_resolve(JSON_GRAMMAR).expect("benchmark grammar resolves");
	let grammar = lower(&source).expect("benchmark grammar lowers");
	let right_linear = right_linearize(&grammar.grammar);
	lr1::build(&right_linear.cfg)
}

/// Minimal dense-LR JSON plan for paired runtime benchmarks.
///
/// Unlike [`LrBenchmarkPlan`], this plan constructs no packed, displaced,
/// defaulted, or IELR artifacts. It is available only through the
/// `backend-bench` feature and is not part of the production parser API.
pub struct DenseLrBenchmarkPlan {
	dense: DenseLr1,
	term_ids: BTreeMap<String, u32>,
}

impl DenseLrBenchmarkPlan {
	/// Builds the dense LR(1) reference for the checked-in JSON grammar.
	pub fn json() -> Self { Self::from_grammar_source(JSON_GRAMMAR) }

	/// Builds a dense reference for an accepted benchmark grammar source.
	pub fn from_grammar_source(source: &str) -> Self {
		let source = parse_and_resolve(source).expect("benchmark grammar resolves");
		let grammar = lower(&source).expect("benchmark grammar lowers");
		let right_linear = right_linearize(&grammar.grammar);
		let canonical = lr1::build(&right_linear.cfg);
		let dense = DenseLr1::build(&canonical);
		let term_ids = right_linear.term_id.into_iter().collect();
		Self { dense, term_ids }
	}

	/// Runs one already-tokenized stream through the dense LR runtime.
	pub fn recognizes(&self, tokens: &[u32]) -> bool { self.dense.recognizes(tokens) }

	/// Converts authored terminal spellings to this plan's LR terminal IDs.
	/// Unknown names are programmer errors and panic, matching benchmark fixture
	/// construction in [`LrBenchmarkPlan::tokens`].
	pub fn tokens(&self, names: &[&str]) -> Vec<u32> {
		names.iter().map(|name| self.term_ids[*name]).collect()
	}

	/// Applies the benchmark's name-to-ID adapter into a reusable buffer before
	/// invoking dense LR, exposing token adaptation separately from the table loop.
	pub fn recognizes_names(&self, names: &[&str], scratch: &mut Vec<u32>) -> bool {
		scratch.clear();
		scratch.extend(names.iter().map(|name| self.term_ids[*name]));
		self.recognizes(scratch)
	}

	/// Runs the deterministic operation-count probe outside throughput timing.
	pub fn profile(&self, tokens: &[u32]) -> (bool, DenseLrProfile) {
		self.dense.recognizes_profiled(tokens)
	}
}

#[cfg(test)]
mod dense_lr_benchmark_plan_tests {
	use super::DenseLrBenchmarkPlan;

	#[test]
	fn minimal_dense_plan_recognizes_valid_and_rejects_invalid_json_streams() {
		let plan = DenseLrBenchmarkPlan::json();
		assert!(plan.recognizes(&plan.tokens(&["[", "true", ",", "false", "]"])));
		assert!(!plan.recognizes(&plan.tokens(&["[", "true", ",", "]"])));
	}

	#[test]
	fn arbitrary_benchmark_grammar_builds_a_dense_repetition_reference() {
		let plan = DenseLrBenchmarkPlan::from_grammar_source("axiom Run\n\nRun = \"a\" \"b\"*\n");
		assert!(plan.recognizes(&plan.tokens(&["a"])));
		assert!(plan.recognizes(&plan.tokens(&["a", "b", "b"])));
		assert!(!plan.recognizes(&plan.tokens(&["b"])));
	}
}
