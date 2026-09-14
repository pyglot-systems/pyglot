//! Dense static dispatch compiled from a canonical ELR(1) pilot.
//!
//! This artifact contains only logical pilot transitions. Runtime candidate
//! propagation, lookahead subsets, and vector-stack origins remain dynamic.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasherDefault, Hash, Hasher};

/// Fast non-cryptographic hashing for immutable, validated parser indexes.
///
/// These maps are derived from a grammar artifact and are never exposed as a
/// general-purpose user map.  SipHash's DoS resistance is therefore not useful
/// on this trusted, static key space, while its per-lookup setup is measurable
/// in the parser's token/edge hot path.  Equality remains authoritative if keys
/// collide, so this is only a performance/layout choice.
#[derive(Default)]
struct DispatchHasher(u64);

impl Hasher for DispatchHasher {
	fn finish(&self) -> u64 { self.0 }
	fn write(&mut self, bytes: &[u8]) {
		const FNV_PRIME: u64 = 1_099_511_628_211;
		if self.0 == 0 {
			self.0 = 14_695_981_039_346_656_037;
		}
		for byte in bytes {
			self.0 ^= u64::from(*byte);
			self.0 = self.0.wrapping_mul(FNV_PRIME);
		}
	}

	#[inline]
	fn write_u64(&mut self, value: u64) {
		// `FlowKey` and `ClosureKey` each emit one packed word. Avoid the default
		// Hasher implementation's temporary byte slice and second method call on
		// every candidate-flow/closure lookup, while retaining byte-for-byte FNV
		// compatibility with `write` for hash/equality consistency.
		const FNV_PRIME: u64 = 1_099_511_628_211;
		if self.0 == 0 {
			self.0 = 14_695_981_039_346_656_037;
		}
		for byte in value.to_le_bytes() {
			self.0 ^= u64::from(byte);
			self.0 = self.0.wrapping_mul(FNV_PRIME);
		}
	}
}

type DispatchMap<K, V> = HashMap<K, V, BuildHasherDefault<DispatchHasher>>;

/// Compact source-qualified edge coordinate used by the runtime flow index.
///
/// Hashing the three-tuple directly invokes the generic `Hash` implementation
/// once per component. Packing the two artifact coordinates and the two halves
/// of the grammar identity into two writes keeps equality fully authoritative
/// while reducing hashing overhead in the candidate-shift hot loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FlowKey {
	state: ArtifactIndex,
	symbol: ArtifactIndex,
	source: GrammarNodeKey,
}

impl Hash for FlowKey {
	fn hash<H: Hasher>(&self, hasher: &mut H) {
		// Fold the two coordinate words before entering the trusted static-map
		// hasher. Equality remains authoritative; this only avoids a second
		// Hasher dispatch and FNV pass on every candidate shift.
		let state_symbol = (u64::from(self.state) << 32) | u64::from(self.symbol);
		let source = (u64::from(self.source.rule.0) << 32) | u64::from(self.source.node.0);
		hasher.write_u64(state_symbol ^ source.rotate_left(29));
	}
}

/// Compact key for the closure recipe index. Closure lookup is performed for
/// every newly discovered runtime candidate, so avoid the generic tuple hash's
/// per-field dispatch while retaining exact source identity for equality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClosureKey {
	state: ArtifactIndex,
	source: GrammarNodeKey,
}

impl Hash for ClosureKey {
	fn hash<H: Hasher>(&self, hasher: &mut H) {
		// The map is validated and equality still checks both fields exactly;
		// folding is solely a hot-path hash-cost reduction for closure activation.
		let source = (u64::from(self.source.rule.0) << 32) | u64::from(self.source.node.0);
		hasher.write_u64(u64::from(self.state) ^ source.rotate_left(29));
	}
}

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};

use super::analysis::InitialTerminalSets;
use super::lookahead::LookaheadAtom;
use super::pilot::{Elr1State, Elr1Transition};

/// Fixed-width coordinates retained by generated ELR artifacts. These are not
/// grammar or runtime-stack identities; they are bounded indexes into artifact
/// vectors and are widened only at runtime slice boundaries.
pub(crate) type ArtifactIndex = u32;

/// Encoded logical action stored in the generated action table. Zero is empty,
/// `u32::MAX` is conflict/error, shifts occupy the state range, and reductions
/// occupy the following interned-descriptor range.
pub(crate) type ActionCode = u32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LogicalAction {
	Shift(usize),
	Reduce(GrammarNodeKey),
	Error,
}

#[derive(Clone, Debug)]
pub(crate) struct Elr1Dispatch {
	state_count: usize,
	/// Deterministic maps are retained for artifact identity; hash maps serve
	/// the hot token/goto lookup path without tree traversal.
	terminal_ids: BTreeMap<SimpleSymbol, usize>,
	nonterminal_ids: BTreeMap<SimpleSymbol, usize>,
	terminal_lookup: DispatchMap<SimpleSymbol, usize>,
	nonterminal_lookup: DispatchMap<SimpleSymbol, usize>,
	/// Dense artifact-local target coordinates. Zero means no transition;
	/// targets are stored as `target + 1` so each cell remains one 32-bit word.
	terminals: Vec<ArtifactIndex>,
	nonterminals: Vec<ArtifactIndex>,
	actions: Vec<ActionCode>,
	reductions: Vec<GrammarNodeKey>,
}

