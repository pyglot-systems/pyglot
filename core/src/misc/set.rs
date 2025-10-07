use std::collections::HashSet;
use std::hash::Hash;

/// Minimal set abstraction.
/// Note: the trait itself is `Send + Sync`, so implementors must be thread-safe.
pub trait Set<T>: Send + Sync {
	/// Insert and return whether it was newly added.
	fn insert(&mut self, value: T) -> bool;
	fn contains(&self, value: &T) -> bool;
	fn len(&self) -> usize;
	fn is_empty(&self) -> bool {
		self.len() == 0
	}

	/// Add without caring whether it was newly added (like F# `AddNew : 'T -> unit`).
	fn add_new(&mut self, value: T) {
		let _ = self.insert(value);
	}
}

/// HashSet-backed Set.
/// Requires `T: Send + Sync` to satisfy the trait's thread-safety bounds.
#[derive(Clone, Debug)]
pub struct HashSetSet<T: Eq + Hash + Send + Sync>(pub HashSet<T>);

impl<T: Eq + Hash + Send + Sync> Default for HashSetSet<T> {
	fn default() -> Self {
		Self(HashSet::new())
	}
}

impl<T: Eq + Hash + Send + Sync> Set<T> for HashSetSet<T> {
	fn insert(&mut self, value: T) -> bool {
		self.0.insert(value)
	}
	fn contains(&self, value: &T) -> bool {
		self.0.contains(value)
	}
	fn len(&self) -> usize {
		self.0.len()
	}
}
