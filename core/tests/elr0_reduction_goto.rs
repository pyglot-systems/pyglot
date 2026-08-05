//! ELR(0) reduction/goto execution over real transition mappings.

use std::collections::HashSet;

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::lookahead::BasicLookaheadSet;
use pyglot::graph::macro_state::{
	MacroState, MacroStateEdgePayload, MacroStateItem, VmsSurjunctiveMapping,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::driver::recognize_elr0;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::elr0::pilot_graph::{PilotEdge, PilotGraph};
use pyglot::pilot::types::{
	ItemKey, NodeId, ParseError, ParseErrorKind, ParserObserver, RuleId, TokenSource,
};

struct VecTokenSource {
	tokens: Vec<SimpleSymbol>,
	position: usize,
	bumps: usize,
}

impl VecTokenSource {
	fn new(tokens: Vec<SimpleSymbol>) -> Self { Self { tokens, position: 0, bumps: 0 } }
}

impl TokenSource for VecTokenSource {
	fn peek(&self) -> Option<SimpleSymbol> { self.tokens.get(self.position).cloned() }

	fn bump(&mut self) {
		self.position += 1;
		self.bumps += 1;
	}
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
	Shift(String),
	Reduce(RuleId),
	Accept,
	Error(ParseErrorKind),
}

#[derive(Default)]
struct Events(Vec<Event>);

impl ParserObserver for Events {
	fn on_shift(&mut self, symbol: &SimpleSymbol) {
		self.0.push(Event::Shift(symbol.name().to_string()));
	}

	fn on_reduce(&mut self, rule: &RuleId) { self.0.push(Event::Reduce(*rule)); }

	fn on_accept(&mut self) { self.0.push(Event::Accept); }

	fn on_error(&mut self, error: &ParseError) { self.0.push(Event::Error(error.kind.clone())); }
}

fn node(symbol: &SimpleSymbol, node_id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), node_id, reducible))
}

fn nested_pilot() -> (PilotGraph, SimpleSymbol, SimpleSymbol, RuleId, RuleId) {
	// S -> A "b"; A -> "a".
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let exit = SimpleSymbol::terminal("$");

	let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	s_rule.add_node(node(&s, 1, false)).unwrap();
	s_rule.add_node(node(&s, 2, true)).unwrap();
	let mut a_rule = BasicGrammarRule::new("A", node(&a_nt, 0, false)).unwrap();
	a_rule.add_node(node(&a_nt, 1, true)).unwrap();

	let mut grammar = BasicGrammar::new(exit);
	let s_rule_id = grammar.add_rule(&s, s_rule).unwrap();
	let a_rule_id = grammar.add_rule(&a_nt, a_rule).unwrap();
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

fn base_origin_pilot()
-> (PilotGraph, SimpleSymbol, SimpleSymbol, SimpleSymbol, SimpleSymbol, RuleId, RuleId) {
	// S -> "x" A "b"; A -> "a".
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let x = SimpleSymbol::terminal("x");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	s_rule.add_node(node(&s, 1, false)).unwrap();
	s_rule.add_node(node(&s, 2, false)).unwrap();
	s_rule.add_node(node(&s, 3, true)).unwrap();
	let mut a_rule = BasicGrammarRule::new("A", node(&a_nt, 0, false)).unwrap();
	a_rule.add_node(node(&a_nt, 1, true)).unwrap();
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let s_rule_id = grammar.add_rule(&s, s_rule).unwrap();
	let a_rule_id = grammar.add_rule(&a_nt, a_rule).unwrap();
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
	let mut s_rule = BasicGrammarRule::new("S", node(&s, 10, false)).unwrap();
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	if with_prefix {
		s_rule.add_node(node(&s, 11, false)).unwrap();
		s_rule.add_node(node(&s, 12, false)).unwrap();
		s_rule.add_node(node(&s, 13, true)).unwrap();
	} else {
		s_rule.add_node(node(&s, 11, false)).unwrap();
		s_rule.add_node(node(&s, 12, true)).unwrap();
	}
	let a_rule = BasicGrammarRule::new("A", node(&a_nt, 7, true)).unwrap();
	let s_rule_id = grammar.add_rule(&s, s_rule).unwrap();
	let a_rule_id = grammar.add_rule(&a_nt, a_rule).unwrap();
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
			Event::Reduce(a_rule),
			Event::Shift("b".to_string()),
			Event::Reduce(s_rule),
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
			Event::Reduce(a_rule),
			Event::Shift("b".to_string()),
			Event::Reduce(s_rule),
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
	let mut rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	rule.add_node(node(&s, 1, true)).unwrap();
	rule.add_node(node(&s, 2, true)).unwrap();
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let rule_id = grammar.add_rule(&s, rule).unwrap();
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

#[test]
fn reduction_event_precedes_error_when_lhs_goto_metadata_is_corrupt() {
	let (mut pilot, a, _b, _s_rule, a_rule) = nested_pilot();
	pilot.rule_symbols.remove(&a_rule);
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 1);
	assert_eq!(
		events.0,
		[Event::Shift("a".to_string()), Event::Reduce(a_rule), Event::Error(error.kind),]
	);
}

#[test]
fn missing_non_axiom_rule_start_metadata_errors_before_nullable_classification() {
	let (mut pilot, a, _b, _s_rule, a_rule) = nested_pilot();
	pilot.rule_start_nodes.remove(&a_rule);
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 1);
	assert_eq!(events.0, [Event::Shift("a".to_string()), Event::Error(error.kind.clone())]);
	assert!(!events.0.iter().any(|event| matches!(event, Event::Reduce(_))));
	assert!(!events.0.contains(&Event::Accept));
}