/// State-qualified physical graph edges used for candidate propagation.
/// Runtime lookahead and origin data are intentionally not stored here.
#[derive(Clone, Debug)]
pub(crate) struct CandidateFlow {
	symbol_ids: BTreeMap<SimpleSymbol, usize>,
	/// Hot-path symbol resolution avoids tree traversal while the ordered map
	/// remains the canonical artifact representation.
	symbol_lookup: DispatchMap<SimpleSymbol, usize>,
	/// Rows stay sorted for deterministic artifact identity; the hash index is
	/// used by the compiled runtime. `source` remains part of the key so
	/// convergence never erases physical candidate identity.
	rows: Vec<FlowRow>,
	targets: Vec<GrammarNodeKey>,
	lookup: DispatchMap<FlowKey, (ArtifactIndex, ArtifactIndex)>,
}

/// Static caller-to-callee edges used by compiled closure activation. The
/// runtime still derives rho from the active caller and `Ini`/nullability.
#[derive(Clone, Debug)]
pub(crate) struct ClosureFlow {
	rows: Vec<ClosureRow>,
	steps: Vec<ClosureStep>,
	/// Direct row index for the hot closure-activation path. The sorted rows
	/// remain the canonical representation and are still hashed/validated;
	/// this derived index removes a binary search for every active candidate.
	lookup: DispatchMap<ClosureKey, (ArtifactIndex, ArtifactIndex)>,
	/// Equal static `(Ini, nullable)` facts may share an ID; caller-local rho and
	/// restoration state must never be pooled into this table.
	facts: Vec<ClosureFact>,
}

/// One static closure recipe row. The row key identifies the logical pilot
/// state and physical source node; the contiguous step range contains only
/// topology/analysis facts. Runtime `rho`, origin, and fixed-point membership
/// are deliberately absent from this compiled storage.
#[derive(Clone, Debug)]
struct ClosureRow {
	state: ArtifactIndex,
	source: GrammarNodeKey,
	start: ArtifactIndex,
	len: ArtifactIndex,
}

#[derive(Clone, Debug)]
pub(crate) struct ClosureStep {
	pub callee: GrammarNodeKey,
	/// Interned static closure fact; the physical return node is construction-only
	/// once its `Ini` and nullability have been compiled into this recipe.
	pub fact_id: ArtifactIndex,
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
						let fact_id = intern_closure_fact(&mut facts, &mut fact_ids, ini, nullable);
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
		let lookup = rows
			.iter()
			.map(|row| (ClosureKey { state: row.state, source: row.source }, (row.start, row.len)))
			.collect();
		Self { rows, steps, lookup, facts }
	}

	#[inline(always)]
	pub(crate) fn fact(&self, id: ArtifactIndex) -> (&super::lookahead::CanonicalLookaheadSet, bool) {
		let fact = &self.facts[id as usize];
		(&fact.ini, fact.nullable)
	}

	#[inline(always)]
	pub(crate) fn steps(&self, state: usize, source: GrammarNodeKey) -> &[ClosureStep] {
		let state = artifact_index(state);
		self
			.lookup
			.get(&ClosureKey { state, source })
			.map_or(&[], |&(start, len)| &self.steps[start as usize..(start + len) as usize])
	}

	#[cfg(feature = "backend-bench")]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.rows.len() * std::mem::size_of::<ClosureRow>()
			+ self.steps.len() * std::mem::size_of::<ClosureStep>()
			+ self.facts.len() * std::mem::size_of::<ClosureFact>()
			+ self.lookup.len() * std::mem::size_of::<(ClosureKey, (ArtifactIndex, ArtifactIndex))>()
	}

	#[allow(dead_code)]
	pub(crate) fn row_count(&self) -> usize { self.rows.len() }

	#[allow(dead_code)]
	pub(crate) fn step_count(&self) -> usize { self.steps.len() }

	pub(crate) fn validate(&self, states: &[Elr1State]) -> Result<(), String> {
		let state_count = states.len();
		let state_sources: BTreeMap<ArtifactIndex, BTreeMap<GrammarNodeKey, ()>> = states
			.iter()
			.map(|state| {
				(artifact_index(state.id), state.candidates.keys().copied().map(|key| (key, ())).collect())
			})
			.collect();
		let known_nodes: BTreeMap<GrammarNodeKey, ()> = states
			.iter()
			.flat_map(|state| state.candidates.keys().copied())
			.map(|key| (key, ()))
			.collect();
		let mut previous = None;
		for row in &self.rows {
			if row.state as usize >= state_count {
				return Err("closure row references an unknown state".to_string());
			}
			if !state_sources[&row.state].contains_key(&row.source) {
				return Err("closure row source is not a state candidate".to_string());
			}
			if previous.is_some_and(|key| key >= (row.state, row.source)) {
				return Err("closure rows are not strictly sorted".to_string());
			}
			let end = (row.start as usize)
				.checked_add(row.len as usize)
				.ok_or_else(|| "closure row range overflows".to_string())?;
			if end > self.steps.len() {
				return Err("closure row range exceeds closure steps".to_string());
			}
			if self.lookup.get(&ClosureKey { state: row.state, source: row.source })
				!= Some(&(row.start, row.len))
			{
				return Err("closure lookup disagrees with packed rows".to_string());
			}
			previous = Some((row.state, row.source));
		}
		if self.lookup.len() != self.rows.len() {
			return Err("closure lookup has extraneous rows".to_string());
		}
		if self.steps.iter().any(|step| {
			step.fact_id as usize >= self.facts.len() || !known_nodes.contains_key(&step.callee)
		}) {
			return Err("closure step references an unknown fact or candidate".to_string());
		}
		Ok(())
	}

	pub(crate) fn hash_content<H: Hasher>(&self, hasher: &mut H) {
		self.rows.len().hash(hasher);
		for row in &self.rows {
			row.state.hash(hasher);
			row.source.hash(hasher);
			row.start.hash(hasher);
			row.len.hash(hasher);
		}
		self.steps.len().hash(hasher);
		for step in &self.steps {
			step.callee.hash(hasher);
			step.fact_id.hash(hasher);
		}
		self.facts.len().hash(hasher);
		for fact in &self.facts {
			fact.ini.hash(hasher);
			fact.nullable.hash(hasher);
		}
	}
}

