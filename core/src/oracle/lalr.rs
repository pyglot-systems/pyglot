//! Canonical-first LALR(1) compaction reference.
//!
//! This deliberately materializes canonical LR(1) first, then merges states
//! with equal LR(0) cores. It is an intentionally transparent compaction oracle,
//! not an efficient generator and not a replacement for the canonical oracle.

use std::collections::{BTreeMap, BTreeSet};

use super::grammar::{Look, Sym};
use super::lr1::{Action, Conflict, ConflictKind, Item, Lr1};

type Lr0State = BTreeSet<(usize, usize)>;
type Lr0Goto = BTreeMap<(usize, Sym), usize>;

/// Canonical-first LALR(1) artifact with explicit canonical-to-merged groups.
pub struct Lalr1 {
	pub cfg: super::grammar::Cfg,
	pub states: Vec<BTreeSet<Item>>,
	pub goto: BTreeMap<(usize, Sym), usize>,
	pub action: BTreeMap<(usize, Look), Action>,
	pub conflicts: Vec<Conflict>,
	pub groups: Vec<Vec<usize>>,
}

impl Lalr1 {
	/// Builds LALR(1) directly from the LR(0) automaton and lookahead
	/// propagation fixed point, without materializing canonical LR(1) states.
	pub fn build_efficient(cfg: &super::grammar::Cfg) -> Self {
		// LR(0) cores define control identity. Lookahead facts are then propagated
		// through closure and goto until no item gains a new fact; this is the
		// semantic operation, not an incidental consequence of the map containers.
		let (states, goto) = build_lr0(cfg);
		let null = cfg.nullable();
		let first = cfg.first(&null);
		let mut looks: BTreeMap<(usize, (usize, usize)), BTreeSet<Look>> = BTreeMap::new();
		let start_prod = cfg.prods.iter().position(|p| p.lhs == cfg.start).unwrap();
		looks.entry((0, (start_prod, 0))).or_default().insert(Look::Eof);
		loop {
			let mut changed = false;
			for (state, items) in states.iter().enumerate() {
				for &(prod, dot) in items {
					let source = looks.get(&(state, (prod, dot))).cloned().unwrap_or_default();
					if source.is_empty() {
						continue;
					}
					if let Some(Sym::Nont(nt)) = cfg.prods[prod].rhs.get(dot) {
						// For A -> alpha . B beta, each B production receives FIRST(beta a)
						// for every incoming lookahead a. Nullable beta is what carries a.
						for &callee in cfg.prods_of(*nt) {
							let mut target = BTreeSet::new();
							for look in source.iter().copied() {
								let mut suffix =
									cfg.first_seq_look(&null, &first, &cfg.prods[prod].rhs[dot + 1..], look);
								target.append(&mut suffix);
							}
							let entry = looks.entry((state, (callee, 0))).or_default();
							let before = entry.len();
							entry.extend(target);
							changed |= entry.len() != before;
						}
					}
					if let Some(symbol) = cfg.prods[prod].rhs.get(dot) {
						// A goto moves both the LR(0) item and its accumulated lookahead
						// facts to the successor core.
						let next = goto[&(state, *symbol)];
						let entry = looks.entry((next, (prod, dot + 1))).or_default();
						let before = entry.len();
						entry.extend(source);
						changed |= entry.len() != before;
					}
				}
			}
			if !changed {
				break;
			}
		}
		Self::from_lr0(cfg, states, goto, looks)
	}

