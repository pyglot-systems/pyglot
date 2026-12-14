//! # Grammar Graph
//!
//! A grammar graph models the structure of a grammar directly as a
//! connected network of nodes and edges. Each grammar rule contributes
//! a subgraph with one entry and one or more final nodes. The complete grammar
//! is the union of all rule subgraphs.
//!
//! Edge *insertion* order is not part of a graph's identity. Each node keeps its
//! outgoing edges sorted by `(symbol, target)` — the canonical edge order — at the
//! single site that mutates them, and that one order is what the canonical wire
//! encoding, the content fingerprint and every deployed runtime projection read.
//! Two graphs assembled from the same edges added in a different order are
//! therefore the same graph in every observable byte, including the executable
//! artifact; `from_bytes` re-imports canonical bytes into that same order.

use super::symbol::{SimpleSymbol, Symbol};
use crate::error::{PyError, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, btree_map::Entry};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

const GRAMMAR_WIRE_MAGIC: &[u8; 8] = b"PYGLGRM\0";
/// Version of the canonical grammar byte representation.
pub const CANONICAL_GRAMMAR_WIRE_VERSION: u16 = 1;

/// Failure while decoding a canonical grammar artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrammarCodecError {
	InvalidMagic,
	UnsupportedVersion(u16),
	Truncated,
	InvalidUtf8,
	InvalidValue(&'static str),
	TooLarge(&'static str),
	Grammar(String),
}

impl std::fmt::Display for GrammarCodecError {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::InvalidMagic => write!(formatter, "invalid canonical grammar artifact magic"),
			Self::UnsupportedVersion(version) => {
				write!(formatter, "unsupported canonical grammar version {version}")
			}
			Self::Truncated => write!(formatter, "truncated canonical grammar artifact"),
			Self::InvalidUtf8 => write!(formatter, "canonical grammar artifact contains invalid UTF-8"),
			Self::InvalidValue(field) => write!(formatter, "invalid canonical grammar field: {field}"),
			Self::TooLarge(field) => write!(formatter, "canonical grammar field is too large: {field}"),
			Self::Grammar(message) => write!(formatter, "canonical grammar is invalid: {message}"),
		}
	}
}

impl std::error::Error for GrammarCodecError {}

const MAX_WIRE_ITEMS: u32 = 1_000_000;
const MAX_WIRE_STRING: u32 = 16 * 1024 * 1024;

/// Identifies a rule/component within one [`BasicGrammar`] instance.
///
/// Rule IDs are opaque grammar-local values. They are not stable across
/// independently constructed grammars or processes.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct RuleId(pub u32);

/// Identifies a node within one grammar rule/component.
///
/// `NodeId` is rule-local; pair it with its owning [`RuleId`] through
/// [`GrammarNodeKey`] for complete canonical Grammar Graph node identity.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct NodeId(pub u32);

/// Node-local semantic payload.
pub trait GrammarNodePayload: Send + Sync {
	fn node_id(&self) -> usize;
	fn is_reducible(&self) -> bool;
}

/// A node in the grammar graph (nonterminal/terminal usages).
pub trait GrammarNode: Send + Sync {
	type Payload: GrammarNodePayload;
	fn payload(&self) -> &Self::Payload;
}

/// A grammar rule/component with one canonical nonterminal and a start node.
pub trait GrammarRule: Send + Sync {
	fn component_symbol(&self) -> &dyn Symbol;
	fn start_node(&self) -> &dyn GrammarNode<Payload = Self::NodePayload>;
	type NodePayload: GrammarNodePayload;
}

/// A grammar is a set of components with lookup by nonterminal symbol.
pub trait Grammar: Send + Sync {
	type Rule: GrammarRule;
	fn rules(&self) -> &[Self::Rule];
	fn get_rule(&self, sym: &dyn Symbol) -> Result<&Self::Rule>;
}

/// Minimal node payload implementation.
#[derive(Clone, Debug)]
pub struct BasicGrammarNodePayload {
	node_id: usize,
	reducible: bool,
}

impl BasicGrammarNodePayload {
	pub fn new(node_id: usize, reducible: bool) -> Self { Self { node_id, reducible } }
}

impl GrammarNodePayload for BasicGrammarNodePayload {
	fn node_id(&self) -> usize { self.node_id }
	fn is_reducible(&self) -> bool { self.reducible }
}

#[derive(Clone, Debug)]
pub struct BasicGrammarNode {
	payload: BasicGrammarNodePayload,
	edges: Vec<BasicGrammarEdge>,
}

impl BasicGrammarNode {
	pub fn new(payload: BasicGrammarNodePayload) -> Self { Self { payload, edges: Vec::new() } }