#[derive(Clone, Debug)]
struct FlowRow {
	state: ArtifactIndex,
	symbol: ArtifactIndex,
	source: GrammarNodeKey,
	start: ArtifactIndex,
	len: ArtifactIndex,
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
		let lookup = rows
			.iter()
			.map(|row| {
				(FlowKey { state: row.state, symbol: row.symbol, source: row.source }, (row.start, row.len))
			})
			.collect();
		let symbol_lookup = symbol_ids.iter().map(|(symbol, &id)| (symbol.clone(), id)).collect();
		Self { symbol_ids, symbol_lookup, rows, targets, lookup }
	}

	#[inline(always)]
	pub(crate) fn symbol_id(&self, symbol: &SimpleSymbol) -> Option<usize> {
		self.symbol_lookup.get(symbol).copied()
	}

	#[inline(always)]
	pub(crate) fn steps_by_id(
		&self,
		state: usize,
		symbol: usize,
		source: GrammarNodeKey,
	) -> &[GrammarNodeKey] {
		let state = artifact_index(state);
		let symbol = artifact_index(symbol);
		let Some(&(start, len)) = self.lookup.get(&FlowKey { state, symbol, source }) else {
			return &[];
		};
		&self.targets[start as usize..(start + len) as usize]
	}

	#[allow(dead_code)]
	pub(crate) fn edge_count(&self) -> usize { self.targets.len() }

	#[allow(dead_code)]
	pub(crate) fn retained_bytes(&self) -> usize {
		(self.symbol_ids.len() + self.symbol_lookup.len())
			* std::mem::size_of::<(SimpleSymbol, usize)>()
			+ self.rows.len() * std::mem::size_of::<FlowRow>()
			+ self.targets.len() * std::mem::size_of::<GrammarNodeKey>()
			+ self.lookup.len()
				* std::mem::size_of::<(
					(ArtifactIndex, ArtifactIndex, GrammarNodeKey),
					(ArtifactIndex, ArtifactIndex),
				)>()
	}

	pub(crate) fn validate(&self, states: &[Elr1State]) -> Result<(), String> {
		let state_count = states.len();
		let state_sources: BTreeMap<ArtifactIndex, BTreeMap<GrammarNodeKey, ()>> = states
			.iter()
			.map(|state| {
				(artifact_index(state.id), state.candidates.keys().copied().map(|key| (key, ())).collect())
			})
			.collect();
		let known_nodes: BTreeMap<GrammarNodeKey, ()> = states
			.iter()
			.flat_map(|state| state.candidates.keys().copied())
			.map(|key| (key, ()))
			.collect();
		let symbol_count = self.symbol_ids.len();
		let mut previous = None;
		for (symbol, &id) in &self.symbol_ids {
			if id >= symbol_count {
				return Err(format!("candidate-flow symbol {symbol:?} has a non-contiguous id"));
			}
		}
		for row in &self.rows {
			if row.state as usize >= state_count || row.symbol as usize >= symbol_count {
				return Err("candidate-flow row references an unknown coordinate".to_string());
			}
			if !state_sources[&row.state].contains_key(&row.source) {
				return Err("candidate-flow row source is not a state candidate".to_string());
			}
			if previous.is_some_and(|key| key >= (row.state, row.symbol, row.source)) {
				return Err("candidate-flow rows are not strictly sorted".to_string());
			}
			let end = (row.start as usize)
				.checked_add(row.len as usize)
				.ok_or_else(|| "candidate-flow row range overflows".to_string())?;
			if end > self.targets.len() {
				return Err("candidate-flow row range exceeds targets".to_string());
			}
			if self.targets[row.start as usize..end]
				.iter()
				.any(|target| !known_nodes.contains_key(target))
			{
				return Err("candidate-flow target is not a pilot candidate".to_string());
			}
			if self.lookup.get(&FlowKey { state: row.state, symbol: row.symbol, source: row.source })
				!= Some(&(row.start, row.len))
			{
				return Err("candidate-flow lookup disagrees with packed rows".to_string());
			}
			previous = Some((row.state, row.symbol, row.source));
		}
		if self.lookup.len() != self.rows.len() {
			return Err("candidate-flow lookup has extraneous rows".to_string());
		}
		Ok(())
	}

	pub(crate) fn hash_content<H: Hasher>(&self, hasher: &mut H) {
		self.symbol_ids.len().hash(hasher);
		for (symbol, id) in &self.symbol_ids {
			symbol.hash(hasher);
			id.hash(hasher);
		}
		self.rows.len().hash(hasher);
		for row in &self.rows {
			row.state.hash(hasher);
			row.symbol.hash(hasher);
			row.source.hash(hasher);
			row.start.hash(hasher);
			row.len.hash(hasher);
		}
		self.targets.len().hash(hasher);
		self.targets.hash(hasher);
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

	#[inline(always)]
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
		let mut terminals = vec![0; state_count * terminal_ids.len()];
		let mut nonterminals = vec![0; state_count * nonterminal_ids.len()];
		for transition in transitions {
			let (ids, table) = if transition.symbol.is_terminal() {
				(&terminal_ids, &mut terminals)
			} else {
				(&nonterminal_ids, &mut nonterminals)
			};
			let id = ids[&transition.symbol];
			let width = ids.len();
			let slot = transition.from * width + id;
			assert_eq!(table[slot], 0, "duplicate ELR dispatch transition");
			table[slot] = artifact_index(transition.to)
				.checked_add(1)
				.expect("ELR dispatch target exhausts coordinate sentinel range");
		}
		let action_width = terminal_ids.len() + 1;
		let mut actions = vec![0; state_count * action_width];
		for transition in transitions {
			if transition.symbol.is_terminal() {
				let column = terminal_ids[&transition.symbol];
				let code = encode_shift(transition.to, state_count)
					.expect("ELR dispatch shift exceeds the valid action-code range");
				insert_action(&mut actions, transition.from * action_width + column, code);
			}
		}
		let terminal_lookup = terminal_ids.iter().map(|(symbol, &id)| (symbol.clone(), id)).collect();
		let nonterminal_lookup =
			nonterminal_ids.iter().map(|(symbol, &id)| (symbol.clone(), id)).collect();
		Self {
			state_count,
			terminal_ids,
			nonterminal_ids,
			terminal_lookup,
			nonterminal_lookup,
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
						encode_reduce(self.state_count, reduction_id)
							.expect("ELR reduction exceeds the valid action-code range"),
					);
				}
			}
		}
	}

	#[inline(always)]
	pub(crate) fn terminal_id(&self, symbol: &SimpleSymbol) -> Option<usize> {
		self.terminal_lookup.get(symbol).copied()
	}

	/// Returns the deterministic terminal vocabulary admitted by `state`.
	/// Keeping this projection in the compiled table makes diagnostics use the
	/// same action representation as execution instead of rescanning grammar
	/// nodes (and gives callers stable, sorted expectations).
	pub(crate) fn expected_terminals(&self, state: usize) -> Vec<String> {
		let width = self.terminal_ids.len() + 1;
		self
			.terminal_ids
			.iter()
			.filter_map(|(symbol, &column)| {
				let code = self.actions.get(state.checked_mul(width)?.checked_add(column)?)?;
				if *code != 0 && *code != ActionCode::MAX { Some(symbol.name().to_string()) } else { None }
			})
			.collect()
	}

	pub(crate) fn eof_column(&self) -> usize { self.terminal_ids.len() }

	#[inline(always)]
	pub(crate) fn action_by_id(&self, state: usize, column: usize) -> LogicalAction {
		let Some(&code) = self.actions.get(state * (self.terminal_ids.len() + 1) + column) else {
			return LogicalAction::Error;
		};
		if code == 0 || code == ActionCode::MAX {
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
	pub(crate) fn target_slots(&self) -> usize { self.terminals.len() + self.nonterminals.len() }

	#[allow(dead_code)]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.actions.len() * std::mem::size_of::<ActionCode>()
			+ (self.terminal_lookup.len() + self.nonterminal_lookup.len())
				* std::mem::size_of::<(SimpleSymbol, usize)>()
			+ self.reductions.len() * std::mem::size_of::<GrammarNodeKey>()
			+ self.terminals.len() * std::mem::size_of::<ArtifactIndex>()
			+ self.nonterminals.len() * std::mem::size_of::<ArtifactIndex>()
	}

	#[inline(always)]
	pub(crate) fn terminal_target_by_id(&self, state: usize, id: usize) -> Option<usize> {
		self
			.terminals
			.get(state * self.terminal_ids.len() + id)
			.copied()
			.and_then(|target| target.checked_sub(1))
			.map(|target| target as usize)
	}

	#[inline(always)]
	pub(crate) fn nonterminal_id(&self, symbol: &SimpleSymbol) -> Option<usize> {
		self.nonterminal_lookup.get(symbol).copied()
	}

	#[inline(always)]
	pub(crate) fn nonterminal_target_by_id(&self, state: usize, id: usize) -> Option<usize> {
		self
			.nonterminals
			.get(state * self.nonterminal_ids.len() + id)
			.copied()
			.and_then(|target| target.checked_sub(1))
			.map(|target| target as usize)
	}

	pub(crate) fn validate(&self, states: &[Elr1State]) -> Result<(), String> {
		let known_nodes: BTreeMap<GrammarNodeKey, ()> = states
			.iter()
			.flat_map(|state| state.candidates.keys().copied())
			.map(|key| (key, ()))
			.collect();
		let terminal_width = self.terminal_ids.len();
		let nonterminal_width = self.nonterminal_ids.len();
		if self.terminal_lookup.len() != terminal_width
			|| self.nonterminal_lookup.len() != nonterminal_width
			|| self.terminal_ids.iter().any(|(symbol, id)| self.terminal_lookup.get(symbol) != Some(id))
			|| self
				.nonterminal_ids
				.iter()
				.any(|(symbol, id)| self.nonterminal_lookup.get(symbol) != Some(id))
		{
			return Err("dispatch lookup maps disagree with deterministic symbol maps".to_string());
		}
		if self.terminals.len() != self.state_count.saturating_mul(terminal_width)
			|| self.nonterminals.len() != self.state_count.saturating_mul(nonterminal_width)
		{
			return Err("dispatch target tables have inconsistent dimensions".to_string());
		}
		if self.actions.len() != self.state_count.saturating_mul(terminal_width.saturating_add(1)) {
			return Err("dispatch action table has inconsistent dimensions".to_string());
		}
		if self
			.terminals
			.iter()
			.chain(&self.nonterminals)
			.any(|&target| target != 0 && (target - 1) as usize >= self.state_count)
		{
			return Err("dispatch target points outside the state artifact".to_string());
		}
		if self.reductions.iter().any(|node| !known_nodes.contains_key(node)) {
			return Err("dispatch reduction references an unknown candidate".to_string());
		}
		for &code in &self.actions {
			if code == 0 || code == ActionCode::MAX {
				continue;
			}
			if (code as usize) <= self.state_count {
				continue;
			}
			let reduction_id = code as usize - self.state_count - 1;
			if reduction_id >= self.reductions.len() {
				return Err("dispatch action references an unknown reduction".to_string());
			}
		}
		Ok(())
	}

	/// Cross-check dense target cells against canonical pilot edges. Structural
	/// validation alone cannot detect a physically plausible but semantically
	/// mismatched target table after artifact corruption.
	pub(crate) fn validate_transitions(&self, transitions: &[Elr1Transition]) -> Result<(), String> {
		for state in 0..self.state_count {
			for (symbol, &id) in &self.terminal_ids {
				let actual = self.terminal_target_by_id(state, id);
				let expected = transitions
					.iter()
					.find(|edge| edge.from == state && edge.symbol == *symbol)
					.map(|edge| edge.to);
				if actual != expected {
					return Err("dispatch terminal target disagrees with pilot transition".to_string());
				}
			}
			for (symbol, &id) in &self.nonterminal_ids {
				let actual = self.nonterminal_target_by_id(state, id);
				let expected = transitions
					.iter()
					.find(|edge| edge.from == state && edge.symbol == *symbol)
					.map(|edge| edge.to);
				if actual != expected {
					return Err("dispatch nonterminal target disagrees with pilot transition".to_string());
				}
			}
		}
		Ok(())
	}

	pub(crate) fn hash_content<H: Hasher>(&self, hasher: &mut H) {
		self.state_count.hash(hasher);
		self.terminal_ids.len().hash(hasher);
		for (symbol, id) in &self.terminal_ids {
			symbol.hash(hasher);
			id.hash(hasher);
		}
		self.nonterminal_ids.len().hash(hasher);
		for (symbol, id) in &self.nonterminal_ids {
			symbol.hash(hasher);
			id.hash(hasher);
		}
		self.terminals.hash(hasher);
		self.nonterminals.hash(hasher);
		self.actions.hash(hasher);
		self.reductions.hash(hasher);
	}
}

