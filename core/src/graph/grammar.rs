//! Grammar traits and minimal implementations mirroring F# interfaces.
use super::symbol::{SimpleSymbol, Symbol};
use crate::error::{PyError, Result};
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
	pub fn symbol(&self) -> &SimpleSymbol {
		&self.symbol
	}
}

impl GrammarNodePayload for BasicGrammarNodePayload {
	fn machine_symbol(&self) -> &dyn Symbol {
		&self.symbol
	}
	fn node_id(&self) -> usize {
		self.node_id
	}
	fn is_reducible(&self) -> bool {
		self.reducible
	}
}

/// Minimal node impl.
#[derive(Clone, Debug)]
pub struct BasicGrammarNode {
	payload: BasicGrammarNodePayload,
}

impl BasicGrammarNode {
	pub fn new(payload: BasicGrammarNodePayload) -> Self {
		Self { payload }
	}
}

impl GrammarNode for BasicGrammarNode {
	type Payload = BasicGrammarNodePayload;
	fn payload(&self) -> &Self::Payload {
		&self.payload
	}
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
}

impl GrammarRule for BasicGrammarRule {
	fn name(&self) -> &str {
		&self.name
	}
	fn start_node(&self) -> &dyn GrammarNode<Payload = Self::NodePayload> {
		&self.start
	}
	type NodePayload = BasicGrammarNodePayload;
}

/// Minimal grammar impl with symbol->rule mapping.
#[derive(Clone, Debug)]
pub struct BasicGrammar {
	rules: Vec<BasicGrammarRule>,
	exit: SimpleSymbol,
	by_symbol: std::collections::HashMap<String, usize>, // key by symbol name
}

impl BasicGrammar {
	pub fn new(exit: SimpleSymbol) -> Self {
		Self { rules: Vec::new(), exit, by_symbol: HashMap::new() }
	}

	pub fn add_rule(&mut self, sym: &SimpleSymbol, rule: BasicGrammarRule) -> Result<()> {
		let idx = self.rules.len();
		if self.by_symbol.insert(sym.name().to_string(), idx).is_some() {
			return Err(PyError::Grammar(format!(
				"duplicate rule for symbol {}",
				sym.name()
			)));
		}
		self.rules.push(rule);
		Ok(())
	}

	/// Returns the grammar's exit symbol.
	pub fn exit_symbol(&self) -> &SimpleSymbol {
		&self.exit
	}

	/// Returns the start node of the grammar (the start of the first rule).
	pub fn start_node(&self) -> &BasicGrammarNode {
		&self.rules[0].start
	}

	/// Returns the start node of the rule that defines the given nonterminal, if any.
	pub fn start_node_of(&self, nt: &SimpleSymbol) -> Option<&BasicGrammarNode> {
		self.by_symbol.get(nt.name()).map(|&i| &self.rules[i].start)
	}

	/// Outgoing transitions (symbol, target) of a grammar node.
	/// TODO: replace stub with your actual adjacency lookup (e.g. via graph module).
	pub fn edges_of(&self, _n: &BasicGrammarNode) -> Vec<(SimpleSymbol, BasicGrammarNode)> {
		// placeholder until full graph linkage is integrated
		Vec::new()
	}
}

impl Grammar for BasicGrammar {
	type Rule = BasicGrammarRule;
	fn rules(&self) -> &[Self::Rule] {
		&self.rules
	}
	fn exit_symbol(&self) -> &dyn Symbol {
		&self.exit
	}
	fn get_rule(&self, sym: &dyn Symbol) -> Result<&Self::Rule> {
		let key = sym.name();
		match self.by_symbol.get(key) {
			Some(&i) => Ok(&self.rules[i]),
			None => Err(PyError::UnknownSymbol { name: key.to_string() }),
		}
	}
}