	/// Inserts one outgoing edge at its canonical position.
	///
	/// This is the only place a node's edge vector mutates, and it keeps the
	/// vector sorted by `(symbol, target)`, so vector order *is* the grammar's
	/// canonical edge order and the caller's insertion order is not observable
	/// anywhere downstream. Owning the order here — rather than sorting a copy in
	/// each consumer — is what keeps the canonical wire encoding, the content
	/// fingerprint and every runtime projection reading the same adjacency in the
	/// same order. Sorting only in the codec was the defect: a projection that
	/// deployed raw insertion order emitted different executable bytes than the
	/// canonical-byte route for one and the same graph.
	///
	/// Insertion is stable, so equal `(symbol, target)` pairs keep their relative
	/// order. Duplicated edges stay constructible here but are refused by the
	/// canonical encoder's own import rule, which requires strictly ordered edges.
	/// The cost is a search plus a tail shift bounded by the node's out-degree —
	/// one label per continuation, not a grammar-sized quantity — so construction
	/// stays linear overall, with an O(k²) insertion tail only at a single node
	/// whose out-degree k is far beyond observed grammar widths.
	fn add_edge_to(&mut self, symbol: SimpleSymbol, target: GrammarNodeKey) {
		let edge = BasicGrammarEdge { symbol, target };
		let position = self.edges.partition_point(|existing| {
			(&existing.symbol, &existing.target) < (&edge.symbol, &edge.target)
		});
		self.edges.insert(position, edge);
	}

	/// Borrows outgoing edges to canonical grammar-owned target nodes, in the
	/// grammar's canonical edge order.
	///
	/// The slice is maintained sorted by `(symbol, target)` by the only mutating
	/// site, reached publicly through [`BasicGrammar::add_edge`], and is therefore
	/// the single ordering every consumer reads: the canonical wire encoding, the
	/// content fingerprint, the deployed runtime edge array and the diagnostic
	/// ordinals derived from it. Consumers must not re-sort it, and must not
	/// assume the order the caller added edges in — that order is deliberately not
	/// retained.
	pub fn out_edges(&self) -> &[BasicGrammarEdge] { &self.edges }
}

impl GrammarNode for BasicGrammarNode {
	type Payload = BasicGrammarNodePayload;
	fn payload(&self) -> &Self::Payload { &self.payload }
}

fn node_id_from_payload(payload: &BasicGrammarNodePayload) -> Result<NodeId> {
	let node_id = payload.node_id();
	let node_id =
		u32::try_from(node_id).map_err(|_| PyError::NodeIdOutOfRange { node_id, max: u32::MAX })?;
	Ok(NodeId(node_id))
}

/// Rule-qualified identity of a node in one `BasicGrammar`.
///
/// `node` is unique only within `rule`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GrammarNodeKey {
	pub rule: RuleId,
	pub node: NodeId,
}

impl GrammarNodeKey {
	pub fn new(rule: RuleId, node: NodeId) -> Self { Self { rule, node } }
}

/// A canonical grammar edge.
///
/// Its target is resolved through `BasicGrammar` to a temporary borrow rather
/// than retained as a cloned node.
#[derive(Clone, Debug)]
pub struct BasicGrammarEdge {
	symbol: SimpleSymbol,
	target: GrammarNodeKey,
}

impl BasicGrammarEdge {
	pub fn symbol(&self) -> &SimpleSymbol { &self.symbol }
	pub fn target(&self) -> GrammarNodeKey { self.target }
}

/// Construction-time owner of the canonical nodes belonging to one grammar rule.
#[derive(Clone, Debug)]
pub struct BasicGrammarRule {
	component_symbol: SimpleSymbol,
	start: NodeId,
	nodes: BTreeMap<NodeId, BasicGrammarNode>,
}

impl BasicGrammarRule {
	/// Creates a component and takes ownership of its entry node.
	///
	/// `component_symbol` must be a nonterminal. Authored/display labels belong
	/// to source or diagnostic metadata rather than this parser-control record.
	///
	/// Node IDs must be in `0..=u32::MAX`; an out-of-range entry ID returns
	/// [`PyError::NodeIdOutOfRange`] before a rule is created. The entry node's
	/// rule-local `NodeId` becomes the rule start identity.
	pub fn new(component_symbol: SimpleSymbol, start: BasicGrammarNode) -> Result<Self> {
		if component_symbol.is_terminal() {
			return Err(PyError::InvalidComponentSymbol { name: component_symbol.name().to_string() });
		}
		let start_id = node_id_from_payload(start.payload())?;
		let mut nodes = BTreeMap::new();
		nodes.insert(start_id, start);
		Ok(Self { component_symbol, start: start_id, nodes })
	}

	/// Returns the canonical nonterminal represented by this component.
	pub fn component_symbol(&self) -> &SimpleSymbol { &self.component_symbol }

	/// Adds a node owned by this rule.
	///
	/// Node IDs must be in `0..=u32::MAX`. Duplicate or out-of-range IDs return
	/// an error before changing the rule; a duplicate preserves its canonical
	/// node and adjacency.
	pub fn add_node(&mut self, node: BasicGrammarNode) -> Result<()> {
		let node_id = node_id_from_payload(node.payload())?;
		let rule_name = self.component_symbol.name();
		// Duplicate rejection must not replace the canonical node or its adjacency.
		match self.nodes.entry(node_id) {
			Entry::Occupied(_) => {
				Err(PyError::Grammar(format!("duplicate node ID {} in rule {}", node_id.0, rule_name)))
			}
			Entry::Vacant(entry) => {
				entry.insert(node);
				Ok(())
			}
		}
	}

