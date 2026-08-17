//! ELR(0) reduction/goto execution over real transition mappings.

use std::collections::HashSet;

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::grammar::{NodeId, RuleId};
use pyglot::graph::lookahead::BasicLookaheadSet;
use pyglot::graph::macro_state::{
	MacroState, MacroStateEdgePayload, MacroStateItem, VmsSurjunctiveMapping,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::driver::recognize_elr0;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::elr0::pilot_graph::{PilotEdge, PilotGraph};
use pyglot::pilot::types::{ItemKey, ParseErrorKind, ParseEvent, ParseObserver, TokenSource};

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

#[derive(Debug, PartialEq, Eq)]
enum Event {
	Shift(String),
	Reduce(ItemKey),
	Accept,
	Error(ParseErrorKind),
}

#[derive(Default)]
struct Events(Vec<Event>);

impl ParseObserver for Events {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::TerminalRead { terminal, .. } => {
				self.0.push(Event::Shift(terminal.name().to_string()));
			}
			ParseEvent::ProductionReduced { node, .. } => self.0.push(Event::Reduce(node)),
			ParseEvent::Accepted => self.0.push(Event::Accept),
			ParseEvent::Failed { error } => self.0.push(Event::Error(error.kind.clone())),
		}
	}
}

fn node(node_id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(node_id, reducible))
}

fn key(rule: RuleId, node: u32) -> ItemKey { ItemKey::new(rule, NodeId(node)) }

