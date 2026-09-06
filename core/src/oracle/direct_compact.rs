//! Canonical-first compact direct-ELR relation prototype.
//!
//! The first relation intentionally ignores candidate lookahead (`pi`) and
//! groups states by physical candidate-node kernel. Refinement then restores
//! full candidate lookahead and outgoing transition identity. This makes the
//! proposed quotient falsifiable while preserving the recursive ELR control
//! distinctions; it is not presented as a production quotient or a minimum.

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::grammar::{GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::SimpleSymbol;
use crate::pilot::elr1::lookahead::LookaheadAtom;
use crate::pilot::elr1::pilot::{ConflictFreeElr1Pilot, Elr1Pilot};
use crate::pilot::token::TerminalSymbol;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectAction {
	Shift(usize),
	Reduce(GrammarNodeKey),
	Error,
}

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
	coarse_group_count: usize,
	coarse_merged_state_count: usize,
}

impl DirectCompactElr1 {
	/// Builds the coarse-kernel relation and refines it to canonical behavior.
	pub fn build(pilot: &Elr1Pilot) -> Self {
		// The coarse relation forgets candidate lookahead (`pi`) and keeps only
		// the physical candidate-node kernel. This is a hypothesis about logical
		// state identity, not an assertion that rho/origin/restoration can be
		// merged. Refinement compares the complete candidate context and every
		// outgoing labeled transition, so a group represents equivalent logical
		// control only under those observations.
		let mut coarse: BTreeMap<BTreeSet<GrammarNodeKey>, Vec<usize>> = BTreeMap::new();
		for state in &pilot.states {
			coarse.entry(state.candidates.keys().copied().collect()).or_default().push(state.id);
		}
		let coarse_group_count = coarse.len();
		let coarse_merged_state_count =
			coarse.values().filter(|members| members.len() > 1).map(Vec::len).sum();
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
				// A difference in pi or labeled target identity is a counterexample
				// to the coarse relation: it can change shift/reduce control even if
				// the kernel nodes themselves are identical.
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
		Self { groups, split_witnesses, coarse_group_count, coarse_merged_state_count }
	}

	pub fn canonical_state_count(&self) -> usize { self.groups.iter().map(Vec::len).sum() }

	pub fn compact_state_count(&self) -> usize { self.groups.len() }

	/// Returns `(coarse groups, states in initially merged groups)`.
	///
	/// These counts describe the candidate relation before refinement. A smaller
	/// coarse relation is only an opportunity: every later split witness records
	/// why a proposed whole-state merge was rejected under the observed logical
	/// behavior, and neither count proves physical rho/origin compatibility.
	pub fn coarse_counts(&self) -> (usize, usize) {
		(self.coarse_group_count, self.coarse_merged_state_count)
	}

	/// Selects the compact logical action for one terminal or EOF lookahead.
	///
	/// This is intentionally an action oracle, not the complete direct runtime:
	/// `rho`, origins, handle starts, and restoration remain physical candidate
	/// obligations and are validated by the production/reference differential
	/// harness. A merged group is executable here only when its canonical members
	/// have already passed the contribution refinement above.
	pub fn action(
		&self,
		pilot: &Elr1Pilot,
		grammar: &crate::graph::grammar::BasicGrammar,
		group: usize,
		lookahead: Option<&SimpleSymbol>,
	) -> DirectAction {
		let Some(&state_id) = self.groups.get(group).and_then(|members| members.first()) else {
			return DirectAction::Error;
		};
		let state = &pilot.states[state_id];
		if let Some(symbol) = lookahead {
			// Shift has precedence here only because this method is a logical
			// action projection for a conflict-free pilot. Physical execution must
			// still validate the active candidate rho/origin before shifting or
			// reducing; this method is not a physical quotient.
			if let Some(transition) = pilot.transition(state_id, symbol) {
				return DirectAction::Shift(self.group_of(transition.to));
			}
		}
		let atom = lookahead
			.map(|symbol| {
				LookaheadAtom::Terminal(
					crate::pilot::token::TerminalSymbol::from_terminal(symbol.clone())
						.expect("terminal lookahead"),
				)
			})
			.unwrap_or(LookaheadAtom::EndOfInput);
		let mut reductions = state
			.candidates
			.iter()
			.filter(|(node, rho)| {
				grammar.node(**node).is_some_and(|node| node.payload().is_reducible())
					&& rho.contains(&atom)
			})
			.map(|(node, _)| *node);
		match (reductions.next(), reductions.next()) {
			// Exactly one eligible final node is the only reduction this logical
			// projection can justify. Multiple nodes are inadequacy evidence, not a
			// license to select the first BTree entry.
			(Some(node), None) => DirectAction::Reduce(node),
			_ => DirectAction::Error,
		}
	}

	/// Executes the canonical direct runtime as the physical adequacy reference.
	///
	/// The compact logical relation is deliberately not allowed to erase
	/// candidate `rho`, origins, convergence, or restoration obligations. Keeping
	/// this reference seam explicit lets callers compare a future quotient against
	/// the complete direct semantics instead of validating acceptance alone.
	pub fn recognizes_reference(
		&self,
		pilot: &ConflictFreeElr1Pilot,
		grammar: &crate::graph::grammar::BasicGrammar,
		tokens: Vec<TerminalSymbol>,
	) -> bool {
		let mut source = crate::lexer::vec_token_source::VecTokenSource::new(tokens);
		crate::pilot::elr1::driver::recognize_elr1(pilot, grammar, &mut source, None).is_ok()
	}

	fn group_of(&self, state: usize) -> usize {
		self
			.groups
			.iter()
			.position(|members| members.binary_search(&state).is_ok())
			.unwrap_or(usize::MAX)
	}
}

#[cfg(test)]
mod tests {
	use super::{DirectAction, DirectCompactElr1};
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
		assert_eq!(
			compact.action(pilot.inner(), &grammar, 0, Some(&SimpleSymbol::terminal("a"))),
			DirectAction::Shift(1)
		);
		assert_eq!(
			compact.action(pilot.inner(), &grammar, 1, None),
			DirectAction::Reduce(crate::graph::grammar::GrammarNodeKey::new(
				rule_id,
				crate::graph::grammar::NodeId(1)
			))
		);
		assert!(compact.recognizes_reference(
			&pilot,
			&grammar,
			vec![crate::pilot::token::TerminalSymbol::terminal("a")]
		));
		assert!(!compact.recognizes_reference(&pilot, &grammar, Vec::new()));
	}
}
