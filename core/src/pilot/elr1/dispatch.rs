//! Dense static dispatch compiled from a canonical ELR(1) pilot.
//!
//! This artifact contains only logical pilot transitions. Runtime candidate
//! propagation, lookahead subsets, and vector-stack origins remain dynamic.

use std::collections::BTreeMap;

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};

use super::lookahead::LookaheadAtom;
use super::pilot::{Elr1State, Elr1Transition};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LogicalAction {
	Shift(usize),
	Reduce(GrammarNodeKey),
	Error,
}

#[derive(Clone, Debug)]
pub(crate) struct Elr1Dispatch {
	terminal_ids: BTreeMap<SimpleSymbol, usize>,
	nonterminal_ids: BTreeMap<SimpleSymbol, usize>,
	terminals: Vec<Option<usize>>,
	nonterminals: Vec<Option<usize>>,
	actions: BTreeMap<(usize, Option<SimpleSymbol>), LogicalAction>,
}

/// State-qualified physical graph edges used for candidate propagation.
/// Runtime lookahead and origin data are intentionally not stored here.
#[derive(Clone, Debug)]
pub(crate) struct CandidateFlow {
	steps: BTreeMap<(usize, SimpleSymbol), Vec<(GrammarNodeKey, GrammarNodeKey)>>,
}

impl CandidateFlow {
	pub(crate) fn build(grammar: &BasicGrammar, states: &[Elr1State]) -> Self {
		let mut steps = BTreeMap::new();
		for state in states {
			for &source in state.candidates.keys() {
				let node = grammar.node(source).expect("pilot candidate node must resolve");
				for edge in node.out_edges() {
					steps
						.entry((state.id, edge.symbol().clone()))
						.or_insert_with(Vec::new)
						.push((source, edge.target()));
				}
			}
		}
		for values in steps.values_mut() {
			values.sort();
			values.dedup();
		}
		Self { steps }
	}

	pub(crate) fn steps(
		&self,
		state: usize,
		symbol: &SimpleSymbol,
	) -> &[(GrammarNodeKey, GrammarNodeKey)] {
		self.steps.get(&(state, symbol.clone())).map(Vec::as_slice).unwrap_or(&[])
	}

	pub(crate) fn edge_count(&self) -> usize { self.steps.values().map(Vec::len).sum() }
}

impl Elr1Dispatch {
	pub(crate) fn build(state_count: usize, transitions: &[Elr1Transition]) -> Self {
		let mut terminal_ids = BTreeMap::new();
		let mut nonterminal_ids = BTreeMap::new();
		let mut terminal_symbols: Vec<SimpleSymbol> =
			transitions.iter().filter(|t| t.symbol.is_terminal()).map(|t| t.symbol.clone()).collect();
		terminal_symbols.sort();
		terminal_symbols.dedup();
		for (id, symbol) in terminal_symbols.into_iter().enumerate() {
			terminal_ids.insert(symbol, id);
		}
		let mut nonterminal_symbols: Vec<SimpleSymbol> =
			transitions.iter().filter(|t| !t.symbol.is_terminal()).map(|t| t.symbol.clone()).collect();
		nonterminal_symbols.sort();
		nonterminal_symbols.dedup();
		for (id, symbol) in nonterminal_symbols.into_iter().enumerate() {
			nonterminal_ids.insert(symbol, id);
		}
		let mut terminals = vec![None; state_count * terminal_ids.len()];
		let mut nonterminals = vec![None; state_count * nonterminal_ids.len()];
		for transition in transitions {
			let (ids, table) = if transition.symbol.is_terminal() {
				(&terminal_ids, &mut terminals)
			} else {
				(&nonterminal_ids, &mut nonterminals)
			};
			let id = ids[&transition.symbol];
			let width = ids.len();
			let slot = transition.from * width + id;
			assert!(table[slot].is_none(), "duplicate ELR dispatch transition");
			table[slot] = Some(transition.to);
		}
		let mut actions = BTreeMap::new();
		for transition in transitions {
			let key = (transition.from, Some(transition.symbol.clone()));
			insert_action(&mut actions, key, LogicalAction::Shift(transition.to));
		}
		Self { terminal_ids, nonterminal_ids, terminals, nonterminals, actions }
	}

	pub(crate) fn add_reductions(&mut self, states: &[Elr1State], grammar: &BasicGrammar) {
		for state in states {
			for (&node_key, lookaheads) in &state.candidates {
				if !grammar
					.node(node_key)
					.expect("pilot candidate node must resolve")
					.payload()
					.is_reducible()
				{
					continue;
				}
				for lookahead in lookaheads.iter() {
					let symbol = match lookahead {
						LookaheadAtom::Terminal(terminal) => Some(terminal.as_simple().clone()),
						LookaheadAtom::EndOfInput => None,
					};
					insert_action(&mut self.actions, (state.id, symbol), LogicalAction::Reduce(node_key));
				}
			}
		}
	}

	pub(crate) fn action(&self, state: usize, symbol: Option<&SimpleSymbol>) -> LogicalAction {
		self.actions.get(&(state, symbol.cloned())).cloned().unwrap_or(LogicalAction::Error)
	}

	pub(crate) fn action_count(&self) -> usize { self.actions.len() }

	pub(crate) fn terminal_target(&self, state: usize, symbol: &SimpleSymbol) -> Option<usize> {
		let id = self.terminal_ids.get(symbol).copied()?;
		self.terminals.get(state * self.terminal_ids.len() + id).copied().flatten()
	}

	pub(crate) fn nonterminal_target(&self, state: usize, symbol: &SimpleSymbol) -> Option<usize> {
		let id = self.nonterminal_ids.get(symbol).copied()?;
		self.nonterminals.get(state * self.nonterminal_ids.len() + id).copied().flatten()
	}
}

fn insert_action(
	actions: &mut BTreeMap<(usize, Option<SimpleSymbol>), LogicalAction>,
	key: (usize, Option<SimpleSymbol>),
	action: LogicalAction,
) {
	actions
		.entry(key)
		.and_modify(|existing| {
			if *existing != action {
				*existing = LogicalAction::Error;
			}
		})
		.or_insert(action);
}