fn nested_pilot() -> (PilotGraph, SimpleSymbol, SimpleSymbol, RuleId, RuleId) {
	// S -> A "b"; A -> "a".
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");

	let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	s_rule.add_node(node(1, false)).unwrap();
	s_rule.add_node(node(2, true)).unwrap();
	let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
	a_rule.add_node(node(1, true)).unwrap();

	let mut grammar = BasicGrammar::new();
	let s_rule_id = grammar.add_rule(s_rule).unwrap();
	let a_rule_id = grammar.add_rule(a_rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(s_rule_id, NodeId(0)),
			a_nt,
			GrammarNodeKey::new(s_rule_id, NodeId(1)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(s_rule_id, NodeId(1)),
			b.clone(),
			GrammarNodeKey::new(s_rule_id, NodeId(2)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(a_rule_id, NodeId(0)),
			a.clone(),
			GrammarNodeKey::new(a_rule_id, NodeId(1)),
		)
		.unwrap();

	(build_elr_0(&grammar), a, b, s_rule_id, a_rule_id)
}

// Grammar:
//   S -> A | B
//   A -> "t"
//   B -> "t"
//
// Both closure calls are active at S's start.
//
// Generated pilot/runtime shape:
//   S start
//     |--activates--> A0 --"t"--> A1(final kernel/base item)
//     `--activates--> B0 --"t"--> B1(final kernel/base item)
//
// The builder-generated "t" transition activates two distinct reducible
// ItemKeys, so runtime action selection reports ReduceReduceConflict.
fn generated_reduce_reduce_pilot() -> (PilotGraph, SimpleSymbol, RuleId, RuleId) {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::non_terminal("A");
	let b = SimpleSymbol::non_terminal("B");
	let t = SimpleSymbol::terminal("t");
	let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	s_rule.add_node(node(1, true)).unwrap();
	let mut a_rule = BasicGrammarRule::new(a.clone(), node(0, false)).unwrap();
	a_rule.add_node(node(1, true)).unwrap();
	let mut b_rule = BasicGrammarRule::new(b.clone(), node(0, false)).unwrap();
	b_rule.add_node(node(1, true)).unwrap();
	let mut grammar = BasicGrammar::new();
	let s_rule_id = grammar.add_rule(s_rule).unwrap();
	let a_rule_id = grammar.add_rule(a_rule).unwrap();
	let b_rule_id = grammar.add_rule(b_rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	for (from, symbol, to) in [
		(
			GrammarNodeKey::new(s_rule_id, NodeId(0)),
			a.clone(),
			GrammarNodeKey::new(s_rule_id, NodeId(1)),
		),
		(
			GrammarNodeKey::new(s_rule_id, NodeId(0)),
			b.clone(),
			GrammarNodeKey::new(s_rule_id, NodeId(1)),
		),
		(
			GrammarNodeKey::new(a_rule_id, NodeId(0)),
			t.clone(),
			GrammarNodeKey::new(a_rule_id, NodeId(1)),
		),
		(
			GrammarNodeKey::new(b_rule_id, NodeId(0)),
			t.clone(),
			GrammarNodeKey::new(b_rule_id, NodeId(1)),
		),
	] {
		grammar.add_edge(from, symbol, to).unwrap();
	}
	(build_elr_0(&grammar), t, a_rule_id, b_rule_id)
}

fn base_origin_pilot()
-> (PilotGraph, SimpleSymbol, SimpleSymbol, SimpleSymbol, SimpleSymbol, RuleId, RuleId) {
	// S -> "x" A "b"; A -> "a".
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let x = SimpleSymbol::terminal("x");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	s_rule.add_node(node(1, false)).unwrap();
	s_rule.add_node(node(2, false)).unwrap();
	s_rule.add_node(node(3, true)).unwrap();
	let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
	a_rule.add_node(node(1, true)).unwrap();
	let mut grammar = BasicGrammar::new();
	let s_rule_id = grammar.add_rule(s_rule).unwrap();
	let a_rule_id = grammar.add_rule(a_rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	for (from, symbol, to) in [
		(NodeId(0), x.clone(), NodeId(1)),
		(NodeId(1), a_nt.clone(), NodeId(2)),
		(NodeId(2), b.clone(), NodeId(3)),
	] {
		grammar
			.add_edge(GrammarNodeKey::new(s_rule_id, from), symbol, GrammarNodeKey::new(s_rule_id, to))
			.unwrap();
	}
	grammar
		.add_edge(
			GrammarNodeKey::new(a_rule_id, NodeId(0)),
			a.clone(),
			GrammarNodeKey::new(a_rule_id, NodeId(1)),
		)
		.unwrap();
	(build_elr_0(&grammar), x, a, b, a_nt, s_rule_id, a_rule_id)
}

fn nullable_nested_pilot(
	with_prefix: bool,
) -> (PilotGraph, SimpleSymbol, SimpleSymbol, SimpleSymbol, SimpleSymbol, RuleId, RuleId) {
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let x = SimpleSymbol::terminal("x");
	let b = SimpleSymbol::terminal("b");
	let mut s_rule = BasicGrammarRule::new(s.clone(), node(10, false)).unwrap();
	let mut grammar = BasicGrammar::new();
	if with_prefix {
		s_rule.add_node(node(11, false)).unwrap();
		s_rule.add_node(node(12, false)).unwrap();
		s_rule.add_node(node(13, true)).unwrap();
	} else {
		s_rule.add_node(node(11, false)).unwrap();
		s_rule.add_node(node(12, true)).unwrap();
	}
	let a_rule = BasicGrammarRule::new(a_nt.clone(), node(7, true)).unwrap();
	let s_rule_id = grammar.add_rule(s_rule).unwrap();
	let a_rule_id = grammar.add_rule(a_rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	if with_prefix {
		for (from, symbol, to) in [
			(NodeId(10), x.clone(), NodeId(11)),
			(NodeId(11), a_nt.clone(), NodeId(12)),
			(NodeId(12), b.clone(), NodeId(13)),
		] {
			grammar
				.add_edge(GrammarNodeKey::new(s_rule_id, from), symbol, GrammarNodeKey::new(s_rule_id, to))
				.unwrap();
		}
	} else {
		grammar
			.add_edge(
				GrammarNodeKey::new(s_rule_id, NodeId(10)),
				a_nt.clone(),
				GrammarNodeKey::new(s_rule_id, NodeId(11)),
			)
			.unwrap();
		grammar
			.add_edge(
				GrammarNodeKey::new(s_rule_id, NodeId(11)),
				b.clone(),
				GrammarNodeKey::new(s_rule_id, NodeId(12)),
			)
			.unwrap();
	}
	(build_elr_0(&grammar), x, b, a_nt, s, s_rule_id, a_rule_id)
}

fn state_after_a(pilot: &PilotGraph, a: &SimpleSymbol) -> usize {
	pilot.transition_edge(pilot.start_state_id(), a).unwrap().to
}

#[test]
fn nested_nonterminal_reduces_before_following_terminal_shift() {
	let (pilot, a, b, s_rule, a_rule) = nested_pilot();
	let mut tokens = VecTokenSource::new(vec![a, b]);
	let mut events = Events::default();

	assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut events)).is_ok());
	assert_eq!(tokens.bumps, 2, "only terminal shifts may consume input");
	assert_eq!(
		events.0,
		[
			Event::Shift("a".to_string()),
			Event::Reduce(key(a_rule, 1)),
			Event::Shift("b".to_string()),
			Event::Reduce(key(s_rule, 2)),
			Event::Accept,
		]
	);
}

#[test]
fn base_origin_nested_reduction_uses_base_mapping_boundary() {
	let (pilot, x, a, b, a_nt, s_rule, a_rule) = base_origin_pilot();
	let after_x = state_after_a(&pilot, &x);
	let goto_a = pilot
		.edges
		.iter()
		.find(|edge| edge.from == after_x && edge.payload.symbol == a_nt)
		.expect("state after x must have the S -> x A goto");
	assert!(goto_a.payload.vms_surjunctive_mappings[0].is_from_base_item);

	let mut tokens = VecTokenSource::new(vec![x, a, b]);
	let mut events = Events::default();
	assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut events)).is_ok());
	assert_eq!(tokens.bumps, 3);
	assert_eq!(
		events.0,
		[
			Event::Shift("x".to_string()),
			Event::Shift("a".to_string()),
			Event::Reduce(key(a_rule, 1)),
			Event::Shift("b".to_string()),
			Event::Reduce(key(s_rule, 3)),
			Event::Accept,
		]
	);
}

