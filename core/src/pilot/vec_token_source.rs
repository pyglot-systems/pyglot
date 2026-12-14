use crate::pilot::token::TerminalSymbol;
use crate::pilot::types::TokenSource;

/// In-memory source of already-tokenized parser input.
///
/// This remains useful independently of the old recognizer: callers and tests
/// that already have target terminal identities need no lexer. End-of-input is
/// source exhaustion, never a manufactured terminal spelling.
pub struct VecTokenSource {
	tokens: Vec<TerminalSymbol>,
	idx: usize,
}

impl VecTokenSource {
	/// Builds a source from target terminal identities.
	pub fn new(tokens: Vec<TerminalSymbol>) -> Self { Self { tokens, idx: 0 } }

	/// Rewinds this reusable source without reallocating its token storage.
	pub fn reset(&mut self) { self.idx = 0; }
}

impl TokenSource for VecTokenSource {
	fn peek(&self) -> Option<TerminalSymbol> { self.tokens.get(self.idx).cloned() }

	fn bump(&mut self) {
		if self.idx < self.tokens.len() {
			self.idx += 1;
		}
	}
}