fn insert_action(actions: &mut [ActionCode], index: usize, action: ActionCode) {
	match actions[index] {
		0 => actions[index] = action,
		existing if existing != action => actions[index] = ActionCode::MAX,
		_ => {}
	}
}

fn encode_shift(target: usize, state_count: usize) -> Result<ActionCode, &'static str> {
	if target >= state_count {
		return Err("shift target is outside the state artifact");
	}
	let code = target.checked_add(1).ok_or("shift action overflows")?;
	let code = ActionCode::try_from(code).map_err(|_| "shift action exceeds 32-bit range")?;
	if code == ActionCode::MAX {
		return Err("shift action collides with the conflict sentinel");
	}
	Ok(code)
}

fn encode_reduce(state_count: usize, reduction_id: usize) -> Result<ActionCode, &'static str> {
	let code = state_count
		.checked_add(1)
		.and_then(|base| base.checked_add(reduction_id))
		.ok_or("reduce action overflows")?;
	let code = ActionCode::try_from(code).map_err(|_| "reduce action exceeds 32-bit range")?;
	if code == ActionCode::MAX {
		return Err("reduce action collides with the conflict sentinel");
	}
	Ok(code)
}

fn intern_closure_fact(
	facts: &mut Vec<ClosureFact>,
	fact_ids: &mut BTreeMap<(super::lookahead::CanonicalLookaheadSet, bool), ArtifactIndex>,
	ini: super::lookahead::CanonicalLookaheadSet,
	nullable: bool,
) -> ArtifactIndex {
	let fact_key = (ini, nullable);
	if let Some(&id) = fact_ids.get(&fact_key) {
		return id;
	}
	let id = artifact_index(facts.len());
	fact_ids.insert(fact_key.clone(), id);
	facts.push(ClosureFact { ini: fact_key.0, nullable: fact_key.1 });
	id
}

