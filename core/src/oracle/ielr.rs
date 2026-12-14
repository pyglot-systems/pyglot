//! Partial canonical-first contribution refinement over **ordinary LR(1)**, not
//! IELR(1) and not an ELR construction.
//!
//! This is deliberately not a claim of a complete minimal IELR generator. It
//! starts from LALR isocores of an already built canonical LR(1) automaton,
//! attributes each merged conflict to canonical contributions, and refines only
//! members with different contribution signatures. Denny/Malloy's full lane and
//! predecessor propagation remains a separate adequacy boundary; this reference
//! makes the local contribution decision explicit instead of silently treating
//! every conflict as a reason to split every member.
//!
//! Two boundaries a reader in the ELR lane must not cross. First, the *use* of
//! this reference in that lane is over the ordinary CFG built by
//! [`super::right_linear`], and over that input state identity, lookahead and
//! reduction structure are those of LR(1) on the right-linearized grammar, so
//! results are not machine-net ELR state identities and cannot be quoted as ELR
//! adequacy evidence. That domain is a usage convention, not an enforced
//! invariant: [`Ielr1::build`] accepts any canonical [`Lr1`] automaton and takes
//! no view on how its grammar was produced, and this module's own test feeds a
//! deliberately non-right-linear grammar because middle-nonterminal productions
//! are what put a mergeable conflict into an LALR isocore. A caller outside the
//! right-linearized domain gets the same refinement machinery and must name its
//! own domain before reusing any of its numbers. Second, being canonical-first, it materializes the
//! full canonical LR(1) family before refining anything; it is an adequacy and
//! refinement reference, not a compact generator, and its state counts say
//! nothing about construction cost.

use super::grammar::{Look, Sym};
use super::lalr::Lalr1;
use super::lr1::{Action, Conflict, Item, Lr1};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContributionClass {
	Irrelevant,
	Stable,
	Invasive,
	Mutated,
	New,
}

/// Why a canonical member was kept separate from a coarse LALR group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitWitness {
	pub lalr_state: usize,
	pub canonical_members: Vec<usize>,
	pub conflict: Conflict,
	pub classes: Vec<(usize, ContributionClass)>,
	pub contributions: Vec<(usize, Action)>,
}

/// Ordinary-LR canonical-power adequacy reference with an inspectable compacting
/// relation: `canonical` is the full LR(1) automaton, `groups` the refined isocore
/// partition, and `split_witnesses` why each canonical member stayed separate.
pub struct Ielr1 {
	pub canonical: Lr1,
	pub groups: Vec<Vec<usize>>,
	pub split_witnesses: Vec<SplitWitness>,
	action: BTreeMap<(usize, Look), Action>,
	goto: BTreeMap<(usize, Sym), usize>,
}

fn contributions(canonical: &Lr1, state: usize, look: Look) -> Vec<Action> {
	// This is the canonical contribution domain: actions are attributed to the
	// original LR(1) state, not to the merged LALR state. A terminal item
	// contributes its shift and a completed item contributes its reduction (or
	// root accept); deduplication removes duplicate descriptions of one logical
	// action without conflating different productions.
	canonical.states[state]
		.iter()
		.filter_map(|item: &Item| {
			let production = &canonical.cfg.prods[item.prod];
			if item.dot < production.rhs.len() {
				match production.rhs[item.dot] {
					Sym::Term(terminal) if look == Look::Term(terminal) => {
						Some(Action::Shift(canonical.goto[&(state, Sym::Term(terminal))]))
					}
					_ => None,
				}
			} else if item.look == look {
				Some(if production.lhs == canonical.cfg.start && look == Look::Eof {
					Action::Accept
				} else {
					Action::Reduce(item.prod)
				})
			} else {
				None
			}
		})
		.collect::<std::collections::BTreeSet<_>>()
		.into_iter()
		.collect()
}

