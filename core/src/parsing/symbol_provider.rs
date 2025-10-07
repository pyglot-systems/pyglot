use crate::graph::symbol::Symbol;
pub trait SymbolProvider: Send + Sync {
  fn take(&mut self) -> Option<Box<dyn Symbol>>;
}
