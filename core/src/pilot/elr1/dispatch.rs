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
	state_count: usize,
	terminal_ids: BTreeMap<SimpleSymbol, usize>,
	nonterminal_ids: BTreeMap<SimpleSymbol, usize>,
	terminals: Vec<Option<u32>>,
	nonterminals: Vec<Option<u32>>,
	actions: Vec<u32>,
	reductions: Vec<GrammarNodeKey>,
}

/// State-qualified physical graph edges used for candidate propagation.
/// Runtime lookahead and origin data are intentionally not stored here.
#[derive(Clone, Debug)]
pub(crate) struct CandidateFlow {
	symbol_ids: BTreeMap<SimpleSymbol, usize>,
	rows: Vec<FlowRow>,
	targets: Vec<GrammarNodeKey>,
}

/// Static caller-to-callee edges used by compiled closure activation. The
/// runtime still derives rho from the active caller and `Ini`/nullability.
#[derive(Clone, Debug)]
pub(crate) struct ClosureFlow {
	rows: Vec<ClosureRow>,
	steps: Vec<ClosureStep>,
	facts: Vec<ClosureFact>,
}

/// One static closure recipe row. The row key identifies the logical pilot
/// state and physical source node; the contiguous step range contains only
/// topology/analysis facts. Runtime `rho`, origin, and fixed-point membership
/// are deliberately absent from this compiled storage.
#[derive(Clone, Debug)]
struct ClosureRow {
	state: u32,
	source: GrammarNodeKey,
	start: u32,
	len: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct ClosureStep {
	pub callee: GrammarNodeKey,
	/// Interned static closure fact; the physical return node is construction-only
	/// once its `Ini` and nullability have been compiled into this recipe.
	pub fact_id: u32,
}

#[derive(Clone, Debug)]
struct ClosureFact {
	ini: super::lookahead::CanonicalLookaheadSet,
	nullable: bool,
}

impl ClosureFlow {
	pub(crate) fn build(
		grammar: &BasicGrammar,
		states: &[Elr1State],
		analysis: &InitialTerminalSets,
	) -> Self {
		let mut grouped = BTreeMap::new();
		let mut facts = Vec::new();
		let mut fact_ids = BTreeMap::new();
		for state in states {
			// Compile the grammar's caller-local call edges into recipe rows. This
			// removes repeated adjacency, callee-entry, and `Ini` lookup from the
			// hot path, but does not precompute the caller's runtime lookahead.
			for &source in state.candidates.keys() {
				let node = grammar.node(source).expect("pilot candidate node must resolve");
				for edge in node.out_edges() {
					if edge.symbol().is_terminal() {
						continue;
					}
					let Some(callee) = grammar.start_node_key_of(edge.symbol()) else { continue };
					if state.candidates.contains_key(&callee) {
						let ini = super::lookahead::CanonicalLookaheadSet::from_atoms(
							analysis.ini(&edge.target()).iter().cloned().map(LookaheadAtom::Terminal),
						);
						let nullable = analysis.nullable(edge.target());
						let fact_key = (ini, nullable);
						let fact_id = if let Some(&id) = fact_ids.get(&fact_key) {
							id
						} else {
							let id = artifact_index(facts.len());
							fact_ids.insert(fact_key.clone(), id);
							facts.push(ClosureFact { ini: fact_key.0.clone(), nullable: fact_key.1 });
							id
						};
						grouped
							.entry((state.id, source))
							.or_insert_with(Vec::new)
							.push(ClosureStep { callee, fact_id });
					}
				}
			}
		}
		for values in grouped.values_mut() {
			values.sort_by_key(|step| (step.callee, step.fact_id));
			values.dedup_by_key(|step| (step.callee, step.fact_id));
		}
		// Flatten deterministic rows so the artifact has one compact backing
		// array and a small state/source descriptor per caller recipe.
		let mut rows = Vec::with_capacity(grouped.len());
		let mut steps = Vec::new();
		for ((state, source), values) in grouped {
			let start = artifact_index(steps.len());
			let len = artifact_index(values.len());
			steps.extend(values);
			rows.push(ClosureRow { state: artifact_index(state), source, start, len });
		}
		Self { rows, steps, facts }
	}

