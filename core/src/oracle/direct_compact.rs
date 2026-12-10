//! Canonical-first compact native-ELR *relation* prototype: a quotient over an
//! already materialized canonical pilot, not a compact generator.
//!
//! [`DirectCompactElr1::build`] takes a complete [`Elr1Pilot`] and partitions its
//! states, so every canonical state and transition exists before any reduction
//! happens: this is a quotient and a falsification instrument, and its cost is
//! canonical materialization. It does not construct compact states without first
//! building the canonical ones, and nothing here should be read as removing that
//! requirement.
//!
//! The first relation intentionally ignores candidate lookahead (`pi`) and groups
//! states by physical candidate-node kernel. Refinement then restores full
//! candidate lookahead and outgoing transition identity. This makes the proposed
//! quotient falsifiable while preserving the recursive ELR control distinctions;
//! it is not presented as a production quotient or a minimum. The native-ELR
//! correspondence it can be compared against is the ordinary-LR literature on
//! quotienting and lookahead propagation **over context-free grammars** — LALR's
//! kernel equivalence and the DP/lane conditions on when that quotient is
//! adequate, whose executable counterpart in this repository is [`super::lalr`]
//! over the right-linearized CFG — and not a direct construction procedure.
//! Those results are stated for CFG item sets, so their transfer to
//! machine-net candidate contexts is a shape analogy until it is proved per
//! property: nothing here licenses quoting an ordinary-LR quotient theorem as
//! machine-net ELR adequacy evidence. Lookback/readback-style direct techniques
//! build states without enumerating the canonical family, which is precisely what
//! this prototype does not do.

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::grammar::{GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::elr1::lookahead::LookaheadAtom;
use crate::pilot::elr1::pilot::{CandidateContext, ConflictFreeElr1Pilot, Elr1Pilot};
use crate::pilot::token::TerminalSymbol;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectAction {
	Shift(usize),
	Reduce(GrammarNodeKey),
	Error,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LogicalActionSignature {
	Shift,
	Reduce(GrammarNodeKey),
	Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectSplitWitness {
	/// The current partition block immediately before this refinement split.
	pub parent_members: Vec<usize>,
	/// The deterministic sub-blocks produced by the observed signature.
	pub split_members: Vec<Vec<usize>>,
	/// Summary of the signature dimensions; not a distinguishing input witness.
	pub reason: &'static str,
}

/// Refined direct-ELR state relation with canonical member identity retained.
pub struct DirectCompactElr1 {
	pub groups: Vec<Vec<usize>>,
	pub split_witnesses: Vec<DirectSplitWitness>,
	coarse_group_count: usize,
	coarse_merged_state_count: usize,
}

/// Projects each relevant terminal and genuine EOF to one conflict-free action.
/// Shift destinations remain in the separately refined transition relation;
/// reductions preserve exact grammar-node identity.
fn logical_action_profile(
	pilot: &Elr1Pilot,
	grammar: &crate::graph::grammar::BasicGrammar,
	state_id: usize,
	terminals: &[SimpleSymbol],
) -> Vec<LogicalActionSignature> {
	let state = &pilot.states[state_id];
	let mut profile = Vec::with_capacity(terminals.len() + 1);
	for symbol in terminals {
		if pilot.transition(state_id, symbol).is_some() {
			profile.push(LogicalActionSignature::Shift);
			continue;
		}
		let atom = LookaheadAtom::Terminal(
			TerminalSymbol::from_terminal(symbol.clone()).expect("profile symbol is terminal"),
		);
		let mut reductions = state
			.candidates
			.iter()
			.filter(|(node, rho)| {
				grammar.node(**node).is_some_and(|node| node.payload().is_reducible())
					&& rho.contains(&atom)
			})
			.map(|(node, _)| *node);
		profile.push(match (reductions.next(), reductions.next()) {
			(Some(node), None) => LogicalActionSignature::Reduce(node),
			_ => LogicalActionSignature::Error,
		});
	}
	let mut reductions = state
		.candidates
		.iter()
		.filter(|(node, rho)| {
			grammar.node(**node).is_some_and(|node| node.payload().is_reducible())
				&& rho.contains(&LookaheadAtom::EndOfInput)
		})
		.map(|(node, _)| *node);
	profile.push(match (reductions.next(), reductions.next()) {
		(Some(node), None) => LogicalActionSignature::Reduce(node),
		_ => LogicalActionSignature::Error,
	});
	profile
}

/// Refines initial blocks by a state signature and labeled successor block.
fn refine_by_signatures<S: Clone + Ord>(
	mut groups: Vec<Vec<usize>>,
	signatures: &[S],
	outgoing: &[Vec<(SimpleSymbol, usize)>],
	reason: &'static str,
) -> (Vec<Vec<usize>>, Vec<DirectSplitWitness>) {
	let mut split_witnesses = Vec::new();
	loop {
		let mut block_of = vec![usize::MAX; signatures.len()];
		for (block_id, block) in groups.iter().enumerate() {
			for &state_id in block {
				block_of[state_id] = block_id;
			}
		}
		debug_assert!(block_of.iter().all(|block_id| *block_id != usize::MAX));
		let mut next_groups = Vec::new();
		let mut changed = false;
		for block in &groups {
			let mut refined: BTreeMap<_, Vec<usize>> = BTreeMap::new();
			for &state_id in block {
				let transitions = outgoing[state_id]
					.iter()
					.map(|(symbol, target)| (symbol.clone(), block_of[*target]))
					.collect::<Vec<_>>();
				// Use global successor blocks so edges leaving an initial class
				// remain distinguishable from edges to other target classes.
				refined.entry((signatures[state_id].clone(), transitions)).or_default().push(state_id);
			}
			let mut partitions = refined.into_values().collect::<Vec<_>>();
			changed |= partitions.len() > 1;
			if partitions.len() > 1 {
				let mut split_members = partitions.clone();
				split_members.sort_by_key(|part| part[0]);
				split_witnesses.push(DirectSplitWitness {
					parent_members: block.clone(),
					split_members,
					reason,
				});
			}
			next_groups.append(&mut partitions);
		}
		groups = next_groups;
		if !changed {
			break;
		}
	}
	(groups, split_witnesses)
}

/// Refines initial kernel classes by exact candidate context and successor class.
fn refine_partition(
	groups: Vec<Vec<usize>>,
	candidates: &[CandidateContext],
	outgoing: &[Vec<(SimpleSymbol, usize)>],
) -> (Vec<Vec<usize>>, Vec<DirectSplitWitness>) {
	refine_by_signatures(
		groups,
		candidates,
		outgoing,
		"candidate lookahead or successor-block contribution differs",
	)
}

impl DirectCompactElr1 {
	/// Builds the coarse-kernel relation and refines its candidate/transition profile.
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
		let candidates = pilot.states.iter().map(|state| state.candidates.clone()).collect::<Vec<_>>();
		let mut outgoing = vec![Vec::new(); pilot.states.len()];
		for transition in &pilot.transitions {
			outgoing[transition.from].push((transition.symbol.clone(), transition.to));
		}
		for transitions in &mut outgoing {
			transitions.sort();
		}
		let (mut groups, mut split_witnesses) =
			refine_partition(coarse.into_values().collect(), &candidates, &outgoing);
		groups.sort_by_key(|group| group[0]);
		split_witnesses.sort_by_key(|witness| witness.parent_members[0]);
		Self { groups, split_witnesses, coarse_group_count, coarse_merged_state_count }
	}

	/// Builds a bounded logical-action relation without requiring equal candidate contexts.
	///
	/// This research-only relation is limited to conflict-free pilots and exact
	/// reduction-node identity; terminal shifts and EOF are distinct profile
	/// entries, and all labeled (including nonterminal) transitions are refined.
	/// `grammar` must be the exact snapshot used to build `pilot`. Root-state
	/// identity is kept separate but root acceptance is not modeled as a
	/// state-only action. Physical candidate `rho`, origin, call/return, and
	/// restoration remain unrepresented.
	pub(crate) fn build_action_profile(
		pilot: &ConflictFreeElr1Pilot,
		grammar: &crate::graph::grammar::BasicGrammar,
	) -> Self {
		let pilot = pilot.inner();
		assert!(
			grammar.matches_snapshot(&pilot.grammar_snapshot),
			"action-profile grammar must match the pilot's canonical snapshot",
		);
		let mut terminals = BTreeSet::new();
		for transition in &pilot.transitions {
			if transition.symbol.is_terminal() {
				terminals.insert(transition.symbol.clone());
			}
		}
		for state in &pilot.states {
			for lookahead in state.candidates.values().flat_map(|set| set.iter()) {
				if let LookaheadAtom::Terminal(terminal) = lookahead {
					terminals.insert(terminal.as_simple().clone());
				}
			}
		}
		let terminals = terminals.into_iter().collect::<Vec<_>>();
		let profiles = pilot
			.states
			.iter()
			.map(|state| logical_action_profile(pilot, grammar, state.id, &terminals))
			.collect::<Vec<_>>();
		let mut initial: BTreeMap<_, Vec<usize>> = BTreeMap::new();
		for state in &pilot.states {
			initial
				.entry((profiles[state.id].clone(), state.id == pilot.start_state))
				.or_default()
				.push(state.id);
		}
		let coarse_group_count = initial.len();
		let coarse_merged_state_count =
			initial.values().filter(|members| members.len() > 1).map(Vec::len).sum();
		let mut outgoing = vec![Vec::new(); pilot.states.len()];
		for transition in &pilot.transitions {
			outgoing[transition.from].push((transition.symbol.clone(), transition.to));
		}
		for transitions in &mut outgoing {
			transitions.sort();
		}
		let (mut groups, mut split_witnesses) = refine_by_signatures(
			initial.into_values().collect(),
			&profiles,
			&outgoing,
			"logical action profile or successor-block contribution differs",
		);
		groups.sort_by_key(|group| group[0]);
		split_witnesses.sort_by_key(|witness| witness.parent_members[0]);
		Self { groups, split_witnesses, coarse_group_count, coarse_merged_state_count }
	}

	pub fn canonical_state_count(&self) -> usize { self.groups.iter().map(Vec::len).sum() }

	pub fn compact_state_count(&self) -> usize { self.groups.len() }

	/// Returns `(coarse groups, states in initially merged groups)`.
	///
	/// These counts describe this builder's initial partition before successor
	/// refinement. A smaller initial relation is only an opportunity; split
	/// records summarize which signature dimensions caused further partitioning.
	/// Neither count proves physical rho/origin compatibility.
	pub fn coarse_counts(&self) -> (usize, usize) {
		(self.coarse_group_count, self.coarse_merged_state_count)
	}

	/// Selects the group's logical action for one terminal or genuine EOF lookahead.
	///
	/// `group` is an artifact-local index; `None` denotes actual EOF, not an
	/// authored terminal spelling. `grammar` must match the conflict-free pilot;
	/// an invalid group or nonterminal lookahead yields `Error`. Members share the
	/// selected relation's action and transition signatures. A test-only hybrid
	/// driver uses this on-demand query for logical action selection while retaining
	/// canonical flow/closure/goto rows and reduction metadata. This is not a
	/// compiled compact action table or complete direct runtime; general `rho`,
	/// origin, handle, restoration, and root-acceptance quotient obligations remain.
	pub fn action(
		&self,
		pilot: &ConflictFreeElr1Pilot,
		grammar: &crate::graph::grammar::BasicGrammar,
		group: usize,
		lookahead: Option<&SimpleSymbol>,
	) -> DirectAction {
		let Some(&state_id) = self.groups.get(group).and_then(|members| members.first()) else {
			return DirectAction::Error;
		};
		self.action_at_state(pilot, grammar, state_id, lookahead)
	}

	/// Projects one canonical state's logical action for internal adequacy tests.
	/// The grammar must match the conflict-free pilot; an invalid state yields `Error`.
	pub(crate) fn action_at_state(
		&self,
		pilot: &ConflictFreeElr1Pilot,
		grammar: &crate::graph::grammar::BasicGrammar,
		state_id: usize,
		lookahead: Option<&SimpleSymbol>,
	) -> DirectAction {
		let pilot = pilot.inner();
		assert!(
			grammar.matches_snapshot(&pilot.grammar_snapshot),
			"action grammar must match the pilot's canonical snapshot",
		);
		let Some(state) = pilot.states.get(state_id) else {
			return DirectAction::Error;
		};
		if let Some(symbol) = lookahead {
			if !symbol.is_terminal() {
				return DirectAction::Error;
			}
			// Shift is a logical action only; physical execution must validate the
			// active candidate rho/origin and runtime stack before taking the edge.
			if let Some(transition) = pilot.transition(state_id, symbol) {
				return DirectAction::Shift(self.group_of(transition.to));
			}
		}
		let atom = lookahead
			.map(|symbol| {
				LookaheadAtom::Terminal(
					TerminalSymbol::from_terminal(symbol.clone()).expect("terminal lookahead"),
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
			(Some(node), None) => DirectAction::Reduce(node),
			_ => DirectAction::Error,
		}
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
	use super::{DirectAction, DirectCompactElr1, refine_partition};
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
	};
	use crate::graph::symbol::SimpleSymbol;
	use crate::pilot::elr1::pilot::{Elr1Build, build_elr_1};

	#[test]
	fn transition_refinement_distinguishes_targets_in_other_kernel_classes() {
		let candidates = vec![Default::default(); 4];
		let outgoing = vec![
			vec![(SimpleSymbol::terminal("x"), 2)],
			vec![(SimpleSymbol::terminal("x"), 3)],
			Vec::new(),
			Vec::new(),
		];
		let (groups, witnesses) =
			refine_partition(vec![vec![0, 1], vec![2], vec![3]], &candidates, &outgoing);
		assert_eq!(groups, vec![vec![0], vec![1], vec![2], vec![3]]);
		assert_eq!(witnesses[0].parent_members, vec![0, 1]);
		assert_eq!(witnesses[0].split_members, vec![vec![0], vec![1]]);
	}

	#[test]
	fn transition_refinement_merges_distinct_but_equivalent_targets() {
		let candidates = vec![Default::default(); 4];
		let outgoing = vec![
			vec![(SimpleSymbol::terminal("x"), 2)],
			vec![(SimpleSymbol::terminal("x"), 3)],
			Vec::new(),
			Vec::new(),
		];
		let (groups, witnesses) =
			refine_partition(vec![vec![0, 1], vec![2, 3]], &candidates, &outgoing);
		assert_eq!(groups, vec![vec![0, 1], vec![2, 3]]);
		assert!(witnesses.is_empty());
	}

	#[test]
	fn direct_action_profile_distinguishes_authored_eof_spelling_from_eof() {
		let symbol = SimpleSymbol::terminal("$");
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
				symbol.clone(),
				crate::graph::grammar::GrammarNodeKey::new(rule_id, crate::graph::grammar::NodeId(1)),
			)
			.unwrap();
		let Elr1Build::Ready(pilot) = build_elr_1(&grammar).unwrap() else {
			panic!("simple grammar must be conflict-free")
		};
		let compact = DirectCompactElr1::build(pilot.inner());
		let action_profile = DirectCompactElr1::build_action_profile(&pilot, &grammar);
		let start_state = pilot.inner().start_state;
		let target_state = pilot.inner().transition(start_state, &symbol).unwrap().to;
		let group_of = |state_id| {
			action_profile.groups.iter().position(|members| members.contains(&state_id)).unwrap()
		};
		let start_group = group_of(start_state);
		let target_group = group_of(target_state);
		assert_eq!(
			action_profile.action(&pilot, &grammar, start_group, Some(&symbol)),
			DirectAction::Shift(target_group),
		);
		assert_eq!(action_profile.action(&pilot, &grammar, start_group, None), DirectAction::Error);
		assert_eq!(
			action_profile.action(&pilot, &grammar, target_group, Some(&symbol)),
			DirectAction::Error
		);
		assert_eq!(
			action_profile.action(&pilot, &grammar, target_group, None),
			DirectAction::Reduce(crate::graph::grammar::GrammarNodeKey::new(
				rule_id,
				crate::graph::grammar::NodeId(1),
			)),
		);
		assert_eq!(compact.canonical_state_count(), pilot.inner().states.len());
		assert_eq!(compact.compact_state_count(), pilot.inner().states.len());
		assert_eq!(compact.action(&pilot, &grammar, 0, Some(&symbol)), DirectAction::Shift(1));
		assert_eq!(
			compact.action(&pilot, &grammar, 0, Some(&SimpleSymbol::non_terminal("S"))),
			DirectAction::Error
		);
		assert_eq!(
			compact.action(&pilot, &grammar, 1, None),
			DirectAction::Reduce(crate::graph::grammar::GrammarNodeKey::new(
				rule_id,
				crate::graph::grammar::NodeId(1)
			))
		);
	}
}
