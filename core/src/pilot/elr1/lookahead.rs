//! Parser-analysis lookahead domain.
//!
//! One-symbol lookahead is expressed over a terminal identity plus an explicit
//! end-of-input/EOF marker. EOF is parser-analysis control, not an authored
//! Grammar Graph terminal: an authored terminal with an EOF-looking spelling
//! remains an ordinary terminal.
//!
//! The terminal identity is the parser-boundary terminal projection
//! ([`TerminalSymbol`]). That projection is the durable seam that can later be
//! re-backed by a grammar-local `TerminalId` without changing this analysis
//! domain or candidate-state equality structure.

use crate::pilot::token::TerminalSymbol;
/// One parser-analysis lookahead atom.
///
/// `Terminal(t)` is an authored terminal; `EndOfInput` is the paper's end
/// marker `⊣`, which never enters the Grammar Graph symbol domain.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum LookaheadAtom {
	/// An authored terminal identity projected at the parser boundary.
	Terminal(TerminalSymbol),
	/// Genuine end-of-input (token absence with `NoTokenCause::EndOfInput`).
	EndOfInput,
}

impl LookaheadAtom {
	/// A terminal lookahead atom from a terminal-boundary projection.
	pub fn terminal(terminal: TerminalSymbol) -> Self { Self::Terminal(terminal) }
}

/// A canonical, deterministic lookahead set.
///
/// Backed by a sorted vector so materialization is deterministic without a tree
/// allocation per runtime candidate. For a stored candidate it is always
/// non-empty; empty sets are used transiently during construction only.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CanonicalLookaheadSet(Vec<LookaheadAtom>);

// The vector is always sorted and duplicate-free. This is a semantic
// determinism guarantee for equality/iteration, not an invitation to coarsen
// origin-specific runtime rho values.

impl CanonicalLookaheadSet {
	/// An empty lookahead set (construction/transient use only).
	pub fn new() -> Self { Self(Vec::new()) }

	/// Builds a lookahead set from an iterator of atoms.
	pub fn from_atoms<I: IntoIterator<Item = LookaheadAtom>>(atoms: I) -> Self {
		let mut atoms: Vec<_> = atoms.into_iter().collect();
		atoms.sort();
		atoms.dedup();
		Self(atoms)
	}

	/// The singleton set containing one atom.
	pub fn single(atom: LookaheadAtom) -> Self { Self(vec![atom]) }

	/// Whether `atom` is an admitted lookahead.
	pub fn contains(&self, atom: &LookaheadAtom) -> bool { self.0.binary_search(atom).is_ok() }

	/// Inserts an atom; returns whether it was newly added.
	pub fn insert(&mut self, atom: LookaheadAtom) -> bool {
		match self.0.binary_search(&atom) {
			Ok(_) => false,
			Err(index) => {
				self.0.insert(index, atom);
				true
			}
		}
	}

	/// Whether this set is empty.
	pub fn is_empty(&self) -> bool { self.0.is_empty() }

	/// Number of admitted atoms.
	pub fn len(&self) -> usize { self.0.len() }

	/// Iterates admitted atoms in deterministic order.
	pub fn iter(&self) -> impl Iterator<Item = &LookaheadAtom> { self.0.iter() }

	/// Union-assigns `other` into `self`; returns whether anything was added.
	pub fn absorb(&mut self, other: &CanonicalLookaheadSet) -> bool {
		let mut changed = false;
		for atom in &other.0 {
			changed |= self.insert(atom.clone());
		}
		changed
	}

	/// Union-assigns the atoms of `other` into `self`; returns whether anything
	/// was added.
	pub fn absorb_iter<I: IntoIterator<Item = LookaheadAtom>>(&mut self, other: I) -> bool {
		let mut changed = false;
		for atom in other {
			changed |= self.insert(atom);
		}
		changed
	}

	/// Returns the intersection of `self` and `other`.
	pub fn intersection<'a>(
		&'a self,
		other: &'a CanonicalLookaheadSet,
	) -> impl Iterator<Item = &'a LookaheadAtom> {
		self.0.iter().filter(move |atom| other.contains(atom))
	}

	/// Whether `self` and `other` share any atom.
	pub fn overlaps(&self, other: &CanonicalLookaheadSet) -> bool {
		self.0.iter().any(|atom| other.contains(atom))
	}
}

impl FromIterator<LookaheadAtom> for CanonicalLookaheadSet {
	fn from_iter<I: IntoIterator<Item = LookaheadAtom>>(iter: I) -> Self { Self::from_atoms(iter) }
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::pilot::token::TerminalSymbol;

	#[test]
	fn eof_is_distinct_from_authored_terminals() {
		let eof = LookaheadAtom::EndOfInput;
		let dollar = LookaheadAtom::Terminal(TerminalSymbol::terminal("$"));
		assert_ne!(eof, dollar, "EOF is parser control, not an authored terminal");
	}

	#[test]
	fn lookahead_set_absorbs_deterministically_and_idempotently() {
		let mut set = CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput);
		let a = LookaheadAtom::Terminal(TerminalSymbol::terminal("a"));
		set.insert(a.clone());
		assert!(set.contains(&a));
		assert!(set.contains(&LookaheadAtom::EndOfInput));

		let other =
			CanonicalLookaheadSet::single(LookaheadAtom::Terminal(TerminalSymbol::terminal("b")));
		assert!(set.absorb(&other), "adds a new atom");
		assert!(!set.absorb(&other), "idempotent on repeat");
		assert_eq!(set.len(), 3);

		let iterated = set.iter().cloned().collect::<CanonicalLookaheadSet>();
		assert_eq!(iterated, set);
	}

	#[test]
	fn lookahead_set_is_sorted_and_insertion_order_independent() {
		let a = LookaheadAtom::Terminal(TerminalSymbol::terminal("a"));
		let b = LookaheadAtom::Terminal(TerminalSymbol::terminal("b"));
		let eof = LookaheadAtom::EndOfInput;
		let forward = CanonicalLookaheadSet::from_atoms([a.clone(), b.clone(), eof.clone()]);
		let reverse = CanonicalLookaheadSet::from_atoms([eof, b, a]);
		assert_eq!(forward, reverse);
		let ordered: Vec<_> = forward.iter().collect();
		assert!(ordered.windows(2).all(|pair| pair[0] < pair[1]));
	}

	#[test]
	fn overlap_detection_is_exact() {
		let a = CanonicalLookaheadSet::single(LookaheadAtom::Terminal(TerminalSymbol::terminal("a")));
		let ab = CanonicalLookaheadSet::from_atoms([
			LookaheadAtom::Terminal(TerminalSymbol::terminal("a")),
			LookaheadAtom::Terminal(TerminalSymbol::terminal("b")),
		]);
		let c = CanonicalLookaheadSet::single(LookaheadAtom::Terminal(TerminalSymbol::terminal("c")));
		assert!(a.overlaps(&ab));
		assert!(!a.overlaps(&c));
		assert_eq!(ab.intersection(&a).count(), 1);
	}

	#[test]
	fn empty_set_is_disjoint_and_length_zero() {
		let empty = CanonicalLookaheadSet::new();
		let a = CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput);
		assert!(empty.is_empty());
		assert_eq!(empty.len(), 0);
		assert!(!empty.overlaps(&a));
	}
}
