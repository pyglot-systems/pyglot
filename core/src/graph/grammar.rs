//! # Grammar Graph
//!
//! A grammar graph models the structure of a grammar directly as a
//! connected network of nodes and edges. Each grammar rule contributes
//! a subgraph with a single entry and exit node. The complete grammar
//! is the union of all rule subgraphs.

use super::symbol::{SimpleSymbol, Symbol};
use crate::error::{PyError, Result};
use crate::pilot::types::{NodeId, RuleId};
use std::collections::HashMap;

/// Payload carried by a grammar node (e.g., machine symbol, etc.).
pub trait GrammarNodePayload: Send + Sync {
	fn machine_symbol(&self) -> &dyn Symbol;
	fn node_id(&self) -> usize;
	fn is_reducible(&self) -> bool;
}

/// A node in the grammar graph (nonterminal/terminal usages).
pub trait GrammarNode: Send + Sync {
	type Payload: GrammarNodePayload;
	fn payload(&self) -> &Self::Payload;
}

/// A grammar rule with a name and a start node (entry into the rule graph).
pub trait GrammarRule: Send + Sync {
	fn name(&self) -> &str;
	fn start_node(&self) -> &dyn GrammarNode<Payload = Self::NodePayload>;
	type NodePayload: GrammarNodePayload;
}

/// A grammar is a set of grammar rules, with an exit symbol and lookup by symbol.
pub trait Grammar: Send + Sync {
	type Rule: GrammarRule;
	fn rules(&self) -> &[Self::Rule];
	fn exit_symbol(&self) -> &dyn Symbol;
	fn get_rule(&self, sym: &dyn Symbol) -> Result<&Self::Rule>;
}

/// Minimal payload impl.
#[derive(Clone, Debug)]
pub struct BasicGrammarNodePayload {
	symbol: SimpleSymbol,
	node_id: usize,
	reducible: bool,
}

impl BasicGrammarNodePayload {
	pub fn new(symbol: SimpleSymbol, node_id: usize, reducible: bool) -> Self {
		Self { symbol, node_id, reducible }
	}
	pub fn symbol(&self) -> &SimpleSymbol { &self.symbol }
}

impl GrammarNodePayload for BasicGrammarNodePayload {
	fn machine_symbol(&self) -> &dyn Symbol { &self.symbol }
	fn node_id(&self) -> usize { self.node_id }
	fn is_reducible(&self) -> bool { self.reducible }
}

#[derive(Clone, Debug)]
pub struct BasicGrammarNode {
	payload: BasicGrammarNodePayload,
	edges: Vec<(SimpleSymbol, BasicGrammarNodePayload)>,
}

impl BasicGrammarNode {
	pub fn new(payload: BasicGrammarNodePayload) -> Self { Self { payload, edges: Vec::new() } }

	/// Attach an edge from this node to `to` with symbol `sym`.
	/// We store the target *payload* so the node is self-contained; reconstruction is lossless via node_id().
	pub fn add_edge_to(&mut self, sym: SimpleSymbol, to: &BasicGrammarNode) {
		self.edges.push((sym, to.payload().clone()));
	}

	/// Outgoing edges as `(symbol, target-node)`. Rebuilds nodes from stored payloads.
	pub fn out_edges(&self) -> Vec<(SimpleSymbol, BasicGrammarNode)> {
		self.edges.iter().map(|(s, p)| (s.clone(), BasicGrammarNode::new(p.clone()))).collect()
	}
}

impl GrammarNode for BasicGrammarNode {
	type Payload = BasicGrammarNodePayload;
	fn payload(&self) -> &Self::Payload { &self.payload }
}

/// Minimal rule impl.
#[derive(Clone, Debug)]
pub struct BasicGrammarRule {
	name: String,
	start: BasicGrammarNode,
}

impl BasicGrammarRule {
	pub fn new<N: Into<String>>(name: N, start: BasicGrammarNode) -> Self {
		Self { name: name.into(), start }
	}

	/// Resolve a node by traversing the rule's graph structure.
	/// For now, this is a placeholder that returns the start node if node_id is 0.
	pub fn node_by_id(&self, node_id: usize) -> Option<BasicGrammarNode> {
		if node_id == 0 {
			Some(self.start.clone())
		} else {
			// TODO: Implement full node traversal by ID
			None
		}
	}
}