#[test]
fn builder_produces_at_most_one_edge_per_state_and_symbol() {
	let (pilot, _x, _a, _b, _a_nt, _s_rule, _a_rule) = base_origin_pilot();
	let mut transitions = HashSet::new();
	for edge in &pilot.edges {
		assert!(
			transitions.insert((edge.from, edge.payload.symbol.clone())),
			"duplicate edge from state {} on {}",
			edge.from,
			edge.payload.symbol.name()
		);
	}
}

#[test]
fn builder_produced_shift_reduce_conflict_does_not_consume_lookahead() {
	// S accepts both "a" and "a" "b".
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	rule.add_node(node(1, true)).unwrap();
	rule.add_node(node(2, true)).unwrap();
	let mut grammar = BasicGrammar::new();
	let rule_id = grammar.add_rule(rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(rule_id, NodeId(0)),
			a.clone(),
			GrammarNodeKey::new(rule_id, NodeId(1)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(rule_id, NodeId(1)),
			b.clone(),
			GrammarNodeKey::new(rule_id, NodeId(2)),
		)
		.unwrap();
	let pilot = build_elr_0(&grammar);
	let state = state_after_a(&pilot, &a);
	assert_eq!(pilot.expected_terminals(state as u32), ["b"]);
	assert_eq!(pilot.reducible_items(state as u32).len(), 1);

	let mut tokens = VecTokenSource::new(vec![a, b]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(tokens.bumps, 1);
	assert_eq!(
		events.0,
		[Event::Shift("a".to_string()), Event::Error(ParseErrorKind::ShiftReduceConflict)]
	);
}

// Kernel and closure representations of the same final ItemKey denote one
// logical reduction, not two competing reductions.
#[test]
fn kernel_and_closure_duplicate_final_item_is_not_reduce_reduce_conflict() {
	let (pilot, a, _b, _s_rule, a_rule) = nested_pilot();
	let state = state_after_a(&pilot, &a);
	assert_eq!(pilot.states[state].base_items.items[0].key.rule, a_rule);
	assert!(
		pilot.states[state]
			.closure_items
			.items
			.iter()
			.any(|item| { item.key == pilot.states[state].base_items.items[0].key })
	);
	assert_eq!(pilot.reducible_items(state as u32).len(), 1);
}

// Initial closure activation needs A's symbol metadata before terminal
// propagation, so this corruption has zero bumps and an error-only transcript.
#[test]
fn missing_called_rule_symbol_metadata_errors_before_shifting() {
	let (mut pilot, a, _b, _s_rule, a_rule) = nested_pilot();
	pilot.rule_symbols.remove(&a_rule);
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(error.kind)]);
}

