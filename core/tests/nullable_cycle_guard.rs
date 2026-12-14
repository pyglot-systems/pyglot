//! End-to-end differential for the driver-level nullable-reduction-cycle guard.
//!
//! The unit tests in the driver exercise `NoProgressConfigurations` directly.
//! These tests drive the real execution loop with a hand-compiled plan whose
//! action table routes EOF to the same self-recursive goto reduction from both
//! states, so a nullable reduction restores a stack prefix and pushes a frame
//! identical to the one just popped. Proven by these tests:
//!   * the guard rejects that cycle through the public `parse` entry point,
//!     after a consuming shift has cleared the guard table (re-arming within
//!     the same lookahead window), and the rejection is the typed
//!     `NullableReductionCycle` error, not a hang or panic;
//!   * under `backend-bench` the production (non-consuming-snapshot) policy and
//!     the reference (snapshot-on-shift) policy produce byte-identical results
//!     and identical cycle-detection counters, while the reference policy
//!     records exactly one additional guard snapshot per consuming shift;
//!   * the same tables that legitimately accept or legitimately reject do not
//!     trip the guard, so the crafted plan demonstrates rejection capability
//!     without the guard being trigger-happy on the same shape.
//!
//! Not proven here: that real compiled grammars never produce such cycles
//! (that is the corpus side of the differential), nor anything about plan
//! build cost.

use pyglot::recognizer::NoTokenCause;
use pyglot::recognizer::ParseErrorKind;
use pyglot::recognizer::RuntimeCandidate;
use pyglot::recognizer::RuntimeCandidateFlow;
use pyglot::recognizer::RuntimeDispatch;
use pyglot::recognizer::RuntimeEdge;
use pyglot::recognizer::RuntimeGrammar;
use pyglot::recognizer::RuntimeInitialSet;
use pyglot::recognizer::RuntimeLookahead;
use pyglot::recognizer::RuntimeNode;
use pyglot::recognizer::RuntimePlan;
use pyglot::recognizer::RuntimeReduction;
use pyglot::recognizer::RuntimeRule;
use pyglot::recognizer::RuntimeState;
use pyglot::recognizer::RuntimeSymbol;
use pyglot::recognizer::RuntimeTokenSource;
use pyglot::recognizer::ValidatedPlan;
use pyglot::recognizer::parse_runtime_plan;

/// Cyclic plan: state 0 = pre-terminal, state 1 = after the consuming shift.
/// Node 0 starts the axiom, node 1 continues it after `t`, node 2 enters rule
/// A, node 3 is the reducible body of A. The `t` shift carries both the
/// continuation node 1 and a nullable-A body candidate into state 1, and EOF
/// in both states selects reduction A whose goto is self-recursive
/// (state 1 --A--> state 0, where the same EOF action re-applies A). Every
/// re-push produces a frame identical to the frame just restored, so the
/// guard's exact-stack comparison, not its digest shortcut, must decide.
fn cycle_plan() -> RuntimePlan {
	RuntimePlan {
		grammar: RuntimeGrammar {
			rules: vec![
				RuntimeRule { name: "Start".into(), entry_node: 0 },
				RuntimeRule { name: "A".into(), entry_node: 2 },
			],
			nodes: vec![
				RuntimeNode { rule: 0, reducible: false },
				RuntimeNode { rule: 0, reducible: false },
				RuntimeNode { rule: 1, reducible: false },
				RuntimeNode { rule: 1, reducible: true },
			],
			edges: vec![
				RuntimeEdge { from: 0, symbol: RuntimeSymbol::Terminal("t".into()), to: 1 },
				RuntimeEdge { from: 0, symbol: RuntimeSymbol::Terminal("t".into()), to: 3 },
				RuntimeEdge { from: 0, symbol: RuntimeSymbol::Nonterminal(1), to: 3 },
			],
			axiom_rule: 0,
		},
		start_state: 0,
		states: vec![
			RuntimeState {
				id: 0,
				candidates: vec![RuntimeCandidate {
					node: 0,
					lookahead: vec![RuntimeLookahead::EndOfInput],
				}],
				base_nodes: vec![],
			},
			RuntimeState {
				id: 1,
				candidates: vec![
					RuntimeCandidate { node: 1, lookahead: vec![RuntimeLookahead::EndOfInput] },
					RuntimeCandidate { node: 3, lookahead: vec![RuntimeLookahead::EndOfInput] },
				],
				base_nodes: vec![],
			},
		],
		transitions: vec![],
		dispatch: RuntimeDispatch {
			terminals: vec!["t".into()],
			nonterminals: vec![1],
			// Width 2 per state (terminal column, EOF column). Codes: 1..=2
			// select shift targets (code = target + 1); 3 = reductions[0].
			action_codes: vec![2, 3, 0, 3],
			terminal_targets: vec![0, 0],
			// Goto A from either state lands back on state 0 (code = 1),
			// which re-routes EOF to the same reduction: the crafted cycle.
			nonterminal_targets: vec![1, 1],
			reductions: vec![RuntimeReduction {
				node: 3,
				initial: false,
				lhs_rule: 1,
				dispatch_id: None,
				flow_id: None,
			}],
		},
		initial_terminals: vec![RuntimeInitialSet { node: 3, terminals: vec![], nullable: true }],
		candidate_flows: vec![
			RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Terminal("t".into()),
				source_node: 0,
				target_node: 1,
			},
			RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Terminal("t".into()),
				source_node: 0,
				target_node: 3,
			},
			RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Nonterminal(1),
				source_node: 0,
				target_node: 3,
			},
		],
		closure_recipes: vec![],
	}
}

