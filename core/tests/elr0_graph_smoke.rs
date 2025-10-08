#![allow(non_snake_case)]

use pyglot::prelude::*;
use pyglot::pilot::elr0::adapter::SimpleAdapter;
use pyglot::pilot::elr0::builder::build_elr_0;

#[test]
fn elr0_graph_builds() {
	let S = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let exit = SimpleSymbol::terminal("$");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, false));
	let n2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 2, false));

	let mut g = SimpleAdapter::new(n0.clone(), exit.clone());
	g.set_nt_start(&S, n0.clone());
	g.push_edge(&n0, a.clone(), n1.clone());
	g.push_edge(&n0, S.clone(), n0.clone());
	g.push_edge(&n1, b.clone(), n2.clone());

	let pilot = build_elr_0(&g);
	assert!(!pilot.states.is_empty());
	assert!(pilot.edges.iter().any(|e| e.payload.symbol.name() == "a"));
}
