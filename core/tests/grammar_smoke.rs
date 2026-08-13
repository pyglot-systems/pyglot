use pyglot::prelude::*;

#[test]
fn grammar_rule_lookup() {
	let nt = SimpleSymbol::non_terminal("Expr");
	let payload = BasicGrammarNodePayload::new(nt.clone(), 0, false);
	let node = BasicGrammarNode::new(payload);
	let rule = BasicGrammarRule::new("Expr", node).unwrap();
	let mut g = BasicGrammar::new();
	let rule_id = g.add_rule(rule).unwrap();

	let r = g.get_rule(&nt).unwrap();
	assert_eq!(r.name(), "Expr");
	assert_eq!(g.symbol_of_rule(rule_id), Some(&nt));
}

#[test]
fn lookahead_basic() {
	let mut s = BasicLookaheadSet::<SimpleSymbol>::new();
	let a = SimpleSymbol::terminal("a");
	assert!(s.insert(a.clone()));
	assert!(s.contains(&a));
	assert_eq!(s.len(), 1);
}
