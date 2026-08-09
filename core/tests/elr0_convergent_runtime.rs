//! Generated-pilot coverage for conflict-free convergent ELR(0) transitions.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::driver::{
	RuntimeEvent, RuntimeEventKind, RuntimeObserver, recognize_elr0,
	recognize_elr0_with_runtime_observer,
};
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::elr0::pilot_graph::PilotGraph;
use pyglot::pilot::types::{
	NodeId, ParseError, ParseErrorKind, ParseEvent, ParseObserver, RuleId, TokenSource,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Test token source that records actual consumption independently of callbacks.
struct VecTokenSource {
	tokens: Vec<SimpleSymbol>,
	position: usize,
	bumps: usize,
}

impl VecTokenSource {
	fn new(tokens: Vec<SimpleSymbol>) -> Self { Self { tokens, position: 0, bumps: 0 } }
}

impl TokenSource for VecTokenSource {
	fn peek(&self) -> Option<pyglot::pilot::TerminalSymbol> {
		let symbol: Option<SimpleSymbol> = self.tokens.get(self.position).cloned();
		symbol.map(|symbol| {
			pyglot::pilot::TerminalSymbol::from_terminal(symbol)
				.expect("TokenSource fixture contains only authored terminals")
		})
	}

	fn bump(&mut self) {
		self.position += 1;
		self.bumps += 1;
	}
}

/// One exact parser-observer callback in the test transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
	Shift(String),
	Reduce(RuleId),
	Accept,
	Error(ParseErrorKind),
}

/// Ordered observer transcript used to assert semantic callback order.
#[derive(Default)]
struct Events(Vec<Event>);

impl ParseObserver for Events {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::TerminalRead { terminal, .. } => {
				self.0.push(Event::Shift(terminal.name().to_string()));
			}
			ParseEvent::ProductionReduced { rule, .. } => self.0.push(Event::Reduce(rule)),
			ParseEvent::Accepted => self.0.push(Event::Accept),
			ParseEvent::Failed { error } => self.0.push(Event::Error(error.kind.clone())),
		}
	}
}

/// A non-trace runtime observer proving events are emitted through the public
/// observer abstraction rather than through `RuntimeTrace`-specific code.
#[derive(Default)]
struct RuntimeEvents(Vec<RuntimeEventKind>);

impl RuntimeObserver for RuntimeEvents {
	fn on_event(&mut self, event: RuntimeEvent<'_>) { self.0.push(event.kind()); }
}

#[derive(Default)]
struct ReductionStateEvents {
	selected: Vec<(RuleId, u32)>,
	restored: Vec<(RuleId, u32)>,
	committed: Vec<(RuleId, u32)>,
}

impl RuntimeObserver for ReductionStateEvents {
	fn on_event(&mut self, event: RuntimeEvent<'_>) {
		match event {
			RuntimeEvent::ReductionSelected { state_id, action, .. } => {
				self.selected.push((action.rule, state_id));
			}
			RuntimeEvent::CallerRestorationCompleted { state_id, action, .. } => {
				self.restored.push((action.rule, state_id));
			}
			RuntimeEvent::ReductionCommitted { state_id, action } => {
				self.committed.push((action.rule, state_id));
			}
			_ => {}
		}
	}
}

#[derive(Clone, Default)]
struct OrderedEvents(Rc<RefCell<Vec<String>>>);

impl OrderedEvents {
	fn push(&self, event: impl Into<String>) { self.0.borrow_mut().push(event.into()); }
	fn transcript(&self) -> Vec<String> { self.0.borrow().clone() }
}

impl ParseObserver for OrderedEvents {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::TerminalRead { .. } => self.push("parser.shift"),
			ParseEvent::ProductionReduced { .. } => self.push("parser.reduce"),
			ParseEvent::Accepted => self.push("parser.accept"),
			ParseEvent::Failed { .. } => self.push("parser.error"),
		}
	}
}

struct OrderedRuntimeEvents(OrderedEvents);

impl RuntimeObserver for OrderedRuntimeEvents {
	fn on_event(&mut self, event: RuntimeEvent<'_>) {
		self.0.push(format!("runtime.{:?}", event.kind()));
	}
}

