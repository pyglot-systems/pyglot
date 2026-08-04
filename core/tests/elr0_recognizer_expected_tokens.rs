//! Focused diagnostic tests verifying that expected‐token sets
//! and reducible‐state checks work as intended.

use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::graph::grammar::{
  BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::pilot::recognizer;
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::pilot::types::NodeId;
use pyglot::prelude::Symbol;

/// Build the toy_ab grammar: S → "a" "b"
fn toy_ab() -> BasicGrammar {
  let s = SimpleSymbol::non_terminal("S");
  let a = SimpleSymbol::terminal("a");
  let b = SimpleSymbol::terminal("b");
  let eof = SimpleSymbol::terminal("⊣");

  let n0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 0, false));
  let n1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 1, false));
  let n2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 2, true));
  let mut g = BasicGrammar::new(eof.clone());
  let mut rule = BasicGrammarRule::new("S", n0).unwrap();
  rule.add_node(n1).unwrap();
  rule.add_node(n2).unwrap();
  let s_rule = g.add_rule(&s, rule).unwrap();
  g.set_axiom(&s).unwrap();
  g.add_edge(
    GrammarNodeKey::new(s_rule, NodeId(1)),
    b.clone(),
    GrammarNodeKey::new(s_rule, NodeId(2)),
  )
  .unwrap();
  g.add_edge(
    GrammarNodeKey::new(s_rule, NodeId(0)),
    a.clone(),
    GrammarNodeKey::new(s_rule, NodeId(1)),
  )
  .unwrap();
  g
}

#[test]
fn expected_tokens_are_reported_on_error() {
  let g = toy_ab();
  let pilot = build_elr_0(&g);
  let a = SimpleSymbol::terminal("a");
  let x = SimpleSymbol::terminal("x");
  let src = VecTokenSource::new(vec![a.clone(), x.clone()]);

  let res = recognizer::run(&pilot, src);
  assert!(res.is_err(), "Recognizer must reject bad token");
  let err = res.unwrap_err();

  // Print diagnostics for manual inspection
  println!(
    "state={} got={:?} expected={:?}",
    err.state_id, err.got, err.expected
  );

  // Optional stricter check: "b" should be among expected tokens.
  assert!(
    err.expected.iter().any(|e| e.name() == "b"),
    "expected list should include 'b'"
  );
}

#[test]
fn reducible_state_is_detected_on_accept() {
  // ensure landing state after 'a b' has reducible item
  let g = toy_ab();
  let pilot = build_elr_0(&g);
  let a = SimpleSymbol::terminal("a");
  let b = SimpleSymbol::terminal("b");
  let src = VecTokenSource::new(vec![a.clone(), b.clone()]);
  let res = recognizer::run(&pilot, src);
  assert!(res.is_ok());
}
