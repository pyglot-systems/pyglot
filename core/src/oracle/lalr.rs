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

/// Canonical contributions explaining one conflict introduced by an isocore
/// merge. This is intentionally an evidence object, not a conflict resolver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictWitness {
	pub merged_state: usize,
	pub canonical_members: Vec<usize>,
	pub look: Look,
	pub canonical_actions: Vec<(usize, Action)>,
}

impl Lalr1 {
	/// Builds LALR(1) directly from the LR(0) automaton and lookahead
	/// propagation fixed point, without materializing canonical LR(1) states.
	/// The relation ladder supplies reductions while preserving the LR(0) control
	/// automaton, making this an efficient comparison artifact rather than a
	/// production parser-generator claim.
	pub fn build_efficient(cfg: &super::grammar::Cfg) -> Self {
		let (states, goto) = build_lr0(cfg);
		let null = cfg.nullable();
		let start_prod = cfg.prods.iter().position(|p| p.lhs == cfg.start).unwrap();
		// DeRemer-Pennello separates spontaneous lookahead from propagation:
		// direct-read terminals seed transitions, `reads` carries those seeds
		// through nullable suffixes, `includes` carries FOLLOW through nullable
		// grammar contexts, and lookback projects FOLLOW onto reductions.
		let transitions = nonterminal_transitions(&goto);
		let direct = direct_read(cfg, &states, &transitions, start_prod);
		let reads = reads_relation(cfg, &states, &transitions, &null);
		let read_sets = digraph_sets(&direct, &reads);
		let includes = includes_relation(cfg, &states, &goto, &transitions, &null);
		let follow_sets = digraph_sets(&read_sets, &includes);
		let lookback = lookback_relation(cfg, &states, &goto, &transitions);
		let mut looks = BTreeMap::new();
		for (state, items) in states.iter().enumerate() {
			for &(prod, dot) in items {
				if dot == cfg.prods[prod].rhs.len() {
					let mut look = BTreeSet::new();
					for transition in lookback.get(&(state, prod)).into_iter().flatten() {
						look.extend(follow_sets[*transition].iter().copied());
					}
					if prod == start_prod {
						look.insert(Look::Eof);
					}
					looks.insert((state, (prod, dot)), look);
				}
			}
		}
		Self::from_lr0(cfg, states, goto, looks)
	}

	/// Merges canonical states with identical LR(0) cores.
	/// LR(0) core equality is only the coarse control identity: canonical
	/// lookahead-bearing members are unioned, equal actions collapse, and
	/// incompatible contributions remain explicit conflicts.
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

