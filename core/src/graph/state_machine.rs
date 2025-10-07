//! Deterministic macro-state machine (shell).
use super::macro_state::MacroStateNode;

/// Minimal state machine over macro-state nodes.
/// Add builders/indices as algorithms materialize.
#[derive(Clone, Debug, Default)]
pub struct StateMachine {
	pub nodes: Vec<MacroStateNode>,
}

impl StateMachine {
	pub fn new() -> Self {
		Self { nodes: Vec::new() }
	}
	pub fn add_node(&mut self, node: MacroStateNode) -> usize {
		let id = self.nodes.len();
		self.nodes.push(node);
		id
	}
	pub fn get(&self, id: usize) -> Option<&MacroStateNode> {
		self.nodes.get(id)
	}
}
