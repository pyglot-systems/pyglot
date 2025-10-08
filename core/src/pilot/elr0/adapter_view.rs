//! GrammarView adapter that lets the ELR(0) builder traverse a real grammar
//! without modifying `BasicGrammar`. You supply an adjacency map keyed by
//! `node_id()`, and the builder uses it via `GrammarNetAdapter`.
//!
//! This keeps your existing files untouched and is ideal while we wire the
//! graph-native adjacency in small steps.
//!
//! Tabs on.

use std::collections::HashMap;

use crate::graph::grammar::{BasicGrammar, BasicGrammarNode, GrammarNode, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use super::adapter::GrammarNetAdapter;

/// A lightweight view that pairs your BasicGrammar with an adjacency map.
/// Key: source node_id(); Value: list of (symbol, target-node).
#[derive(Clone)]
pub struct GrammarView<'a> {
	pub grammar: &'a BasicGrammar,
	pub adjacency: HashMap<usize, Vec<(SimpleSymbol, BasicGrammarNode)>>,
}

impl<'a> GrammarView<'a> {
	#[inline]
	pub fn new(grammar: &'a BasicGrammar) -> Self {
		Self { grammar, adjacency: HashMap::new() }
	}
	/// Convenience to add an edge: from ->(sym)-> to
	#[inline]
	pub fn add_edge(&mut self, from: &BasicGrammarNode, sym: SimpleSymbol, to: &BasicGrammarNode) {
		let fid = from.payload().node_id();
		self.adjacency.entry(fid).or_default().push((sym, to.clone()));
	}
}

impl<'a> GrammarNetAdapter for GrammarView<'a> {
	fn start_node(&self) -> BasicGrammarNode {
		self.grammar.start_node().clone()
	}
	fn exit_symbol(&self) -> SimpleSymbol {
		self.grammar.exit_symbol().clone()
	}
	fn is_terminal(&self, s: &SimpleSymbol) -> bool {
		s.is_terminal()
	}
	fn edges(&self, n: &BasicGrammarNode) -> Vec<(SimpleSymbol, BasicGrammarNode)> {
		let id = n.payload().node_id();
		self.adjacency.get(&id).cloned().unwrap_or_default()
	}
	fn start_node_of(&self, nt: &SimpleSymbol) -> BasicGrammarNode {
		self.grammar.start_node_of(nt).expect("unknown nonterminal").clone()
	}
}