/// Compact grammar-node constructor for fixture graphs.
fn node(symbol: &SimpleSymbol, node_id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), node_id, reducible))
}

// Grammar:
//   S -> A "b"
//   A recognizes "x" "a" through two paths that converge before reduction.
//
// Pilot shape:
//                /-> A1 --\
//   A0 --"x"---           --"a"--> A3(final)
//                \-> A2 --/
//
// After "x", A1 and A2 are active base candidates. The "a" transition carries
// two source mappings to the same A3 kernel item.
//
// Purpose: preserve both mapping-derived origins through convergence and restore
// one equivalent A caller before shifting "b".
fn convergent_pilot() -> (PilotGraph, SimpleSymbol, SimpleSymbol, SimpleSymbol, RuleId, RuleId) {
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let x = SimpleSymbol::terminal("x");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	s_rule.add_node(node(&s, 1, false)).unwrap();
	s_rule.add_node(node(&s, 2, true)).unwrap();
	let mut a_rule = BasicGrammarRule::new("A", node(&a_nt, 10, false)).unwrap();
	a_rule.add_node(node(&a_nt, 11, false)).unwrap();
	a_rule.add_node(node(&a_nt, 12, false)).unwrap();
	a_rule.add_node(node(&a_nt, 13, true)).unwrap();
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let s_rule_id = grammar.add_rule(&s, s_rule).unwrap();
	let a_rule_id = grammar.add_rule(&a_nt, a_rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	for (from, symbol, to) in [(NodeId(0), a_nt, NodeId(1)), (NodeId(1), b.clone(), NodeId(2))] {
		grammar
			.add_edge(GrammarNodeKey::new(s_rule_id, from), symbol, GrammarNodeKey::new(s_rule_id, to))
			.unwrap();
	}
	for (from, to) in [(NodeId(10), NodeId(11)), (NodeId(10), NodeId(12))] {
		grammar
			.add_edge(GrammarNodeKey::new(a_rule_id, from), x.clone(), GrammarNodeKey::new(a_rule_id, to))
			.unwrap();
	}
	for from in [NodeId(11), NodeId(12)] {
		grammar
			.add_edge(
				GrammarNodeKey::new(a_rule_id, from),
				a.clone(),
				GrammarNodeKey::new(a_rule_id, NodeId(13)),
			)
			.unwrap();
	}
	(build_elr_0(&grammar), x, a, b, s_rule_id, a_rule_id)
}

/// Runs a fixture and returns its result, actual token consumption, and callbacks.
fn run(
	pilot: &PilotGraph,
	tokens: Vec<SimpleSymbol>,
) -> (Result<(), ParseError>, VecTokenSource, Events) {
	let mut tokens = VecTokenSource::new(tokens);
	let mut events = Events::default();
	let result = recognize_elr0(pilot, &mut tokens, Some(&mut events));
	(result, tokens, events)
}

// Zero-progress grammar-graph shapes:
//   direct: S0 --A--> S0; A10 --A--> A10
//   mutual: S0 --A--> S0; A10 --B--> A10; B20 --A--> B20
//
// Closure activation revisits call positions without input. Ancestry pruning
// reaches a finite fixed point; with no base terminal, parsing ends at EarlyEof.
fn recursive_pilot(mutual: bool) -> PilotGraph {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::non_terminal("A");
	let b = SimpleSymbol::non_terminal("B");
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let s_rule =
		grammar.add_rule(&s, BasicGrammarRule::new("S", node(&s, 0, false)).unwrap()).unwrap();
	let a_rule =
		grammar.add_rule(&a, BasicGrammarRule::new("A", node(&a, 10, false)).unwrap()).unwrap();
	let b_rule = if mutual {
		Some(grammar.add_rule(&b, BasicGrammarRule::new("B", node(&b, 20, false)).unwrap()).unwrap())
	} else {
		None
	};
	grammar.set_axiom(&s).unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(s_rule, NodeId(0)),
			a.clone(),
			GrammarNodeKey::new(s_rule, NodeId(0)),
		)
		.unwrap();
	if let Some(b_rule) = b_rule {
		grammar
			.add_edge(
				GrammarNodeKey::new(a_rule, NodeId(10)),
				b.clone(),
				GrammarNodeKey::new(a_rule, NodeId(10)),
			)
			.unwrap();
		grammar
			.add_edge(GrammarNodeKey::new(b_rule, NodeId(20)), a, GrammarNodeKey::new(b_rule, NodeId(20)))
			.unwrap();
	} else {
		grammar
			.add_edge(GrammarNodeKey::new(a_rule, NodeId(10)), a, GrammarNodeKey::new(a_rule, NodeId(10)))
			.unwrap();
	}
	build_elr_0(&grammar)
}

