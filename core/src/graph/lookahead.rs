//! Lookahead set (set of symbols) with a minimal API.
use super::symbol::Symbol;
use std::collections::HashSet;

/// A set of lookahead symbols.
pub trait LookaheadSet<S: Symbol>: Send + Sync {
	fn contains(&self, s: &S) -> bool;
	fn insert(&mut self, s: S) -> bool;
	fn len(&self) -> usize;
	fn is_empty(&self) -> bool { self.len() == 0 }
}

#[derive(Clone, Debug)]
pub struct BasicLookaheadSet<S: Symbol + Eq + std::hash::Hash> {
	inner: HashSet<S>,
}

impl<S: Symbol + Eq + std::hash::Hash> Default for BasicLookaheadSet<S> {
	fn default() -> Self { Self { inner: std::collections::HashSet::new() } }
}

impl<S: Symbol + Eq + std::hash::Hash> BasicLookaheadSet<S> {
	pub fn new() -> Self { Self { inner: HashSet::new() } }
}

impl<S: Symbol + Eq + std::hash::Hash> FromIterator<S> for BasicLookaheadSet<S> {
	fn from_iter<I: IntoIterator<Item = S>>(iter: I) -> Self {
		Self { inner: iter.into_iter().collect() }
	}
}

impl<S: Symbol + Eq + std::hash::Hash> LookaheadSet<S> for BasicLookaheadSet<S> {
	fn contains(&self, s: &S) -> bool { self.inner.contains(s) }
	fn insert(&mut self, s: S) -> bool { self.inner.insert(s) }
	fn len(&self) -> usize { self.inner.len() }
}

#[cfg(test)]
mod tests {
	use super::{BasicLookaheadSet, LookaheadSet};
	use crate::graph::symbol::SimpleSymbol;

	#[test]
	fn collects_symbols_from_an_iterator() {
		let a = SimpleSymbol::terminal("a");
		let lookaheads: BasicLookaheadSet<_> = [a.clone()].into_iter().collect();

		assert!(lookaheads.contains(&a));
		assert_eq!(lookaheads.len(), 1);
	}
}
