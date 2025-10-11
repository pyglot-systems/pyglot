//! # ELR(0) Determinism Test
//!
//! Ensures the ELR(0) builder is **deterministic**:
//! identical Grammar Graphs must produce identical Macro-State Graphs
//! (same state/edge counts, structure).

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;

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

	let mut n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let mut n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));
	let n2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 2, true));

	let mut g = BasicGrammar::new(exit);
	g.add_edge(&mut n0, a.clone(), &n1);
	g.add_edge(&mut n1, b.clone(), &n2);
	let r = BasicGrammarRule::new("S", n0);
	g.add_rule(&S, r).unwrap();

	// Build twice; both runs should yield structurally identical Macro-State Graphs.
	let p1 = build_elr_0(&g);
	let p2 = build_elr_0(&g);

	assert_eq!(p1.states.len(), p2.states.len(), "state count must match");
	assert_eq!(p1.edges.len(), p2.edges.len(), "edge count must match");
}