// Grammar:
//   S -> A
//   A -> "x" A | "y"
//
// Runtime shape: each x suspends another A caller; y reaches the base final,
// then A reductions unwind outward. This separates recursive stack growth after
// input progress from zero-consumption closure activation.
fn finite_recursive_pilot() -> (PilotGraph, SimpleSymbol, SimpleSymbol, RuleId, RuleId) {
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let x = SimpleSymbol::terminal("x");
	let y = SimpleSymbol::terminal("y");
	let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	s_rule.add_node(node(&s, 1, true)).unwrap();
	let mut a_rule = BasicGrammarRule::new("A", node(&a_nt, 10, false)).unwrap();
	a_rule.add_node(node(&a_nt, 11, false)).unwrap();
	a_rule.add_node(node(&a_nt, 12, true)).unwrap();
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let s_rule = grammar.add_rule(&s, s_rule).unwrap();
	let a_rule = grammar.add_rule(&a_nt, a_rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(s_rule, NodeId(0)),
			a_nt.clone(),
			GrammarNodeKey::new(s_rule, NodeId(1)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(a_rule, NodeId(10)),
			x.clone(),
			GrammarNodeKey::new(a_rule, NodeId(11)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(a_rule, NodeId(11)),
			a_nt,
			GrammarNodeKey::new(a_rule, NodeId(12)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(a_rule, NodeId(10)),
			y.clone(),
			GrammarNodeKey::new(a_rule, NodeId(12)),
		)
		.unwrap();
	(build_elr_0(&grammar), x, y, s_rule, a_rule)
}

// Pilot shape after "x":
//   S1 --A--> S3
//   S2 --A--> S3
//
// Both active callers enter A. Its single final item therefore restores two
// incompatible caller origins; reduction must report AmbiguousReduction rather
// than guess which predecessor/LHS goto to use.
fn ambiguous_caller_pilot() -> (PilotGraph, SimpleSymbol, SimpleSymbol) {
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let x = SimpleSymbol::terminal("x");
	let a = SimpleSymbol::terminal("a");
	let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	for node_id in 1..=3 {
		s_rule.add_node(node(&s, node_id, node_id == 3)).unwrap();
	}
	let mut a_rule = BasicGrammarRule::new("A", node(&a_nt, 10, false)).unwrap();
	a_rule.add_node(node(&a_nt, 11, true)).unwrap();
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let s_rule = grammar.add_rule(&s, s_rule).unwrap();
	let a_rule = grammar.add_rule(&a_nt, a_rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	for to in [NodeId(1), NodeId(2)] {
		grammar
			.add_edge(GrammarNodeKey::new(s_rule, NodeId(0)), x.clone(), GrammarNodeKey::new(s_rule, to))
			.unwrap();
	}
	for from in [NodeId(1), NodeId(2)] {
		grammar
			.add_edge(
				GrammarNodeKey::new(s_rule, from),
				a_nt.clone(),
				GrammarNodeKey::new(s_rule, NodeId(3)),
			)
			.unwrap();
	}
	grammar
		.add_edge(
			GrammarNodeKey::new(a_rule, NodeId(10)),
			a.clone(),
			GrammarNodeKey::new(a_rule, NodeId(11)),
		)
		.unwrap();
	(build_elr_0(&grammar), x, a)
}

/// Locates the generated post-"x" convergent "a" edge for structural checks.
fn convergent_a_edge(pilot: &PilotGraph, x: &SimpleSymbol, a: &SimpleSymbol) -> usize {
	let after_x = pilot.transition_edge(pilot.start_state_id(), x).unwrap().to;
	pilot
		.edges
		.iter()
		.position(|edge| edge.from == after_x && edge.payload.symbol == *a)
		.expect("state after x must have the convergent a transition")
}

// Direct self-call closure cycle: no token, reduction, or accept callback occurs.
#[test]
fn direct_recursive_closure_has_a_finite_result() {
	let (result, tokens, events) = run(&recursive_pilot(false), vec![]);
	assert_eq!(result.unwrap_err().kind, ParseErrorKind::EarlyEof);
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(ParseErrorKind::EarlyEof)]);
}

// Mutual closure cycle has the same finite no-progress boundary.
#[test]
fn mutual_recursive_closure_has_a_finite_result() {
	let (result, tokens, events) = run(&recursive_pilot(true), vec![]);
	assert_eq!(result.unwrap_err().kind, ParseErrorKind::EarlyEof);
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(ParseErrorKind::EarlyEof)]);
}