	fn node_by_id(&self, node_id: NodeId) -> Option<&BasicGrammarNode> { self.nodes.get(&node_id) }

	fn node_by_id_mut(&mut self, node_id: NodeId) -> Option<&mut BasicGrammarNode> {
		self.nodes.get_mut(&node_id)
	}

	/// Iterates the rule-local `NodeId` of every node owned by this rule.
	///
	/// This is a narrow read-only accessor for whole-net grammar analysis. It is
	/// intentionally not a mutable node view.
	pub fn node_ids(&self) -> impl Iterator<Item = NodeId> + '_ { self.nodes.keys().copied() }
}

impl GrammarRule for BasicGrammarRule {
	fn component_symbol(&self) -> &dyn Symbol { &self.component_symbol }
	fn start_node(&self) -> &dyn GrammarNode<Payload = Self::NodePayload> {
		self.nodes.get(&self.start).expect("rule start node must exist")
	}
	type NodePayload = BasicGrammarNodePayload;
}

/// Derived lookup: canonical nonterminal symbol → grammar-local rule identity.
#[derive(Clone, Debug, Default)]
struct RuleIndex(HashMap<SimpleSymbol, RuleId>);

impl RuleIndex {
	/// Inserts a canonical nonterminal → grammar-local rule identity mapping.
	#[inline]
	fn insert_nt(&mut self, nt: SimpleSymbol, rule_id: RuleId) -> Option<RuleId> {
		debug_assert!(!nt.is_terminal());
		self.0.insert(nt, rule_id)
	}

	/// Returns the grammar-local rule identity associated with a symbol, if any.
	#[inline]
	fn get_id(&self, symbol: &SimpleSymbol) -> Option<RuleId> { self.0.get(symbol).copied() }
}

/// Mutable construction-time owner of canonical rules, nodes, and adjacency.
///
/// Rules own their nonterminal symbols and are indexed by those full symbols.
#[derive(Clone, Debug)]
pub struct BasicGrammar {
	/// All production rules that make up this grammar.
	rules: Vec<BasicGrammarRule>,

	/// Lookup table mapping each nonterminal symbol to its grammar-local rule identity.
	index: RuleIndex,

	/// Lookup table mapping grammar-local rule identities to storage positions.
	rule_positions: HashMap<RuleId, usize>,

	/// Next opaque rule identity allocated by this grammar, if any remain.
	next_rule_id: Option<u32>,

	/// The designated grammar axiom, independent of rule insertion order.
	axiom: Option<RuleId>,

	/// Ephemeral identity of this exact immutable grammar snapshot. Successful
	/// mutation replaces it so derived artifacts cannot be paired with stale or
	/// independently constructed grammar-local IDs.
	snapshot: Arc<()>,
}

impl BasicGrammar {
	/// Creates a new, initially empty grammar.
	///
	/// End-of-input is parser/lookahead control, not an authored grammar symbol,
	/// so it is deliberately absent from the Grammar Graph.
	///
	/// The grammar has no axiom until [`BasicGrammar::set_axiom`] succeeds.
	pub fn new() -> Self {
		Self {
			rules: Vec::new(),
			index: RuleIndex::default(),
			rule_positions: HashMap::new(),
			next_rule_id: Some(0),
			axiom: None,
			snapshot: Arc::new(()),
		}
	}

	/// Adds a node to an already registered rule.
	///
	/// Returns an error when `rule` is unknown or the node ID is duplicate or
	/// out of range; failure leaves the grammar unchanged.
	pub fn add_node(&mut self, rule: RuleId, node: BasicGrammarNode) -> Result<()> {
		self
			.rule_mut(rule)
			.ok_or_else(|| PyError::Grammar(format!("unknown rule ID {}", rule.0)))?
			.add_node(node)?;
		self.mark_mutated();
		Ok(())
	}

	/// Adds an edge between canonical grammar-owned nodes.
	///
	/// The edge takes its position in the source node's canonical `(symbol,
	/// target)` order, never an append position, so adding the same set of edges
	/// in any order produces one indistinguishable graph: identical canonical
	/// bytes, identical content fingerprint and identical deployed runtime edges.
	///
	/// Returns an error when either rule-qualified endpoint cannot be resolved.
	pub fn add_edge(
		&mut self,
		from: GrammarNodeKey,
		symbol: SimpleSymbol,
		to: GrammarNodeKey,
	) -> Result<()> {
		if self.node(to).is_none() {
			return Err(PyError::Grammar(format!(
				"edge target ({}, {}) does not exist",
				to.rule.0, to.node.0
			)));
		}
		let source = self.node_mut(from).ok_or_else(|| {
			PyError::Grammar(format!("edge source ({}, {}) does not exist", from.rule.0, from.node.0))
		})?;
		source.add_edge_to(symbol, to);
		self.mark_mutated();
		Ok(())
	}

