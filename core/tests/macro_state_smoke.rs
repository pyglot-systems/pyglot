use pyglot::graph::grammar::{NodeId, RuleId};
use pyglot::graph::lookahead::BasicLookaheadSet;
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::types::ItemKey;
use pyglot::prelude::MacroStateItem;
use pyglot::prelude::*;

#[test]
fn macro_state_types_compile() {
	let payload = BasicGrammarNodePayload::new(0, false);
	let _node = BasicGrammarNode::new(payload);
	let key = ItemKey { rule: RuleId(0), node: NodeId(0) };
	let _item = MacroStateItem {
		key,
		reducible: false,
		lookaheads: BasicLookaheadSet::<SimpleSymbol>::default(),
	};
	let _ms = MacroState::new(1);
}