	/// Reconstructs the canonical actions contributing to each merged conflict.
	/// The canonical state/action pair is retained so an inadequacy is falsifiable
	/// without reverse-engineering the merged table or relying on state numbering.
	pub fn conflict_witnesses(&self, canonical: &Lr1) -> Vec<ConflictWitness> {
		let mut witnesses = Vec::new();
		for conflict in &self.conflicts {
			let members = self.groups[conflict.state].clone();
			let mut actions = members
				.iter()
				.filter_map(|&state| {
					canonical.action.get(&(state, conflict.on)).copied().map(|action| (state, action))
				})
				.collect::<Vec<_>>();
			actions.sort_by_key(|(state, _)| *state);
			witnesses.push(ConflictWitness {
				merged_state: conflict.state,
				canonical_members: members,
				look: conflict.on,
				canonical_actions: actions,
			});
		}
		witnesses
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
			// Shift actions are LR(0) control facts and do not need a propagated
			// lookahead item. Reduction actions below are supplied by the DP sets.
			for &(prod, dot) in &states[state] {
				if let Some(Sym::Term(term)) = cfg.prods[prod].rhs.get(dot) {
					candidates
						.entry(Look::Term(*term))
						.or_default()
						.insert(Action::Shift(goto[&(state, Sym::Term(*term))]));
				}
			}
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
	// This closure expands nonterminal predictions but deliberately carries no
	// lookahead; the DeRemer/Pennello pass supplies reduction context later.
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

type NtTransition = (usize, u32, usize);

fn nonterminal_transitions(goto: &Lr0Goto) -> Vec<NtTransition> {
	goto
		.iter()
		.filter_map(|(&(from, symbol), &to)| match symbol {
			Sym::Nont(nt) => Some((from, nt, to)),
			Sym::Term(_) => None,
		})
		.collect()
}

fn transition_id(transitions: &[NtTransition], from: usize, nt: u32) -> Option<usize> {
	transitions.iter().position(|&(state, symbol, _)| state == from && symbol == nt)
}

/// Direct-read seeds for each nonterminal transition. A completed augmented
/// item contributes EOF exactly as the LR start condition contributes it.
fn direct_read(
	cfg: &super::grammar::Cfg,
	states: &[Lr0State],
	transitions: &[NtTransition],
	start_prod: usize,
) -> Vec<BTreeSet<Look>> {
	let mut sets = vec![BTreeSet::new(); transitions.len()];
	for (id, &(_, _, target)) in transitions.iter().enumerate() {
		for &(prod, dot) in &states[target] {
			if let Some(Sym::Term(term)) = cfg.prods[prod].rhs.get(dot) {
				sets[id].insert(Look::Term(*term));
			}
			if prod == start_prod && dot == cfg.prods[prod].rhs.len() {
				sets[id].insert(Look::Eof);
			}
		}
	}
	sets
}

/// `reads` relates a nonterminal transition to another transition reached by a
/// nullable suffix in its successor LR(0) state.
fn reads_relation(
	cfg: &super::grammar::Cfg,
	states: &[Lr0State],
	transitions: &[NtTransition],
	null: &[bool],
) -> Vec<Vec<usize>> {
	let mut edges = vec![Vec::new(); transitions.len()];
	for (id, &(_, _, target)) in transitions.iter().enumerate() {
		for &(prod, dot) in &states[target] {
			let Some(Sym::Nont(nt)) = cfg.prods[prod].rhs.get(dot) else { continue };
			if !nullable_suffix(&cfg.prods[prod].rhs[dot + 1..], null) {
				continue;
			}
			if let Some(next) = transition_id(transitions, target, *nt) {
				edges[id].push(next);
			}
		}
	}
	edges
}

/// `includes` carries FOLLOW from an outer nonterminal transition to the inner
/// transition used by a nullable grammar context. The path `beta` is traversed
/// in the LR(0) automaton, so this relation preserves state identity rather than
/// inferring it from production symbols alone.
fn includes_relation(
	cfg: &super::grammar::Cfg,
	states: &[Lr0State],
	goto: &Lr0Goto,
	transitions: &[NtTransition],
	null: &[bool],
) -> Vec<Vec<usize>> {
	let mut edges = vec![Vec::new(); transitions.len()];
	for (outer, &(from, outer_nt, _)) in transitions.iter().enumerate() {
		for &prod in cfg.prods_of(outer_nt) {
			for dot in 0..cfg.prods[prod].rhs.len() {
				let Some(Sym::Nont(inner_nt)) = cfg.prods[prod].rhs.get(dot) else { continue };
				if !nullable_suffix(&cfg.prods[prod].rhs[dot + 1..], null) {
					continue;
				}
				let mut state = from;
				let mut valid = true;
				for symbol in &cfg.prods[prod].rhs[..dot] {
					let Some(&next) = goto.get(&(state, *symbol)) else {
						valid = false;
						break;
					};
					state = next;
				}
				if valid {
					if let Some(inner) = transition_id(transitions, state, *inner_nt) {
						edges[inner].push(outer);
					}
				}
			}
		}
	}
	let _ = states;
	edges
}

fn lookback_relation(
	cfg: &super::grammar::Cfg,
	states: &[Lr0State],
	goto: &Lr0Goto,
	transitions: &[NtTransition],
) -> BTreeMap<(usize, usize), Vec<usize>> {
	// Lookback is the state-qualified bridge from FOLLOW-like transition sets to
	// the completed production item that can reduce in this state.
	let mut result: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
	for (state, _) in states.iter().enumerate() {
		for (prod, production) in cfg.prods.iter().enumerate() {
			for (from, _) in states.iter().enumerate() {
				let mut reached = from;
				let mut valid = true;
				for symbol in &production.rhs {
					let Some(&next) = goto.get(&(reached, *symbol)) else {
						valid = false;
						break;
					};
					reached = next;
				}
				if valid && reached == state {
					if let Some(transition) = transition_id(transitions, from, production.lhs) {
						result.entry((state, prod)).or_default().push(transition);
					}
				}
			}
		}
	}
	result
}

fn nullable_suffix(suffix: &[Sym], null: &[bool]) -> bool {
	suffix.iter().all(|symbol| matches!(symbol, Sym::Nont(nt) if null[*nt as usize]))
}

/// Computes relation-graph set equations with SCC condensation. This is the
/// same monotone operation as DeRemer-Pennello's `Digraph`: cyclic relation
/// components are unioned once, then the acyclic component graph is evaluated
/// from its dependencies.
fn digraph_sets(seed: &[BTreeSet<Look>], edges: &[Vec<usize>]) -> Vec<BTreeSet<Look>> {
	struct Tarjan<'a> {
		edges: &'a [Vec<usize>],
		next_index: usize,
		index: Vec<Option<usize>>,
		low: Vec<usize>,
		stack: Vec<usize>,
		on_stack: Vec<bool>,
		component: Vec<usize>,
		count: usize,
	}
	impl Tarjan<'_> {
		fn visit(&mut self, node: usize) {
			self.index[node] = Some(self.next_index);
			self.low[node] = self.next_index;
			self.next_index += 1;
			self.stack.push(node);
			self.on_stack[node] = true;
			for &next in &self.edges[node] {
				if self.index[next].is_none() {
					self.visit(next);
					self.low[node] = self.low[node].min(self.low[next]);
				} else if self.on_stack[next] {
					self.low[node] = self.low[node].min(self.index[next].expect("visited node"));
				}
			}
			if self.low[node] == self.index[node].expect("visited node") {
				loop {
					let member = self.stack.pop().expect("SCC member");
					self.on_stack[member] = false;
					self.component[member] = self.count;
					if member == node {
						break;
					}
				}
				self.count += 1;
			}
		}
	}
	let mut tarjan = Tarjan {
		edges,
		next_index: 0,
		index: vec![None; edges.len()],
		low: vec![0; edges.len()],
		stack: Vec::new(),
		on_stack: vec![false; edges.len()],
		component: vec![0; edges.len()],
		count: 0,
	};
	for node in 0..edges.len() {
		if tarjan.index[node].is_none() {
			tarjan.visit(node);
		}
	}
	let mut component_edges = vec![BTreeSet::new(); tarjan.count];
	let mut component_seed = vec![BTreeSet::new(); tarjan.count];
	for (node, node_edges) in edges.iter().enumerate() {
		let component = tarjan.component[node];
		component_seed[component].extend(seed[node].iter().copied());
		for &next in node_edges {
			if tarjan.component[next] != component {
				component_edges[component].insert(tarjan.component[next]);
			}
		}
	}
	fn solve(
		component: usize,
		edges: &[BTreeSet<usize>],
		seed: &[BTreeSet<Look>],
		memo: &mut [Option<BTreeSet<Look>>],
	) -> BTreeSet<Look> {
		if let Some(result) = &memo[component] {
			return result.clone();
		}
		let mut result = seed[component].clone();
		for &dependency in &edges[component] {
			result.extend(solve(dependency, edges, seed, memo));
		}
		memo[component] = Some(result.clone());
		result
	}
	let mut memo = vec![None; tarjan.count];
	(0..edges.len())
		.map(|node| solve(tarjan.component[node], &component_edges, &component_seed, &mut memo))
		.collect()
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
		assert!(crate::oracle::pushdown::recognizes(&canonical, &[0, 2, 3]));
		assert!(!compact.recognizes(&[0, 2, 3]));
		assert!(!efficient.recognizes(&[0, 2, 3]));
		assert_eq!(
			efficient.conflicts.iter().map(|c| (c.kind, c.on)).collect::<Vec<_>>(),
			compact.conflicts.iter().map(|c| (c.kind, c.on)).collect::<Vec<_>>()
		);
		let witnesses = compact.conflict_witnesses(&canonical);
		assert_eq!(witnesses.len(), compact.conflicts.len());
		assert!(witnesses.iter().all(|witness| witness.canonical_members.len() > 1));
		assert!(witnesses.iter().all(|witness| !witness.canonical_actions.is_empty()));
	}

	#[test]
	fn relation_builder_preserves_nullable_language() {
		let mut cfg =
			Cfg::new(vec!["a".into(), "b".into()], vec!["S".into(), "A".into(), "S'".into()], 2);
		cfg.add_prod(0, vec![Sym::Nont(1), Sym::Term(1)]);
		cfg.add_prod(1, vec![Sym::Term(0)]);
		cfg.add_prod(1, vec![]);
		cfg.add_prod(2, vec![Sym::Nont(0)]);
		let canonical = lr1::build(&cfg);
		let efficient = Lalr1::build_efficient(&cfg);
		assert_eq!(efficient.conflicts.len(), 0);
		for input in [vec![], vec![0], vec![1], vec![0, 1]] {
			assert_eq!(
				efficient.recognizes(&input),
				crate::oracle::pushdown::recognizes(&canonical, &input),
				"input {input:?}"
			);
		}
	}
}
