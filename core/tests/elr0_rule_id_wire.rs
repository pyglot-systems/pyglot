use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;

#[test]
fn item_keys_carry_real_rule_id() {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 1, true));
	let mut g = BasicGrammar::new(exit);
	let mut r = BasicGrammarRule::new("S", n0).unwrap();
	r.add_node(n1).unwrap();
	let s_rule = g.add_rule(&s, r).unwrap();
	g.set_axiom(&s).unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_rule, NodeId(0)),
		a.clone(),
		GrammarNodeKey::new(s_rule, NodeId(1)),
	)
	.unwrap();

	let pilot = build_elr_0(&g);

	let has_s_rule = pilot.states.iter().any(|st| {
		st.base_items.items.iter().any(|it| it.key.rule == s_rule)
			|| st.closure_items.items.iter().any(|it| it.key.rule == s_rule)
	});
	assert!(has_s_rule, "ELR(0) items should carry the owning rule ID");
}
