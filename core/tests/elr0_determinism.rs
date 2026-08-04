//! # ELR(0) Determinism Test
//!
//! Ensures the ELR(0) builder is **deterministic**:
//! identical Grammar Graphs must produce the same state and edge counts.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;

#[test]
fn elr0_build_is_deterministic() {
	// Grammar Graph:
	//   S → "a" "b"
	// Machine-net (regular-right form):
	//   (S0) --"a"--> (S1) --"b"--> (S2)
	// Expected language: {"ab"}

	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let exit = SimpleSymbol::terminal("⊣");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));
	let n2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 2, true));

	let mut g = BasicGrammar::new(exit);
	let mut r = BasicGrammarRule::new("S", n0).unwrap();
	r.add_node(n1).unwrap();
	r.add_node(n2).unwrap();
	let s_rule = g.add_rule(&S, r).unwrap();
	g.set_axiom(&S).unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_rule, NodeId(0)),
		a.clone(),
		GrammarNodeKey::new(s_rule, NodeId(1)),
	)
	.unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_rule, NodeId(1)),
		b.clone(),
		GrammarNodeKey::new(s_rule, NodeId(2)),
	)
	.unwrap();

	// Build twice; both runs should yield the same state and edge counts.
	let p1 = build_elr_0(&g);
	let p2 = build_elr_0(&g);

	assert_eq!(p1.states.len(), p2.states.len(), "state count must match");
	assert_eq!(p1.edges.len(), p2.edges.len(), "edge count must match");
}
