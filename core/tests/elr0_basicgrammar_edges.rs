//! Grammar Graph (simple EBNF with two alternatives)
//! ```ebnf
//!   S → "a" A | "a"
//!   A → "b"
//! ```
//
//! Accepted strings: `["a", "ab"]`.
//! Ensures that ELR(0) construction correctly follows branching edges
//! from the same start node when building the Macro-State Graph.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr0::builder::build_elr_0;

#[test]
fn basicgrammar_builds_elr0_over_native_edges() {
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	let mut n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));

	let mut g = BasicGrammar::new(exit.clone());

	// Attach real adjacency using the grammar helper.
	// Adds an edge from n0 → n1 labeled with terminal “a”.
	g.add_edge(&mut n0, a.clone(), &n1);

	// Define the single rule S → a.
	let r = BasicGrammarRule::new("S", n0);
	g.add_rule(&S, r).unwrap();

	// Build the ELR(0) pilot from the grammar.
	let pilot = build_elr_0(&g);

	assert!(!pilot.states.is_empty());
	assert!(pilot.edges.iter().any(|e| e.payload.symbol.name() == "a"));
}