	/// Adds a nonterminal component and returns its opaque grammar-local `RuleId`.
	///
	/// Rule insertion does not select the grammar axiom.
	///
	/// Returns an error if the component's canonical nonterminal already has a
	/// rule or rule IDs are exhausted.
	pub fn add_rule(&mut self, rule: BasicGrammarRule) -> Result<RuleId> {
		if self.index.get_id(rule.component_symbol()).is_some() {
			return Err(PyError::DuplicateRule);
		}
		let rule_id = RuleId(
			self
				.next_rule_id
				.ok_or_else(|| PyError::Grammar("exhausted grammar-local rule IDs".to_string()))?,
		);
		let next_rule_id = rule_id.0.checked_add(1);
		let idx = self.rules.len();
		self.index.insert_nt(rule.component_symbol().clone(), rule_id);
		self.rule_positions.insert(rule_id, idx);
		self.rules.push(rule);
		self.next_rule_id = next_rule_id;
		self.mark_mutated();
		Ok(rule_id)
	}

	/// Selects a registered nonterminal as the explicit axiom for generation.
	///
	/// Returns an error when no rule is registered for `sym`.
	pub fn set_axiom(&mut self, sym: &SimpleSymbol) -> Result<()> {
		let rule_id = self
			.rule_id_for_symbol(sym)
			.ok_or_else(|| PyError::UndefinedRule { rule: sym.name().to_string() })?;
		if self.axiom != Some(rule_id) {
			self.axiom = Some(rule_id);
			self.mark_mutated();
		}
		Ok(())
	}

	/// Returns the explicit grammar axiom's entry node identity, if an axiom is set.
	pub fn start_node_key(&self) -> Option<GrammarNodeKey> {
		let rule_id = self.axiom?;
		let rule = self.rule(rule_id)?;
		Some(GrammarNodeKey::new(rule_id, rule.start))
	}

	/// Returns the entry-node identity for a registered nonterminal, if it exists.
	pub fn start_node_key_of(&self, nt: &SimpleSymbol) -> Option<GrammarNodeKey> {
		let rule_id = self.rule_id_for_symbol(nt)?;
		self.start_node_key_of_rule(rule_id)
	}

	/// Returns the entry-node identity for a canonical grammar rule, if it exists.
	pub fn start_node_key_of_rule(&self, rule_id: RuleId) -> Option<GrammarNodeKey> {
		let rule = self.rule(rule_id)?;
		Some(GrammarNodeKey::new(rule_id, rule.start))
	}

	/// Maps a nonterminal symbol to its grammar-local RuleId.
	pub fn rule_id_of_symbol(&self, nt: &SimpleSymbol) -> Option<RuleId> { self.index.get_id(nt) }

	/// Returns the canonical nonterminal owned by a grammar component.
	///
	/// The ELR runtime uses this to perform the nonterminal goto after reducing
	/// a rule identified only by its canonical `RuleId`.
	pub fn symbol_of_rule(&self, rule_id: RuleId) -> Option<&SimpleSymbol> {
		Some(self.rule(rule_id)?.component_symbol())
	}

	/// Resolves a canonical node from its full rule-qualified identity.
	///
	/// The returned borrow is valid only for this grammar borrow; returns `None`
	/// when the rule or node does not exist.
	pub fn node(&self, key: GrammarNodeKey) -> Option<&BasicGrammarNode> {
		self.rule(key.rule)?.node_by_id(key.node)
	}

	/// Resolves a canonical node from an owning rule ID and local node ID.
	pub fn node_of_ids(&self, rule: RuleId, node: NodeId) -> Option<&BasicGrammarNode> {
		self.node(GrammarNodeKey::new(rule, node))
	}

	/// Resolve the rule that owns the given nonterminal symbol.
	///
	/// Returns the grammar-local `RuleId` currently mapped to the symbol.
	/// Returns `None` if no rule is associated with the symbol.
	pub fn rule_id_for_symbol(&self, sym: &SimpleSymbol) -> Option<RuleId> { self.index.get_id(sym) }

