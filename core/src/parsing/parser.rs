//! Parser trait & a placeholder driver; will be backed by the state machine.
use crate::graph::macro_state::MacroStateItem;

pub trait Parser: Send + Sync {
	/// Run the parser; placeholder output for now (macro-state items encountered).
	fn parse(&mut self) -> Vec<MacroStateItem>;
}

/// A no-op parser that returns an empty set (to be replaced).
#[derive(Default)]
pub struct NoopParser;
impl Parser for NoopParser {
	fn parse(&mut self) -> Vec<MacroStateItem> {
		Vec::new()
	}
}
