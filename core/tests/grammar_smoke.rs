use pyglot::prelude::*;

#[test]
fn grammar_rule_lookup() {
  let nt = SimpleSymbol::non_terminal("Expr");
  let exit = SimpleSymbol::non_terminal("Exit");
  let payload = BasicGrammarNodePayload::new(nt.clone(), 0, false);
  let node = BasicGrammarNode::new(payload);
  let rule = BasicGrammarRule::new("ExprRule", node);
  let mut g = BasicGrammar::new(exit);
  g.add_rule(&nt, rule).unwrap();

  let r = g.get_rule(&nt).unwrap();
  assert_eq!(r.name(), "ExprRule");
}

#[test]
fn lookahead_basic() {
  let mut s = BasicLookaheadSet::<SimpleSymbol>::new();
  let a = SimpleSymbol::terminal("a");
  assert!(s.insert(a.clone()));
  assert!(s.contains(&a));
  assert_eq!(s.len(), 1);
}