#[test]
fn nullable_reduction_event_precedes_error_when_lhs_metadata_is_corrupt() {
	let (mut pilot, _x, _b, _a_nt, _s, _s_rule, a_rule) = nullable_nested_pilot(false);
	pilot.rule_symbols.remove(&a_rule);
	let mut tokens = VecTokenSource::new(vec![]);
	let mut events = Events::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Reduce(a_rule), Event::Error(error.kind.clone())]);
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
		[Event::Reduce(a_rule), Event::Shift("b".to_string()), Event::Reduce(s_rule), Event::Accept,]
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
			Event::Reduce(a_rule),
			Event::Shift("b".to_string()),
			Event::Reduce(s_rule),
			Event::Accept,
		]
	);
}

#[test]
fn nullable_axiom_accepts_empty_input_after_reduction() {
	let s = SimpleSymbol::non_terminal("S");
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let s_rule =
		grammar.add_rule(&s, BasicGrammarRule::new("S", node(&s, 42, true)).unwrap()).unwrap();
	grammar.set_axiom(&s).unwrap();
	let pilot = build_elr_0(&grammar);
	assert_eq!(pilot.rule_start_nodes[&s_rule], NodeId(42));
	let mut tokens = VecTokenSource::new(vec![]);
	let mut events = Events::default();
	assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut events)).is_ok());
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Reduce(s_rule), Event::Accept]);
}

