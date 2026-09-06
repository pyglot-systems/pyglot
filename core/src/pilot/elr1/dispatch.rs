//! Dense static dispatch compiled from a canonical ELR(1) pilot.
//!
//! This artifact contains only logical pilot transitions. Runtime candidate
//! propagation, lookahead subsets, and vector-stack origins remain dynamic.

use std::collections::BTreeMap;

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};

use super::analysis::InitialTerminalSets;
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
	actions: Vec<Option<LogicalAction>>,
}

/// State-qualified physical graph edges used for candidate propagation.
/// Runtime lookahead and origin data are intentionally not stored here.
#[derive(Clone, Debug)]
pub(crate) struct CandidateFlow {
	symbol_ids: BTreeMap<SimpleSymbol, usize>,
	rows: Vec<FlowRow>,
	edges: Vec<(GrammarNodeKey, GrammarNodeKey)>,
}

/// Static caller-to-callee edges used by compiled closure activation. The
/// runtime still derives rho from the active caller and `Ini`/nullability.
#[derive(Clone, Debug)]
pub(crate) struct ClosureFlow {
	rows: BTreeMap<(usize, GrammarNodeKey), Vec<ClosureStep>>,
}

#[derive(Clone, Debug)]
pub(crate) struct ClosureStep {
	pub callee: GrammarNodeKey,
	pub return_node: GrammarNodeKey,
	pub ini: super::lookahead::CanonicalLookaheadSet,
	pub nullable: bool,
}

impl ClosureFlow {
	pub(crate) fn build(
		grammar: &BasicGrammar,
		states: &[Elr1State],
		analysis: &InitialTerminalSets,
	) -> Self {
		let mut rows = BTreeMap::new();
		for state in states {
			for &source in state.candidates.keys() {
				let node = grammar.node(source).expect("pilot candidate node must resolve");
				for edge in node.out_edges() {
					if edge.symbol().is_terminal() {
						continue;
					}
					let Some(callee) = grammar.start_node_key_of(edge.symbol()) else { continue };
					if state.candidates.contains_key(&callee) {
						rows.entry((state.id, source)).or_insert_with(Vec::new).push(ClosureStep {
							callee,
							return_node: edge.target(),
							ini: super::lookahead::CanonicalLookaheadSet::from_atoms(
								analysis.ini(&edge.target()).iter().cloned().map(LookaheadAtom::Terminal),
							),
							nullable: analysis.nullable(edge.target()),
						});
					}
				}
			}
		}
		for values in rows.values_mut() {
			values.sort_by_key(|step| (step.callee, step.return_node));
			values.dedup_by_key(|step| (step.callee, step.return_node));
		}
		Self { rows }
	}

	pub(crate) fn steps(&self, state: usize, source: GrammarNodeKey) -> &[ClosureStep] {
		self.rows.get(&(state, source)).map(Vec::as_slice).unwrap_or(&[])
	}

	#[cfg(feature = "backend-bench")]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.rows.len() * std::mem::size_of::<((usize, GrammarNodeKey), Vec<ClosureStep>)>()
			+ self.rows.values().map(|values| values.len()).sum::<usize>()
				* std::mem::size_of::<ClosureStep>()
	}
}

#[derive(Clone, Debug)]
struct FlowRow {
	state: usize,
	symbol: usize,
	start: usize,
	len: usize,
}

impl CandidateFlow {
	pub(crate) fn build(grammar: &BasicGrammar, states: &[Elr1State]) -> Self {
		let mut grouped: BTreeMap<(usize, SimpleSymbol), Vec<(GrammarNodeKey, GrammarNodeKey)>> =
			BTreeMap::new();
		for state in states {
			for &source in state.candidates.keys() {
				let node = grammar.node(source).expect("pilot candidate node must resolve");
				for edge in node.out_edges() {
					grouped
						.entry((state.id, edge.symbol().clone()))
						.or_default()
						.push((source, edge.target()));
				}
			}
		}
		let mut symbols: Vec<SimpleSymbol> = grouped.keys().map(|(_, symbol)| symbol.clone()).collect();
		symbols.sort();
		symbols.dedup();
		let symbol_ids: BTreeMap<SimpleSymbol, usize> =
			symbols.into_iter().enumerate().map(|(id, symbol)| (symbol, id)).collect();
		let mut rows = Vec::with_capacity(grouped.len());
		let mut edges = Vec::new();
		for ((state, symbol), mut values) in grouped.into_iter() {
			values.sort();
			values.dedup();
			let start = edges.len();
			let len = values.len();
			edges.extend(values);
			rows.push(FlowRow { state, symbol: symbol_ids[&symbol], start, len });
		}
		Self { symbol_ids, rows, edges }
	}

