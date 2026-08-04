//! Minimal smoke test for ELR(0) recognizer.
//!
//! Goal: prove the main path "build pilot → recognize → accept" works,
//! using the smallest possible grammar and token stream.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::recognizer::{self, TokenSource};
use pyglot::pilot::types::NodeId;

/// Tiny in-test token source.
struct VecSrc {
	toks: Vec<SimpleSymbol>,
	i: usize,
}
impl VecSrc {
	fn new(toks: Vec<SimpleSymbol>) -> Self { Self { toks, i: 0 } }
}
impl TokenSource for VecSrc {
	fn next(&mut self) -> SimpleSymbol {
		let sym = if self.i < self.toks.len() {
			self.toks[self.i].clone()
		} else {
			SimpleSymbol::terminal("⊣")
		};
		self.i += 1;
		sym
	}
}

#[test]
fn elr0_smoke_accepts_a_b() {
	// Grammar (regular-right): S → "a" "b"
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let eof = SimpleSymbol::terminal("⊣");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));
	let n2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 2, true));
	let mut g = BasicGrammar::new(eof.clone());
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

	// tokens: "a", "b", then EOF
	let src = VecSrc::new(vec![a, b, eof]);
	let res = recognizer::run(&pilot, src);
	assert!(res.is_ok(), "recognizer should accept \"ab\"");
}