// The generated post-"x" "a" edge preserves two base-source mappings to one
// A3 final kernel item; this structural evidence is independent of parsing.
#[test]
fn generated_pilot_exposes_two_origins_for_the_convergent_transition() {
	let (pilot, x, a, _b, _s_rule, a_rule) = convergent_pilot();
	let edge_index = convergent_a_edge(&pilot, &x, &a);
	let edge = &pilot.edges[edge_index];
	assert_eq!(edge.payload.vms_surjunctive_mappings.len(), 2);
	let mappings = &edge.payload.vms_surjunctive_mappings;
	assert!(mappings.iter().all(|mapping| mapping.is_from_base_item));
	assert_eq!(mappings[0].target_candidate_item_id, mappings[1].target_candidate_item_id);
	assert_ne!(mappings[0].source_candidate_item_number, mappings[1].source_candidate_item_number);
	for mapping in mappings {
		let source = &pilot.states[edge.from].base_items.items[mapping.source_candidate_item_number];
		let target = &pilot.states[edge.to].base_items.items[mapping.target_candidate_item_id];
		assert_eq!(source.key.rule, a_rule);
		assert!(matches!(source.key.node, NodeId(11) | NodeId(12)));
		assert_eq!(target.key.rule, a_rule);
		assert_eq!(target.key.node, NodeId(13));
	}
}

// Input: "x" "a" "b". Both origins converge, reduce A once, then continue
// through b to reduce and accept S.
#[test]
fn convergent_origins_reduce_back_to_the_a_caller() {
	let (pilot, x, a, b, s_rule, a_rule) = convergent_pilot();
	let (result, tokens, events) = run(&pilot, vec![x, a, b]);
	assert!(result.is_ok());
	assert_eq!(tokens.bumps, 3, "each terminal is consumed exactly once");
	assert_eq!(
		events.0,
		[
			Event::Shift("x".to_string()),
			Event::Shift("a".to_string()),
			Event::Reduce(a_rule),
			Event::Shift("b".to_string()),
			Event::Reduce(s_rule),
			Event::Accept,
		]
	);
}

