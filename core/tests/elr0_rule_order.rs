//! # ELR(0) Rule Order Invariance Test
//!
//! Building equivalent Grammar Graphs with different insertion orders for
//! reachable non-start rules must yield the same pilot transition signature.
//!
//! Grammar Graph:
//!
//! ```text
//! S → A | B
//! A → "a"
//! B → "b"
//! ```
//!
//! `S` is selected explicitly as the axiom. Rules `A` and `B` are inserted in
//! opposite orders between the two grammar instances.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;

fn make_grammar(reverse_auxiliary_rules: bool) -> BasicGrammar {
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let b_nt = SimpleSymbol::non_terminal("B");

	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let exit = SimpleSymbol::terminal("⊣");

	let s0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 0, false));
	let s1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 1, true));
	let s2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 2, true));

	let a0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(a_nt.clone(), 10, false));
	let a1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(a_nt.clone(), 11, true));

	let b0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(b_nt.clone(), 20, false));
	let b1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(b_nt.clone(), 21, true));

	let mut grammar = BasicGrammar::new(exit);

	let mut s_rule = BasicGrammarRule::new("S", s0).unwrap();
	s_rule.add_node(s1).unwrap();
	s_rule.add_node(s2).unwrap();
	let mut a_rule = BasicGrammarRule::new("A", a0).unwrap();
	a_rule.add_node(a1).unwrap();
	let mut b_rule = BasicGrammarRule::new("B", b0).unwrap();
	b_rule.add_node(b1).unwrap();

	let s_id = grammar.add_rule(&s, s_rule).unwrap();
	let (a_id, b_id) = if reverse_auxiliary_rules {
		let b_id = grammar.add_rule(&b_nt, b_rule).unwrap();
		let a_id = grammar.add_rule(&a_nt, a_rule).unwrap();
		(a_id, b_id)
	} else {
		let a_id = grammar.add_rule(&a_nt, a_rule).unwrap();
		let b_id = grammar.add_rule(&b_nt, b_rule).unwrap();
		(a_id, b_id)
	};
	grammar.set_axiom(&s).unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(s_id, NodeId(0)),
			a_nt.clone(),
			GrammarNodeKey::new(s_id, NodeId(1)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(s_id, NodeId(0)),
			b_nt.clone(),
			GrammarNodeKey::new(s_id, NodeId(2)),
		)
		.unwrap();
	grammar
		.add_edge(GrammarNodeKey::new(a_id, NodeId(10)), a, GrammarNodeKey::new(a_id, NodeId(11)))
		.unwrap();
	grammar
		.add_edge(GrammarNodeKey::new(b_id, NodeId(20)), b, GrammarNodeKey::new(b_id, NodeId(21)))
		.unwrap();

	grammar
}

fn pilot_signature(grammar: &BasicGrammar) -> (usize, Vec<(usize, usize, String)>) {
	let pilot = build_elr_0(grammar);

	let mut edges: Vec<_> = pilot
		.edges
		.iter()
		.map(|edge| (edge.from, edge.to, edge.payload.symbol.name().to_string()))
		.collect();

	edges.sort();

	(pilot.states.len(), edges)
}

#[test]
fn elr0_is_invariant_to_rule_insertion_order() {
	let grammar_ab = make_grammar(false);
	let grammar_ba = make_grammar(true);

	assert_eq!(
		pilot_signature(&grammar_ab),
		pilot_signature(&grammar_ba),
		"changing insertion order of reachable non-start rules must not change the pilot",
	);
}