	pub(crate) fn fact(&self, id: u32) -> (&super::lookahead::CanonicalLookaheadSet, bool) {
		let fact = &self.facts[id as usize];
		(&fact.ini, fact.nullable)
	}

	pub(crate) fn steps(&self, state: usize, source: GrammarNodeKey) -> &[ClosureStep] {
		let state = artifact_index(state);
		self
			.rows
			.binary_search_by_key(&(state, source), |row| (row.state, row.source))
			.map(|index| {
				let row = &self.rows[index];
				&self.steps[row.start as usize..(row.start + row.len) as usize]
			})
			.unwrap_or(&[])
	}

	#[cfg(feature = "backend-bench")]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.rows.len() * std::mem::size_of::<ClosureRow>()
			+ self.steps.len() * std::mem::size_of::<ClosureStep>()
			+ self.facts.len() * std::mem::size_of::<ClosureFact>()
	}

	#[allow(dead_code)]
	pub(crate) fn row_count(&self) -> usize { self.rows.len() }

	#[allow(dead_code)]
	pub(crate) fn step_count(&self) -> usize { self.steps.len() }
}

#[derive(Clone, Debug)]
struct FlowRow {
	state: u32,
	symbol: u32,
	source: GrammarNodeKey,
	start: u32,
	len: u32,
}

impl CandidateFlow {
	pub(crate) fn build(grammar: &BasicGrammar, states: &[Elr1State]) -> Self {
		let mut grouped: BTreeMap<(usize, SimpleSymbol, GrammarNodeKey), Vec<GrammarNodeKey>> =
			BTreeMap::new();
		for state in states {
			for &source in state.candidates.keys() {
				let node = grammar.node(source).expect("pilot candidate node must resolve");
				for edge in node.out_edges() {
					grouped.entry((state.id, edge.symbol().clone(), source)).or_default().push(edge.target());
				}
			}
		}
		let mut symbols: Vec<SimpleSymbol> =
			grouped.keys().map(|(_, symbol, _)| symbol.clone()).collect();
		symbols.sort();
		symbols.dedup();
		let symbol_ids: BTreeMap<SimpleSymbol, usize> =
			symbols.into_iter().enumerate().map(|(id, symbol)| (symbol, id)).collect();
		let mut rows = Vec::with_capacity(grouped.len());
		let mut targets = Vec::new();
		for ((state, symbol, source), mut values) in grouped.into_iter() {
			values.sort();
			values.dedup();
			let start = targets.len();
			let len = values.len();
			targets.extend(values);
			rows.push(FlowRow {
				state: artifact_index(state),
				symbol: artifact_index(symbol_ids[&symbol]),
				source,
				start: artifact_index(start),
				len: artifact_index(len),
			});
		}
		Self { symbol_ids, rows, targets }
	}

	pub(crate) fn symbol_id(&self, symbol: &SimpleSymbol) -> Option<usize> {
		self.symbol_ids.get(symbol).copied()
	}

	pub(crate) fn steps_by_id(
		&self,
		state: usize,
		symbol: usize,
		source: GrammarNodeKey,
	) -> &[GrammarNodeKey] {
		let state = artifact_index(state);
		let symbol = artifact_index(symbol);
		self
			.rows
			.binary_search_by_key(&(state, symbol, source), |row| (row.state, row.symbol, row.source))
			.map(|index| {
				let row = &self.rows[index];
				&self.targets[row.start as usize..(row.start + row.len) as usize]
			})
			.unwrap_or(&[])
	}

	#[allow(dead_code)]
	pub(crate) fn edge_count(&self) -> usize { self.targets.len() }

