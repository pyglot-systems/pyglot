//! # ELR(0) Reducible Node Presence Test
//!
//! Confirms that reducible nodes (Grammar Graph nodes marked `reducible = true`)
//! appear in at least one Macro-State item in the constructed graph.
//!
//! Grammar Graph (EBNF):
//!   S → "a"
//!
//! Machine-net (regular-right form):
//!   (S0) --"a"--> (S1)
//!
//! (S1) is reducible and should surface as a reducible item in ELR(0).
//!
//! Expected language: {"a"}.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;

#[test]
fn elr0_includes_reducible_nodes_in_macrostate_items() {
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

	// Scan both base and closure item sets for any reducible item.
	let reducible_found = pilot.states.iter().any(|state| {
		state.base_items.items.iter().any(|it| it.key.reducible)
			|| state.closure_items.items.iter().any(|it| it.key.reducible)
	});

	assert!(reducible_found, "At least one item must reference a reducible Grammar Graph node");
}
