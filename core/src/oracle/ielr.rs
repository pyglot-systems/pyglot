//! Transparent IELR adequacy prototype.
//!
//! This is deliberately not a claim of a complete minimal IELR generator. It
//! starts from LALR isocores, identifies groups whose merge creates a conflict,
//! and refines those groups to their canonical members. The resulting reference
//! executes the canonical table, while the retained groups and witnesses make
//! the adequacy decision inspectable and provide a safe baseline for later
//! lane/contribution refinement.

use super::lalr::Lalr1;
use super::lr1::{Conflict, Lr1};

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
		Self { canonical: canonical.clone(), groups, split_witnesses }
	}

	/// Executes the canonical reference. This preserves canonical actions while
	/// the prototype's compacting relation is still being refined.
	pub fn recognizes(&self, tokens: &[u32]) -> bool {
		super::runtime::recognizes(&self.canonical, tokens)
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
		assert!(ielr.recognizes(&[0, 2, 3]));
	}
}
