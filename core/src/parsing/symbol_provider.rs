use crate::graph::symbol::SimpleSymbol;

/// Source of symbols for the parser.
pub trait SymbolProvider: Send + Sync {
	/// Produce the next symbol (or None on end).
	fn take(&mut self) -> Option<SimpleSymbol>;
}

/// A simple queue-backed symbol provider (mirrors QueueSymbolProvider.fs).
#[derive(Clone, Debug, Default)]
pub struct QueueSymbolProvider {
	queue: std::collections::VecDeque<SimpleSymbol>,
}
impl QueueSymbolProvider {
	pub fn new<I: IntoIterator<Item = SimpleSymbol>>(it: I) -> Self {
		Self { queue: it.into_iter().collect() }
	}
	pub fn push(&mut self, sym: SimpleSymbol) {
		self.queue.push_back(sym);
	}
	pub fn is_empty(&self) -> bool {
		self.queue.is_empty()
	}
}
impl SymbolProvider for QueueSymbolProvider {
	fn take(&mut self) -> Option<SimpleSymbol> {
		self.queue.pop_front()
	}
}
