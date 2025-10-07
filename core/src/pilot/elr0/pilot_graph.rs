use crate::graph::macro_state::{MacroState, MacroStateEdgePayload};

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
