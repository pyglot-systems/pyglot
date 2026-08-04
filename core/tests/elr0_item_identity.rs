//! # ELR(0) Item Identity Test
//!
//! Verifies that Macro-State items use grammar-local `RuleId` and `NodeId` keys
//! instead of node pointers, and that those item types are `Send` + `Sync`.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;

use pyglot::pilot::types::ItemKey;
use pyglot::prelude::MacroStateItem;

#[test]
fn items_are_id_based_and_send_sync() {
	// Grammar Graph:
	//   S → "a"
	// Machine-net (regular-right form):
	//   (S0) --"a"--> (S1)
	// Expected language: {"a"}

	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, true));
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
	assert!(!pilot.states.is_empty(), "Macro-State Graph must contain at least one state");

	// Compile-time trait checks: items are thread-safe and ID-based.
	fn assert_send_sync<T: Send + Sync>() {}
	assert_send_sync::<ItemKey>();
	assert_send_sync::<MacroStateItem>();
}