// Input: "a". Shift and semantic A reduction are valid; only following A/LHS
// goto target is corrupt, proving Shift, Reduce, then Error.
#[test]
fn non_empty_reduction_precedes_corrupt_lhs_goto_error() {
	let (mut pilot, a, _b, _s_rule, a_rule) = nested_pilot();
	pilot
		.edges
		.iter_mut()
		.find(|edge| edge.payload.symbol.name() == "A")
		.unwrap()
		.payload
		.vms_surjunctive_mappings[0]
		.target_candidate_item_id = 999;
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 1);
	assert_eq!(
		events.0,
		[Event::Shift("a".to_string()), Event::Reduce(key(a_rule, 1)), Event::Error(error.kind)]
	);
}

// Missing axiom identity fails root selection before input, unlike missing start.
#[test]
fn missing_axiom_rule_is_a_deterministic_corruption_error() {
	let (mut pilot, a, _b, _s_rule, _a_rule) = nested_pilot();
	pilot.axiom_rule = None;
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(error.kind)]);
	assert!(!events.0.contains(&Event::Accept));
}

// Axiom exists but its canonical start node is absent, before token consumption.
#[test]
fn missing_axiom_start_metadata_is_a_deterministic_corruption_error() {
	let (mut pilot, a, _b, s_rule, _a_rule) = nested_pilot();
	pilot.rule_start_nodes.remove(&s_rule);
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(error.kind)]);
}

// Called A has a symbol but no canonical start, before shift or reduction.
#[test]
fn missing_non_axiom_rule_start_metadata_errors_before_nullable_classification() {
	let (mut pilot, a, _b, _s_rule, a_rule) = nested_pilot();
	pilot.rule_start_nodes.remove(&a_rule);
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(error.kind.clone())]);
	assert!(!events.0.iter().any(|event| matches!(event, Event::Reduce(_))));
	assert!(!events.0.contains(&Event::Accept));
}

// Empty input reduces nullable A without consumption; only its following LHS goto
// target is corrupt, proving Reduce then Error.
#[test]
fn nullable_reduction_precedes_corrupt_lhs_goto_error() {
	let (mut pilot, _x, _b, _a_nt, _s, _s_rule, a_rule) = nullable_nested_pilot(false);
	pilot
		.edges
		.iter_mut()
		.find(|edge| edge.payload.symbol.name() == "A")
		.unwrap()
		.payload
		.vms_surjunctive_mappings[0]
		.target_candidate_item_id = 999;
	let mut tokens = VecTokenSource::new(vec![]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Reduce(key(a_rule, 7)), Event::Error(error.kind)]);
}

// A cannot activate without symbol metadata, so this fails before nullable
// reduction, unlike the deliberately post-reduction corrupt-goto case.
#[test]
fn missing_called_rule_symbol_metadata_errors_before_nullable_reduction() {
	let (mut pilot, _x, _b, _a_nt, _s, _s_rule, a_rule) = nullable_nested_pilot(false);
	pilot.rule_symbols.remove(&a_rule);
	let mut tokens = VecTokenSource::new(vec![]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(error.kind.clone())]);
	assert!(!events.0.contains(&Event::Accept));
}

#[test]
fn nullable_closure_nonterminal_reduces_without_consuming_lookahead() {
	let (pilot, _x, b, a_nt, _s, s_rule, a_rule) = nullable_nested_pilot(false);
	assert_eq!(pilot.rule_start_nodes[&a_rule], NodeId(7));
	assert!(
		pilot.reducible_items(0).iter().any(|item| item.rule == a_rule && item.node == NodeId(7))
	);
	let mut tokens = VecTokenSource::new(vec![b]);
	let mut events = Events::default();
	assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut events)).is_ok());
	assert_eq!(tokens.bumps, 1);
	assert_eq!(
		events.0,
		[
			Event::Reduce(key(a_rule, 7)),
			Event::Shift("b".to_string()),
			Event::Reduce(key(s_rule, 12)),
			Event::Accept,
		]
	);
	assert!(pilot.edges.iter().any(|edge| edge.payload.symbol == a_nt));
}

