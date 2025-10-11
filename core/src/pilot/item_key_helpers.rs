//! # Item-Key Helpers
//!
//! Build ID-based `MacroStateItem` values from Grammar Graph nodes.
//!
//! These helpers are defined at the `pilot/` level so that all ELR
//! builders (ELR(0), ELR(1), etc.) can reuse them without duplication.

use crate::graph::grammar::{BasicGrammarNode, GrammarNode, GrammarNodePayload};
use crate::graph::lookahead::BasicLookaheadSet;
use crate::graph::macro_state::MacroStateItem;
use crate::pilot::elr0::adapter::GrammarNetAdapter;
use crate::pilot::types::{ItemKey, NodeId};

/// Creates an ID-based `MacroStateItem` for the given grammar node.
///
/// The function extracts the node’s payload and converts it into an
/// `ItemKey` composed of:
/// - the node’s owning rule (`rule_id_of`)
/// - its stable `NodeId`
/// - its reducibility flag
///
/// This helper ensures consistent, adapter-agnostic item construction.
#[inline]
pub fn make_item_from_node(
	adapter: &dyn GrammarNetAdapter,
	n: &BasicGrammarNode,
) -> MacroStateItem {
	let p = n.payload();
	let key = ItemKey {
		rule: adapter.rule_id_of(n),
		node: NodeId(p.node_id() as u32),
		reducible: p.is_reducible(),
	};
	MacroStateItem { key, lookaheads: BasicLookaheadSet::default() }
}

/// Converts an iterable of grammar nodes into a vector of ID-based items.
///
/// This wrapper simply applies [`make_item_from_node`] to each element.
/// It is used by ELR(0) and future builders for concise item creation.
#[inline]
pub fn items_from_nodes<'a, I: IntoIterator<Item = &'a BasicGrammarNode>>(
	adapter: &dyn GrammarNetAdapter,
	iter: I,
) -> Vec<MacroStateItem> {
	iter.into_iter().map(|n| make_item_from_node(adapter, n)).collect()
}