	#[allow(dead_code)]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.symbol_ids.len() * std::mem::size_of::<(SimpleSymbol, usize)>()
			+ self.rows.len() * std::mem::size_of::<FlowRow>()
			+ self.targets.len() * std::mem::size_of::<GrammarNodeKey>()
	}

	#[cfg(feature = "backend-bench")]
	pub(crate) fn lookup_checksum(&self, dense: &DenseCandidateFlow, use_dense: bool) -> usize {
		self
			.rows
			.iter()
			.map(|row| {
				let targets = if use_dense {
					dense.steps_by_id(row.state as usize, row.symbol as usize, row.source)
				} else {
					&self.targets[row.start as usize..(row.start + row.len) as usize]
				};
				targets.iter().map(|target| target.node.0 as usize + target.rule.0 as usize).sum::<usize>()
			})
			.sum()
	}
}

/// Benchmark-only direct-index alternative for source-qualified candidate flow.
/// It deliberately remains outside the parser pilot: the dense slot product is
/// useful as a physical-layout comparator, but its memory cost must be measured
/// before it can compete with packed rows.
#[cfg(feature = "backend-bench")]
#[derive(Clone, Debug)]
pub(crate) struct DenseCandidateFlow {
	rows: Vec<Option<(usize, usize)>>,
	targets: Vec<GrammarNodeKey>,
	symbol_count: usize,
	source_ids: BTreeMap<GrammarNodeKey, usize>,
}

#[cfg(feature = "backend-bench")]
impl DenseCandidateFlow {
	pub(crate) fn build(flow: &CandidateFlow) -> Self {
		let mut sources: Vec<GrammarNodeKey> = flow.rows.iter().map(|row| row.source).collect();
		sources.sort();
		sources.dedup();
		let source_ids: BTreeMap<GrammarNodeKey, usize> =
			sources.into_iter().enumerate().map(|(id, source)| (source, id)).collect();
		let state_count =
			flow.rows.iter().map(|row| row.state as usize).max().map_or(0, |state| state + 1);
		let symbol_count = flow.symbol_ids.len();
		let source_count = source_ids.len();
		let mut rows = vec![None; state_count * symbol_count * source_count];
		for row in &flow.rows {
			let source = flow_source_id(&source_ids, row.source);
			let index = (row.state as usize * symbol_count + row.symbol as usize) * source_count + source;
			assert!(rows[index].is_none(), "duplicate dense candidate-flow row");
			rows[index] = Some((row.start as usize, row.len as usize));
		}
		Self { rows, targets: flow.targets.clone(), symbol_count, source_ids }
	}

	pub(crate) fn steps_by_id(
		&self,
		state: usize,
		symbol: usize,
		source: GrammarNodeKey,
	) -> &[GrammarNodeKey] {
		let source_count = self.source_ids.len();
		let Some(&source) = self.source_ids.get(&source) else { return &[] };
		let Some(Some((start, len))) =
			self.rows.get((state * self.symbol_count + symbol) * source_count + source)
		else {
			return &[];
		};
		&self.targets[*start..*start + *len]
	}

	pub(crate) fn retained_bytes(&self) -> usize {
		self.rows.len() * std::mem::size_of::<Option<(usize, usize)>>()
			+ self.targets.len() * std::mem::size_of::<GrammarNodeKey>()
			+ self.source_ids.len() * std::mem::size_of::<(GrammarNodeKey, usize)>()
	}
}

#[cfg(feature = "backend-bench")]
fn flow_source_id(source_ids: &BTreeMap<GrammarNodeKey, usize>, source: GrammarNodeKey) -> usize {
	source_ids[&source]
}