fn artifact_index(value: usize) -> ArtifactIndex {
	ArtifactIndex::try_from(value).expect("compiled parser artifact exceeds 32-bit index range")
}

#[cfg(test)]
mod tests {
	use super::super::lookahead::CanonicalLookaheadSet;
	use super::*;
	use crate::graph::grammar::{NodeId, RuleId};
	use std::collections::BTreeSet;

	fn key(rule: u32, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(RuleId(rule), NodeId(node)) }

	#[test]
	fn retained_artifact_fields_are_structurally_fixed_width() {
		fn require_artifact_index(_: ArtifactIndex) {}
		fn require_action_code(_: ActionCode) {}

		fn assert_flow_row(row: &FlowRow) {
			require_artifact_index(row.state);
			require_artifact_index(row.symbol);
			require_artifact_index(row.start);
			require_artifact_index(row.len);
		}
		fn assert_closure_row(row: &ClosureRow) {
			require_artifact_index(row.state);
			require_artifact_index(row.start);
			require_artifact_index(row.len);
		}
		fn assert_closure_step(step: &ClosureStep) { require_artifact_index(step.fact_id); }

		fn assert_storage_types(dispatch: &Elr1Dispatch, flow: &CandidateFlow, closure: &ClosureFlow) {
			for action in &dispatch.actions {
				require_action_code(*action);
			}
			for target in dispatch.terminals.iter().chain(&dispatch.nonterminals) {
				require_artifact_index(*target);
			}
			for row in &flow.rows {
				assert_flow_row(row);
			}
			for row in &closure.rows {
				assert_closure_row(row);
			}
			for step in &closure.steps {
				assert_closure_step(step);
			}
		}

		assert_eq!(std::mem::size_of::<ArtifactIndex>(), 4);
		assert_eq!(std::mem::size_of::<ActionCode>(), 4);
		println!(
			"artifact ABI sizes: index={}, action={}, option_index={}",
			std::mem::size_of::<ArtifactIndex>(),
			std::mem::size_of::<ActionCode>(),
			std::mem::size_of::<Option<ArtifactIndex>>()
		);
		let empty_dispatch = Elr1Dispatch {
			state_count: 0,
			terminal_ids: BTreeMap::new(),
			nonterminal_ids: BTreeMap::new(),
			terminal_lookup: DispatchMap::default(),
			nonterminal_lookup: DispatchMap::default(),
			terminals: Vec::new(),
			nonterminals: Vec::new(),
			actions: Vec::new(),
			reductions: Vec::new(),
		};
		let empty_flow = CandidateFlow {
			symbol_ids: BTreeMap::new(),
			symbol_lookup: DispatchMap::default(),
			rows: Vec::new(),
			targets: Vec::new(),
			lookup: DispatchMap::default(),
		};
		let empty_closure = ClosureFlow {
			rows: Vec::new(),
			steps: Vec::new(),
			lookup: DispatchMap::default(),
			facts: Vec::new(),
		};
		assert_storage_types(&empty_dispatch, &empty_flow, &empty_closure);
	}

