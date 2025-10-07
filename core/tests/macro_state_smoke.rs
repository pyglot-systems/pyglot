use pyglot::prelude::*;

#[test]
fn macro_state_types_compile() {
	let nt = SimpleSymbol::non_terminal("Expr");
	let payload = BasicGrammarNodePayload::new(nt.clone(), 0, false);
	let node = BasicGrammarNode::new(payload);
	let _item = MacroStateItem {
		node,
		lookaheads: BasicLookaheadSet::new(),
	};
	let _ms = MacroState::new(1);
}