	/// Merges canonical states with identical LR(0) cores.
	pub fn from_canonical(lr: &Lr1) -> Self {
		// Canonical LR(1) state identity includes lookahead. LALR deliberately
		// drops that part for grouping, then unions lookaheads in each core group.
		let mut group_for_core: BTreeMap<BTreeSet<(usize, usize)>, usize> = BTreeMap::new();
		let mut groups = Vec::<Vec<usize>>::new();
		let mut state_group = Vec::with_capacity(lr.states.len());
		for (state, items) in lr.states.iter().enumerate() {
			let core = items.iter().map(|item| (item.prod, item.dot)).collect();
			let group = match group_for_core.get(&core) {
				Some(&group) => group,
				None => {
					let group = groups.len();
					group_for_core.insert(core, group);
					groups.push(Vec::new());
					group
				}
			};
			groups[group].push(state);
			state_group.push(group);
		}

		let mut states = vec![BTreeSet::new(); groups.len()];
		for (canonical, items) in lr.states.iter().enumerate() {
			states[state_group[canonical]].extend(items.iter().copied());
		}

		let mut goto = BTreeMap::new();
		for (&(from, symbol), &to) in &lr.goto {
			let key = (state_group[from], symbol);
			let target = state_group[to];
			if let Some(previous) = goto.insert(key, target) {
				assert_eq!(previous, target, "equal LR(0) cores must preserve merged goto");
			}
		}

		let mut action = BTreeMap::new();
		let mut conflicts = Vec::new();
		let start_prod = lr.cfg.prods.iter().position(|p| p.lhs == lr.cfg.start).unwrap();
		for (merged, group) in groups.iter().enumerate() {
			let representative = group[0];
			let mut candidates: BTreeMap<Look, BTreeSet<Action>> = BTreeMap::new();
			// Equal shifts deduplicate as one logical action. Distinct reductions or
			// shift/reduce mixtures become explicit conflict evidence.
			for &item in &states[merged] {
				if let Some(Sym::Term(terminal)) = lr.cfg.prods[item.prod].rhs.get(item.dot) {
					let target = state_group[lr.goto[&(representative, Sym::Term(*terminal))]];
					candidates.entry(Look::Term(*terminal)).or_default().insert(Action::Shift(target));
				} else if item.dot == lr.cfg.prods[item.prod].rhs.len() {
					let action = if item.prod == start_prod && item.look == Look::Eof {
						Action::Accept
					} else {
						Action::Reduce(item.prod)
					};
					candidates.entry(item.look).or_default().insert(action);
				}
			}
			for (look, actions) in candidates {
				let has_shift = actions.iter().any(|a| matches!(a, Action::Shift(_)));
				let reductions: Vec<Action> = actions
					.iter()
					.copied()
					.filter(|a| matches!(a, Action::Reduce(_) | Action::Accept))
					.collect();
				let selected = if !has_shift && reductions.len() == 1 {
					reductions[0]
				} else if has_shift && reductions.is_empty() && actions.len() == 1 {
					*actions.iter().next().unwrap()
				} else {
					conflicts.push(Conflict {
						kind: if has_shift { ConflictKind::ShiftReduce } else { ConflictKind::ReduceReduce },
						state: merged,
						on: look,
						symbol: match look {
							Look::Term(t) => Some(t),
							Look::Eof => None,
						},
					});
					Action::Error
				};
				action.insert((merged, look), selected);
			}
		}
		conflicts.sort_by_key(|conflict| (conflict.state, conflict.on));
		conflicts.dedup_by_key(|conflict| (conflict.state, conflict.on));
		Self { cfg: lr.cfg.clone(), states, goto, action, conflicts, groups }
	}

	/// Returns whether the compact action table accepts the token stream.
	pub fn recognizes(&self, tokens: &[u32]) -> bool {
		let mut stack = vec![0usize];
		let mut position = 0;
		for _ in 0..1_000_000 {
			let look = tokens.get(position).copied().map_or(Look::Eof, Look::Term);
			let Some(&state) = stack.last() else { return false };
			match self.action.get(&(state, look)).copied().unwrap_or(Action::Error) {
				Action::Accept => return true,
				Action::Shift(next) => {
					stack.push(next);
					position += 1;
				}
				Action::Reduce(production) => {
					let Some(rule) = self.cfg.prods.get(production) else { return false };
					if rule.rhs.len() >= stack.len() {
						return false;
					}
					stack.truncate(stack.len() - rule.rhs.len());
					let Some(&top) = stack.last() else { return false };
					let Some(&next) = self.goto.get(&(top, Sym::Nont(rule.lhs))) else { return false };
					stack.push(next);
				}
				Action::Error => return false,
			}
		}
		false
	}

	fn from_lr0(
		cfg: &super::grammar::Cfg,
		states: Vec<Lr0State>,
		goto: Lr0Goto,
		looks: BTreeMap<(usize, (usize, usize)), BTreeSet<Look>>,
	) -> Self {
		let groups = (0..states.len()).map(|state| vec![state]).collect::<Vec<_>>();
		let items = states
			.iter()
			.enumerate()
			.map(|(state, core)| {
				core
					.iter()
					.flat_map(|&(prod, dot)| {
						looks.get(&(state, (prod, dot))).into_iter().flatten().map(move |look| Item {
							prod,
							dot,
							look: *look,
						})
					})
					.collect()
			})
			.collect::<Vec<BTreeSet<Item>>>();
		let mut action = BTreeMap::new();
		let mut conflicts = Vec::new();
		let start_prod = cfg.prods.iter().position(|p| p.lhs == cfg.start).unwrap();
		for (state, state_items) in items.iter().enumerate() {
			let mut candidates: BTreeMap<Look, BTreeSet<Action>> = BTreeMap::new();
			for item in state_items {
				if let Some(Sym::Term(terminal)) = cfg.prods[item.prod].rhs.get(item.dot) {
					candidates
						.entry(Look::Term(*terminal))
						.or_default()
						.insert(Action::Shift(goto[&(state, Sym::Term(*terminal))]));
				} else if item.dot == cfg.prods[item.prod].rhs.len() {
					candidates.entry(item.look).or_default().insert(
						if item.prod == start_prod && item.look == Look::Eof {
							Action::Accept
						} else {
							Action::Reduce(item.prod)
						},
					);
				}
			}
			for (look, candidates) in candidates {
				let has_shift = candidates.iter().any(|a| matches!(a, Action::Shift(_)));
				let reductions: Vec<Action> = candidates
					.iter()
					.copied()
					.filter(|a| matches!(a, Action::Reduce(_) | Action::Accept))
					.collect();
				let selected = if !has_shift && reductions.len() == 1 {
					reductions[0]
				} else if has_shift && reductions.is_empty() && candidates.len() == 1 {
					*candidates.iter().next().unwrap()
				} else {
					conflicts.push(Conflict {
						kind: if has_shift { ConflictKind::ShiftReduce } else { ConflictKind::ReduceReduce },
						state,
						on: look,
						symbol: match look {
							Look::Term(t) => Some(t),
							Look::Eof => None,
						},
					});
					Action::Error
				};
				action.insert((state, look), selected);
			}
		}
		Self { cfg: cfg.clone(), states: items, goto, action, conflicts, groups }
	}
}

