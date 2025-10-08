#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::adapter_view::GrammarView;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::prelude::Symbol;

#[test]
fn view_adapter_builds_elr0_over_real_edges() {
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));

	let rule = BasicGrammarRule::new("S", n0.clone());
	let mut g = BasicGrammar::new(exit.clone());
	g.add_rule(&S, rule).unwrap();

	// Build a view and feed real adjacency (no core file edits required).
	let mut view = GrammarView::new(&g);
	view.add_edge(&n0, a.clone(), &n1);

	let pilot = build_elr_0(&view);
	assert!(!pilot.states.is_empty());
	assert!(pilot.edges.iter().any(|e| e.payload.symbol.name() == "a"));
}