	/// Enumerates every canonical [`GrammarNodeKey`] of the grammar.
	///
	/// This is a narrow read-only accessor for whole-net recursive analysis
	/// (e.g. machine-net nullability) that needs every graph node, including
	/// nodes in components not reachable from the axiom. It yields nodes in
	/// rule storage order then rule-local node order for deterministic
	/// materialization, but it does not make raw `RuleId`/`NodeId` numeric order
	/// *semantic*: callers that need canonical/deterministic structure should
	/// collect into an ordered container such as [`std::collections::BTreeSet`].
	pub fn node_keys(&self) -> impl Iterator<Item = GrammarNodeKey> + '_ {
		let position_to_rule: BTreeMap<usize, RuleId> =
			self.rule_positions.iter().map(|(rule_id, &position)| (position, *rule_id)).collect();
		(0..self.rules.len()).flat_map(move |position| {
			let rule = &self.rules[position];
			let rule_id = *position_to_rule.get(&position).expect("stored rule position must resolve");
			rule.node_ids().map(move |node| GrammarNodeKey::new(rule_id, node))
		})
	}

	pub(crate) fn snapshot_token(&self) -> Arc<()> { self.snapshot.clone() }

	pub(crate) fn matches_snapshot(&self, snapshot: &Arc<()>) -> bool {
		Arc::ptr_eq(&self.snapshot, snapshot)
	}

	/// Hashes semantic graph content without including the process-local snapshot
	/// capability. The latter protects pairing, while this content identity
	/// explains what execution would actually observe.
	pub(crate) fn hash_content<H: Hasher>(&self, hasher: &mut H) {
		self.start_node_key().hash(hasher);
		for key in self.node_keys() {
			key.hash(hasher);
			let node = self.node(key).expect("node key must resolve during hashing");
			node.payload().node_id().hash(hasher);
			node.payload().is_reducible().hash(hasher);
			node.out_edges().len().hash(hasher);
			// `out_edges` is maintained in canonical `(symbol, target)` order by the
			// node itself — the order the wire encoder writes — so no local sort is
			// needed here and a rebuilt parser artifact retains its integrity
			// fingerprint whatever order the graph was assembled in.
			for edge in node.out_edges() {
				edge.symbol().hash(hasher);
				edge.target().hash(hasher);
			}
		}
	}

	/// Encodes canonical graph ownership into a versioned, deterministic byte
	/// artifact. This contains no process-local snapshot token or derived pilot
	/// state; consumers can import it and regenerate backend-specific artifacts.
	pub fn to_bytes(&self) -> Vec<u8> {
		let mut writer = WireWriter::default();
		writer.bytes(GRAMMAR_WIRE_MAGIC);
		writer.u16(CANONICAL_GRAMMAR_WIRE_VERSION);
		writer.u32(self.rules.len() as u32);
		for (position, rule) in self.rules.iter().enumerate() {
			let rule_id = self
				.rule_positions
				.iter()
				.find_map(|(id, stored_position)| (*stored_position == position).then_some(*id))
				.expect("every stored rule position must resolve");
			writer.u32(rule_id.0);
			write_symbol(&mut writer, &rule.component_symbol);
			writer.u32(rule.start.0);
			writer.u32(rule.nodes.len() as u32);
			for (node_id, node) in &rule.nodes {
				writer.u32(node_id.0);
				writer.u8(u8::from(node.payload.is_reducible()));
				writer.u32(node.edges.len() as u32);
				// The node's adjacency is already in canonical `(symbol, target)`
				// order (maintained by `BasicGrammarNode::add_edge_to`), so the
				// encoder writes it as stored and `from_bytes` can require the
				// strict order it reads back.
				for edge in &node.edges {
					write_symbol(&mut writer, &edge.symbol);
					writer.u32(edge.target.rule.0);
					writer.u32(edge.target.node.0);
				}
			}
		}
		match self.axiom {
			Some(rule_id) => {
				writer.u8(1);
				writer.u32(rule_id.0);
			}
			None => writer.u8(0),
		}
		writer.finish()
	}

	/// Imports a canonical grammar artifact and creates a fresh local snapshot.
	/// All references, bounds, IDs, and the complete byte stream are validated
	/// before the result is returned.
	pub fn from_bytes(bytes: &[u8]) -> std::result::Result<Self, GrammarCodecError> {
		let mut reader = WireReader::new(bytes);
		if reader.take(8)? != GRAMMAR_WIRE_MAGIC {
			return Err(GrammarCodecError::InvalidMagic);
		}
		let version = reader.u16()?;
		if version != CANONICAL_GRAMMAR_WIRE_VERSION {
			return Err(GrammarCodecError::UnsupportedVersion(version));
		}
		let rule_count = reader.count("rules")?;
		let mut serialized_rules = Vec::with_capacity(rule_count as usize);
		for expected_id in 0..rule_count {
			let rule_id = reader.u32()?;
			if rule_id != expected_id {
				return Err(GrammarCodecError::InvalidValue("rule IDs must follow insertion order"));
			}
			let component = read_symbol(&mut reader, false)?;
			let start = NodeId(reader.u32()?);
			let node_count = reader.count("nodes")?;
			let mut nodes = Vec::with_capacity(node_count as usize);
			let mut previous_node_id: Option<NodeId> = None;
			for _ in 0..node_count {
				let node_id = NodeId(reader.u32()?);
				if previous_node_id.is_some_and(|previous| node_id.0 <= previous.0) {
					return Err(GrammarCodecError::InvalidValue("node IDs must be strictly increasing"));
				}
				previous_node_id = Some(node_id);
				let reducible = match reader.u8()? {
					0 => false,
					1 => true,
					_ => return Err(GrammarCodecError::InvalidValue("node reducibility")),
				};
				let edge_count = reader.count("edges")?;
				let mut edges = Vec::with_capacity(edge_count as usize);
				let mut previous_edge: Option<(SimpleSymbol, GrammarNodeKey)> = None;
				for _ in 0..edge_count {
					let symbol = read_symbol(&mut reader, true)?;
					let target = GrammarNodeKey::new(RuleId(reader.u32()?), NodeId(reader.u32()?));
					if previous_edge.as_ref().is_some_and(|(previous_symbol, previous_target)| {
						(symbol.clone(), target) <= (previous_symbol.clone(), *previous_target)
					}) {
						return Err(GrammarCodecError::InvalidValue("node edges must be strictly ordered"));
					}
					previous_edge = Some((symbol.clone(), target));
					edges.push((symbol, target));
				}
				nodes.push((node_id, reducible, edges));
			}
			serialized_rules.push((RuleId(rule_id), component, start, nodes));
		}
		let axiom = match reader.u8()? {
			0 => None,
			1 => Some(RuleId(reader.u32()?)),
			_ => return Err(GrammarCodecError::InvalidValue("axiom marker")),
		};
		if !reader.is_empty() {
			return Err(GrammarCodecError::InvalidValue("trailing bytes"));
		}

		let mut grammar = Self::new();
		for (rule_id, component, start, nodes) in &serialized_rules {
			let start_node = nodes
				.iter()
				.find(|(node_id, _, _)| *node_id == *start)
				.map(|(node_id, reducible, _)| {
					BasicGrammarNode::new(BasicGrammarNodePayload::new(node_id.0 as usize, *reducible))
				})
				.ok_or(GrammarCodecError::InvalidValue("rule start node"))?;
			let actual_id = grammar
				.add_rule(
					BasicGrammarRule::new(component.clone(), start_node)
						.map_err(|error| GrammarCodecError::Grammar(error.to_string()))?,
				)
				.map_err(|error| GrammarCodecError::Grammar(error.to_string()))?;
			if actual_id != *rule_id {
				return Err(GrammarCodecError::InvalidValue("rule ID reconstruction"));
			}
			for (node_id, reducible, _) in nodes {
				if *node_id != *start {
					grammar
						.add_node(
							*rule_id,
							BasicGrammarNode::new(BasicGrammarNodePayload::new(node_id.0 as usize, *reducible)),
						)
						.map_err(|error| GrammarCodecError::Grammar(error.to_string()))?;
				}
			}
		}
		for (rule_id, _, _, nodes) in &serialized_rules {
			for (node_id, _, edges) in nodes {
				for (symbol, target) in edges {
					grammar
						.add_edge(GrammarNodeKey::new(*rule_id, *node_id), symbol.clone(), *target)
						.map_err(|error| GrammarCodecError::Grammar(error.to_string()))?;
				}
			}
		}
		if let Some(axiom_rule) = axiom {
			let symbol = grammar
				.symbol_of_rule(axiom_rule)
				.cloned()
				.ok_or(GrammarCodecError::InvalidValue("axiom rule"))?;
			grammar.set_axiom(&symbol).map_err(|error| GrammarCodecError::Grammar(error.to_string()))?;
		}
		Ok(grammar)
	}

	/// Returns a deterministic same-schema cache hint for the canonical bytes.
	/// The complete bytes remain the authority; this compact value is not a
	/// cryptographic identity and must not be used as an unvalidated cache key.
	pub fn content_fingerprint(&self) -> u64 {
		let mut value = 0xcbf29ce484222325_u64;
		for byte in self.to_bytes() {
			value ^= u64::from(byte);
			value = value.wrapping_mul(0x100000001b3);
		}
		value
	}

	/// Computes a conservative rule-level invalidation frontier for canonical
	/// grammar edits. Callers and callees in the same nonterminal dependency
	/// component are included because nullability, initial terminals, and pilot
	/// closure may propagate in either direction. This is dependency evidence,
	/// not permission to reuse derived state: pilot coordinates remain snapshot-
	/// local and require clean regeneration until a section-level proof exists.
	pub fn invalidation_frontier(&self, changed: &[RuleId]) -> BTreeSet<RuleId> {
		let mut adjacency: BTreeMap<RuleId, BTreeSet<RuleId>> = BTreeMap::new();
		for (rule_id, rule) in self.rules.iter().enumerate().map(|(position, rule)| {
			(
				*self
					.rule_positions
					.iter()
					.find(|(_, stored)| **stored == position)
					.map(|(id, _)| id)
					.expect("rule position resolves"),
				rule,
			)
		}) {
			for node in rule.nodes.values() {
				for edge in &node.edges {
					if !edge.symbol.is_terminal() {
						if let Some(callee) = self.rule_id_for_symbol(&edge.symbol) {
							adjacency.entry(rule_id).or_default().insert(callee);
							adjacency.entry(callee).or_default().insert(rule_id);
						}
					}
				}
			}
		}
		let mut frontier: BTreeSet<RuleId> = changed.iter().copied().collect();
		let mut queue: Vec<RuleId> = frontier.iter().copied().collect();
		while let Some(rule_id) = queue.pop() {
			for dependent in adjacency.get(&rule_id).into_iter().flat_map(|rules| rules.iter()) {
				if frontier.insert(*dependent) {
					queue.push(*dependent);
				}
			}
		}
		frontier
	}

	/// Logical retained-payload estimate for the immutable grammar owner. It
	/// includes graph containers and string payload lengths, but excludes
	/// allocator slack and process-local `Arc` allocation headers.
	#[cfg(feature = "backend-bench")]
	pub(crate) fn retained_bytes(&self) -> usize {
		let mut bytes = std::mem::size_of::<Self>()
			+ self.rules.len() * std::mem::size_of::<BasicGrammarRule>()
			+ self.index.0.len() * std::mem::size_of::<(SimpleSymbol, RuleId)>()
			+ self.rule_positions.len() * std::mem::size_of::<(RuleId, usize)>();
		for rule in &self.rules {
			bytes += rule.component_symbol.name().len();
			bytes += rule.nodes.len() * std::mem::size_of::<(NodeId, BasicGrammarNode)>();
			for node in rule.nodes.values() {
				bytes += node.edges.len() * std::mem::size_of::<BasicGrammarEdge>();
				bytes += node.edges.iter().map(|edge| edge.symbol.name().len()).sum::<usize>();
			}
		}
		bytes
	}

	fn mark_mutated(&mut self) { self.snapshot = Arc::new(()); }

	fn rule(&self, rule_id: RuleId) -> Option<&BasicGrammarRule> {
		self.rules.get(*self.rule_positions.get(&rule_id)?)
	}

	fn rule_mut(&mut self, rule_id: RuleId) -> Option<&mut BasicGrammarRule> {
		let position = *self.rule_positions.get(&rule_id)?;
		self.rules.get_mut(position)
	}

	fn node_mut(&mut self, key: GrammarNodeKey) -> Option<&mut BasicGrammarNode> {
		self.rule_mut(key.rule)?.node_by_id_mut(key.node)
	}
}