fn build_lr0(cfg: &super::grammar::Cfg) -> (Vec<Lr0State>, Lr0Goto) {
	let start = cfg.prods.iter().position(|p| p.lhs == cfg.start).unwrap();
	let close = |mut items: BTreeSet<(usize, usize)>| {
		let mut work = items.iter().copied().collect::<Vec<_>>();
		while let Some((prod, dot)) = work.pop() {
			if let Some(Sym::Nont(nt)) = cfg.prods[prod].rhs.get(dot) {
				for &callee in cfg.prods_of(*nt) {
					if items.insert((callee, 0)) {
						work.push((callee, 0));
					}
				}
			}
		}
		items
	};
	let mut states = vec![close(BTreeSet::from([(start, 0)]))];
	let mut index = BTreeMap::from([(states[0].clone(), 0)]);
	let mut goto = BTreeMap::new();
	let mut cursor = 0;
	while cursor < states.len() {
		let mut moved: BTreeMap<Sym, BTreeSet<(usize, usize)>> = BTreeMap::new();
		for &(prod, dot) in &states[cursor] {
			if let Some(&symbol) = cfg.prods[prod].rhs.get(dot) {
				moved.entry(symbol).or_default().insert((prod, dot + 1));
			}
		}
		for (symbol, target_items) in moved {
			let target_items = close(target_items);
			let target = match index.get(&target_items) {
				Some(&target) => target,
				None => {
					let target = states.len();
					index.insert(target_items.clone(), target);
					states.push(target_items);
					target
				}
			};
			goto.insert((cursor, symbol), target);
		}
		cursor += 1;
	}
	(states, goto)
}

#[cfg(test)]
mod tests {
	use super::Lalr1;
	use crate::oracle::grammar::{Cfg, Sym};
	use crate::oracle::lr1;

	#[test]
	fn canonical_first_lalr_merges_a_simple_grammar() {
		let mut cfg = Cfg::new(vec!["a".into()], vec!["S".into(), "S'".into()], 1);
		cfg.add_prod(0, vec![Sym::Term(0)]);
		cfg.add_prod(1, vec![Sym::Nont(0)]);
		let canonical = lr1::build(&cfg);
		let compact = Lalr1::from_canonical(&canonical);
		assert_eq!(compact.groups.len(), compact.states.len());
		assert!(compact.recognizes(&[0]));
		assert!(!compact.recognizes(&[]));
	}

	#[test]
	fn canonical_lr_but_not_lalr_witness_exposes_reduce_conflict() {
		let mut cfg = Cfg::new(
			vec!["a".into(), "b".into(), "c".into(), "d".into(), "e".into()],
			vec!["S".into(), "A".into(), "B".into(), "S'".into()],
			3,
		);
		cfg.add_prod(0, vec![Sym::Term(0), Sym::Nont(1), Sym::Term(3)]);
		cfg.add_prod(0, vec![Sym::Term(1), Sym::Nont(1), Sym::Term(4)]);
		cfg.add_prod(0, vec![Sym::Term(0), Sym::Nont(2), Sym::Term(4)]);
		cfg.add_prod(0, vec![Sym::Term(1), Sym::Nont(2), Sym::Term(3)]);
		cfg.add_prod(1, vec![Sym::Term(2)]);
		cfg.add_prod(2, vec![Sym::Term(2)]);
		cfg.add_prod(3, vec![Sym::Nont(0)]);
		let canonical = lr1::build(&cfg);
		let compact = Lalr1::from_canonical(&canonical);
		assert!(canonical.conflicts.is_empty());
		assert!(!compact.conflicts.is_empty());
		assert!(compact.groups.iter().any(|group| group.len() > 1));
		let efficient = Lalr1::build_efficient(&cfg);
		assert_eq!(efficient.states.len(), compact.states.len());
		assert_eq!(efficient.conflicts.len(), compact.conflicts.len());
		assert!(crate::oracle::runtime::recognizes(&canonical, &[0, 2, 3]));
		assert!(!compact.recognizes(&[0, 2, 3]));
		assert!(!efficient.recognizes(&[0, 2, 3]));
		assert_eq!(
			efficient.conflicts.iter().map(|c| (c.kind, c.on)).collect::<Vec<_>>(),
			compact.conflicts.iter().map(|c| (c.kind, c.on)).collect::<Vec<_>>()
		);
	}
}
