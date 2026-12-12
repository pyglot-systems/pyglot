use std::collections::{BTreeMap, BTreeSet};

use crate::graph::grammar::{NodeId, RuleId};
use crate::graph::macro_state::{MacroState, MacroStateEdgePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::elr1::lookahead::LookaheadAtom;
use crate::pilot::token::TerminalSymbol;
use crate::pilot::types::ItemKey;

/// Index-based edge (until edges use handles instead of by-value nodes).
#[derive(Clone, Debug)]
pub struct PilotEdge {
	pub from: usize,
	pub to: usize,
	pub payload: MacroStateEdgePayload,
}

/// Graph-native pilot payload (states + edges with your payload types).
#[derive(Clone, Debug, Default)]
pub struct PilotGraph {
	pub states: Vec<MacroState>,
	pub edges: Vec<PilotEdge>,
	/// Axiom rule accepted after it reduces at end of input.
	pub axiom_rule: Option<RuleId>,
	/// Nonterminal symbol needed for the goto following a rule reduction.
	pub rule_symbols: BTreeMap<RuleId, SimpleSymbol>,
	/// Canonical initial node of every reachable rule, used for null reductions.
	pub rule_start_nodes: BTreeMap<RuleId, NodeId>,
}

impl PilotGraph {
	/// Start macro-state id (assumed to be 0 by the builder).
	pub fn start_state_id(&self) -> u32 { 0 }

	/// For error messages: list of terminal symbol names that leave this state.
	pub fn expected_terminals(&self, sid: u32) -> Vec<String> {
		self
			.edges
			.iter()
			.filter(|e| e.from as u32 == sid && e.payload.symbol.is_terminal())
			.map(|e| e.payload.symbol.name().to_string())
			.collect()
	}

	/// Typed counterpart of [`Self::expected_terminals`]: the same admitted terminal
	/// edges projected as [`LookaheadAtom::Terminal`] atoms. The ELR(0) table has no
	/// dedicated end-of-input action column — acceptance happens when the axiom
	/// reduces at end of input — so these atoms never include
	/// [`LookaheadAtom::EndOfInput`]; a consumer that must distinguish an authored
	/// EOF-like terminal from genuine end-of-input uses the runtime's typed
	/// expectation set instead.
	pub fn expected_lookahead(&self, sid: u32) -> Vec<LookaheadAtom> {
		self
			.edges
			.iter()
			.filter(|e| e.from as u32 == sid && e.payload.symbol.is_terminal())
			.map(|e| {
				LookaheadAtom::Terminal(
					TerminalSymbol::from_terminal(e.payload.symbol.clone())
						.expect("terminal edges hold only authored terminals"),
				)
			})
			.collect()
	}

	/// Finds the transition on a terminal or nonterminal symbol.
	///
	/// [`build_elr_0`](super::builder::build_elr_0) emits at most one edge for
	/// each `(state, symbol)` pair. Manually constructed pilots must preserve
	/// that deterministic invariant; this lookup returns the first matching edge
	/// and does not validate uniqueness.
	pub fn transition_edge(&self, sid: u32, sym: &SimpleSymbol) -> Option<&PilotEdge> {
		self.edges.iter().find(|edge| edge.from as u32 == sid && edge.payload.symbol == *sym)
	}

	/// Returns distinct reducible candidate identities in a state.
	///
	/// `RuleId` alone is insufficient: different final machine nodes of the
	/// same rule may describe distinct reduction handles.
	pub fn reducible_items(&self, sid: u32) -> Vec<ItemKey> {
		let state = &self.states[sid as usize];
		state
			.base_items
			.items
			.iter()
			.chain(state.closure_items.items.iter())
			.filter(|item| item.reducible)
			.map(|item| item.key)
			.collect::<BTreeSet<_>>()
			.into_iter()
			.collect()
	}

	/// Borrow all outgoing edges from a state (no allocation).
	pub fn edges_from<'a>(&'a self, sid: u32) -> impl Iterator<Item = &'a PilotEdge> + 'a {
		self.edges.iter().filter(move |e| e.from as u32 == sid)
	}

	/// Borrow all outgoing terminal edges from a state (no allocation).
	pub fn terminal_edges_from<'a>(&'a self, sid: u32) -> impl Iterator<Item = &'a PilotEdge> + 'a {
		self.edges.iter().filter(move |e| e.from as u32 == sid && e.payload.symbol.is_terminal())
	}
}
