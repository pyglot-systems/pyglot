//! Independent canonical LR(1) construction and conflict classification.
//!
//! This is a plain, explicit LR(1) automaton: each item is a dotted production
//! plus one lookahead, CLOSURE expands items by computing FIRST of the RHS
//! remainder followed by the current lookahead, and states are interned by exact
//! item-set equality. Closures are recomputed from scratch (no incremental
//! worklist), and the code shares no closure/successor/action machinery with the
//! production ELR(1) builder, so a bug in the production logic would not be
//! reproduced here merely by reuse.

use std::collections::{BTreeMap, BTreeSet};

use super::grammar::{Cfg, Look, Sym};

/// A canonical LR(1) item: `[prod ::= rhs[..dot] . rhs[dot..], look]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Item {
	pub prod: usize,
	pub dot: usize,
	pub look: Look,
}

/// A deterministic LR(1) table action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
	Shift(usize),
	Reduce(usize),
	Accept,
	Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictKind {
	ShiftReduce,
	ReduceReduce,
}

/// One LR(1) conflict detected in a state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
	pub kind: ConflictKind,
	pub state: usize,
	/// The lookahead that overlaps.
	pub on: Look,
	/// The shift symbol (present for shift/reduce on a terminal).
	pub symbol: Option<u32>,
}

/// A completed canonical LR(1) automaton over a CFG.
#[derive(Clone)]
pub struct Lr1 {
	pub cfg: Cfg,
	/// States, each an exact item set (the canonical state identity).
	pub states: Vec<BTreeSet<Item>>,
	/// `(state, symbol) -> successor state` for terminals and nonterminals.
	pub goto: BTreeMap<(usize, Sym), usize>,
	/// `(state, look) -> action` for conflict-free entries.
	pub action: BTreeMap<(usize, Look), Action>,
	pub conflicts: Vec<Conflict>,
}

fn closure(cfg: &Cfg, null: &[bool], first: &[BTreeSet<Look>], items: &mut BTreeSet<Item>) {
	let mut work: Vec<Item> = items.iter().copied().collect();
	while let Some(item) = work.pop() {
		let Some(&Sym::Nont(nt)) = cfg.prods[item.prod].rhs.get(item.dot) else {
			continue;
		};
		let seq = &cfg.prods[item.prod].rhs[item.dot + 1..];
		let looks = cfg.first_seq_look(null, first, seq, item.look);
		for &pid in cfg.prods_of(nt) {
			for look in &looks {
				let new_item = Item { prod: pid, dot: 0, look: *look };
				if items.insert(new_item) {
					work.push(new_item);
				}
			}
		}
	}
}

/// Builds the canonical LR(1) automaton for `cfg`.
pub fn build(cfg: &Cfg) -> Lr1 {
	let null = cfg.nullable();
	let first = cfg.first(&null);
	let start_prod = cfg.prods.iter().position(|p| p.lhs == cfg.start).expect("start production");

	let mut states: Vec<BTreeSet<Item>> = Vec::new();
	let mut goto: BTreeMap<(usize, Sym), usize> = BTreeMap::new();
	let mut index: BTreeMap<BTreeSet<Item>, usize> = BTreeMap::new();

	let mut seed: BTreeSet<Item> = BTreeSet::new();
	seed.insert(Item { prod: start_prod, dot: 0, look: Look::Eof });
	closure(cfg, &null, &first, &mut seed);
	index.insert(seed.clone(), 0);
	states.push(seed);

	let mut worklist: Vec<usize> = vec![0];
	while let Some(si) = worklist.pop() {
		let mut by_sym: BTreeMap<Sym, BTreeSet<Item>> = BTreeMap::new();
		for &item in &states[si] {
			if let Some(&sym) = cfg.prods[item.prod].rhs.get(item.dot) {
				let moved = Item { prod: item.prod, dot: item.dot + 1, look: item.look };
				by_sym.entry(sym).or_default().insert(moved);
			}
		}
		for (sym, mut target_items) in by_sym {
			closure(cfg, &null, &first, &mut target_items);
			let tid = match index.get(&target_items) {
				Some(&id) => id,
				None => {
					let id = states.len();
					index.insert(target_items.clone(), id);
					states.push(target_items.clone());
					worklist.push(id);
					id
				}
			};
			goto.insert((si, sym), tid);
		}
	}

	let mut action: BTreeMap<(usize, Look), Action> = BTreeMap::new();
	let mut conflicts: Vec<Conflict> = Vec::new();

	for (si, items) in states.iter().enumerate() {
		// Deduplicate by action: different item lookaheads on the same shifted
		// terminal produce the same logical shift, while distinct completed
		// items produce distinct reductions.
		let mut acc: BTreeMap<Look, BTreeSet<Action>> = BTreeMap::new();
		for &item in items {
			if let Some(&sym) = cfg.prods[item.prod].rhs.get(item.dot) {
				if let Sym::Term(t) = sym {
					let target = goto[&(si, Sym::Term(t))];
					acc.entry(Look::Term(t)).or_default().insert(Action::Shift(target));
				}
			} else {
				let a = if item.prod == start_prod && item.look == Look::Eof {
					Action::Accept
				} else {
					Action::Reduce(item.prod)
				};
				acc.entry(item.look).or_default().insert(a);
			}
		}
		for (look, acts) in acc {
			let has_shift = acts.iter().any(|a| matches!(a, Action::Shift(_)));
			let reduces: Vec<Action> =
				acts.iter().copied().filter(|a| matches!(a, Action::Reduce(_) | Action::Accept)).collect();
			let single_reduce_or_accept = reduces.len() == 1 && !has_shift;
			let single_shift = has_shift && reduces.is_empty() && acts.len() == 1;
			let entry = if single_shift {
				acts.iter().find(|a| matches!(a, Action::Shift(_))).copied().unwrap()
			} else if single_reduce_or_accept {
				reduces[0]
			} else {
				let in_sr = has_shift && !reduces.is_empty();
				conflicts.push(Conflict {
					kind: if in_sr { ConflictKind::ShiftReduce } else { ConflictKind::ReduceReduce },
					state: si,
					on: look,
					symbol: match look {
						Look::Term(t) => Some(t),
						Look::Eof => None,
					},
				});
				Action::Error
			};
			action.insert((si, look), entry);
		}
	}

	Lr1 { cfg: cfg.clone(), states, goto, action, conflicts }
}

/// True when the LR(1) automaton is conflict-free (deterministic `Ready` class).
pub fn is_ready(lr: &Lr1) -> bool { lr.conflicts.is_empty() }