// The observed and ordinary runs share the same derivation events and token
// consumption. Runtime events expose terminal propagation/closure before the
// derivation `ParseEvent::TerminalRead` and token consumption, then restoration,
// committed reduction, and goto completion in their semantic order.
#[test]
fn runtime_observer_emits_the_shared_shift_and_reduction_lifecycle() {
	let (pilot, x, a, b, s_rule, a_rule) = convergent_pilot();
	let input = vec![x.clone(), a.clone(), b.clone()];
	let (ordinary_result, ordinary_tokens, ordinary_events) = run(&pilot, input.clone());
	let mut tokens = VecTokenSource::new(input);
	let mut parser_events = Events::default();
	let mut runtime_events = RuntimeEvents::default();
	let observed_result = recognize_elr0_with_runtime_observer(
		&pilot,
		&mut tokens,
		Some(&mut parser_events),
		Some(&mut runtime_events),
	);

	assert!(ordinary_result.is_ok());
	assert!(observed_result.is_ok());
	assert_eq!(tokens.bumps, ordinary_tokens.bumps);
	assert_eq!(parser_events.0, ordinary_events.0);
	assert_eq!(
		runtime_events.0,
		[
			RuntimeEventKind::ShiftSelected,
			RuntimeEventKind::MappingPropagationCompleted,
			RuntimeEventKind::ClosureCompleted,
			RuntimeEventKind::TokenConsumed,
			RuntimeEventKind::ShiftSelected,
			RuntimeEventKind::MappingPropagationCompleted,
			RuntimeEventKind::ClosureCompleted,
			RuntimeEventKind::TokenConsumed,
			RuntimeEventKind::ReductionSelected,
			RuntimeEventKind::CallerRestorationStarted,
			RuntimeEventKind::CallerRestorationCompleted,
			RuntimeEventKind::ReductionCommitted,
			RuntimeEventKind::ShiftSelected,
			RuntimeEventKind::MappingPropagationCompleted,
			RuntimeEventKind::ClosureCompleted,
			RuntimeEventKind::ReductionGotoCompleted,
			RuntimeEventKind::ShiftSelected,
			RuntimeEventKind::MappingPropagationCompleted,
			RuntimeEventKind::ClosureCompleted,
			RuntimeEventKind::TokenConsumed,
			RuntimeEventKind::ReductionSelected,
			RuntimeEventKind::ReductionCommitted,
			RuntimeEventKind::Accepted,
		]
	);
	assert_eq!(parser_events.0.last(), Some(&Event::Accept));
	assert_eq!(
		parser_events.0,
		[
			Event::Shift("x".to_string()),
			Event::Shift("a".to_string()),
			Event::Reduce(a_rule),
			Event::Shift("b".to_string()),
			Event::Reduce(s_rule),
			Event::Accept,
		]
	);
}

#[test]
fn runtime_events_have_exact_parser_observer_ordering() {
	let (pilot, x, a, b, _s_rule, _a_rule) = convergent_pilot();
	let mut tokens = VecTokenSource::new(vec![x, a, b]);
	let transcript = OrderedEvents::default();
	let mut parser_observer = transcript.clone();
	let mut runtime_observer = OrderedRuntimeEvents(transcript.clone());

	assert!(
		recognize_elr0_with_runtime_observer(
			&pilot,
			&mut tokens,
			Some(&mut parser_observer),
			Some(&mut runtime_observer),
		)
		.is_ok()
	);

	assert_eq!(
		transcript.transcript(),
		[
			"runtime.ShiftSelected",
			"runtime.MappingPropagationCompleted",
			"runtime.ClosureCompleted",
			"parser.shift",
			"runtime.TokenConsumed",
			"runtime.ShiftSelected",
			"runtime.MappingPropagationCompleted",
			"runtime.ClosureCompleted",
			"parser.shift",
			"runtime.TokenConsumed",
			"runtime.ReductionSelected",
			"runtime.CallerRestorationStarted",
			"runtime.CallerRestorationCompleted",
			"parser.reduce",
			"runtime.ReductionCommitted",
			"runtime.ShiftSelected",
			"runtime.MappingPropagationCompleted",
			"runtime.ClosureCompleted",
			"runtime.ReductionGotoCompleted",
			"runtime.ShiftSelected",
			"runtime.MappingPropagationCompleted",
			"runtime.ClosureCompleted",
			"parser.shift",
			"runtime.TokenConsumed",
			"runtime.ReductionSelected",
			"parser.reduce",
			"runtime.ReductionCommitted",
			"parser.accept",
			"runtime.Accepted",
		]
		.iter()
		.map(|event| event.to_string())
		.collect::<Vec<_>>()
	);
}