#[derive(Default)]
struct WireWriter {
	bytes: Vec<u8>,
}

impl WireWriter {
	fn bytes(&mut self, bytes: &[u8]) { self.bytes.extend_from_slice(bytes); }
	fn u8(&mut self, value: u8) { self.bytes.push(value); }
	fn u16(&mut self, value: u16) { self.bytes.extend_from_slice(&value.to_le_bytes()); }
	fn u32(&mut self, value: u32) { self.bytes.extend_from_slice(&value.to_le_bytes()); }
	fn finish(self) -> Vec<u8> { self.bytes }
}

struct WireReader<'a> {
	bytes: &'a [u8],
	position: usize,
}

impl<'a> WireReader<'a> {
	fn new(bytes: &'a [u8]) -> Self { Self { bytes, position: 0 } }

	fn take(&mut self, length: usize) -> std::result::Result<&'a [u8], GrammarCodecError> {
		let end = self.position.checked_add(length).ok_or(GrammarCodecError::Truncated)?;
		let bytes = self.bytes.get(self.position..end).ok_or(GrammarCodecError::Truncated)?;
		self.position = end;
		Ok(bytes)
	}

	fn u8(&mut self) -> std::result::Result<u8, GrammarCodecError> {
		Ok(*self.take(1)?.first().expect("one byte exists"))
	}

