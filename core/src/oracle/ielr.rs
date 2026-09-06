//! Transparent IELR adequacy prototype.
//!
//! This is deliberately not a claim of a complete minimal IELR generator. It
//! starts from LALR isocores, identifies groups whose merge creates a conflict,
//! and refines those groups to their canonical members. The resulting reference
//! executes the canonical table, while the retained groups and witnesses make
//! the adequacy decision inspectable and provide a safe baseline for later
//! lane/contribution refinement.

use super::grammar::{Look, Sym};
use super::lalr::Lalr1;
use super::lr1::{Action, Conflict, Lr1};
use std::collections::BTreeMap;

/// Why a canonical member was kept separate from a coarse LALR group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitWitness {
	pub lalr_state: usize,
	pub canonical_members: Vec<usize>,
	pub conflict: Conflict,
}

/// Canonical-power adequacy reference with an inspectable compacting relation.
pub struct Ielr1 {
	pub canonical: Lr1,
	pub groups: Vec<Vec<usize>>,
	pub split_witnesses: Vec<SplitWitness>,
	action: BTreeMap<(usize, Look), Action>,
	goto: BTreeMap<(usize, Sym), usize>,
}

impl Ielr1 {
	/// Refines every LALR isocore implicated in a merge conflict.
	///
	/// This coarse rule is intentionally conservative: it cannot silently change
	/// an unresolved canonical action into a merged conflict. It may split more
	/// than a source-faithful IELR implementation, so the result is an adequacy
	/// prototype rather than a globally minimal state space.
	pub fn build(canonical: &Lr1) -> Self {
		let lalr = Lalr1::from_canonical(canonical);
		let mut implicated = lalr.conflicts.iter().map(|conflict| conflict.state).collect::<Vec<_>>();
		implicated.sort_unstable();
		implicated.dedup();
		let mut groups = Vec::new();
		let mut split_witnesses = Vec::new();
		for (lalr_state, members) in lalr.groups.iter().enumerate() {
			if implicated.binary_search(&lalr_state).is_err() {
				groups.push(members.clone());
				continue;
			}
			for &member in members {
				groups.push(vec![member]);
				for conflict in lalr.conflicts.iter().filter(|conflict| conflict.state == lalr_state) {
					split_witnesses.push(SplitWitness {
						lalr_state,
						canonical_members: members.clone(),
						conflict: conflict.clone(),
					});
				}
			}
		}
		split_witnesses.sort_by_key(|witness| (witness.lalr_state, witness.conflict.on));
		let mut state_group = vec![0; canonical.states.len()];
		for (group, members) in groups.iter().enumerate() {
			for &member in members {
				state_group[member] = group;
			}
		}
		let mut action = BTreeMap::new();
		for (group, members) in groups.iter().enumerate() {
			let mut looks = canonical
				.action
				.keys()
				.filter(|(state, _)| members.contains(state))
				.map(|(_, look)| *look)
				.collect::<Vec<_>>();
			looks.sort();
			looks.dedup();
			for look in looks {
				let remap = |action| match action {
					Action::Shift(target) => Action::Shift(state_group[target]),
					other => other,
				};
				let first =
					remap(canonical.action.get(&(members[0], look)).copied().unwrap_or(Action::Error));
				let same = members.iter().all(|&state| {
					remap(canonical.action.get(&(state, look)).copied().unwrap_or(Action::Error)) == first
				});
				// A differing action is retained as an explicit error rather than
				// silently selecting one canonical contribution.
				action.insert((group, look), if same { first } else { Action::Error });
			}
		}
		let mut goto = BTreeMap::new();
		for (&(state, symbol), &target) in &canonical.goto {
			let key = (state_group[state], symbol);
			let target = state_group[target];
			if let Some(previous) = goto.insert(key, target) {
				assert_eq!(previous, target);
			}
		}
		Self { canonical: canonical.clone(), groups, split_witnesses, action, goto }
	}

	/// Executes the refined compact table. The canonical table remains available
	/// for differential adequacy checks and is not used by this runtime path.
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
					let Some(rule) = self.canonical.cfg.prods.get(production) else { return false };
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

	/// Number of canonical states represented by this adequate reference.
	pub fn canonical_state_count(&self) -> usize { self.canonical.states.len() }
}

#[cfg(test)]
mod tests {
	use super::Ielr1;
	use crate::oracle::grammar::{Cfg, Sym};
	use crate::oracle::lr1;

	#[test]
	fn conflict_bearing_lalr_group_is_refined_with_a_witness() {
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
		let ielr = Ielr1::build(&canonical);
		assert!(!ielr.split_witnesses.is_empty());
		assert_eq!(ielr.groups.iter().map(Vec::len).sum::<usize>(), canonical.states.len());
		for input in [vec![], vec![0, 2, 3], vec![1, 2, 4], vec![0, 2, 4]] {
			assert_eq!(ielr.recognizes(&input), super::super::runtime::recognizes(&canonical, &input));
		}
	}
}