#[test]
fn reduction_committed_state_identifies_the_committing_state() {
	let (pilot, x, a, b, s_rule, a_rule) = convergent_pilot();
	let mut tokens = VecTokenSource::new(vec![x, a, b]);
	let mut runtime_events = ReductionStateEvents::default();

	assert!(
		recognize_elr0_with_runtime_observer(&pilot, &mut tokens, None, Some(&mut runtime_events))
			.is_ok()
	);

	let selected_state = |rule| {
		runtime_events
			.selected
			.iter()
			.find_map(|(selected_rule, state)| (*selected_rule == rule).then_some(*state))
			.expect("fixture selects the rule")
	};
	let restored_state = |rule| {
		runtime_events
			.restored
			.iter()
			.find_map(|(restored_rule, state)| (*restored_rule == rule).then_some(*state))
			.expect("fixture restores the non-axiom rule")
	};
	let committed_state = |rule| {
		runtime_events
			.committed
			.iter()
			.find_map(|(committed_rule, state)| (*committed_rule == rule).then_some(*state))
			.expect("fixture commits the rule")
	};

	assert_eq!(committed_state(a_rule), restored_state(a_rule));
	assert_eq!(committed_state(s_rule), selected_state(s_rule));
}

// Two active callers reach the same A reduction, but restore incompatible
// predecessors. The runtime must publish the conflict evidence and failure
// without pretending that a semantic reduction committed or a goto completed.
#[test]
fn ambiguous_reduction_emits_conflict_then_failure_without_commit_or_goto() {
	let (pilot, x, a) = ambiguous_caller_pilot();
	let mut tokens = VecTokenSource::new(vec![x, a]);
	let mut parser_events = Events::default();
	let mut runtime_events = RuntimeEvents::default();
	let error = recognize_elr0_with_runtime_observer(
		&pilot,
		&mut tokens,
		Some(&mut parser_events),
		Some(&mut runtime_events),
	)
	.unwrap_err();

	assert_eq!(error.kind, ParseErrorKind::AmbiguousReduction);
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		parser_events.0,
		[
			Event::Shift("x".to_string()),
			Event::Shift("a".to_string()),
			Event::Error(ParseErrorKind::AmbiguousReduction),
		]
	);
	assert!(runtime_events.0.ends_with(&[
		RuntimeEventKind::ReductionSelected,
		RuntimeEventKind::CallerRestorationStarted,
		RuntimeEventKind::ConflictCreated,
		RuntimeEventKind::Failed,
	]));
	assert!(!runtime_events.0.contains(&RuntimeEventKind::ReductionCommitted));
	assert!(!runtime_events.0.contains(&RuntimeEventKind::ReductionGotoCompleted));
}

// Input: "x" "a" "z". A reduces once, then z remains unread where b is required.
#[test]
fn convergent_invalid_input_is_rejected_after_the_single_a_reduction() {
	let (pilot, x, a, _b, _s_rule, a_rule) = convergent_pilot();
	let (result, tokens, events) = run(&pilot, vec![x, a, SimpleSymbol::terminal("z")]);
	let error = result.unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(error.expected, ["b"]);
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		events.0,
		[
			Event::Shift("x".to_string()),
			Event::Shift("a".to_string()),
			Event::Reduce(a_rule),
			Event::Error(ParseErrorKind::UnexpectedToken),
		]
	);
}

/// Builds the transcript for input `"x"^depth "y"`: depth x shifts, one y
/// shift, depth + 1 outward A reductions, one S reduction, then acceptance.
fn recursive_events(depth: usize, s_rule: RuleId, a_rule: RuleId) -> Vec<Event> {
	let mut events = vec![Event::Shift("x".to_string()); depth];
	events.push(Event::Shift("y".to_string()));
	events.extend(std::iter::repeat_with(|| Event::Reduce(a_rule)).take(depth + 1));
	events.push(Event::Reduce(s_rule));
	events.push(Event::Accept);
	events
}

// Input: "x" "y".
//
// "x" enters one recursive A call. "y" reaches the base case; reductions then
// unwind the inner A, the outer A, and finally S before acceptance.
#[test]
fn finite_recursive_call_accepts_after_the_base_case() {
	let (pilot, x, y, s_rule, a_rule) = finite_recursive_pilot();
	let (result, tokens, events) = run(&pilot, vec![x, y]);
	assert!(result.is_ok());
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		events.0,
		[
			Event::Shift("x".to_string()),
			Event::Shift("y".to_string()),
			Event::Reduce(a_rule),
			Event::Reduce(a_rule),
			Event::Reduce(s_rule),
			Event::Accept,
		]
	);
}