#[test]
fn nullable_axiom_rejects_unread_input_without_consuming_it() {
	let s = SimpleSymbol::non_terminal("S");
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let s_rule =
		grammar.add_rule(&s, BasicGrammarRule::new("S", node(&s, 42, true)).unwrap()).unwrap();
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

#[test]
fn repeated_nullable_configuration_is_rejected_without_looping() {
	// A deliberately malformed structural pilot whose null reduction and
	// following non-null reduction return to the exact same configuration.
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::non_terminal("A");
	let token = SimpleSymbol::terminal("t");
	let s_rule = RuleId(1);
	let a_rule = RuleId(2);
	let item = |rule, node, reducible| MacroStateItem {
		key: ItemKey { rule, node: NodeId(node), reducible },
		lookaheads: BasicLookaheadSet::default(),
	};
	let mut pre = MacroState::new(0);
	pre.base_items.push(item(s_rule, 10, false));
	pre.closure_items.push(item(s_rule, 10, false));
	let mut nullable = MacroState::new(1);
	nullable.base_items.push(item(s_rule, 11, false));
	nullable.closure_items.push(item(a_rule, 7, true));
	let mut completed = MacroState::new(2);
	completed.base_items.push(item(s_rule, 13, true));
	let mapping = |is_from_base_item| VmsSurjunctiveMapping {
		target_candidate_item_id: 0,
		source_candidate_item_number: 0,
		is_from_base_item,
	};
	let edge = |from, to, symbol, is_from_base_item| PilotEdge {
		from,
		to,
		payload: MacroStateEdgePayload {
			symbol,
			vms_surjunctive_mappings: vec![mapping(is_from_base_item)],
		},
	};
	let pilot = PilotGraph {
		states: vec![pre, nullable, completed],
		edges: vec![
			edge(0, 1, token.clone(), false),
			// The base-origin A goto preserves the caller boundary. The following
			// S reduction returns to the same state, stack, and nullable A item,
			// producing an exact repeated runtime configuration.
			edge(1, 2, a.clone(), true),
			edge(0, 1, s.clone(), false),
		],
		axiom_rule: None,
		rule_symbols: [(s_rule, s), (a_rule, a)].into_iter().collect(),
		rule_start_nodes: [(s_rule, NodeId(10)), (a_rule, NodeId(7))].into_iter().collect(),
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
			Event::Reduce(a_rule),
			Event::Reduce(s_rule),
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
			Event::Reduce(a_rule),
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
		[Event::Shift("a".to_string()), Event::Reduce(a_rule), Event::Error(ParseErrorKind::EarlyEof),]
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
			Event::Reduce(a_rule),
			Event::Shift("b".to_string()),
			Event::Error(ParseErrorKind::UnexpectedToken),
		]
	);
	assert!(!events.0.contains(&Event::Reduce(s_rule)));
	assert!(!events.0.contains(&Event::Accept));
}

#[test]
fn shift_reduce_conflict_is_reported_before_action_selection() {
	let (mut pilot, a, b, _s_rule, _a_rule) = nested_pilot();
	let state = state_after_a(&pilot, &a);
	pilot.edges.push(PilotEdge { from: state, to: 0, payload: MacroStateEdgePayload::new(b) });
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();

	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(tokens.bumps, 1);
	assert_eq!(events.0.last(), Some(&Event::Error(ParseErrorKind::ShiftReduceConflict)));
}

#[test]
fn distinct_final_candidates_of_the_same_rule_are_reduce_reduce_conflict() {
	let (mut pilot, a, _b, _s_rule, _a_rule) = nested_pilot();
	let state = state_after_a(&pilot, &a);
	let mut second_final = pilot.states[state].base_items.items[0].clone();
	second_final.key.node = NodeId(999);
	pilot.states[state].base_items.items.push(second_final);
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();

	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::ReduceReduceConflict);
	assert_eq!(tokens.bumps, 1);
	assert_eq!(events.0.last(), Some(&Event::Error(ParseErrorKind::ReduceReduceConflict)));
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

#[test]
fn zero_and_multiple_mappings_are_explicitly_unsupported() {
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

	let (mut multiple, multiple_a, _b, _s_rule, _a_rule) = nested_pilot();
	let mappings = &mut multiple
		.edges
		.iter_mut()
		.find(|edge| edge.from == 0 && edge.payload.symbol == multiple_a)
		.unwrap()
		.payload
		.vms_surjunctive_mappings;
	mappings.push(mappings[0].clone());
	let mut tokens = VecTokenSource::new(vec![a]);
	let mut events = Events::default();
	let error = recognize_elr0(&multiple, &mut tokens, Some(&mut events)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::UnsupportedMapping);
	assert_eq!(tokens.bumps, 0);
	assert_eq!(events.0, [Event::Error(ParseErrorKind::UnsupportedMapping)]);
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
