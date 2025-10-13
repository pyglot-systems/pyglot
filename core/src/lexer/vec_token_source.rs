use crate::graph::symbol::SimpleSymbol;
use crate::pilot::recognizer::TokenSource;

/// Minimal token source backed by a Vec<String>
pub struct VecTokenSource {
  tokens: Vec<SimpleSymbol>,
  idx: usize,
}

impl VecTokenSource {
  pub fn new(ts: Vec<SimpleSymbol>) -> Self { Self { tokens: ts, idx: 0 } }
}

impl TokenSource for VecTokenSource {
  fn next(&mut self) -> SimpleSymbol {
    if self.idx < self.tokens.len() {
      let t = self.tokens[self.idx].clone();
      self.idx += 1;
      t
    } else {
      SimpleSymbol::terminal("⊣")
    }
  }
}