	fn u16(&mut self) -> std::result::Result<u16, GrammarCodecError> {
		Ok(u16::from_le_bytes(self.take(2)?.try_into().expect("two bytes exist")))
	}

	fn u32(&mut self) -> std::result::Result<u32, GrammarCodecError> {
		Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("four bytes exist")))
	}

	fn count(&mut self, field: &'static str) -> std::result::Result<u32, GrammarCodecError> {
		let value = self.u32()?;
		if value > MAX_WIRE_ITEMS {
			return Err(GrammarCodecError::TooLarge(field));
		}
		Ok(value)
	}

	fn is_empty(&self) -> bool { self.position == self.bytes.len() }
}

fn write_symbol(writer: &mut WireWriter, symbol: &SimpleSymbol) {
	writer.u8(u8::from(symbol.is_terminal()));
	writer.u32(symbol.name().len() as u32);
	writer.bytes(symbol.name().as_bytes());
}

fn read_symbol(
	reader: &mut WireReader<'_>,
	_terminal_allowed: bool,
) -> std::result::Result<SimpleSymbol, GrammarCodecError> {
	let terminal = match reader.u8()? {
		0 => false,
		1 => true,
		_ => return Err(GrammarCodecError::InvalidValue("symbol kind")),
	};
	if !_terminal_allowed && terminal {
		return Err(GrammarCodecError::InvalidValue("component symbol kind"));
	}
	let length = reader.u32()?;
	if length > MAX_WIRE_STRING {
		return Err(GrammarCodecError::TooLarge("symbol name"));
	}
	let name = std::str::from_utf8(reader.take(length as usize)?)
		.map_err(|_| GrammarCodecError::InvalidUtf8)?;
	Ok(SimpleSymbol::new(name, terminal))
}

