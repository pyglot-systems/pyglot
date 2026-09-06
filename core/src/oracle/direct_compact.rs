//! Canonical-first compact direct-ELR relation prototype.
//!
//! The first relation intentionally ignores candidate lookahead (`pi`) and
//! groups states by physical candidate-node kernel. Refinement then restores
//! full candidate lookahead and outgoing transition identity. This makes the
//! proposed quotient falsifiable while preserving the recursive ELR control
//! distinctions; it is not presented as a production quotient or a minimum.

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::grammar::GrammarNodeKey;
use crate::graph::symbol::SimpleSymbol;
use crate::pilot::elr1::pilot::Elr1Pilot;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectSplitWitness {
	pub coarse_members: Vec<usize>,
	pub split_members: Vec<Vec<usize>>,
	pub reason: &'static str,
}

/// Refined direct-ELR state relation with canonical member identity retained.
pub struct DirectCompactElr1 {
	pub groups: Vec<Vec<usize>>,
	pub split_witnesses: Vec<DirectSplitWitness>,
}

impl DirectCompactElr1 {
	/// Builds the coarse-kernel relation and refines it to canonical behavior.
	pub fn build(pilot: &Elr1Pilot) -> Self {
		let mut coarse: BTreeMap<BTreeSet<GrammarNodeKey>, Vec<usize>> = BTreeMap::new();
		for state in &pilot.states {
			coarse.entry(state.candidates.keys().copied().collect()).or_default().push(state.id);
		}
		let mut groups = Vec::new();
		let mut split_witnesses = Vec::new();
		for members in coarse.into_values() {
			let mut refined: BTreeMap<_, Vec<usize>> = BTreeMap::new();
			for &state_id in &members {
				let state = &pilot.states[state_id];
				let candidates = state.candidates.clone();
				let transitions = pilot
					.transitions
					.iter()
					.filter(|transition| transition.from == state_id)
					.map(|transition| (transition.symbol.clone(), transition.to))
					.collect::<Vec<(SimpleSymbol, usize)>>();
				refined.entry((candidates, transitions)).or_default().push(state_id);
			}
			let split_members = refined.into_values().collect::<Vec<_>>();
			if split_members.len() > 1 {
				split_witnesses.push(DirectSplitWitness {
					coarse_members: members.clone(),
					split_members: split_members.clone(),
					reason: "candidate lookahead or transition contribution differs",
				});
			}
			groups.extend(split_members);
		}
		groups.sort_by_key(|group| group[0]);
		split_witnesses.sort_by_key(|witness| witness.coarse_members[0]);
		Self { groups, split_witnesses }
	}

	pub fn canonical_state_count(&self) -> usize { self.groups.iter().map(Vec::len).sum() }

	pub fn compact_state_count(&self) -> usize { self.groups.len() }
}

#[cfg(test)]
mod tests {
	use super::DirectCompactElr1;
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
	};
	use crate::graph::symbol::SimpleSymbol;
	use crate::pilot::elr1::pilot::{Elr1Build, build_elr_1};

	#[test]
	fn kernel_relation_refines_to_canonical_direct_states() {
		let symbol = SimpleSymbol::terminal("a");
		let name = SimpleSymbol::non_terminal("S");
		let mut grammar = BasicGrammar::new();
		let mut rule = BasicGrammarRule::new(
			name.clone(),
			BasicGrammarNode::new(BasicGrammarNodePayload::new(0, false)),
		)
		.unwrap();
		rule.add_node(BasicGrammarNode::new(BasicGrammarNodePayload::new(1, true))).unwrap();
		let rule_id = grammar.add_rule(rule).unwrap();
		grammar.set_axiom(&name).unwrap();
		grammar
			.add_edge(
				crate::graph::grammar::GrammarNodeKey::new(rule_id, crate::graph::grammar::NodeId(0)),
				symbol,
				crate::graph::grammar::GrammarNodeKey::new(rule_id, crate::graph::grammar::NodeId(1)),
			)
			.unwrap();
		let Elr1Build::Ready(pilot) = build_elr_1(&grammar).unwrap() else {
			panic!("simple grammar must be conflict-free")
		};
		let compact = DirectCompactElr1::build(pilot.inner());
		assert_eq!(compact.canonical_state_count(), pilot.inner().states.len());
		assert_eq!(compact.compact_state_count(), pilot.inner().states.len());
	}
}
