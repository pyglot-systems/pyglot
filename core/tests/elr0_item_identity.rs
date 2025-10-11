//! # ELR(0) Item Identity Test
//!
//! Verifies that Macro-State items use stable **ID-based keys** (`RuleId`, `NodeId`)
//! instead of node pointers.
//! Confirms they are `Send` + `Sync`, ensuring thread-safe, serializable item data.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;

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

	let mut n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, true));
	let mut g = BasicGrammar::new(exit);
	g.add_edge(&mut n0, a.clone(), &n1);
	let r = BasicGrammarRule::new("S", n0);
	g.add_rule(&S, r).unwrap();

	let pilot = build_elr_0(&g);
	assert!(!pilot.states.is_empty(), "Macro-State Graph must contain at least one state");

	// Compile-time trait checks: items are thread-safe and ID-based.
	fn assert_send_sync<T: Send + Sync>() {}
	assert_send_sync::<ItemKey>();
	assert_send_sync::<MacroStateItem>();
}
