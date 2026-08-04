//! Canonical node-edge smoke test.
//! ```ebnf
//!   S → "a"
//! ```
//!
//! Verifies that ELR(0) uses grammar-owned node adjacency when building the
//! Macro-State Graph.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;

#[test]
fn elr0_uses_node_edges() {
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));

	let mut g = BasicGrammar::new(exit);
	let mut r = BasicGrammarRule::new("S", n0).unwrap();
	r.add_node(n1).unwrap();
	let s_rule = g.add_rule(&S, r).unwrap();
	g.set_axiom(&S).unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_rule, NodeId(0)),
		a.clone(),
		GrammarNodeKey::new(s_rule, NodeId(1)),
	)
	.unwrap();

	let pilot = build_elr_0(&g);
	assert!(!pilot.states.is_empty());
	assert!(pilot.edges.iter().any(|e| e.payload.symbol.name() == "a"));
}
