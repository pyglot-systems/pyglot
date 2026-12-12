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

use std::hash::{Hash, Hasher};
use std::sync::Arc;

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
#[derive(Clone, Debug)]
pub struct CanonicalLookaheadSet(Arc<[LookaheadAtom]>, u64);

impl PartialEq for CanonicalLookaheadSet {
	fn eq(&self, other: &Self) -> bool { self.0 == other.0 }
}

impl Eq for CanonicalLookaheadSet {}

impl PartialOrd for CanonicalLookaheadSet {
	fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}

impl Ord for CanonicalLookaheadSet {
	fn cmp(&self, other: &Self) -> std::cmp::Ordering { self.0.cmp(&other.0) }
}

impl Hash for CanonicalLookaheadSet {
	fn hash<H: Hasher>(&self, state: &mut H) { state.write_u64(self.1) }
}

// The vector is always sorted and duplicate-free. This is a semantic
// determinism guarantee for equality/iteration, not an invitation to coarsen
// origin-specific runtime rho values.

impl Default for CanonicalLookaheadSet {
	fn default() -> Self { Self::new() }
}

impl CanonicalLookaheadSet {
	/// Computes a stable bucket digest for the canonical atom sequence. This is
	/// cached because runtime stack identity hashes rho repeatedly during nullable
	/// cycle checks; equality still compares the exact atom sequence.
	fn digest(atoms: &[LookaheadAtom]) -> u64 {
		// This is only a bucket selector: exact equality still compares the atom
		// slice. Keep construction allocation-free and avoid initializing SipHash
		// for the many singleton/two-element rho values made during closure. The
		// explicit tags and length delimit terminal spellings, so distinct atom
		// sequences do not collapse merely because their byte concatenation agrees.
		const OFFSET: u64 = 0xcbf29ce484222325;
		const PRIME: u64 = 0x100000001b3;
		#[inline]
		fn byte(mut hash: u64, value: u8) -> u64 {
			hash ^= u64::from(value);
			hash.wrapping_mul(PRIME)
		}
		#[inline]
		fn word(mut hash: u64, value: u64) -> u64 {
			for value in value.to_le_bytes() {
				hash = byte(hash, value);
			}
			hash
		}
		let mut hash = word(OFFSET, atoms.len() as u64);
		for atom in atoms {
			match atom {
				LookaheadAtom::EndOfInput => hash = byte(hash, 0),
				LookaheadAtom::Terminal(terminal) => {
					hash = byte(hash, 1);
					hash = word(hash, terminal.name().len() as u64);
					for &value in terminal.name().as_bytes() {
						hash = byte(hash, value);
					}
				}
			}
		}
		hash
	}

	/// An empty lookahead set (construction/transient use only).
	pub fn new() -> Self { Self(Arc::from([]), Self::digest(&[])) }

	/// Builds a lookahead set from an iterator of atoms.
	pub fn from_atoms<I: IntoIterator<Item = LookaheadAtom>>(atoms: I) -> Self {
		let mut atoms: Vec<_> = atoms.into_iter().collect();
		atoms.sort();
		atoms.dedup();
		let digest = Self::digest(&atoms);
		Self(Arc::from(atoms.into_boxed_slice()), digest)
	}

	/// The singleton set containing one atom.
	pub fn single(atom: LookaheadAtom) -> Self {
		let digest = Self::digest(std::slice::from_ref(&atom));
		Self(Arc::from([atom]), digest)
	}

	/// Cached semantic digest for hash-table bucket selection.
	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn digest_value(&self) -> u64 { self.1 }

	/// Whether `atom` is an admitted lookahead.
	#[inline(always)]
	pub fn contains(&self, atom: &LookaheadAtom) -> bool {
		// Runtime rho values are overwhelmingly singletons. Avoid invoking the
		// slice binary-search loop for that dominant representation while keeping
		// the canonical sorted representation and exact equality unchanged.
		match self.0.as_ref() {
			[] => false,
			[only] => only == atom,
			values => values.binary_search(atom).is_ok(),
		}
	}

	/// Inserts an atom; returns whether it was newly added.
	pub fn insert(&mut self, atom: LookaheadAtom) -> bool {
		let Err(index) = self.0.binary_search(&atom) else { return false };
		let mut values: Vec<_> = self.0.iter().cloned().collect();
		values.insert(index, atom);
		self.0 = Arc::from(values.into_boxed_slice());
		self.1 = Self::digest(&self.0);
		true
	}

	/// Whether this set is empty.
	pub fn is_empty(&self) -> bool { self.0.is_empty() }

	/// Number of admitted atoms.
	pub fn len(&self) -> usize { self.0.len() }

	/// Iterates admitted atoms in deterministic order.
	pub fn iter(&self) -> impl Iterator<Item = &LookaheadAtom> { self.0.iter() }