#[test]
fn nullable_base_origin_reduces_after_prefix_without_consuming_lookahead() {
	let (pilot, x, b, a_nt, _s, s_rule, a_rule) = nullable_nested_pilot(true);
	let after_x = state_after_a(&pilot, &x);
	let goto_a = pilot
		.edges
		.iter()
		.find(|edge| edge.from == after_x && edge.payload.symbol == a_nt)
		.expect("state after x must have the S -> x A goto");
	assert!(goto_a.payload.vms_surjunctive_mappings[0].is_from_base_item);
	let mut tokens = VecTokenSource::new(vec![x, b]);
	let mut events = Events::default();
	assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut events)).is_ok());
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		events.0,
		[
			Event::Shift("x".to_string()),
			Event::Reduce(key(a_rule, 7)),
			Event::Shift("b".to_string()),
			Event::Reduce(key(s_rule, 13)),
			Event::Accept,
		]
	);
}

#[test]
fn nullable_axiom_accepts_empty_input_after_reduction() {
	let s = SimpleSymbol::non_terminal("S");
	let mut grammar = BasicGrammar::new();
	let s_rule = grammar.add_rule(BasicGrammarRule::new(s.clone(), node(42, true)).unwrap()).unwrap();
	grammar.set_axiom(&s).unwrap();
	let pilot = build_elr_0(&grammar);
	assert_eq!(pilot.rule_start_nodes[&s_rule], NodeId(42));
	let mut tokens = VecTokenSource::new(vec![]);
	let mut events = Events::default();
	assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut events)).is_ok());
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Reduce(key(s_rule, 42)), Event::Accept]);
}

#[test]
fn nullable_axiom_rejects_unread_input_without_consuming_it() {
	let s = SimpleSymbol::non_terminal("S");
	let mut grammar = BasicGrammar::new();
	let s_rule = grammar.add_rule(BasicGrammarRule::new(s.clone(), node(42, true)).unwrap()).unwrap();
	grammar.set_axiom(&s).unwrap();
	let pilot = build_elr_0(&grammar);
	let mut tokens = VecTokenSource::new(vec![SimpleSymbol::terminal("x")]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(ParseErrorKind::UnexpectedToken)]);
	assert!(!events.0.contains(&Event::Accept));
	assert_eq!(pilot.rule_start_nodes[&s_rule], NodeId(42));
}

// This deliberately hand-constructed pathological pilot isolates runtime-cycle
// detection; it is not claimed to be emitted by the ELR(0) builder.
//
// Input: "t".
//
// R initially activates S. After shifting "t", the runtime loop is:
//
//   state-1 candidate configuration C
//     --nullable A reduction / A goto--> completed S
//     --S reduction / R -> S goto--> the same state-1 configuration C
//
// The base-origin A goto preserves the caller boundary. Recording the complete
// candidate configuration before semantic reduction detects the repeated
// no-progress configuration on the next visit.
#[test]
fn repeated_complete_nullable_configuration_is_rejected_without_looping() {
	let r = SimpleSymbol::non_terminal("R");
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::non_terminal("A");
	let token = SimpleSymbol::terminal("t");
	let r_rule = RuleId(0);
	let s_rule = RuleId(1);
	let a_rule = RuleId(2);
	let item = |rule, node, reducible| MacroStateItem {
		key: ItemKey { rule, node: NodeId(node) },
		reducible,
		lookaheads: BasicLookaheadSet::default(),
	};
	let mut pre = MacroState::new(0);
	pre.closure_items.push(item(r_rule, 0, false));
	pre.closure_items.push(item(s_rule, 10, false));
	let mut nullable = MacroState::new(1);
	nullable.base_items.push(item(s_rule, 11, false));
	nullable.closure_items.push(item(a_rule, 7, true));
	let mut completed = MacroState::new(2);
	completed.base_items.push(item(s_rule, 13, true));
	let edge = |from, to, symbol, source, is_from_base_item| PilotEdge {
		from,
		to,
		payload: MacroStateEdgePayload {
			symbol,
			vms_surjunctive_mappings: vec![VmsSurjunctiveMapping {
				target_candidate_item_id: 0,
				source_candidate_item_number: source,
				is_from_base_item,
			}],
		},
	};
	let pilot = PilotGraph {
		states: vec![pre, nullable, completed],
		edges: vec![
			edge(0, 1, token.clone(), 1, false),
			edge(1, 2, a.clone(), 0, true),
			edge(0, 1, s.clone(), 0, false),
		],
		axiom_rule: Some(r_rule),
		rule_symbols: [(r_rule, r), (s_rule, s), (a_rule, a)].into_iter().collect(),
		rule_start_nodes: [(r_rule, NodeId(0)), (s_rule, NodeId(10)), (a_rule, NodeId(7))]
			.into_iter()
			.collect(),
	};
	let mut tokens = VecTokenSource::new(vec![token]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::NullableReductionCycle);
	assert_eq!(tokens.bumps, 1);
	assert_eq!(
		events.0,
		[
			Event::Shift("t".to_string()),
			Event::Reduce(key(a_rule, 7)),
			Event::Reduce(key(s_rule, 13)),
			Event::Error(ParseErrorKind::NullableReductionCycle),
		]
	);
}