impl Elr1Dispatch {
	pub(crate) fn build(state_count: usize, transitions: &[Elr1Transition]) -> Self {
		assert!(state_count < u32::MAX as usize, "ELR dispatch state count exceeds action-code range");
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
			table[slot] = Some(artifact_index(transition.to));
		}
		let action_width = terminal_ids.len() + 1;
		let mut actions = vec![0; state_count * action_width];
		for transition in transitions {
			if transition.symbol.is_terminal() {
				let column = terminal_ids[&transition.symbol];
				let code = u32::try_from(transition.to)
					.expect("ELR dispatch target exceeds action-code range")
					.checked_add(1)
					.expect("ELR dispatch target exhausts action-code range");
				insert_action(&mut actions, transition.from * action_width + column, code);
			}
		}
		Self {
			state_count,
			terminal_ids,
			nonterminal_ids,
			terminals,
			nonterminals,
			actions,
			reductions: Vec::new(),
		}
	}

	pub(crate) fn add_reductions(&mut self, states: &[Elr1State], grammar: &BasicGrammar) {
		let mut reduction_ids = BTreeMap::new();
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
					let reduction_id = if let Some(&id) = reduction_ids.get(&node_key) {
						id
					} else {
						let id = self.reductions.len();
						reduction_ids.insert(node_key, id);
						self.reductions.push(node_key);
						id
					};
					insert_action(
						&mut self.actions,
						state.id * width + column,
						u32::try_from(self.state_count + 1 + reduction_id)
							.expect("ELR reduction action exceeds action-code range"),
					);
				}
			}
		}
	}

	pub(crate) fn terminal_id(&self, symbol: &SimpleSymbol) -> Option<usize> {
		self.terminal_ids.get(symbol).copied()
	}

	pub(crate) fn eof_column(&self) -> usize { self.terminal_ids.len() }

	pub(crate) fn action_by_id(&self, state: usize, column: usize) -> LogicalAction {
		let Some(&code) = self.actions.get(state * (self.terminal_ids.len() + 1) + column) else {
			return LogicalAction::Error;
		};
		if code == 0 || code == u32::MAX {
			LogicalAction::Error
		} else if (code as usize) <= self.state_count {
			LogicalAction::Shift(code as usize - 1)
		} else {
			self
				.reductions
				.get(code as usize - self.state_count - 1)
				.copied()
				.map_or(LogicalAction::Error, LogicalAction::Reduce)
		}
	}

	#[allow(dead_code)]
	pub(crate) fn action_count(&self) -> usize {
		self.actions.iter().filter(|action| **action != 0).count()
	}

	#[allow(dead_code)]
	pub(crate) fn action_slots(&self) -> usize { self.actions.len() }

	#[allow(dead_code)]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.actions.len() * std::mem::size_of::<u32>()
			+ self.reductions.len() * std::mem::size_of::<GrammarNodeKey>()
			+ self.terminals.len() * std::mem::size_of::<Option<u32>>()
			+ self.nonterminals.len() * std::mem::size_of::<Option<u32>>()
	}

	pub(crate) fn terminal_target_by_id(&self, state: usize, id: usize) -> Option<usize> {
		self
			.terminals
			.get(state * self.terminal_ids.len() + id)
			.copied()
			.flatten()
			.map(|target| target as usize)
	}

	pub(crate) fn nonterminal_id(&self, symbol: &SimpleSymbol) -> Option<usize> {
		self.nonterminal_ids.get(symbol).copied()
	}

	pub(crate) fn nonterminal_target_by_id(&self, state: usize, id: usize) -> Option<usize> {
		self
			.nonterminals
			.get(state * self.nonterminal_ids.len() + id)
			.copied()
			.flatten()
			.map(|target| target as usize)
	}
}

fn insert_action(actions: &mut [u32], index: usize, action: u32) {
	match actions[index] {
		0 => actions[index] = action,
		existing if existing != action => actions[index] = u32::MAX,
		_ => {}
	}
}

fn artifact_index(value: usize) -> u32 {
	u32::try_from(value).expect("compiled parser artifact exceeds 32-bit index range")
}
