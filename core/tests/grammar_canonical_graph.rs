//! Canonical Grammar Graph ownership, identity, cycles, shared targets, and
//! construction-order regressions.

use pyglot::graph::grammar::NodeId;
use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, Grammar, GrammarNode,
	GrammarNodeKey, GrammarNodePayload,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::elr1::pilot::{Elr1Build, build_elr_1};

fn node(id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
}

fn chain(edges_from_start_first: bool) -> BasicGrammar {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	rule.add_node(node(1, false)).unwrap();
	rule.add_node(node(2, true)).unwrap();

	let mut grammar = BasicGrammar::new();
	let rule_id = grammar.add_rule(rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	let n0 = GrammarNodeKey::new(rule_id, NodeId(0));
	let n1 = GrammarNodeKey::new(rule_id, NodeId(1));
	let n2 = GrammarNodeKey::new(rule_id, NodeId(2));

	if edges_from_start_first {
		grammar.add_edge(n0, a, n1).unwrap();
		grammar.add_edge(n1, b, n2).unwrap();
	} else {
		grammar.add_edge(n1, b, n2).unwrap();
		grammar.add_edge(n0, a, n1).unwrap();
	}
	grammar
}

fn pilot_signature(grammar: &BasicGrammar) -> (usize, Vec<(usize, usize, String)>) {
	let pilot = build_elr_0(grammar);
	let mut edges = pilot
		.edges
		.iter()
		.map(|edge| (edge.from, edge.to, edge.payload.symbol.name().to_string()))
		.collect::<Vec<_>>();
	edges.sort();
	(pilot.states.len(), edges)
}

#[test]
fn canonical_edges_are_independent_of_insertion_order_and_lookup_all_nodes() {
	let forward = chain(true);
	let reverse = chain(false);
	assert_eq!(pilot_signature(&forward), pilot_signature(&reverse));

	let s = SimpleSymbol::non_terminal("S");
	let rule_id = forward.rule_id_for_symbol(&s).unwrap();
	let non_start = forward.node_of_ids(rule_id, NodeId(2)).expect("non-start node must resolve");
	assert!(non_start.payload().is_reducible());
	assert_eq!(non_start.payload().node_id(), 2);
}

#[test]
fn edges_share_rule_qualified_canonical_targets() {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	rule.add_node(node(1, false)).unwrap();
	rule.add_node(node(2, true)).unwrap();

	let mut grammar = BasicGrammar::new();
	let rule_id = grammar.add_rule(rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	let n0 = GrammarNodeKey::new(rule_id, NodeId(0));
	let n1 = GrammarNodeKey::new(rule_id, NodeId(1));
	let target = GrammarNodeKey::new(rule_id, NodeId(2));
	grammar.add_edge(n0, a, target).unwrap();
	grammar.add_edge(n1, b, target).unwrap();

	let first_target = grammar.node(n0).unwrap().out_edges()[0].target();
	let second_target = grammar.node(n1).unwrap().out_edges()[0].target();
	assert_eq!(first_target, target);
	assert_eq!(second_target, target);
	assert!(std::ptr::eq(grammar.node(first_target).unwrap(), grammar.node(second_target).unwrap(),));
}

#[test]
fn canonical_adjacency_supports_direct_cycles() {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	rule.add_node(node(1, false)).unwrap();

	let mut grammar = BasicGrammar::new();
	let rule_id = grammar.add_rule(rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	let n0 = GrammarNodeKey::new(rule_id, NodeId(0));
	let n1 = GrammarNodeKey::new(rule_id, NodeId(1));
	grammar.add_edge(n0, a.clone(), n1).unwrap();
	grammar.add_edge(n1, b.clone(), n0).unwrap();

	assert_eq!(grammar.node(n0).unwrap().out_edges()[0].target(), n1);
	assert_eq!(grammar.node(n1).unwrap().out_edges()[0].target(), n0);

	let pilot = build_elr_0(&grammar);
	assert!(pilot.edges.iter().any(|edge| edge.payload.symbol == a));
	assert!(pilot.edges.iter().any(|edge| edge.payload.symbol == b));
}

#[test]
fn component_symbol_is_canonical_rule_metadata_with_kind_separation() {
	let registered = SimpleSymbol::non_terminal("A");
	let same_name_terminal = SimpleSymbol::terminal("A");
	let rule = BasicGrammarRule::new(registered.clone(), node(0, true)).unwrap();
	assert_eq!(rule.component_symbol(), &registered);
	assert!(!rule.component_symbol().is_terminal());
	let mut grammar = BasicGrammar::new();
	let rule_id = grammar.add_rule(rule).unwrap();
	grammar.set_axiom(&registered).unwrap();

	assert_eq!(grammar.rule_id_of_symbol(&registered), Some(rule_id));
	assert_eq!(grammar.rule_id_of_symbol(&same_name_terminal), None);
	assert_eq!(grammar.symbol_of_rule(rule_id), Some(&registered));
	assert_eq!(grammar.rules()[0].component_symbol(), &registered);

	let pilot = build_elr_0(&grammar);
	assert_eq!(pilot.rule_symbols.get(&rule_id), Some(&registered));

	let elr1 = build_elr_1(&grammar).unwrap();
	let elr1_pilot = match elr1 {
		Elr1Build::Ready(pilot) => pilot,
		Elr1Build::Conflict(_) => panic!("nullable component should be conflict-free"),
	};
	assert_eq!(elr1_pilot.inner().rule_symbols.get(&rule_id), Some(&registered));
}