	#[test]
	fn action_codes_encode_shift_reduce_error_and_collision() {
		let mut actions = vec![0; 2];
		insert_action(&mut actions, 0, 1);
		insert_action(&mut actions, 0, 1);
		assert_eq!(actions[0], 1, "equal actions must remain stable");
		insert_action(&mut actions, 0, 2);
		assert_eq!(actions[0], ActionCode::MAX, "different actions must encode conflict");

		let reduction = key(2, 3);
		let dispatch = Elr1Dispatch {
			state_count: 2,
			terminal_ids: BTreeMap::from([(SimpleSymbol::terminal("a"), 0)]),
			nonterminal_ids: BTreeMap::new(),
			terminal_lookup: DispatchMap::default(),
			nonterminal_lookup: DispatchMap::default(),
			terminals: Vec::new(),
			nonterminals: Vec::new(),
			actions: vec![1, 3, ActionCode::MAX],
			reductions: vec![reduction],
		};
		assert_eq!(dispatch.action_by_id(0, 0), LogicalAction::Shift(0));
		assert_eq!(dispatch.action_by_id(0, 1), LogicalAction::Reduce(reduction));
		assert_eq!(dispatch.action_by_id(0, 2), LogicalAction::Error);
	}

	#[test]
	fn action_encoding_rejects_the_reserved_sentinel_boundary() {
		let max = u32::MAX as usize;
		assert_eq!(encode_shift(max - 2, max - 1).unwrap(), ActionCode::MAX - 1);
		assert_eq!(encode_reduce(1, max - 3).unwrap(), ActionCode::MAX - 1);
		assert_eq!(
			encode_shift(max - 1, max).unwrap_err(),
			"shift action collides with the conflict sentinel"
		);
		assert_eq!(
			encode_reduce(1, max - 2).unwrap_err(),
			"reduce action collides with the conflict sentinel"
		);
		assert!(encode_shift(max, max).is_err());
		assert!(encode_reduce(max, max).is_err());
	}