#[test]
fn unexpected_token_after_reduction_reports_once_without_consuming_it() {
	let (pilot, a, _b, _s_rule, a_rule) = nested_pilot();
	let unexpected = SimpleSymbol::terminal("x");
	let mut tokens = VecTokenSource::new(vec![a, unexpected]);
	let mut events = Events::default();

	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(error.expected, ["b"]);
	assert_eq!(tokens.bumps, 1);
	assert_eq!(
		events.0,
		[
			Event::Shift("a".to_string()),
			Event::Reduce(key(a_rule, 1)),
			Event::Error(ParseErrorKind::UnexpectedToken),
		]
	);
}

#[test]
fn early_eof_after_reduction_reports_expected_terminal_once() {
	let (pilot, a, _b, _s_rule, a_rule) = nested_pilot();
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();

	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::EarlyEof);
	assert_eq!(error.expected, ["b"]);
	assert_eq!(tokens.bumps, 1);
	assert_eq!(
		events.0,
		[
			Event::Shift("a".to_string()),
			Event::Reduce(key(a_rule, 1)),
			Event::Error(ParseErrorKind::EarlyEof),
		]
	);
}

#[test]
fn invalid_start_token_reports_expected_terminal_once() {
	let (pilot, _a, _b, _s_rule, _a_rule) = nested_pilot();
	let mut tokens = VecTokenSource::new(vec![SimpleSymbol::terminal("x")]);
	let mut events = Events::default();

	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(error.expected, ["a"]);
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(ParseErrorKind::UnexpectedToken)]);
}

#[test]
fn axiom_reduction_with_unread_input_rejects_without_accepting() {
	let (pilot, a, b, s_rule, a_rule) = nested_pilot();
	let mut tokens = VecTokenSource::new(vec![a, b, SimpleSymbol::terminal("x")]);
	let mut events = Events::default();

	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		events.0,
		[
			Event::Shift("a".to_string()),
			Event::Reduce(key(a_rule, 1)),
			Event::Shift("b".to_string()),
			Event::Error(ParseErrorKind::UnexpectedToken),
		]
	);
	assert!(
		!events.0.iter().any(|event| { matches!(event, Event::Reduce(node) if node.rule == s_rule) })
	);
	assert!(!events.0.contains(&Event::Accept));
}

#[test]
fn active_shift_reduce_conflict_is_reported_before_action_selection() {
	let (mut pilot, a, b, _s_rule, _a_rule) = nested_pilot();
	let state = state_after_a(&pilot, &a);
	pilot.edges.push(PilotEdge {
		from: state,
		to: state,
		payload: MacroStateEdgePayload {
			symbol: b,
			vms_surjunctive_mappings: vec![VmsSurjunctiveMapping {
				target_candidate_item_id: 0,
				source_candidate_item_number: 0,
				is_from_base_item: true,
			}],
		},
	});
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();

	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(tokens.bumps, 1);
	assert_eq!(events.0.last(), Some(&Event::Error(ParseErrorKind::ShiftReduceConflict)));
}

