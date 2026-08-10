//! Minimal canonical ELR(0) runtime smoke test.
//!
//! Stronger reduction, diagnostics, target-token, provenance, and conflict
//! contracts have their own focused evidence.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::pilot::driver::recognize_elr0;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::NodeId;

#[test]
fn canonical_runtime_accepts_simple_terminal_chain() {
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));
	let n2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 2, true));

	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let mut rule = BasicGrammarRule::new("S", n0).unwrap();
	rule.add_node(n1).unwrap();
	rule.add_node(n2).unwrap();
	let rule_id = grammar.add_rule(&S, rule).unwrap();
	grammar.set_axiom(&S).unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(rule_id, NodeId(0)),
			a.clone(),
			GrammarNodeKey::new(rule_id, NodeId(1)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(rule_id, NodeId(1)),
			b.clone(),
			GrammarNodeKey::new(rule_id, NodeId(2)),
		)
		.unwrap();

	let pilot = build_elr_0(&grammar);
	let mut input = VecTokenSource::new(vec![
		TerminalSymbol::from_terminal(a).unwrap(),
		TerminalSymbol::from_terminal(b).unwrap(),
	]);

	assert!(recognize_elr0(&pilot, &mut input, None).is_ok());
}
