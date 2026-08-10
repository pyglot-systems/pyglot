//! # Item-Key Helpers
//!
//! Build ID-based `MacroStateItem` values from canonical Grammar Graph nodes.
//!
//! These helpers are defined at the `pilot/` level so that all ELR
//! builders (ELR(0), ELR(1), etc.) can reuse them without duplication.

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::lookahead::BasicLookaheadSet;
use crate::graph::macro_state::MacroStateItem;

/// Creates pilot data for a canonical grammar node.
///
/// The canonical [`GrammarNodeKey`] remains the item identity. Reducibility is
/// copied from the graph node only because the standalone pilot must retain
/// final-state information after construction.
#[inline]
pub fn make_item_from_key(grammar: &BasicGrammar, key: GrammarNodeKey) -> MacroStateItem {
	let p = grammar.node(key).expect("item key must resolve to a grammar node").payload();
	MacroStateItem { key, reducible: p.is_reducible(), lookaheads: BasicLookaheadSet::default() }
}

/// Converts canonical grammar identities into ID-based items through one grammar.
#[inline]
pub fn items_from_keys<I: IntoIterator<Item = GrammarNodeKey>>(
	grammar: &BasicGrammar,
	iter: I,
) -> Vec<MacroStateItem> {
	iter.into_iter().map(|key| make_item_from_key(grammar, key)).collect()
}