// A terminal edge is only an available runtime action when one of its mapping
// sources has active provenance. Neither an inactive mapped source nor a
// zero-mapping structural edge can compete with the active A reduction.
#[test]
fn inactive_structural_terminals_do_not_create_a_shift_reduce_conflict() {
	let (mut pilot, a, b, s_rule, a_rule) = nested_pilot();
	let state = state_after_a(&pilot, &a);
	let mut inactive = pilot.states[state].base_items.items[0].clone();
	inactive.key.node = NodeId(999);
	inactive.reducible = false;
	let inactive_index = pilot.states[state].base_items.items.len();
	pilot.states[state].base_items.items.push(inactive);
	pilot.edges.push(PilotEdge {
		from: state,
		to: state,
		payload: MacroStateEdgePayload {
			symbol: SimpleSymbol::terminal("inactive"),
			vms_surjunctive_mappings: vec![VmsSurjunctiveMapping {
				target_candidate_item_id: 0,
				source_candidate_item_number: inactive_index,
				is_from_base_item: true,
			}],
		},
	});
	pilot.edges.push(PilotEdge {
		from: state,
		to: state,
		payload: MacroStateEdgePayload::new(SimpleSymbol::terminal("unmapped")),
	});
	let mut tokens = VecTokenSource::new(vec![a, b]);
	let mut events = Events::default();

	assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut events)).is_ok());
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		events.0,
		[
			Event::Shift("a".to_string()),
			Event::Reduce(key(a_rule, 1)),
			Event::Shift("b".to_string()),
			Event::Reduce(key(s_rule, 2)),
			Event::Accept,
		]
	);
}

// A reducible structural item without active provenance must be ignored so the
// active A reduction can continue.
#[test]
fn inactive_structural_final_does_not_create_a_reduce_reduce_conflict() {
	let (mut pilot, a, b, s_rule, a_rule) = nested_pilot();
	let state = state_after_a(&pilot, &a);
	let mut inactive_final = pilot.states[state].base_items.items[0].clone();
	inactive_final.key.node = NodeId(999);
	pilot.states[state].base_items.items.push(inactive_final);
	let mut tokens = VecTokenSource::new(vec![a, b]);
	let mut events = Events::default();

	assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut events)).is_ok());
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		events.0,
		[
			Event::Shift("a".to_string()),
			Event::Reduce(key(a_rule, 1)),
			Event::Shift("b".to_string()),
			Event::Reduce(key(s_rule, 2)),
			Event::Accept,
		]
	);
}

// Parsing "t" consumes one token and reports RR before any reduction callback.
#[test]
fn builder_generated_two_active_final_candidates_are_a_reduce_reduce_conflict() {
	let (pilot, token, a_rule, b_rule) = generated_reduce_reduce_pilot();
	let edge = pilot.transition_edge(0, &token).unwrap();
	assert_eq!(edge.payload.vms_surjunctive_mappings.len(), 2);
	let finals = &pilot.states[edge.to];
	assert_eq!(finals.base_items.items.len(), 2);
	let final_keys: HashSet<_> = finals.base_items.items.iter().map(|item| item.key).collect();
	assert_eq!(
		final_keys,
		[ItemKey { rule: a_rule, node: NodeId(1) }, ItemKey { rule: b_rule, node: NodeId(1) },]
			.into_iter()
			.collect()
	);
	let mut tokens = VecTokenSource::new(vec![token]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::ReduceReduceConflict);
	assert_eq!(tokens.bumps, 1);
	assert_eq!(
		events.0,
		[Event::Shift("t".to_string()), Event::Error(ParseErrorKind::ReduceReduceConflict)]
	);
}

