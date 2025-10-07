use crate::graph::macro_state::MacroStateItem;

pub trait Parser: Send + Sync {
	fn parse(&mut self) -> Vec<MacroStateItem>;
}

#[derive(Default)]
pub struct NoopParser;
impl Parser for NoopParser {
	fn parse(&mut self) -> Vec<MacroStateItem> {
		Vec::new()
	}
}