impl Ielr1 {
	/// Refines LALR isocores using canonical contribution signatures.
	///
	/// A member's signature records its canonical action for every conflict
	/// lookahead in the isocore. Members with the same signature remain together;
	/// members with different contributions are split. This captures the local
	/// stable/irrelevant/invasive/mutated/new distinction, but does not claim the
	/// nonlocal lane propagation required by a complete IELR implementation.
	pub fn build(canonical: &Lr1) -> Self {
		let lalr = Lalr1::from_canonical(canonical);
		let mut groups = Vec::new();
		let mut split_witnesses = Vec::new();
		for (lalr_state, members) in lalr.groups.iter().enumerate() {
			let conflicts =
				lalr.conflicts.iter().filter(|conflict| conflict.state == lalr_state).collect::<Vec<_>>();
			if conflicts.is_empty() {
				groups.push(members.clone());
				continue;
			}
			let mut refined: BTreeMap<Vec<Vec<Action>>, Vec<usize>> = BTreeMap::new();
			for &member in members {
				// A signature is one ordered contribution vector per merged conflict.
				// It is deliberately narrower than the full canonical state: only
				// behavior relevant to an observed inadequacy can justify a split.
				let signature = conflicts
					.iter()
					.map(|conflict| contributions(canonical, member, conflict.on))
					.collect::<Vec<_>>();
				refined.entry(signature).or_default().push(member);
			}
			let split_members = refined.into_values().collect::<Vec<_>>();
			groups.extend(split_members.iter().cloned());
			if split_members.len() > 1 {
				for conflict in conflicts {
					// The witness records the proof obligation for this split: members
					// of one coarse core do not all make the same canonical
					// contribution on this lookahead. The class labels are diagnostic;
					// the signature difference, not the label alone, determines the
					// partition.
					let member_contributions = members
						.iter()
						.flat_map(|&member| {
							contributions(canonical, member, conflict.on)
								.into_iter()
								.map(move |action| (member, action))
						})
						.collect::<Vec<_>>();
					let union = member_contributions
						.iter()
						.map(|&(_, action)| action)
						.collect::<std::collections::BTreeSet<_>>();
					let classes = members
						.iter()
						.map(|&member| {
							let local = contributions(canonical, member, conflict.on);
							let class = if local.is_empty() {
								ContributionClass::Irrelevant
							} else if local.len() == 1 && union.len() == 1 {
								ContributionClass::Stable
							} else if local.len() == 1 {
								ContributionClass::Invasive
							} else {
								ContributionClass::Mutated
							};
							(member, class)
						})
						.collect();
					split_witnesses.push(SplitWitness {
						lalr_state,
						canonical_members: members.clone(),
						conflict: conflict.clone(),
						classes,
						contributions: member_contributions,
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
				// A refined group may be used as a logical table row only when every
				// member projects to the same action after shifts are retargeted to
				// refined groups. Otherwise Error is conservative evidence that the
				// local contribution partition is still inadequate; this prototype
				// does not silently choose a representative action.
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
		// Deliberately **not** right-linear: every production here puts a nonterminal
		// between two terminals, which is what makes two distinct canonical states with
		// the same LALR kernel contribute different lookaheads to the same merged
		// conflict. The right-linearized machine-net CFG is this reference's use case in
		// the ELR lane, but it yields no such conflict on any small fixture, so the
		// refinement path is exercised on a plain CFG instead - which is exactly why the
		// module header states the domain as a usage convention rather than as something
		// the builder enforces. Nothing in this test interprets the result as ELR
		// adequacy evidence: it asserts partition conservation, witness non-emptiness
		// and language agreement with the canonical driver over the same automaton.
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
		assert!(ielr.split_witnesses.iter().all(|witness| !witness.contributions.is_empty()));
		assert!(ielr.split_witnesses.iter().any(|witness| {
			witness.classes.iter().any(|(_, class)| *class != super::ContributionClass::Irrelevant)
		}));
		assert_eq!(ielr.groups.iter().map(Vec::len).sum::<usize>(), canonical.states.len());
		for input in [vec![], vec![0, 2, 3], vec![1, 2, 4], vec![0, 2, 4]] {
			assert_eq!(ielr.recognizes(&input), super::super::pushdown::recognizes(&canonical, &input));
		}
	}
}