	/// Union-assigns `other` into `self`; returns whether anything was added.
	pub fn absorb(&mut self, other: &CanonicalLookaheadSet) -> bool {
		// Recursive nullable closure often propagates the exact same rho. Arc
		// equality makes that common idempotent union a single pointer/length
		// comparison instead of walking both sorted domains; the full merge below
		// remains the general path for distinct sets and preserves exact ordering.
		if self == other {
			return false;
		}
		// Both vectors are sorted and duplicate-free. Merge in one pass rather
		// than repeatedly binary-searching and shifting the tail of `self`; rho
		// propagation is on the compiled runtime's hot path and often unions a
		// multi-terminal set into another multi-terminal set.
		if other.0.is_empty() {
			return false;
		}
		if self.0.is_empty() {
			self.0 = other.0.clone();
			self.1 = other.1;
			return true;
		}
		// Closure propagation overwhelmingly combines singleton lookaheads. Keep
		// that case allocation-light and avoid the general iterator merge; this is
		// still an exact sorted representation, not a semantic widening.
		if let ([left], [right]) = (self.0.as_ref(), other.0.as_ref()) {
			if left == right {
				return false;
			}
			self.0 = if left < right {
				Arc::from([left.clone(), right.clone()])
			} else {
				Arc::from([right.clone(), left.clone()])
			};
			self.1 = Self::digest(&self.0);
			return true;
		}
		if other.0.len() == 1 {
			let atom = &other.0[0];
			if self.contains(atom) {
				return false;
			}
			return self.insert(atom.clone());
		}
		// Nullable closure frequently propagates a rho already contained in the
		// caller-local seed. Check this before allocating the merge buffer: the
		// old merge path cloned both sets even when no semantic change was made.
		// Keep the canonical representation and exact set semantics unchanged.
		// Both sets are sorted, so determine whether this union is a no-op with
		// one linear merge pass. Calling `contains` for every atom would repeat a
		// binary search (and its bounds checks) for multi-terminal rho values.
		let mut existing = self.0.iter();
		let mut incoming = other.0.iter();
		let mut left = existing.next();
		let mut right = incoming.next();
		loop {
			match (left, right) {
				(_, None) => return false,
				(None, Some(_)) => break,
				(Some(a), Some(b)) if a < b => left = existing.next(),
				(Some(a), Some(b)) if a == b => {
					left = existing.next();
					right = incoming.next();
				}
				(Some(_), Some(_)) => break,
			}
		}
		let mut merged = Vec::with_capacity(self.0.len() + other.0.len());
		let mut left = self.0.iter();
		let mut right = other.0.iter();
		let mut a = left.next();
		let mut b = right.next();
		let mut changed = false;
		loop {
			match (a, b) {
				(Some(x), Some(y)) if x < y => {
					merged.push(x.clone());
					a = left.next();
				}
				(Some(x), Some(y)) if y < x => {
					merged.push(y.clone());
					changed = true;
					b = right.next();
				}
				(Some(x), Some(_)) => {
					merged.push(x.clone());
					a = left.next();
					b = right.next();
				}
				(Some(x), None) => {
					merged.push(x.clone());
					a = left.next();
				}
				(None, Some(y)) => {
					merged.push(y.clone());
					changed = true;
					b = right.next();
				}
				(None, None) => break,
			}
		}
		if changed {
			self.0 = Arc::from(merged.into_boxed_slice());
			self.1 = Self::digest(&self.0);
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
		let identical = set.clone();
		assert!(!set.absorb(&identical), "an identical rho union is a no-op");

		let iterated = set.iter().cloned().collect::<CanonicalLookaheadSet>();
		assert_eq!(iterated, set);
	}

	#[test]
	fn equal_sets_have_equal_cached_hashes_after_union() {
		let a = LookaheadAtom::Terminal(TerminalSymbol::terminal("a"));
		let b = LookaheadAtom::Terminal(TerminalSymbol::terminal("b"));
		let mut left = CanonicalLookaheadSet::single(a.clone());
		left.insert(b.clone());
		let right = CanonicalLookaheadSet::from_atoms([b, a]);
		assert_eq!(left, right);
		assert_eq!(left.digest_value(), right.digest_value());
		let mut left_hasher = std::collections::hash_map::DefaultHasher::new();
		let mut right_hasher = std::collections::hash_map::DefaultHasher::new();
		left.hash(&mut left_hasher);
		right.hash(&mut right_hasher);
		assert_eq!(left_hasher.finish(), right_hasher.finish());
	}

	#[test]
	fn absorb_singletons_keeps_exact_canonical_order() {
		let a = LookaheadAtom::Terminal(TerminalSymbol::terminal("a"));
		let b = LookaheadAtom::Terminal(TerminalSymbol::terminal("b"));
		let mut left = CanonicalLookaheadSet::single(b.clone());
		assert!(left.absorb(&CanonicalLookaheadSet::single(a.clone())));
		assert_eq!(left, CanonicalLookaheadSet::from_atoms([a.clone(), b.clone()]));
		assert!(!left.absorb(&CanonicalLookaheadSet::single(a)));
	}

	#[test]
	fn absorb_merges_sorted_sets_without_losing_existing_atoms() {
		let a = LookaheadAtom::Terminal(TerminalSymbol::terminal("a"));
		let b = LookaheadAtom::Terminal(TerminalSymbol::terminal("b"));
		let c = LookaheadAtom::Terminal(TerminalSymbol::terminal("c"));
		let mut left = CanonicalLookaheadSet::from_atoms([a.clone(), c.clone()]);
		let right = CanonicalLookaheadSet::from_atoms([a.clone(), b.clone()]);
		assert!(left.absorb(&right));
		assert_eq!(left, CanonicalLookaheadSet::from_atoms([a.clone(), b.clone(), c.clone()]));
		assert!(!left.absorb(&right), "repeating a subset union is a no-op");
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
