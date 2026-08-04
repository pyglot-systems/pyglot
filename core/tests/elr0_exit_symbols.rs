//! # ELR(0) Exit Symbol Handling Test
//!
//! Ensures the special exit symbol (⊣) is never traversed as a normal grammar edge.
//!
//! Grammar Graph (EBNF):
//!   S → "a"
//!
//! Machine-net (regular-right form):
//!   (S0) --"a"--> (S1)
//!
//! Expected language: {"a"}.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;
use pyglot::prelude::Symbol;

#[test]
fn elr0_does_not_traverse_exit_symbol_as_edge() {
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, true));

	let mut g = BasicGrammar::new(exit.clone());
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

	// Verify no edge in the Macro-State Graph uses the exit symbol.
	assert!(
		pilot.edges.iter().all(|e| e.payload.symbol.name() != exit.name()),
		"Exit symbol (⊣) must never appear as an edge in Macro-State Graph"
	);
}
