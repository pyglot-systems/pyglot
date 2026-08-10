use pyglot::prelude::*;

#[test]
fn basics() {
	let s = SimpleSymbol::terminal("NUMBER");
	assert!(s.is_terminal());
	assert_eq!(s.name(), "NUMBER");

	let n = Node::new("payload", vec![1, 2, 3]);
	assert_eq!(n.payload(), &"payload");
	assert_eq!(n.edges(), &vec![1, 2, 3]);
}