	#[test]
	fn content_hashes_cover_dispatch_flow_and_closure_payloads() {
		fn hash_dispatch(dispatch: &Elr1Dispatch) -> u64 {
			let mut hasher = std::collections::hash_map::DefaultHasher::new();
			dispatch.hash_content(&mut hasher);
			hasher.finish()
		}
		fn hash_flow(flow: &CandidateFlow) -> u64 {
			let mut hasher = std::collections::hash_map::DefaultHasher::new();
			flow.hash_content(&mut hasher);
			hasher.finish()
		}
		fn hash_closure(flow: &ClosureFlow) -> u64 {
			let mut hasher = std::collections::hash_map::DefaultHasher::new();
			flow.hash_content(&mut hasher);
			hasher.finish()
		}

		let mut dispatch = Elr1Dispatch {
			state_count: 1,
			terminal_ids: BTreeMap::new(),
			nonterminal_ids: BTreeMap::new(),
			terminal_lookup: DispatchMap::default(),
			nonterminal_lookup: DispatchMap::default(),
			terminals: Vec::new(),
			nonterminals: Vec::new(),
			actions: vec![1],
			reductions: Vec::new(),
		};
		let dispatch_hash = hash_dispatch(&dispatch);
		dispatch.actions[0] = ActionCode::MAX;
		assert_ne!(hash_dispatch(&dispatch), dispatch_hash);

		let source = key(1, 1);
		let mut flow = CandidateFlow {
			symbol_ids: BTreeMap::from([(SimpleSymbol::terminal("a"), 0)]),
			symbol_lookup: DispatchMap::default(),
			rows: vec![FlowRow { state: 0, symbol: 0, source, start: 0, len: 1 }],
			targets: vec![key(2, 1)],
			lookup: DispatchMap::from_iter([(FlowKey { state: 0, symbol: 0, source }, (0, 1))]),
		};
		let flow_hash = hash_flow(&flow);
		flow.rows[0].len = 0;
		assert_ne!(hash_flow(&flow), flow_hash);

		let ini = CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput);
		let mut closure = ClosureFlow {
			rows: vec![ClosureRow { state: 0, source, start: 0, len: 1 }],
			steps: vec![ClosureStep { callee: key(2, 1), fact_id: 0 }],
			lookup: DispatchMap::from_iter([(ClosureKey { state: 0, source }, (0, 1))]),
			facts: vec![ClosureFact { ini, nullable: false }],
		};
		let closure_hash = hash_closure(&closure);
		closure.facts[0].nullable = true;
		assert_ne!(hash_closure(&closure), closure_hash);
	}

	#[test]
	fn validators_reject_corrupt_ranges_sorting_and_references() {
		let source = key(1, 1);
		let target = key(2, 1);
		let states = vec![Elr1State {
			id: 0,
			candidates: BTreeMap::from([(
				source,
				CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput),
			)]),
			base_nodes: BTreeSet::new(),
		}];

		let mut dispatch = Elr1Dispatch {
			state_count: 1,
			terminal_ids: BTreeMap::new(),
			nonterminal_ids: BTreeMap::new(),
			terminal_lookup: DispatchMap::default(),
			nonterminal_lookup: DispatchMap::default(),
			terminals: Vec::new(),
			nonterminals: Vec::new(),
			actions: vec![2],
			reductions: vec![source],
		};
		assert!(dispatch.validate(&states).is_ok());
		dispatch.actions[0] = 3;
		assert!(dispatch.validate(&states).is_err(), "unknown reduction must be rejected");

		let mut candidate = CandidateFlow {
			symbol_ids: BTreeMap::from([(SimpleSymbol::terminal("a"), 0)]),
			symbol_lookup: DispatchMap::default(),
			rows: vec![FlowRow { state: 0, symbol: 0, source, start: 0, len: 1 }],
			targets: vec![target],
			lookup: DispatchMap::from_iter([(FlowKey { state: 0, symbol: 0, source }, (0, 1))]),
		};
		assert!(candidate.validate(&states).is_err(), "unknown target must be rejected");
		candidate.targets[0] = source;
		assert!(candidate.validate(&states).is_ok());
		candidate.lookup.insert(FlowKey { state: 0, symbol: 0, source }, (1, 1));
		assert!(candidate.validate(&states).is_err(), "lookup mismatch must be rejected");
		candidate.lookup.insert(FlowKey { state: 0, symbol: 0, source }, (0, 1));
		candidate.rows[0].start = 1;
		assert!(candidate.validate(&states).is_err(), "out-of-range row must be rejected");

		let mut closure = ClosureFlow {
			rows: vec![ClosureRow { state: 0, source, start: 0, len: 1 }],
			steps: vec![ClosureStep { callee: source, fact_id: 0 }],
			lookup: DispatchMap::from_iter([(ClosureKey { state: 0, source }, (0, 1))]),
			facts: vec![ClosureFact { ini: CanonicalLookaheadSet::new(), nullable: false }],
		};
		assert!(closure.validate(&states).is_ok());
		closure.steps[0].fact_id = 1;
		assert!(closure.validate(&states).is_err(), "unknown fact must be rejected");
	}

	#[test]
	fn artifact_index_checks_bounds_without_large_allocations() {
		assert_eq!(artifact_index(0), 0);
		assert_eq!(artifact_index(u32::MAX as usize), ArtifactIndex::MAX);
		if usize::BITS > 32 {
			assert!(std::panic::catch_unwind(|| artifact_index(u32::MAX as usize + 1)).is_err());
		}
	}

	#[test]
	fn packed_flow_rows_lookup_first_middle_last_and_absent_keys() {
		let sources = [key(1, 1), key(1, 2), key(1, 3)];
		let flow = CandidateFlow {
			symbol_ids: BTreeMap::new(),
			symbol_lookup: DispatchMap::default(),
			rows: vec![
				FlowRow { state: 0, symbol: 0, source: sources[0], start: 0, len: 1 },
				FlowRow { state: 0, symbol: 0, source: sources[1], start: 1, len: 1 },
				FlowRow { state: 0, symbol: 0, source: sources[2], start: 2, len: 1 },
			],
			targets: vec![key(2, 1), key(2, 2), key(2, 3)],
			lookup: DispatchMap::from_iter([
				(FlowKey { state: 0, symbol: 0, source: sources[0] }, (0, 1)),
				(FlowKey { state: 0, symbol: 0, source: sources[1] }, (1, 1)),
				(FlowKey { state: 0, symbol: 0, source: sources[2] }, (2, 1)),
			]),
		};
		assert_eq!(flow.steps_by_id(0, 0, sources[0]), &[key(2, 1)]);
		assert_eq!(flow.steps_by_id(0, 0, sources[1]), &[key(2, 2)]);
		assert_eq!(flow.steps_by_id(0, 0, sources[2]), &[key(2, 3)]);
		assert!(flow.steps_by_id(0, 1, sources[1]).is_empty());
	}

	#[test]
	fn packed_closure_rows_lookup_and_fact_ids_remain_distinct() {
		let first = key(1, 1);
		let second = key(1, 2);
		let fact = CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput);
		let flow = ClosureFlow {
			rows: vec![
				ClosureRow { state: 0, source: first, start: 0, len: 1 },
				ClosureRow { state: 0, source: second, start: 1, len: 1 },
			],
			lookup: DispatchMap::from_iter([
				(ClosureKey { state: 0, source: first }, (0, 1)),
				(ClosureKey { state: 0, source: second }, (1, 1)),
			]),
			steps: vec![
				ClosureStep { callee: key(2, 1), fact_id: 0 },
				ClosureStep { callee: key(2, 2), fact_id: 1 },
			],
			facts: vec![
				ClosureFact { ini: fact.clone(), nullable: false },
				ClosureFact { ini: fact, nullable: true },
			],
		};
		assert_eq!(flow.steps(0, first)[0].fact_id, 0);
		assert_eq!(flow.steps(0, second)[0].fact_id, 1);
		assert!(!flow.fact(0).1);
		assert!(flow.fact(1).1);
		assert!(flow.steps(1, first).is_empty());
	}

	#[test]
	fn closure_fact_interning_pools_only_equal_static_facts() {
		let mut facts = Vec::new();
		let mut ids = BTreeMap::new();
		let ini = CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput);
		let first = intern_closure_fact(&mut facts, &mut ids, ini.clone(), false);
		let equal = intern_closure_fact(&mut facts, &mut ids, ini.clone(), false);
		let nullable_variant = intern_closure_fact(&mut facts, &mut ids, ini, true);
		assert_eq!(first, equal);
		assert_ne!(first, nullable_variant);
		assert_eq!(facts.len(), 2);
	}
}
