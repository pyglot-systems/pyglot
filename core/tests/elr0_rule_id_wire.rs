use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;

#[test]
fn item_keys_carry_real_rule_id() {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	let mut n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 0, false));
	let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 1, true));
	let mut g = BasicGrammar::new(exit);
	g.add_edge(&mut n0, a.clone(), &n1);
	let r = BasicGrammarRule::new("S", n0);
	g.add_rule(&s, r).unwrap();

	let pilot = build_elr_0(&g);

	// At least one item should reference the owning rule id of S (which is 0 in this 1-rule grammar).
	let has_rule0 = pilot.states.iter().any(|st| {
		st.base_items.items.iter().any(|it| it.key.rule.0 == 0)
			|| st.closure_items.items.iter().any(|it| it.key.rule.0 == 0)
	});
	assert!(has_rule0, "ELR(0) items should carry real RuleId from adapter");
}