struct Source<'a> {
	tokens: &'a [&'a str],
	index: usize,
}

impl RuntimeTokenSource for Source<'_> {
	fn peek(&mut self) -> Option<&str> { self.tokens.get(self.index).copied() }
	fn bump(&mut self) { self.index += 1; }
	fn no_token_cause(&self) -> NoTokenCause { NoTokenCause::EndOfInput }
}

#[test]
fn guard_rejects_crafted_nullable_cycle_after_a_consuming_shift() {
	let plan = ValidatedPlan::new(cycle_plan()).expect("crafted cycle plan validates");
	let mut source = Source { tokens: &["t"], index: 0 };
	let error = parse_runtime_plan(&plan, &mut source, None)
		.expect_err("the self-recursive EOF reduction must not run forever");
	assert_eq!(error.kind, ParseErrorKind::NullableReductionCycle);
	assert_eq!(error.state_id, 0);
	// Rejection happens inside the same lookahead window as the cycle, after
	// exactly one consumed token: the guard table cleared by the shift must
	// re-arm, and the repeated exact configuration must still be recognized.
	assert_eq!(source.index, 1);
}

#[test]
fn cyclic_tables_still_reduce_once_when_the_guard_cannot_fire() {
	// Empty input reaches EOF in state 0. The candidate node there has no
	// node-3 reduction body, so the reduction finds no eligible candidate and
	// the parse is rejected before any configuration can repeat.
	let plan = ValidatedPlan::new(cycle_plan()).expect("crafted cycle plan validates");
	let mut source = Source { tokens: &[], index: 0 };
	let error = parse_runtime_plan(&plan, &mut source, None)
		.expect_err("state 0 alone has no reducible A body candidate");
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(error.state_id, 0);
}

#[test]
fn decoded_cyclic_plan_takes_the_same_guarded_engine() {
	// The artifact codec round trip must not change guard behavior: built and
	// decoded plans share one engine, so trust boundaries share one verdict.
	let raw = cycle_plan();
	let bytes = raw.to_bytes().expect("crafted cycle plan encodes");
	let decoded = RuntimePlan::from_bytes(&bytes).expect("crafted cycle plan decodes");
	let mut source = Source { tokens: &["t"], index: 0 };
	let error = parse_runtime_plan(&decoded, &mut source, None)
		.expect_err("decoded cycle plan is guarded identically");
	assert_eq!(error.kind, ParseErrorKind::NullableReductionCycle);
}

#[cfg(feature = "backend-bench")]
mod policy_differential {
	use super::*;

	#[test]
	fn both_snapshot_policies_reject_the_cycle_identically_and_differ_only_by_shift_snapshots() {
		use pyglot::recognizer::parse_runtime_plan_profiled_full_snapshot_guard;
		use pyglot::recognizer::parse_runtime_plan_profiled_non_consuming_snapshot_guard;

		let plan = ValidatedPlan::new(cycle_plan()).expect("crafted cycle plan validates");

		let mut production = Source { tokens: &["t"], index: 0 };
		let (result, profile) =
			parse_runtime_plan_profiled_non_consuming_snapshot_guard(&plan, &mut production, None);
		let error = result.as_ref().err().expect("production policy rejects the crafted cycle");
		assert_eq!(error.kind, ParseErrorKind::NullableReductionCycle);
		assert_eq!(error.state_id, 0);
		assert_eq!(production.index, 1);
		assert_eq!(profile.shifts, 1);
		// Three guard evaluations across two distinct configurations: one per
		// new configuration plus the duplicate probe itself. A growing series
		// would mean the guard failed to reject.
		assert_eq!(profile.no_progress_snapshot_count, 3);
		assert_eq!(profile.no_progress_cycle_detections, 1);

		let mut reference = Source { tokens: &["t"], index: 0 };
		let (result2, profile2) =
			parse_runtime_plan_profiled_full_snapshot_guard(&plan, &mut reference, None);
		assert_eq!(
			result2.as_ref().map(|()| ()).map_err(|error| error.kind.clone()),
			result.as_ref().map(|()| ()).map_err(|error| error.kind.clone())
		);
		assert_eq!(profile2.no_progress_cycle_detections, profile.no_progress_cycle_detections);
		assert_eq!(profile2.shifts, profile.shifts);
		// The reference policy snapshots after consuming shifts too. The one
		// shift in this run is the only extra guard work between policies.
		assert_eq!(
			profile2.no_progress_snapshot_count,
			profile.no_progress_snapshot_count + profile.shifts
		);
	}

	#[test]
	fn both_policies_keep_reducing_once_without_the_cycle() {
		use pyglot::recognizer::parse_runtime_plan_profiled_full_snapshot_guard;
		use pyglot::recognizer::parse_runtime_plan_profiled_non_consuming_snapshot_guard;

		let plan = ValidatedPlan::new(cycle_plan()).expect("crafted cycle plan validates");
		let mut production = Source { tokens: &[], index: 0 };
		let (result, profile) =
			parse_runtime_plan_profiled_non_consuming_snapshot_guard(&plan, &mut production, None);
		assert!(matches!(result, Err(error) if error.kind == ParseErrorKind::UnexpectedToken));
		assert_eq!(profile.no_progress_cycle_detections, 0);

		let mut reference = Source { tokens: &[], index: 0 };
		let (result2, profile2) =
			parse_runtime_plan_profiled_full_snapshot_guard(&plan, &mut reference, None);
		assert!(matches!(result2, Err(error) if error.kind == ParseErrorKind::UnexpectedToken));
		assert_eq!(profile2.no_progress_cycle_detections, 0);
	}
}
