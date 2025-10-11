//! # Item-Key Helpers
//!
//! Construct ID-based `MacroStateItem` from Grammar Graph nodes.
//! Lives at `pilot/` (not `elr0/`) so all ELR builders can reuse it.

use crate::graph::grammar::{BasicGrammarNode, GrammarNode, GrammarNodePayload};
use crate::graph::lookahead::BasicLookaheadSet;
use crate::graph::macro_state::MacroStateItem;
use crate::pilot::types::{ItemKey, NodeId, RuleId};

/// Create an ID-based item from a grammar node.
/// NOTE: RuleId is temporarily set to 0; ELR(0) doesn’t inspect rule ids yet.
/// We’ll wire a real rule-id when the adapter exposes indexing.
#[inline]
pub fn make_item_from_node(n: &BasicGrammarNode) -> MacroStateItem {
	let p = n.payload();
	let key =
		ItemKey { rule: RuleId(0), node: NodeId(p.node_id() as u32), reducible: p.is_reducible() };
	MacroStateItem { key, lookaheads: BasicLookaheadSet::default() }
}

/// Map a slice/iterable of nodes to items (ID-based).
#[inline]
pub fn items_from_nodes<'a, I: IntoIterator<Item = &'a BasicGrammarNode>>(
	iter: I,
) -> Vec<MacroStateItem> {
	iter.into_iter().map(make_item_from_node).collect()
}
