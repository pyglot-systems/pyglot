use std::collections::HashSet;
use std::hash::Hash;

pub trait Set<T>: Send + Sync {
  fn insert(&mut self, value: T) -> bool;
  fn contains(&self, value: &T) -> bool;
  fn len(&self) -> usize;
  fn is_empty(&self) -> bool { self.len() == 0 }
  fn add_new(&mut self, value: T) { let _ = self.insert(value); }
}

#[derive(Clone, Debug)]
pub struct HashSetSet<T: Eq + Hash>(pub HashSet<T>);

impl<T: Eq + Hash> Default for HashSetSet<T> {
  fn default() -> Self { Self(HashSet::new()) }
}

impl<T: Eq + Hash> Set<T> for HashSetSet<T> {
  fn insert(&mut self, value: T) -> bool { self.0.insert(value) }
  fn contains(&self, value: &T) -> bool { self.0.contains(value) }
  fn len(&self) -> usize { self.0.len() }
}