impl Default for BasicGrammar {
	fn default() -> Self { Self::new() }
}

impl Grammar for BasicGrammar {
	type Rule = BasicGrammarRule;
	fn rules(&self) -> &[Self::Rule] { &self.rules }
	fn get_rule(&self, sym: &dyn Symbol) -> Result<&Self::Rule> {
		let key = sym.name();
		let symbol = SimpleSymbol::new(key, sym.is_terminal());
		if let Some(rule_id) = self.index.get_id(&symbol) {
			Ok(self.rule(rule_id).expect("rule index must resolve to a rule"))
		} else {
			Err(PyError::UnknownSymbol { name: key.to_string() })
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn node() -> BasicGrammarNode { BasicGrammarNode::new(BasicGrammarNodePayload::new(0, false)) }

	#[test]
	fn final_rule_id_is_allocated_before_exhaustion() {
		let first = SimpleSymbol::non_terminal("First");
		let second = SimpleSymbol::non_terminal("Second");
		let mut grammar = BasicGrammar::new();
		grammar.next_rule_id = Some(u32::MAX);

		assert_eq!(
			grammar.add_rule(BasicGrammarRule::new(first, node()).unwrap()).unwrap(),
			RuleId(u32::MAX)
		);
		assert_eq!(grammar.next_rule_id, None);
		assert!(matches!(
			grammar.add_rule(BasicGrammarRule::new(second.clone(), node()).unwrap()),
			Err(PyError::Grammar(_))
		));
		assert_eq!(grammar.rules.len(), 1);
		assert!(grammar.rule_id_for_symbol(&second).is_none());
	}

	#[test]
	fn canonical_grammar_wire_round_trip_preserves_content_and_fresh_snapshot() {
		let mut grammar = BasicGrammar::new();
		let rule = grammar
			.add_rule(
				BasicGrammarRule::new(
					SimpleSymbol::non_terminal("Start"),
					BasicGrammarNode::new(BasicGrammarNodePayload::new(4, false)),
				)
				.expect("rule shape"),
			)
			.expect("rule");
		grammar
			.add_node(rule, BasicGrammarNode::new(BasicGrammarNodePayload::new(9, true)))
			.expect("node");
		grammar
			.add_edge(
				GrammarNodeKey::new(rule, NodeId(4)),
				SimpleSymbol::terminal("token"),
				GrammarNodeKey::new(rule, NodeId(9)),
			)
			.expect("edge");
		grammar.set_axiom(&SimpleSymbol::non_terminal("Start")).expect("axiom");

		let bytes = grammar.to_bytes();
		let imported = BasicGrammar::from_bytes(&bytes).expect("round trip");
		assert_eq!(grammar.to_bytes(), imported.to_bytes());
		assert_eq!(grammar.content_fingerprint(), imported.content_fingerprint());
		assert_eq!(grammar.start_node_key(), imported.start_node_key());
		assert!(!grammar.matches_snapshot(&imported.snapshot));
	}

	#[test]
	fn canonical_grammar_wire_rejects_trailing_and_truncated_bytes() {
		let bytes = BasicGrammar::new().to_bytes();
		assert!(matches!(
			BasicGrammar::from_bytes(&bytes[..bytes.len() - 1]),
			Err(GrammarCodecError::Truncated)
		));
		let mut trailing = bytes;
		trailing.push(0);
		assert!(matches!(
			BasicGrammar::from_bytes(&trailing),
			Err(GrammarCodecError::InvalidValue("trailing bytes"))
		));
	}

	#[test]
	fn invalidation_frontier_follows_rule_dependency_components() {
		let mut grammar = BasicGrammar::new();
		let a = grammar
			.add_rule(BasicGrammarRule::new(SimpleSymbol::non_terminal("A"), node()).expect("A shape"))
			.expect("A");
		let b = grammar
			.add_rule(BasicGrammarRule::new(SimpleSymbol::non_terminal("B"), node()).expect("B shape"))
			.expect("B");
		let c = grammar
			.add_rule(BasicGrammarRule::new(SimpleSymbol::non_terminal("C"), node()).expect("C shape"))
			.expect("C");
		grammar
			.add_edge(
				GrammarNodeKey::new(a, NodeId(0)),
				SimpleSymbol::non_terminal("B"),
				GrammarNodeKey::new(b, NodeId(0)),
			)
			.expect("call edge");
		assert_eq!(grammar.invalidation_frontier(&[b]), [a, b].into_iter().collect());
		assert_eq!(grammar.invalidation_frontier(&[c]), [c].into_iter().collect());
	}
}
