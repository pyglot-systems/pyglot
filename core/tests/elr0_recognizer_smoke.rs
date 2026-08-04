//! # ELR(0) Recognizer Smoke Test
//!
//! Verifies that the minimal ELR(0) recognizer correctly accepts and rejects
//! simple token sequences using a small grammar graph.
//!
//! Grammar (regular-right EBNF):
//! ```ebnf
//!   S → "a" "b"
//! ```
//!
//! Accepted input: `a b ⊣`
//! Rejected input examples: `a ⊣`, `b ⊣`, `a b b ⊣`
//!
//! This test uses a simple in-memory `TokenSource` implementation and ensures
//! the recognizer terminates cleanly on both success and error.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::recognizer::{self, TokenSource};
use pyglot::pilot::types::NodeId;

/// Minimal mock token stream for recognizer tests.
/// Produces tokens sequentially and appends an explicit end-of-input marker `⊣`.
struct VecTokenSource {
	tokens: Vec<SimpleSymbol>,
	pos: usize,
}

impl VecTokenSource {
	fn new(mut seq: Vec<SimpleSymbol>) -> Self {
		seq.push(SimpleSymbol::terminal("⊣"));
		Self { tokens: seq, pos: 0 }
	}
}

impl TokenSource for VecTokenSource {
	fn next(&mut self) -> SimpleSymbol {
		let sym = self.tokens.get(self.pos).cloned().unwrap_or_else(|| SimpleSymbol::terminal("⊣"));
		self.pos += 1;
		sym
	}
}

#[test]
fn elr0_recognizer_accepts_valid_input() {
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let exit = SimpleSymbol::terminal("⊣");

	// Construct grammar: S → a b
	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));
	let n2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 2, true));
	let mut g = BasicGrammar::new(exit.clone());
	let mut r = BasicGrammarRule::new("S", n0).unwrap();
	r.add_node(n1).unwrap();
	r.add_node(n2).unwrap();
	let s_rule = g.add_rule(&S, r).unwrap();
	g.set_axiom(&S).unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_rule, NodeId(1)),
		b.clone(),
		GrammarNodeKey::new(s_rule, NodeId(2)),
	)
	.unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_rule, NodeId(0)),
		a.clone(),
		GrammarNodeKey::new(s_rule, NodeId(1)),
	)
	.unwrap();

	let pilot = build_elr_0(&g);
	let src = VecTokenSource::new(vec![a.clone(), b.clone()]);
	assert!(recognizer::run(&pilot, src).is_ok(), "Recognizer should accept valid sequence");
}

#[test]
fn elr0_recognizer_rejects_invalid_input() {
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let exit = SimpleSymbol::terminal("⊣");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));
	let n2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 2, true));
	let mut g = BasicGrammar::new(exit.clone());
	let mut r = BasicGrammarRule::new("S", n0).unwrap();
	r.add_node(n1).unwrap();
	r.add_node(n2).unwrap();
	let s_rule = g.add_rule(&S, r).unwrap();
	g.set_axiom(&S).unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_rule, NodeId(1)),
		b.clone(),
		GrammarNodeKey::new(s_rule, NodeId(2)),
	)
	.unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_rule, NodeId(0)),
		a.clone(),
		GrammarNodeKey::new(s_rule, NodeId(1)),
	)
	.unwrap();

	let pilot = build_elr_0(&g);

	// Input missing final 'b'.
	let src = VecTokenSource::new(vec![a.clone()]);
	assert!(recognizer::run(&pilot, src).is_err(), "Recognizer should reject incomplete input");
}