// Exact transcripts for x^depth y at depths 0..=5 verify every unwind event.
#[test]
fn recursive_valid_depth_matrix_preserves_all_reductions() {
	let (pilot, x, y, s_rule, a_rule) = finite_recursive_pilot();
	for depth in 0..=5 {
		let mut input = vec![x.clone(); depth];
		input.push(y.clone());
		let (result, tokens, events) = run(&pilot, input);
		assert!(result.is_ok(), "depth {depth}");
		assert_eq!(tokens.bumps, depth + 1);
		assert_eq!(events.0, recursive_events(depth, s_rule, a_rule));
	}
}

// Depth 16 guards against hidden recursion caps or nondeterministic origins.
#[test]
fn recursive_depth_stress_through_sixteen_is_deterministic() {
	let (pilot, x, y, s_rule, a_rule) = finite_recursive_pilot();
	for depth in 0..=16 {
		let mut input = vec![x.clone(); depth];
		input.push(y.clone());
		let (result, tokens, events) = run(&pilot, input);
		assert!(result.is_ok(), "depth {depth}");
		assert_eq!(tokens.bumps, depth + 1);
		assert_eq!(events.0, recursive_events(depth, s_rule, a_rule));
	}
}

// Missing y reaches EOF after its x prefix; z remains unread after valid x input.
#[test]
fn recursive_invalid_streams_do_not_overconsume_or_accept() {
	let (pilot, x, _y, _s_rule, _a_rule) = finite_recursive_pilot();
	for depth in 1..=3 {
		let (result, tokens, events) = run(&pilot, vec![x.clone(); depth]);
		assert_eq!(result.unwrap_err().kind, ParseErrorKind::EarlyEof);
		assert_eq!(tokens.bumps, depth);
		let mut expected = vec![Event::Shift("x".to_string()); depth];
		expected.push(Event::Error(ParseErrorKind::EarlyEof));
		assert_eq!(events.0, expected);
	}
	let (result, tokens, events) = run(&pilot, vec![x.clone(), x, SimpleSymbol::terminal("z")]);
	assert_eq!(result.unwrap_err().kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		events.0,
		[
			Event::Shift("x".to_string()),
			Event::Shift("x".to_string()),
			Event::Error(ParseErrorKind::UnexpectedToken),
		]
	);
}

// Incompatible predecessor/goto actions must fail before choosing an A reduction.
#[test]
fn incompatible_reduction_origins_are_ambiguous_before_reduction_callbacks() {
	let (pilot, x, a) = ambiguous_caller_pilot();
	let (result, tokens, events) = run(&pilot, vec![x.clone(), a.clone()]);
	assert_eq!(result.unwrap_err().kind, ParseErrorKind::AmbiguousReduction);
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		events.0,
		[
			Event::Shift("x".to_string()),
			Event::Shift("a".to_string()),
			Event::Error(ParseErrorKind::AmbiguousReduction),
		]
	);
}

// Reordering or duplicating equivalent mappings preserves candidates and transcript.
#[test]
fn convergent_mapping_order_and_duplicates_do_not_change_runtime_behavior() {
	let (pilot, x, a, b, s_rule, a_rule) = convergent_pilot();
	let expected = [
		Event::Shift("x".to_string()),
		Event::Shift("a".to_string()),
		Event::Reduce(a_rule),
		Event::Shift("b".to_string()),
		Event::Reduce(s_rule),
		Event::Accept,
	];
	for duplicate in [false, true] {
		let mut reordered = pilot.clone();
		let edge_index = convergent_a_edge(&reordered, &x, &a);
		let edge = &mut reordered.edges[edge_index];
		edge.payload.vms_surjunctive_mappings.reverse();
		if duplicate {
			edge.payload.vms_surjunctive_mappings.push(edge.payload.vms_surjunctive_mappings[0].clone());
		}
		let (result, tokens, events) = run(&reordered, vec![x.clone(), a.clone(), b.clone()]);
		assert!(result.is_ok());
		assert_eq!(tokens.bumps, 3);
		assert_eq!(events.0, expected);
	}
}
