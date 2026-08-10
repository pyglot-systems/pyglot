//! # ELR(0) EOF-like Terminal Spelling
//!
//! Verifies that a spelling conventionally used to display end-of-input is not
//! reserved in the Grammar Graph and remains an ordinary authored terminal.
//!
//! Grammar Graph (EBNF):
//!   S → "⊣"
//!
//! Machine-net:
//!   (S0) --"⊣"--> (S1)
//!
//! Expected language: {"⊣"}.

#![allow(non_snake_case)]

use pyglot::graph::grammar::NodeId;
use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;

#[test]
fn eof_like_spelling_is_an_ordinary_pilot_terminal_edge() {
	let S = SimpleSymbol::non_terminal("S");
	let eof_like = SimpleSymbol::terminal("⊣");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, true));

	let mut g = BasicGrammar::new();
	let mut r = BasicGrammarRule::new("S", n0).unwrap();
	r.add_node(n1).unwrap();
	let s_rule = g.add_rule(&S, r).unwrap();
	g.set_axiom(&S).unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_rule, NodeId(0)),
		eof_like.clone(),
		GrammarNodeKey::new(s_rule, NodeId(1)),
	)
	.unwrap();

	let pilot = build_elr_0(&g);
	assert!(
		pilot.edges.iter().any(|edge| edge.payload.symbol == eof_like),
		"EOF-like authored spelling must remain a real pilot terminal edge"
	);
}
