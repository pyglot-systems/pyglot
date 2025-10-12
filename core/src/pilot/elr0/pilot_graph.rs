use crate::graph::macro_state::{MacroState, MacroStateEdgePayload};
use crate::graph::symbol::Symbol;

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
}

impl PilotGraph {
	/// Start macro-state id (assumed to be 0 by the builder).
	pub fn start_state_id(&self) -> u32 { 0 }

	/// True if this state contains any reducible item.
	pub fn state_has_reducible(&self, sid: u32) -> bool {
		let s = &self.states[sid as usize];
		s.base_items.items.iter().any(|it| it.key.reducible)
			|| s.closure_items.items.iter().any(|it| it.key.reducible)
	}

	/// For error messages: list of terminal symbol names that leave this state.
	pub fn expected_terminals(&self, sid: u32) -> Vec<String> {
		self
			.edges
			.iter()
			.filter(|e| e.from as u32 == sid && e.payload.symbol.is_terminal())
			.map(|e| e.payload.symbol.name().to_string())
			.collect()
	}

	/// Deterministic transition on a terminal (ELR(0) assumption).
	/// Returns the unique next state if an edge with `sym` exists.
	pub fn transition(&self, sid: u32, sym: &str) -> Option<u32> {
		self
			.edges
			.iter()
			.find(|e| {
				e.from as u32 == sid && e.payload.symbol.is_terminal() && e.payload.symbol.name() == sym
			})
			.map(|e| e.to as u32)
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
