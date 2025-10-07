use pyglot::prelude::*;

#[test]
fn basics() {
  let s = SimpleSymbol::terminal("NUMBER");
  assert!(s.is_terminal());
  assert_eq!(s.name(), "NUMBER");

  let t = SimpleToken::new(s.clone());
  assert_eq!(t.symbol().name(), "NUMBER");

  let mut pt = PayloadToken::new(s, 42usize);
  assert_eq!(*pt.payload(), 42);
  *pt.payload_mut() = 7;
  assert_eq!(*pt.payload(), 7);

  let n = Node::new("payload", vec![1,2,3]);
  assert_eq!(n.payload(), &"payload");
  assert_eq!(n.edges(), &vec![1,2,3]);
}

#[test]
fn error_is_typed() {
  let nt = SimpleSymbol::non_terminal("Expr");
  let t = SimpleToken::new(nt);
  let err = token::ensure_terminal(&t).unwrap_err();
  assert!(format!("{err}").contains("non-terminal"));
}