impl GrammarRule for BasicGrammarRule {
	fn name(&self) -> &str { &self.name }
	fn start_node(&self) -> &dyn GrammarNode<Payload = Self::NodePayload> { &self.start }
	type NodePayload = BasicGrammarNodePayload;
}

/// Fast lookup: nonterminal name → index into `rules`.
#[derive(Clone, Debug, Default)]
struct RuleIndex(HashMap<String, usize>);

impl RuleIndex {
	/// Inserts a new nonterminal name → rule index mapping.
	#[inline]
	fn insert_nt(&mut self, nt_name: &str, idx: usize) -> Option<usize> {
		self.0.insert(nt_name.to_string(), idx)
	}

	/// Returns the rule index associated with a nonterminal name, if any.
	#[inline]
	fn get_idx(&self, nt_name: &str) -> Option<usize> { self.0.get(nt_name).copied() }
}

/// Minimal grammar implementation with explicit rule storage and
/// a lightweight index for nonterminal lookup.
#[derive(Clone, Debug)]
pub struct BasicGrammar {
	/// All production rules that make up this grammar.
	rules: Vec<BasicGrammarRule>,

	/// Lookup table mapping each nonterminal symbol to its rule index.
	index: RuleIndex,

	/// Special symbol representing the grammar’s end-of-input marker.
	exit: SimpleSymbol,
}

impl BasicGrammar {
	/// Creates a new, initially empty grammar with a specified end marker.
	pub fn new(exit: SimpleSymbol) -> Self {
		Self { rules: Vec::new(), index: RuleIndex::default(), exit }
	}

	/// Convenience: attach an edge on a node using the grammar API.
	/// This does not mutate the grammar itself; it forwards to the node.
	pub fn add_edge(&self, from: &mut BasicGrammarNode, sym: SimpleSymbol, to: &BasicGrammarNode) {
		from.add_edge_to(sym, to);
	}

	/// Adds a new rule for a given nonterminal symbol.
	/// Returns an error if the nonterminal already has a rule.
	pub fn add_rule(&mut self, sym: &SimpleSymbol, rule: BasicGrammarRule) -> Result<()> {
		let idx = self.rules.len();
		if self.index.insert_nt(sym.name(), idx).is_some() {
			return Err(PyError::DuplicateRule);
		}
		self.rules.push(rule);
		Ok(())
	}

	/// Returns the grammar’s start node (by convention: the first rule’s start).
	pub fn start_node(&self) -> &BasicGrammarNode { &self.rules[0].start }

	/// Returns the start node for the given nonterminal, if it exists.
	pub fn start_node_of(&self, nt: &SimpleSymbol) -> Option<&BasicGrammarNode> {
		self.index.get_idx(nt.name()).map(|i| &self.rules[i].start)
	}

	/// Returns the grammar’s end-of-input marker.
	pub fn exit_symbol(&self) -> &SimpleSymbol { &self.exit }

	/// Map a nonterminal symbol to its rule index as RuleId.
	pub fn rule_id_of_symbol(&self, nt: &SimpleSymbol) -> Option<RuleId> {
		let name = nt.name();
		let idx = self.index.get_idx(name)?;
		Some(RuleId(idx as u32))
	}

	/// Resolve a node from (rule id, node id).
	pub fn node_of_ids(&self, rule: RuleId, node: NodeId) -> Option<BasicGrammarNode> {
		self.rules.get(rule.0 as usize)?.node_by_id(node.0 as usize)
	}

	/// Resolve the rule that owns the given nonterminal symbol.
	///
	/// Returns a `RuleId` based on the grammar’s internal `index`
	/// mapping (nonterminal name → rule position).
	/// Returns `None` if no rule is associated with the symbol.
	pub fn rule_id_for_symbol(&self, sym: &SimpleSymbol) -> Option<RuleId> {
		self.index.0.get(sym.name()).map(|i| RuleId(*i as u32))
	}
}

impl Grammar for BasicGrammar {
	type Rule = BasicGrammarRule;
	fn rules(&self) -> &[Self::Rule] { &self.rules }
	fn exit_symbol(&self) -> &dyn Symbol { &self.exit }
	fn get_rule(&self, sym: &dyn Symbol) -> Result<&Self::Rule> {
		let key = sym.name();
		if let Some(i) = self.index.get_idx(key) {
			Ok(&self.rules[i])
		} else {
			Err(PyError::UnknownSymbol { name: key.to_string() })
		}
	}
}