	pub(crate) fn steps(
		&self,
		state: usize,
		symbol: &SimpleSymbol,
	) -> &[(GrammarNodeKey, GrammarNodeKey)] {
		let Some(&symbol) = self.symbol_ids.get(symbol) else { return &[] };
		self
			.rows
			.binary_search_by_key(&(state, symbol), |row| (row.state, row.symbol))
			.map(|index| {
				let row = &self.rows[index];
				&self.edges[row.start..row.start + row.len]
			})
			.unwrap_or(&[])
	}

	#[allow(dead_code)]
	pub(crate) fn edge_count(&self) -> usize { self.edges.len() }

	#[allow(dead_code)]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.symbol_ids.len() * std::mem::size_of::<(SimpleSymbol, usize)>()
			+ self.rows.len() * std::mem::size_of::<FlowRow>()
			+ self.edges.len() * std::mem::size_of::<(GrammarNodeKey, GrammarNodeKey)>()
	}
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
		let action_width = terminal_ids.len() + 1;
		let mut actions = vec![None; state_count * action_width];
		for transition in transitions {
			if transition.symbol.is_terminal() {
				let column = terminal_ids[&transition.symbol];
				insert_action(
					&mut actions,
					transition.from * action_width + column,
					LogicalAction::Shift(transition.to),
				);
			}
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
					let width = self.terminal_ids.len() + 1;
					let column = symbol.map_or(self.terminal_ids.len(), |symbol| self.terminal_ids[&symbol]);
					insert_action(
						&mut self.actions,
						state.id * width + column,
						LogicalAction::Reduce(node_key),
					);
				}
			}
		}
	}

	pub(crate) fn action(&self, state: usize, symbol: Option<&SimpleSymbol>) -> LogicalAction {
		let column = match symbol {
			Some(symbol) => match self.terminal_ids.get(symbol).copied() {
				Some(column) => column,
				None => return LogicalAction::Error,
			},
			None => self.terminal_ids.len(),
		};
		self
			.actions
			.get(state * (self.terminal_ids.len() + 1) + column)
			.and_then(Clone::clone)
			.unwrap_or(LogicalAction::Error)
	}

	#[allow(dead_code)]
	pub(crate) fn action_count(&self) -> usize {
		self.actions.iter().filter(|action| action.is_some()).count()
	}

	#[allow(dead_code)]
	pub(crate) fn action_slots(&self) -> usize { self.actions.len() }

	#[allow(dead_code)]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.actions.len() * std::mem::size_of::<Option<LogicalAction>>()
			+ self.terminals.len() * std::mem::size_of::<Option<usize>>()
			+ self.nonterminals.len() * std::mem::size_of::<Option<usize>>()
	}

	pub(crate) fn terminal_target(&self, state: usize, symbol: &SimpleSymbol) -> Option<usize> {
		let id = self.terminal_ids.get(symbol).copied()?;
		self.terminals.get(state * self.terminal_ids.len() + id).copied().flatten()
	}

	pub(crate) fn nonterminal_target(&self, state: usize, symbol: &SimpleSymbol) -> Option<usize> {
		let id = self.nonterminal_ids.get(symbol).copied()?;
		self.nonterminals.get(state * self.nonterminal_ids.len() + id).copied().flatten()
	}
}

fn insert_action(actions: &mut [Option<LogicalAction>], index: usize, action: LogicalAction) {
	match &actions[index] {
		Some(existing) if *existing != action => actions[index] = Some(LogicalAction::Error),
		None => actions[index] = Some(action),
		_ => {}
	}
}