// Manual runtime-isolation pilot.
//
// Pilot shape:
//            /-> A(final)
//   S0 -t-> S1
//            \-> B(final)
//
// Unlike the builder-generated fixture above, one active closure source maps
// directly to two final targets. It exercises action selection for a
// hand-constructed pilot and does not claim that the builder emits this
// provenance shape.
#[test]
fn two_active_final_candidates_are_a_reduce_reduce_conflict() {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::non_terminal("A");
	let b = SimpleSymbol::non_terminal("B");
	let token = SimpleSymbol::terminal("t");
	let s_rule = RuleId(0);
	let a_rule = RuleId(1);
	let b_rule = RuleId(2);
	let item = |rule, node| MacroStateItem {
		key: ItemKey { rule, node: NodeId(node) },
		reducible: rule != s_rule,
		lookaheads: BasicLookaheadSet::default(),
	};
	let mut root = MacroState::new(0);
	root.closure_items.push(item(s_rule, 0));
	let mut finals = MacroState::new(1);
	finals.base_items.push(item(a_rule, 1));
	finals.base_items.push(item(b_rule, 2));
	let pilot = PilotGraph {
		states: vec![root, finals],
		edges: vec![PilotEdge {
			from: 0,
			to: 1,
			payload: MacroStateEdgePayload {
				symbol: token.clone(),
				vms_surjunctive_mappings: vec![
					VmsSurjunctiveMapping {
						target_candidate_item_id: 0,
						source_candidate_item_number: 0,
						is_from_base_item: false,
					},
					VmsSurjunctiveMapping {
						target_candidate_item_id: 1,
						source_candidate_item_number: 0,
						is_from_base_item: false,
					},
				],
			},
		}],
		axiom_rule: Some(s_rule),
		rule_symbols: [(s_rule, s), (a_rule, a), (b_rule, b)].into_iter().collect(),
		rule_start_nodes: [(s_rule, NodeId(0)), (a_rule, NodeId(99)), (b_rule, NodeId(98))]
			.into_iter()
			.collect(),
	};
	let mut tokens = VecTokenSource::new(vec![token]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::ReduceReduceConflict);
	assert_eq!(tokens.bumps, 1);
	assert_eq!(
		events.0,
		[Event::Shift("t".to_string()), Event::Error(ParseErrorKind::ReduceReduceConflict)]
	);
}

fn assert_mapping_error(mut pilot: PilotGraph, a: SimpleSymbol, mapping: VmsSurjunctiveMapping) {
	pilot
		.edges
		.iter_mut()
		.find(|edge| edge.from == 0 && edge.payload.symbol == a)
		.unwrap()
		.payload
		.vms_surjunctive_mappings = vec![mapping];
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0.len(), 1);
	assert!(matches!(events.0[0], Event::Error(ParseErrorKind::Internal(_))));
}

// Zero mappings provide no provenance and remain unsupported. Repeating an
// equivalent mapping deduplicates to the same candidate and successful transcript.
#[test]
fn zero_mappings_are_unsupported_and_duplicate_mappings_are_deduplicated() {
	let (mut zero, a, _b, _s_rule, _a_rule) = nested_pilot();
	zero
		.edges
		.iter_mut()
		.find(|edge| edge.from == 0 && edge.payload.symbol == a)
		.unwrap()
		.payload
		.vms_surjunctive_mappings
		.clear();
	let mut tokens = VecTokenSource::new(vec![a.clone()]);
	let mut events = Events::default();
	let error = recognize_elr0(&zero, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::UnsupportedMapping);
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(ParseErrorKind::UnsupportedMapping)]);

	let (mut multiple, multiple_a, multiple_b, multiple_s_rule, multiple_a_rule) = nested_pilot();
	let mappings = &mut multiple
		.edges
		.iter_mut()
		.find(|edge| edge.from == 0 && edge.payload.symbol == multiple_a)
		.unwrap()
		.payload
		.vms_surjunctive_mappings;
	mappings.push(mappings[0].clone());
	let mut tokens = VecTokenSource::new(vec![multiple_a, multiple_b]);
	let mut events = Events::default();
	assert!(recognize_elr0(&multiple, &mut tokens, Some(&mut events)).is_ok());
	assert_eq!(tokens.bumps, 2);
	assert_eq!(
		events.0,
		[
			Event::Shift("a".to_string()),
			Event::Reduce(key(multiple_a_rule, 1)),
			Event::Shift("b".to_string()),
			Event::Reduce(key(multiple_s_rule, 2)),
			Event::Accept,
		]
	);
}

#[test]
fn invalid_mapping_indexes_are_deterministic_internal_errors() {
	let (pilot, a, _b, _s_rule, _a_rule) = nested_pilot();
	assert_mapping_error(
		pilot.clone(),
		a.clone(),
		VmsSurjunctiveMapping {
			target_candidate_item_id: 0,
			source_candidate_item_number: usize::MAX,
			is_from_base_item: false,
		},
	);
	assert_mapping_error(
		pilot,
		a,
		VmsSurjunctiveMapping {
			target_candidate_item_id: usize::MAX,
			source_candidate_item_number: 0,
			is_from_base_item: false,
		},
	);
}
