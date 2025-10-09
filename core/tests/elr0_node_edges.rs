//! Grammar Graph (simple EBNF, single alternative)
//! ```ebnf
//!   S → "a" "b"
//! ```
//
//! Accepted strings: `["ab"]`.
//! Verifies that ELR(0) uses node-owned edges when building the Macro-State Graph.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr0::builder::build_elr_0;

#[test]
fn elr0_uses_node_edges() {
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	let mut n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));

	let mut g = BasicGrammar::new(exit);
	g.add_edge(&mut n0, a.clone(), &n1);
	let r = BasicGrammarRule::new("S", n0);
	g.add_rule(&S, r).unwrap();

	let pilot = build_elr_0(&g);
	assert!(!pilot.states.is_empty());
	assert!(pilot.edges.iter().any(|e| e.payload.symbol.name() == "a"));
}
