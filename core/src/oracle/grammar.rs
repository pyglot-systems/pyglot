//! Independent context-free grammar and FIRST/nullability facts used by the
//! ELR(1) reference oracle.
//!
//! This is a standalone CFG with dense terminal/nonterminal index namespaces and
//! ordinary monotone fixed points for nullability and FIRST. It shares no
//! item/closure/state machinery with the production ELR(1) pilot, so a correlated
//! bug in the production closure cannot leak into the reference through a copied
//! invariant.

use std::collections::BTreeSet;

/// A grammar symbol on a production right-hand side: a terminal or a nonterminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sym {
	Term(u32),
	Nont(u32),
}

/// A one-symbol lookahead in a canonical LR(1) item: a terminal, or genuine
/// end-of-input. EOF is never a grammar symbol; it only ever appears as a
/// lookahead / runtime sentinel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Look {
	Term(u32),
	Eof,
}

/// One production `lhs -> rhs`.
#[derive(Clone, Debug)]
pub struct Production {
	pub lhs: u32,
	pub rhs: Vec<Sym>,
}

/// Reference CFG with dense terminal/nonterminal index namespaces.
#[derive(Clone, Debug)]
pub struct Cfg {
	pub term_names: Vec<String>,
	pub nt_names: Vec<String>,
	pub prods: Vec<Production>,
	prods_by_lhs: Vec<Vec<usize>>,
	/// The intended start nonterminal (the identifier used as the LR(1) seed).
	pub start: u32,
}

impl Cfg {
	pub fn new(term_names: Vec<String>, nt_names: Vec<String>, start: u32) -> Self {
		let prods_by_lhs = vec![Vec::new(); nt_names.len()];
		Self { term_names, nt_names, prods: Vec::new(), prods_by_lhs, start }
	}

	/// Appends a production and returns its index.
	pub fn add_prod(&mut self, lhs: u32, rhs: Vec<Sym>) -> usize {
		let id = self.prods.len();
		self.prods.push(Production { lhs, rhs });
		self.prods_by_lhs[lhs as usize].push(id);
		id
	}

	/// Indices of every production with the given left-hand nonterminal.
	pub fn prods_of(&self, nt: u32) -> &[usize] { &self.prods_by_lhs[nt as usize] }

	/// Nullable nonterminals: a nonterminal that can derive the empty string.
	pub fn nullable(&self) -> Vec<bool> {
		let mut null = vec![false; self.nt_names.len()];
		loop {
			let mut changed = false;
			for p in &self.prods {
				if null[p.lhs as usize] {
					continue;
				}
				if p.rhs.iter().all(|s| matches!(s, Sym::Nont(n) if null[*n as usize])) {
					null[p.lhs as usize] = true;
					changed = true;
				}
			}
			if !changed {
				break;
			}
		}
		null
	}

	/// FIRST(nonterminal): the set of terminal lookaheads derivable at the front
	/// of the nonterminal (without epsilon; nullability is tracked separately).
	pub fn first(&self, null: &[bool]) -> Vec<BTreeSet<Look>> {
		let mut first: Vec<BTreeSet<Look>> = vec![BTreeSet::new(); self.nt_names.len()];
		loop {
			let mut changed = false;
			for p in &self.prods {
				for s in &p.rhs {
					match s {
						Sym::Term(t) => {
							changed |= first[p.lhs as usize].insert(Look::Term(*t));
							break;
						}
						Sym::Nont(n) => {
							let source = first[*n as usize].clone();
							let before = first[p.lhs as usize].len();
							first[p.lhs as usize].extend(source.iter().copied());
							changed |= first[p.lhs as usize].len() != before;
							if !null[*n as usize] {
								break;
							}
						}
					}
				}
			}
			if !changed {
				break;
			}
		}
		first
	}

	/// The canonical-LR(1) CLOSURE lookahead set: FIRST1 of `seq` followed by
	/// `look`. If `seq` derives the empty string, `look` itself is included.
	pub fn first_seq_look(
		&self,
		null: &[bool],
		first: &[BTreeSet<Look>],
		seq: &[Sym],
		look: Look,
	) -> BTreeSet<Look> {
		let mut out = BTreeSet::new();
		let mut eps = true;
		for s in seq {
			match s {
				Sym::Term(t) => {
					out.insert(Look::Term(*t));
					eps = false;
					break;
				}
				Sym::Nont(n) => {
					out.extend(first[*n as usize].iter().copied());
					if !null[*n as usize] {
						eps = false;
						break;
					}
				}
			}
		}
		if eps {
			out.insert(look);
		}
		out
	}
}
