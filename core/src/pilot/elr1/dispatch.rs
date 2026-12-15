//! Dense static dispatch compiled from a canonical ELR(1) pilot.
//!
//! This artifact contains only logical pilot transitions. Runtime candidate
//! propagation, lookahead subsets, and vector-stack origins remain dynamic.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{BuildHasherDefault, Hash, Hasher};

/// Fast non-cryptographic hashing for immutable, validated parser indexes.
///
/// These maps are derived from a grammar artifact and are never exposed as a
/// general-purpose user map.  SipHash's DoS resistance is therefore not useful
/// on this trusted, static key space, while its per-lookup setup is measurable
/// in the parser's token/edge hot path.  Equality remains authoritative if keys
/// collide, so this is only a performance/layout choice.
#[derive(Default)]
pub(crate) struct DispatchHasher(u64);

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

pub(crate) type DispatchMap<K, V> = HashMap<K, V, BuildHasherDefault<DispatchHasher>>;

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

/// Diagnostic vocabulary read-out in numeric id order. The retained
/// `BTreeMap<SimpleSymbol, usize>` iterates in symbol *name* order; the
/// artifact contract (column coordinates, ledger read-outs) is numeric-id
/// order, so the projection must re-sort by id instead of assuming the two
/// orders coincide.
#[cfg(feature = "elr-diagnostics")]
fn id_ordered<'a>(
	entries: impl Iterator<Item = (&'a SimpleSymbol, &'a usize)>,
) -> Vec<SimpleSymbol> {
	let mut ordered: Vec<(usize, SimpleSymbol)> =
		entries.map(|(symbol, id)| (*id, symbol.clone())).collect();
	ordered.sort_by_key(|(id, _)| *id);
	ordered.into_iter().map(|(_, symbol)| symbol).collect()
}

#[inline]
fn packed_source_key(source: GrammarNodeKey) -> u64 {
	(u64::from(source.rule.0) << 32) | u64::from(source.node.0)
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
use crate::pilot::token::TerminalSymbol;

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
	/// A reduction carries the static initial-node classification. This avoids
	/// re-deriving it through the rule metadata map for every compiled reduction;
	/// the candidate's physical origin still remains dynamic and is validated
	/// independently by the runtime.
	Reduce(GrammarNodeKey, bool, usize),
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
	/// Parallel static metadata for reduction descriptors. A final node is an
	/// initial node exactly when it is its rule's entry; this never depends on
	/// the runtime stack origin.
	reduction_initial: Vec<bool>,
	/// LHS coordinates are interned with each reduction descriptor so runtime
	/// reductions do not rehash the rule metadata map after decoding an action.
	reduction_lhs: Vec<SimpleSymbol>,
	reduction_dispatch_ids: Vec<Option<usize>>,
	reduction_flow_ids: Vec<Option<usize>>,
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
	/// retained for validation and compatibility. `source` remains part of the
	/// key so convergence never erases physical candidate identity.
	rows: Vec<FlowRow>,
	targets: Vec<GrammarNodeKey>,
	lookup: DispatchMap<FlowKey, (ArtifactIndex, ArtifactIndex)>,
	/// Interned source identities and packed direct rows remove the composite
	/// `(state, symbol, source)` hash from every compiled shift candidate.
	source_lookup: DispatchMap<GrammarNodeKey, ArtifactIndex>,
	/// Packed grammar-node keys avoid hashing two opaque coordinates on every
	/// dense hot-path lookup; the canonical map remains for artifact validation.
	source_packed_lookup: DispatchMap<u64, ArtifactIndex>,
	source_count: usize,
	/// Precomputed row stride avoids reloading the canonical symbol map in the
	/// candidate-shift hot path; it is fixed when the immutable artifact builds.
	symbol_count: usize,
	direct_rows: Vec<u64>,
}

/// Static caller-to-callee edges used by compiled closure activation. The
/// runtime still derives rho from the active caller and `Ini`/nullability.
#[derive(Clone, Debug)]
pub(crate) struct ClosureFlow {
	rows: Vec<ClosureRow>,
	steps: Vec<ClosureStep>,
	/// Direct row index for the hot closure-activation path. The sorted rows
	/// remain the canonical representation and are still hashed/validated.
	lookup: DispatchMap<ClosureKey, (ArtifactIndex, ArtifactIndex)>,
	/// Closure sources are global grammar-node identities. Interning them once
	/// lets activation use a compact state/source slot instead of hashing a
	/// two-field key for every candidate visit.
	source_lookup: DispatchMap<GrammarNodeKey, ArtifactIndex>,
	/// Packed grammar-node keys avoid hashing two opaque coordinates on every
	/// dense hot-path lookup; the canonical map remains for artifact validation.
	#[allow(dead_code)]
	source_packed_lookup: DispatchMap<u64, ArtifactIndex>,
	/// Packed `(start, len)` rows. `u64::MAX` is the absent-row sentinel;
	/// keeping both coordinates in one word halves the direct-index footprint and
	/// lets activation load/decode one cache line word instead of an `Option`
	/// tuple whose layout is wider than the fixed-width artifact coordinates.
	direct_rows: Vec<u64>,
	/// Number of interned source identities. Keep this scalar alongside the map:
	/// activation needs the cardinality for every candidate, and asking the map
	/// for its length in that hot loop needlessly reloads the hash-table object.
	source_count: usize,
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
	pub(crate) fn runtime_projection(
		&self,
		node_id: impl Fn(GrammarNodeKey) -> u32,
	) -> Vec<crate::recognizer::RuntimeClosureRecipe> {
		let mut output: Vec<_> = self
			.rows
			.iter()
			.map(|row| {
				let start = row.start as usize;
				let end = start + row.len as usize;
				let steps = self.steps[start..end]
					.iter()
					.map(|step| {
						let fact = &self.facts[step.fact_id as usize];
						crate::recognizer::RuntimeClosureStep {
							callee_entry: node_id(step.callee),
							initial_terminals: fact
								.ini
								.iter()
								.map(|atom| match atom {
									super::lookahead::LookaheadAtom::Terminal(terminal) => terminal.name().to_owned(),
									super::lookahead::LookaheadAtom::EndOfInput => {
										unreachable!("Ini contains authored terminals only")
									}
								})
								.collect(),
							nullable: fact.nullable,
						}
					})
					.collect();
				crate::recognizer::RuntimeClosureRecipe {
					state: row.state,
					source_node: node_id(row.source),
					steps,
				}
			})
			.collect();
		output.sort_unstable_by_key(|row| (row.state, row.source_node));
		output
	}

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
		let mut sources: Vec<GrammarNodeKey> = rows.iter().map(|row| row.source).collect();
		sources.sort();
		sources.dedup();
		let source_total = sources.len();
		// The dense index is an artifact allocation, not a best-effort cache: a
		// wrapped dimension would alias unrelated `(state, source)` cells and turn
		// a malformed/oversized grammar into silently incorrect execution.
		let direct_len =
			states.len().checked_mul(source_total).expect("ELR closure direct-index dimensions overflow");
		// Avoid reserving one sentinel word for every impossible coordinate in
		// sparse grammars. An empty vector is the artifact-local sparse marker;
		// in that mode the source-coordinate map is unnecessary because lookup
		// uses the collision-safe composite key directly. Do not retain a second
		// index merely because the dense representation exists for other shapes.
		let dense = direct_len <= rows.len().saturating_mul(8);
		let source_lookup = if dense {
			sources
				.iter()
				.enumerate()
				.map(|(id, &source)| (source, artifact_index(id)))
				.collect::<DispatchMap<_, _>>()
		} else {
			DispatchMap::default()
		};
		let source_packed_lookup = if dense {
			sources
				.iter()
				.enumerate()
				.map(|(id, &source)| (packed_source_key(source), artifact_index(id)))
				.collect::<DispatchMap<_, _>>()
		} else {
			DispatchMap::default()
		};
		let source_count = source_lookup.len();
		let mut direct_rows = if dense { vec![u64::MAX; direct_len] } else { Vec::new() };
		if dense {
			for row in &rows {
				let source = source_lookup[&row.source] as usize;
				let slot = row.state as usize * source_count + source;
				direct_rows[slot] = pack_range(row.start, row.len);
			}
		}
		Self {
			rows,
			steps,
			lookup,
			source_count,
			source_lookup,
			source_packed_lookup,
			direct_rows,
			facts,
		}
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn fact(&self, id: ArtifactIndex) -> (&super::lookahead::CanonicalLookaheadSet, bool) {
		let fact = &self.facts[id as usize];
		(&fact.ini, fact.nullable)
	}

	/// Read a closure fact decoded from a validated immutable recipe.
	///
	/// Every step fact ID is checked against `facts` during artifact validation;
	/// the compiled activation loop can therefore avoid repeating the bounds
	/// check for each closure edge. The checked accessor remains available to
	/// validation-facing and diagnostic callers.
	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) unsafe fn fact_unchecked(
		&self,
		id: ArtifactIndex,
	) -> (&super::lookahead::CanonicalLookaheadSet, bool) {
		let fact = self.facts.get_unchecked(id as usize);
		(&fact.ini, fact.nullable)
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn is_dense(&self) -> bool { !self.direct_rows.is_empty() }

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn source_count(&self) -> usize { self.source_count }

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn source_slot(&self, source: GrammarNodeKey) -> Option<ArtifactIndex> {
		self.source_packed_lookup.get(&packed_source_key(source)).copied()
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn steps_by_source_slot(&self, state: usize, source: ArtifactIndex) -> &[ClosureStep] {
		if self.direct_rows.is_empty() {
			return &[];
		}
		let Some(slot) =
			state.checked_mul(self.source_count).and_then(|base| base.checked_add(source as usize))
		else {
			return &[];
		};
		let Some(&packed) = self.direct_rows.get(slot) else { return &[] };
		let Some((start, len)) = unpack_range(packed) else { return &[] };
		let Some(end) = (start as usize).checked_add(len as usize) else { return &[] };
		self.steps.get(start as usize..end).unwrap_or(&[])
	}

	/// Read a dense closure row after state/source coordinates were validated.
	///
	/// The immutable artifact validator proves the direct-row dimensions and
	/// packed ranges, while callers obtain `source` from the validated source
	/// index. Keeping this unchecked twin avoids repeated arithmetic and slice
	/// checks for every runtime closure candidate.
	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) unsafe fn steps_by_source_slot_unchecked(
		&self,
		state: usize,
		source: ArtifactIndex,
	) -> &[ClosureStep] {
		debug_assert!(!self.direct_rows.is_empty());
		self.steps_by_source_slot_base_unchecked(state * self.source_count, source)
	}

	/// Dense closure lookup with the state/source stride precomputed by the
	/// caller. Closure activation visits many physical candidates in one state;
	/// keeping the multiplication outside that loop removes a fixed arithmetic
	/// cost without changing the checked API used by validation.
	#[inline(always)]
	pub(crate) unsafe fn steps_by_source_slot_base_unchecked(
		&self,
		state_source_base: usize,
		source: ArtifactIndex,
	) -> &[ClosureStep] {
		debug_assert!(!self.direct_rows.is_empty());
		let packed = *self.direct_rows.get_unchecked(state_source_base + source as usize);
		let Some((start, len)) = unpack_range(packed) else { return &[] };
		let start = start as usize;
		let end = start + len as usize;
		self.steps.get_unchecked(start..end)
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn steps(&self, state: usize, source: GrammarNodeKey) -> &[ClosureStep] {
		if self.direct_rows.is_empty() {
			let Some(&(start, len)) =
				self.lookup.get(&ClosureKey { state: artifact_index(state), source })
			else {
				return &[];
			};
			let Some(end) = (start as usize).checked_add(len as usize) else { return &[] };
			return self.steps.get(start as usize..end).unwrap_or(&[]);
		}
		let source = match self.source_packed_lookup.get(&packed_source_key(source)) {
			Some(&source) => source as usize,
			None => return &[],
		};
		// Keep this as a single checked linearization. Closure activation calls
		// this once for every newly visited runtime candidate, so nested checked
		// arithmetic here is measurable even though the dimensions are static.
		let Some(slot) = state.checked_mul(self.source_count).and_then(|base| base.checked_add(source))
		else {
			return &[];
		};
		let Some(&packed) = self.direct_rows.get(slot) else { return &[] };
		let Some((start, len)) = unpack_range(packed) else { return &[] };
		let Some(end) = (start as usize).checked_add(len as usize) else { return &[] };
		self.steps.get(start as usize..end).unwrap_or(&[])
	}

	#[cfg(feature = "backend-bench")]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.rows.len() * std::mem::size_of::<ClosureRow>()
			+ self.steps.len() * std::mem::size_of::<ClosureStep>()
			+ self.facts.len() * std::mem::size_of::<ClosureFact>()
			+ self.lookup.len() * std::mem::size_of::<(ClosureKey, (ArtifactIndex, ArtifactIndex))>()
			+ self.source_lookup.len() * std::mem::size_of::<(GrammarNodeKey, ArtifactIndex)>()
			+ self.source_packed_lookup.len() * std::mem::size_of::<(u64, ArtifactIndex)>()
			+ self.direct_rows.len() * std::mem::size_of::<u64>()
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
		// Length and forward row checks do not prove that the hot lookup retains
		// the same key domain: corruption can replace one key while preserving
		// cardinality. Validate the reverse direction before runtime indexing.
		if self.lookup.iter().any(|(key, range)| {
			!self.rows.iter().any(|row| {
				row.state == key.state && row.source == key.source && (row.start, row.len) == *range
			})
		}) {
			return Err("closure lookup has an unknown or mismatched row".to_string());
		}
		if self.source_count != self.source_lookup.len() {
			return Err("closure source count disagrees with source lookup".to_string());
		}
		// `steps` indexes the source coordinate directly after one map lookup.
		// Validate the map's values as a permutation of the dense coordinate
		// domain: a malformed artifact must fail validation rather than panic in
		// `steps` on an out-of-range coordinate or silently alias two sources.
		let mut source_ids = BTreeSet::new();
		for (&source, &id) in &self.source_lookup {
			if id as usize >= self.source_count || !source_ids.insert(id) {
				return Err("closure source lookup has invalid or duplicate ids".to_string());
			}
			if !self.rows.iter().any(|row| row.source == source) {
				return Err("closure source lookup has an extraneous source".to_string());
			}
		}
		if source_ids.len() != self.source_count {
			return Err("closure source lookup ids are not contiguous".to_string());
		}
		let expected_direct_len = state_count
			.checked_mul(self.source_count)
			.ok_or_else(|| "closure direct index dimensions overflow".to_string())?;
		if !self.direct_rows.is_empty() && expected_direct_len != self.direct_rows.len() {
			return Err("closure direct index has an invalid shape".to_string());
		}
		// Validate every packed cell, not only cells named by `rows`: the runtime
		// indexes this dense array directly, so a stale unreferenced range could
		// otherwise make a corrupted artifact slice outside `steps`.
		for &packed in &self.direct_rows {
			let Some((start, len)) = unpack_range(packed) else { continue };
			let end = (start as usize)
				.checked_add(len as usize)
				.ok_or_else(|| "closure direct range overflows".to_string())?;
			if end > self.steps.len() {
				return Err("closure direct range exceeds closure steps".to_string());
			}
		}
		for row in &self.rows {
			if self.direct_rows.is_empty() {
				break;
			}
			let Some(&source) = self.source_lookup.get(&row.source) else {
				return Err("closure direct index omits a row source".to_string());
			};
			let slot = row.state as usize * self.source_lookup.len() + source as usize;
			if self.direct_rows.get(slot).copied().and_then(unpack_range) != Some((row.start, row.len)) {
				return Err("closure direct index disagrees with packed rows".to_string());
			}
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

	/// Diagnostic read-out of every closure recipe row.
	///
	/// Each entry is `(state, source, steps)` where `steps` is
	/// `(callee, nullable, ini)` in the artifact's own row order. Runtime `rho`,
	/// origin, and fixed-point membership are intentionally absent, exactly as in
	/// the stored rows: this is the static closure table, not a runtime
	/// configuration. Gated so a default build never grows this surface.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_rows(
		&self,
	) -> Vec<(usize, GrammarNodeKey, Vec<(GrammarNodeKey, bool, Vec<LookaheadAtom>)>)> {
		self
			.rows
			.iter()
			.map(|row| {
				let steps = self.steps[row.start as usize..(row.start + row.len) as usize]
					.iter()
					.map(|step| {
						let fact = &self.facts[step.fact_id as usize];
						(step.callee, fact.nullable, fact.ini.iter().cloned().collect())
					})
					.collect();
				(row.state as usize, row.source, steps)
			})
			.collect()
	}

	/// Storage shape of the closure table for a retained-representation ledger:
	/// `(is_dense, row_count, step_count, interned_fact_count, direct_row_slots,
	/// interned_source_count)`. `is_dense` selects which index the artifact
	/// actually retains, so a ledger must not price both alternatives.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_storage(&self) -> (bool, usize, usize, usize, usize, usize) {
		(
			!self.direct_rows.is_empty(),
			self.rows.len(),
			self.steps.len(),
			self.facts.len(),
			self.direct_rows.len(),
			self.source_count,
		)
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
	pub(crate) fn runtime_projection(
		&self,
		node_id: impl Fn(GrammarNodeKey) -> u32,
		symbol: impl Fn(&SimpleSymbol) -> crate::recognizer::RuntimeSymbol,
	) -> Vec<crate::recognizer::RuntimeCandidateFlow> {
		let mut output = Vec::new();
		for row in &self.rows {
			let start = row.start as usize;
			let end = start + row.len as usize;
			let simple_symbol = self
				.symbol_ids
				.iter()
				.find_map(|(candidate, &id)| (id == row.symbol as usize).then_some(candidate))
				.expect("flow row symbol id is interned");
			for &target in &self.targets[start..end] {
				output.push(crate::recognizer::RuntimeCandidateFlow {
					state: row.state,
					symbol: symbol(simple_symbol),
					source_node: node_id(row.source),
					target_node: node_id(target),
				});
			}
		}
		output.sort_unstable_by(|a, b| {
			(a.state, &a.symbol, a.source_node, a.target_node).cmp(&(
				b.state,
				&b.symbol,
				b.source_node,
				b.target_node,
			))
		});
		output
	}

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
		let mut sources: Vec<GrammarNodeKey> = rows.iter().map(|row| row.source).collect();
		sources.sort();
		sources.dedup();
		let source_total = sources.len();
		let symbol_count = symbol_ids.len();
		// Keep the coordinate product checked: wrapping here would make two
		// distinct source-qualified edges share one direct-index slot.
		let direct_len = states
			.len()
			.checked_mul(symbol_count)
			.and_then(|size| size.checked_mul(source_total))
			.expect("ELR candidate-flow direct-index dimensions overflow");
		// Sparse grammars can have a large state/symbol/source product with few
		// physical edges. Keep the hash index as a compact fallback when a dense
		// sentinel table would be mostly empty; an empty vector marks that mode.
		// The source-coordinate map is only needed by the dense path, so omit it
		// from sparse artifacts rather than retaining an unused second index.
		let dense = direct_len <= rows.len().saturating_mul(8);
		let source_lookup = if dense {
			sources
				.iter()
				.enumerate()
				.map(|(id, &source)| (source, artifact_index(id)))
				.collect::<DispatchMap<_, _>>()
		} else {
			DispatchMap::default()
		};
		let source_packed_lookup = if dense {
			sources
				.iter()
				.enumerate()
				.map(|(id, &source)| (packed_source_key(source), artifact_index(id)))
				.collect::<DispatchMap<_, _>>()
		} else {
			DispatchMap::default()
		};
		let source_count = source_lookup.len();
		let mut direct_rows = if dense { vec![u64::MAX; direct_len] } else { Vec::new() };
		if dense {
			for row in &rows {
				let source = source_lookup[&row.source] as usize;
				let slot =
					(row.state as usize * symbol_count + row.symbol as usize) * source_count + source;
				direct_rows[slot] = pack_range(row.start, row.len);
			}
		}
		Self {
			symbol_ids,
			symbol_lookup,
			rows,
			targets,
			lookup,
			source_lookup,
			source_packed_lookup,
			source_count,
			symbol_count,
			direct_rows,
		}
	}

	#[inline(always)]
	pub(crate) fn symbol_id(&self, symbol: &SimpleSymbol) -> Option<usize> {
		self.symbol_lookup.get(symbol).copied()
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn is_dense(&self) -> bool { !self.direct_rows.is_empty() }

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn source_count(&self) -> usize { self.source_count }

	#[inline(always)]
	pub(crate) fn source_slot(&self, source: GrammarNodeKey) -> Option<ArtifactIndex> {
		if self.direct_rows.is_empty() {
			return None;
		}
		self.source_packed_lookup.get(&packed_source_key(source)).copied()
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn steps_by_id(
		&self,
		state: usize,
		symbol: usize,
		source: GrammarNodeKey,
	) -> &[GrammarNodeKey] {
		self.steps_by_id_with_source_slot(state, symbol, source, self.source_slot(source))
	}

	#[inline(always)]
	pub(crate) fn steps_by_id_with_source_slot(
		&self,
		state: usize,
		symbol: usize,
		source: GrammarNodeKey,
		source_slot: Option<ArtifactIndex>,
	) -> &[GrammarNodeKey] {
		if self.direct_rows.is_empty() {
			let Some(&(start, len)) = self.lookup.get(&FlowKey {
				state: artifact_index(state),
				symbol: artifact_index(symbol),
				source,
			}) else {
				return &[];
			};
			let Some(end) = (start as usize).checked_add(len as usize) else { return &[] };
			return self.targets.get(start as usize..end).unwrap_or(&[]);
		}
		let Some(state_symbol) =
			state.checked_mul(self.symbol_count).and_then(|base| base.checked_add(symbol))
		else {
			return &[];
		};
		self.steps_by_id_with_source_slot_base(state_symbol, source_slot)
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn state_symbol_base(&self, state: usize, symbol: usize) -> Option<usize> {
		state.checked_mul(self.symbol_count).and_then(|base| base.checked_add(symbol))
	}

	/// Dense candidate-flow lookup after the invariant `(state, symbol)` stride
	/// has been computed. A shift visits many physical candidates with one pair
	/// of coordinates; keeping this second half separate avoids repeating the
	/// state/symbol multiplication for every candidate while retaining checked
	/// bounds at the artifact-owned slice boundary.
	#[inline(always)]
	pub(crate) fn steps_by_id_with_source_slot_base(
		&self,
		state_symbol: usize,
		source_slot: Option<ArtifactIndex>,
	) -> &[GrammarNodeKey] {
		if self.direct_rows.is_empty() {
			return &[];
		}
		let Some(source) = source_slot else {
			return &[];
		};
		let Some(slot) = state_symbol
			.checked_mul(self.source_count)
			.and_then(|base| base.checked_add(source as usize))
		else {
			return &[];
		};
		let Some(&packed) = self.direct_rows.get(slot) else { return &[] };
		let Some((start, len)) = unpack_range(packed) else { return &[] };
		let Some(end) = (start as usize).checked_add(len as usize) else { return &[] };
		self.targets.get(start as usize..end).unwrap_or(&[])
	}

	/// Hot-path variant for validated artifact coordinates.
	///
	/// `direct_rows` and `targets` are immutable after [`CandidateFlow::build`]
	/// and are checked in `validate`; callers only pass state/symbol/source
	/// coordinates obtained from those same tables. Keep the checked method above
	/// for diagnostics and corruption-facing code, while avoiding repeated slice
	/// bounds checks for every physical candidate in a compiled shift.
	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn steps_by_id_with_source_slot_base_fast(
		&self,
		state_symbol: usize,
		source_slot: ArtifactIndex,
	) -> &[GrammarNodeKey] {
		debug_assert!(!self.direct_rows.is_empty());
		self
			.steps_by_id_with_source_slot_base_source_fast(state_symbol * self.source_count, source_slot)
	}

	/// Dense candidate-flow lookup with both static row strides precomputed.
	/// A shift reuses `(state, symbol)` for every active physical candidate, so
	/// moving the source-domain multiplication out of that loop matters on
	/// convergent states with many origins.
	#[inline(always)]
	pub(crate) fn steps_by_id_with_source_slot_base_source_fast(
		&self,
		state_source_base: usize,
		source_slot: ArtifactIndex,
	) -> &[GrammarNodeKey] {
		debug_assert!(!self.direct_rows.is_empty());
		// SAFETY: construction validation proves the direct-index dimensions and
		// each packed range are within these immutable backing arrays. Runtime
		// coordinates originate from validated state/symbol/source IDs.
		let packed =
			unsafe { *self.direct_rows.get_unchecked(state_source_base + source_slot as usize) };
		let Some((start, len)) = unpack_range(packed) else { return &[] };
		let start = start as usize;
		let end = start + len as usize;
		unsafe { self.targets.get_unchecked(start..end) }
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
			+ self.source_lookup.len() * std::mem::size_of::<(GrammarNodeKey, ArtifactIndex)>()
			+ self.source_packed_lookup.len() * std::mem::size_of::<(u64, ArtifactIndex)>()
			+ self.direct_rows.len() * std::mem::size_of::<u64>()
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
		if self.symbol_lookup.len() != symbol_count {
			return Err("candidate-flow symbol lookup has extraneous entries".to_string());
		}
		let mut symbol_ids = BTreeSet::new();
		for (symbol, &id) in &self.symbol_ids {
			if id >= symbol_count || !symbol_ids.insert(id) {
				return Err(format!("candidate-flow symbol {symbol:?} has an invalid or duplicate id"));
			}
			if self.symbol_lookup.get(symbol) != Some(&id) {
				return Err(format!("candidate-flow symbol lookup disagrees for {symbol:?}"));
			}
		}
		// Length equality alone does not prove the hot lookup has the same key
		// domain: one canonical key can be replaced by a stale key while keeping
		// the map dense. Validate the reverse direction so artifact corruption
		// cannot make a valid symbol resolve to a different coordinate.
		if self.symbol_lookup.iter().any(|(symbol, id)| self.symbol_ids.get(symbol) != Some(id)) {
			return Err("candidate-flow symbol lookup has an unknown or mismatched symbol".to_string());
		}
		if symbol_ids.len() != symbol_count {
			return Err("candidate-flow symbol ids are not contiguous".to_string());
		}
		let mut previous = None;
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
		// A same-size replacement key can otherwise evade the forward row check
		// and make a valid source/symbol resolve to the wrong physical targets.
		// Check every hot-map entry against the canonical row domain as well.
		if self.lookup.iter().any(|(key, range)| {
			!self.rows.iter().any(|row| {
				row.state == key.state
					&& row.symbol == key.symbol
					&& row.source == key.source
					&& (row.start, row.len) == *range
			})
		}) {
			return Err("candidate-flow lookup has an unknown or mismatched row".to_string());
		}
		if self.source_count != self.source_lookup.len() {
			return Err("candidate-flow source count disagrees with source lookup".to_string());
		}
		let mut source_ids = BTreeSet::new();
		for (&source, &id) in &self.source_lookup {
			if id as usize >= self.source_count || !source_ids.insert(id) {
				return Err("candidate-flow source lookup has invalid or duplicate ids".to_string());
			}
			if !self.rows.iter().any(|row| row.source == source) {
				return Err("candidate-flow source lookup has an extraneous source".to_string());
			}
		}
		if source_ids.len() != self.source_count {
			return Err("candidate-flow source lookup ids are not contiguous".to_string());
		}
		let expected_direct_len = state_count
			.checked_mul(symbol_count)
			.and_then(|size| size.checked_mul(self.source_count))
			.ok_or_else(|| "candidate-flow direct index dimensions overflow".to_string())?;
		if !self.direct_rows.is_empty() && expected_direct_len != self.direct_rows.len() {
			return Err("candidate-flow direct index has an invalid shape".to_string());
		}
		for &packed in &self.direct_rows {
			let Some((start, len)) = unpack_range(packed) else { continue };
			let end = (start as usize)
				.checked_add(len as usize)
				.ok_or_else(|| "candidate-flow direct range overflows".to_string())?;
			if end > self.targets.len() {
				return Err("candidate-flow direct range exceeds targets".to_string());
			}
		}
		for row in &self.rows {
			if self.direct_rows.is_empty() {
				break;
			}
			let Some(&source) = self.source_lookup.get(&row.source) else {
				return Err("candidate-flow direct index omits a row source".to_string());
			};
			let slot = (row.state as usize * symbol_count + row.symbol as usize) * self.source_count
				+ source as usize;
			if self.direct_rows.get(slot).copied().and_then(unpack_range) != Some((row.start, row.len)) {
				return Err("candidate-flow direct index disagrees with packed rows".to_string());
			}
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

	/// Diagnostic read-out of the candidate-flow symbol domain, in artifact
	/// symbol-id order. These are grammar symbols (terminals and nonterminals)
	/// that at least one state can propagate a candidate on; the domain is
	/// separate from the action-table terminal columns.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_symbols(&self) -> Vec<SimpleSymbol> {
		id_ordered(self.symbol_ids.iter())
	}

	/// Every physical candidate-flow row as `(state, symbol_id, source, targets)`.
	/// `source` stays part of the row key: two candidates converging on the same
	/// destination node from different physical origins remain distinct rows, so
	/// row content here is physical sharing, never logical state sharing.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_rows(&self) -> Vec<(usize, usize, GrammarNodeKey, Vec<GrammarNodeKey>)> {
		self
			.rows
			.iter()
			.map(|row| {
				let end = (row.start + row.len) as usize;
				(
					row.state as usize,
					row.symbol as usize,
					row.source,
					self.targets[row.start as usize..end].to_vec(),
				)
			})
			.collect()
	}

	/// Storage shape for a retained-representation ledger:
	/// `(is_dense, row_count, target_slots, symbol_count, direct_row_slots)`. The
	/// dense sentinel table and the hash lookup are alternatives chosen at build
	/// time, so a ledger must price the retained one only.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_storage(&self) -> (bool, usize, usize, usize, usize) {
		(
			self.is_dense(),
			self.rows.len(),
			self.targets.len(),
			self.symbol_ids.len(),
			self.direct_rows.len(),
		)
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
		let Some(slot) = state
			.checked_mul(self.symbol_count)
			.and_then(|base| base.checked_add(symbol))
			.and_then(|base| base.checked_mul(source_count))
			.and_then(|base| base.checked_add(source))
		else {
			return &[];
		};
		let Some(Some((start, len))) = self.rows.get(slot) else { return &[] };
		let Some(end) = start.checked_add(*len) else { return &[] };
		self.targets.get(*start..end).unwrap_or(&[])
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
	pub(crate) fn runtime_projection(
		&self,
		rule_id: impl Fn(&SimpleSymbol) -> u32,
		node_id: impl Fn(GrammarNodeKey) -> u32,
	) -> crate::recognizer::RuntimeDispatch {
		let mut terminals = vec![String::new(); self.terminal_ids.len()];
		for (symbol, &id) in &self.terminal_ids {
			terminals[id] = symbol.name().to_owned();
		}
		let mut nonterminals = vec![0; self.nonterminal_ids.len()];
		for (symbol, &id) in &self.nonterminal_ids {
			nonterminals[id] = rule_id(symbol);
		}
		let reductions = self
			.reductions
			.iter()
			.enumerate()
			.map(|(index, &node)| crate::recognizer::RuntimeReduction {
				node: node_id(node),
				initial: self.reduction_initial[index],
				lhs_rule: rule_id(&self.reduction_lhs[index]),
				dispatch_id: self.reduction_dispatch_ids[index].map(|id| id as u32),
				flow_id: self.reduction_flow_ids[index].map(|id| id as u32),
			})
			.collect();
		crate::recognizer::RuntimeDispatch {
			terminals,
			nonterminals,
			action_codes: self.actions.clone(),
			// `self.terminals` is deliberately not projected: `encode_shift` already puts
			// the destination in the action code, and `validate_transitions` is what proves
			// this table against the pilot's canonical edges, so shipping it would move
			// derived bytes to the consumer without adding a check the consumer can perform.
			nonterminal_targets: self.nonterminals.clone(),
			reductions,
		}
	}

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
		let terminal_len = state_count
			.checked_mul(terminal_ids.len())
			.expect("ELR terminal dispatch dimensions overflow");
		let nonterminal_len = state_count
			.checked_mul(nonterminal_ids.len())
			.expect("ELR nonterminal dispatch dimensions overflow");
		let mut terminals = vec![0; terminal_len];
		let mut nonterminals = vec![0; nonterminal_len];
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
		let action_width =
			terminal_ids.len().checked_add(1).expect("ELR action-column dimensions overflow");
		let action_len =
			state_count.checked_mul(action_width).expect("ELR action dispatch dimensions overflow");
		let mut actions = vec![0; action_len];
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
			reduction_initial: Vec::new(),
			reduction_lhs: Vec::new(),
			reduction_dispatch_ids: Vec::new(),
			reduction_flow_ids: Vec::new(),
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
						let lhs = grammar
							.symbol_of_rule(node_key.rule)
							.expect("reduced rule must resolve to an LHS symbol")
							.clone();
						self.reduction_lhs.push(lhs.clone());
						self.reduction_dispatch_ids.push(self.nonterminal_id(&lhs));
						// Candidate-flow coordinates are installed after the flow is built.
						self.reduction_flow_ids.push(None);
						let entry = grammar
							.start_node_key_of_rule(node_key.rule)
							.expect("reduced rule must have an entry node");
						self.reduction_initial.push(entry.node == node_key.node);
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

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn terminal_id(&self, symbol: &SimpleSymbol) -> Option<usize> {
		self.terminal_lookup.get(symbol).copied()
	}

	/// Returns the deterministic terminal vocabulary admitted by `state`.
	/// Keeping this projection in the compiled table makes diagnostics use the
	/// same action representation as execution instead of rescanning grammar
	/// nodes (and gives callers stable, sorted expectations).
	#[allow(dead_code)]
	pub(crate) fn expected_terminals(&self, state: usize) -> Vec<String> {
		let Some(width) = self.terminal_ids.len().checked_add(1) else { return Vec::new() };
		self
			.terminal_ids
			.iter()
			.filter_map(|(symbol, &column)| {
				let code = self.actions.get(state.checked_mul(width)?.checked_add(column)?)?;
				if *code != 0 && *code != ActionCode::MAX { Some(symbol.name().to_string()) } else { None }
			})
			.collect()
	}

	/// Typed counterpart of [`Self::expected_terminals`]: the same admitted columns
	/// projected as lookahead atoms. Terminal entries keep the compiled table's
	/// numeric-id (column) order — the artifact contract's order, which equals
	/// vocabulary order for every `build`-produced dispatch (ids are assigned over
	/// the name-sorted vocabulary) and for every runtime artifact (`validate`
	/// requires a name-sorted terminal vocabulary). The dedicated end-of-input
	/// column, when actionable, is reported last as [`LookaheadAtom::EndOfInput`].
	/// The name-only projection cannot express that control atom, which is why
	/// consumers needing the complete expectation read this typed view: an authored
	/// terminal spelled `EOF` and genuine end-of-input never share a representation.
	#[allow(dead_code)]
	pub(crate) fn expected_lookahead(&self, state: usize) -> Vec<LookaheadAtom> {
		let Some(width) = self.terminal_ids.len().checked_add(1) else { return Vec::new() };
		let actionable = |column: usize| {
			state
				.checked_mul(width)
				.and_then(|row| row.checked_add(column))
				.and_then(|index| self.actions.get(index))
				.is_some_and(|&code| code != 0 && code != ActionCode::MAX)
		};
		// `terminal_ids` iterates in symbol-name order, but the projection must
		// follow the numeric-id order the artifact contract uses (the same reason
		// `id_ordered` exists): the two orders coincide only because `build`
		// assigns ids over the name-sorted vocabulary, and a hand-built table need
		// not preserve that. Sorting by column makes the order structural instead
		// of relying on the invariant; the sort is on a cold failure path.
		let mut admitted: Vec<(&SimpleSymbol, usize)> = self
			.terminal_ids
			.iter()
			.filter(|(_, &column)| actionable(column))
			.map(|(symbol, &column)| (symbol, column))
			.collect();
		admitted.sort_by_key(|(_, column)| *column);
		let mut atoms: Vec<_> = admitted
			.into_iter()
			.map(|(symbol, _)| {
				LookaheadAtom::Terminal(
					TerminalSymbol::from_terminal(symbol.clone())
						.expect("the terminal-id table holds only authored terminals"),
				)
			})
			.collect();
		if actionable(self.eof_column()) {
			atoms.push(LookaheadAtom::EndOfInput);
		}
		atoms
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn state_count(&self) -> usize { self.state_count }

	#[allow(dead_code)]
	pub(crate) fn eof_column(&self) -> usize { self.terminal_ids.len() }

	#[inline(always)]
	pub(crate) fn set_reduction_flow_ids(&mut self, flow: &CandidateFlow) {
		assert_eq!(self.reduction_lhs.len(), self.reductions.len());
		self.reduction_flow_ids = self.reduction_lhs.iter().map(|lhs| flow.symbol_id(lhs)).collect();
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn reduction_metadata(
		&self,
		id: usize,
	) -> Option<(&SimpleSymbol, Option<usize>, Option<usize>)> {
		Some((
			self.reduction_lhs.get(id)?,
			*self.reduction_dispatch_ids.get(id)?,
			*self.reduction_flow_ids.get(id)?,
		))
	}

	/// Read the encoded action without materializing a logical action enum.
	/// The compiled driver only needs the code to select control; reduction
	/// metadata is loaded from the descriptor after physical eligibility is known.
	#[inline(always)]
	pub(crate) fn action_width(&self) -> usize { self.terminal_ids.len().saturating_add(1) }

	#[inline(always)]
	pub(crate) fn action_code_by_id(&self, state: usize, column: usize) -> ActionCode {
		self.action_code_by_id_with_width(state, column, self.action_width())
	}

	/// Read an action using a caller-cached row width. The width is immutable for
	/// an artifact, and the compiled driver keeps it outside the token loop so
	/// nullable reductions do not repeatedly traverse the terminal index map.
	#[inline(always)]
	pub(crate) fn action_code_by_id_with_width(
		&self,
		state: usize,
		column: usize,
		width: usize,
	) -> ActionCode {
		let Some(slot) = state.checked_mul(width).and_then(|base| base.checked_add(column)) else {
			return ActionCode::MAX;
		};
		self.actions.get(slot).copied().unwrap_or(ActionCode::MAX)
	}

	/// Fast action read for the compiled driver.
	///
	/// Pilot construction and artifact validation establish that every runtime
	/// state and terminal column is within this immutable row-major table. Keep
	/// the checked accessor above for validation-facing callers; the hot parser
	/// loop must not repeat overflow and slice bounds checks on every reduction.
	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) unsafe fn action_code_by_id_unchecked(
		&self,
		state: usize,
		column: usize,
		width: usize,
	) -> ActionCode {
		let slot = state * width + column;
		*self.actions.get_unchecked(slot)
	}

	#[allow(dead_code)]
	pub(crate) fn action_by_id(&self, state: usize, column: usize) -> LogicalAction {
		let code = self.action_code_by_id(state, column);
		if code == 0 || code == ActionCode::MAX {
			LogicalAction::Error
		} else if (code as usize) <= self.state_count {
			LogicalAction::Shift(code as usize - 1)
		} else {
			self
				.reductions
				.get(code as usize - self.state_count - 1)
				.copied()
				.and_then(|reduction| {
					let reduction_id = code as usize - self.state_count - 1;
					self
						.reduction_initial
						.get(reduction_id)
						.map(|&initial| LogicalAction::Reduce(reduction, initial, reduction_id))
				})
				.unwrap_or(LogicalAction::Error)
		}
	}

	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) fn reduction_descriptor(&self, id: usize) -> Option<(GrammarNodeKey, bool)> {
		Some((*self.reductions.get(id)?, *self.reduction_initial.get(id)?))
	}

	/// Read a validated reduction descriptor without repeating slice bounds checks.
	/// The artifact validator proves the parallel descriptor arrays have identical
	/// lengths; callers must pass an id decoded from a validated action cell.
	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) unsafe fn reduction_descriptor_unchecked(&self, id: usize) -> (GrammarNodeKey, bool) {
		(*self.reductions.get_unchecked(id), *self.reduction_initial.get_unchecked(id))
	}

	/// Read reduction metadata after action decoding in the compiled runtime.
	/// All three parallel arrays are artifact-owned and validated together.
	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) unsafe fn reduction_metadata_unchecked(
		&self,
		id: usize,
	) -> (&SimpleSymbol, Option<usize>, Option<usize>) {
		(
			self.reduction_lhs.get_unchecked(id),
			*self.reduction_dispatch_ids.get_unchecked(id),
			*self.reduction_flow_ids.get_unchecked(id),
		)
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
		let slot = state.checked_mul(self.terminal_ids.len()).and_then(|base| base.checked_add(id))?;
		self
			.terminals
			.get(slot)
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
		let slot =
			state.checked_mul(self.nonterminal_ids.len()).and_then(|base| base.checked_add(id))?;
		self
			.nonterminals
			.get(slot)
			.copied()
			.and_then(|target| target.checked_sub(1))
			.map(|target| target as usize)
	}

	/// Fast nonterminal goto read for the compiled reduction path.
	///
	/// Validation proves the row-major dimensions and target encoding. A zero
	/// cell means no goto; otherwise the stored value is the target state plus
	/// one. Keeping this unchecked variant beside the checked accessor avoids
	/// repeating multiplication, overflow, and slice checks for every reduce.
	#[allow(dead_code)]
	#[inline(always)]
	pub(crate) unsafe fn nonterminal_target_by_id_unchecked(
		&self,
		state: usize,
		id: usize,
	) -> Option<usize> {
		let slot = state * self.nonterminal_ids.len() + id;
		let target = *self.nonterminals.get_unchecked(slot);
		(target != 0).then_some((target - 1) as usize)
	}

	pub(crate) fn validate(&self, states: &[Elr1State]) -> Result<(), String> {
		let known_nodes: BTreeMap<GrammarNodeKey, ()> = states
			.iter()
			.flat_map(|state| state.candidates.keys().copied())
			.map(|key| (key, ()))
			.collect();
		let terminal_width = self.terminal_ids.len();
		let nonterminal_width = self.nonterminal_ids.len();
		let terminal_ids: BTreeSet<usize> = self.terminal_ids.values().copied().collect();
		let nonterminal_ids: BTreeSet<usize> = self.nonterminal_ids.values().copied().collect();
		if terminal_ids.len() != terminal_width
			|| terminal_ids.iter().any(|&id| id >= terminal_width)
			|| nonterminal_ids.len() != nonterminal_width
			|| nonterminal_ids.iter().any(|&id| id >= nonterminal_width)
		{
			return Err("dispatch symbol ids are not a dense unique coordinate domain".to_string());
		}
		if self.terminal_lookup.len() != terminal_width
			|| self.nonterminal_lookup.len() != nonterminal_width
			|| self.terminal_ids.iter().any(|(symbol, id)| self.terminal_lookup.get(symbol) != Some(id))
			|| self.terminal_lookup.iter().any(|(symbol, id)| self.terminal_ids.get(symbol) != Some(id))
			|| self
				.nonterminal_ids
				.iter()
				.any(|(symbol, id)| self.nonterminal_lookup.get(symbol) != Some(id))
			|| self
				.nonterminal_lookup
				.iter()
				.any(|(symbol, id)| self.nonterminal_ids.get(symbol) != Some(id))
		{
			return Err("dispatch lookup maps disagree with deterministic symbol maps".to_string());
		}
		let Some(terminal_len) = self.state_count.checked_mul(terminal_width) else {
			return Err("dispatch terminal dimensions overflow".to_string());
		};
		let Some(nonterminal_len) = self.state_count.checked_mul(nonterminal_width) else {
			return Err("dispatch nonterminal dimensions overflow".to_string());
		};
		if self.terminals.len() != terminal_len || self.nonterminals.len() != nonterminal_len {
			return Err("dispatch target tables have inconsistent dimensions".to_string());
		}
		let Some(action_width) = terminal_width.checked_add(1) else {
			return Err("dispatch action columns overflow".to_string());
		};
		let Some(action_len) = self.state_count.checked_mul(action_width) else {
			return Err("dispatch action dimensions overflow".to_string());
		};
		if self.actions.len() != action_len {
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
		if self.reduction_initial.len() != self.reductions.len()
			|| self.reduction_lhs.len() != self.reductions.len()
			|| self.reduction_dispatch_ids.len() != self.reductions.len()
			|| self.reduction_flow_ids.len() != self.reductions.len()
		{
			return Err("dispatch reduction metadata has inconsistent dimensions".to_string());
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
		self.reduction_initial.hash(hasher);
	}

	/// Diagnostic read-out of the flat row-major action table.
	///
	/// A state's row is `cells[state * action_width() ..][.. action_width()]`;
	/// the final column is EOF (`eof_column()`). Cells are raw artifact codes:
	/// `0` is an empty entry and `ActionCode::MAX` is the conflict/error sentinel,
	/// shifts occupy the state range and reductions the interned-descriptor range
	/// that follows it. Exposed as codes so a ledger prices the stored artifact,
	/// not a decoded convenience enum.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_action_cells(&self) -> &[ActionCode] { &self.actions }

	/// Action-table column vocabulary in column-id order (EOF excluded; it is the
	/// column at `eof_column()`).
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_terminal_columns(&self) -> Vec<SimpleSymbol> {
		id_ordered(self.terminal_ids.iter())
	}

	/// Goto-table column vocabulary for nonterminal labels, in column-id order.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_nonterminal_columns(&self) -> Vec<SimpleSymbol> {
		id_ordered(self.nonterminal_ids.iter())
	}

	/// Raw terminal-goto cells, row-major with stride
	/// `diagnostic_terminal_columns().len()`; zero means no transition and
	/// targets are stored as `target + 1`.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_terminal_target_cells(&self) -> &[ArtifactIndex] { &self.terminals }

	/// Raw nonterminal-goto cells with the same packing, strided by
	/// `diagnostic_nonterminal_columns().len()`.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_nonterminal_target_cells(&self) -> &[ArtifactIndex] {
		&self.nonterminals
	}

	/// One interned reduction descriptor: `(node, is_initial_node, lhs_symbol)`.
	/// The descriptor table is shared by every state that reduces the same node,
	/// so its size is a property of the artifact, not of a state count.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_reduction_descriptor(
		&self,
		id: usize,
	) -> Option<(GrammarNodeKey, bool, SimpleSymbol)> {
		Some((
			*self.reductions.get(id)?,
			*self.reduction_initial.get(id)?,
			self.reduction_lhs.get(id)?.clone(),
		))
	}

	/// Count of interned reduction descriptors.
	#[cfg(feature = "elr-diagnostics")]
	// Consumed by the diagnostic read-out verification tests in this module
	// and reserved for retained-memory ledger tooling; the normal parse path
	// deliberately never calls them.
	#[allow(dead_code)]
	pub(crate) fn diagnostic_reduction_count(&self) -> usize { self.reductions.len() }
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

#[inline]
fn pack_range(start: ArtifactIndex, len: ArtifactIndex) -> u64 {
	(u64::from(start) << 32) | u64::from(len)
}

#[inline]
fn unpack_range(packed: u64) -> Option<(ArtifactIndex, ArtifactIndex)> {
	(packed != u64::MAX).then_some(((packed >> 32) as ArtifactIndex, packed as ArtifactIndex))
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
			reduction_initial: Vec::new(),
			reduction_lhs: Vec::new(),
			reduction_dispatch_ids: Vec::new(),
			reduction_flow_ids: Vec::new(),
		};
		let empty_flow = CandidateFlow {
			symbol_ids: BTreeMap::new(),
			symbol_lookup: DispatchMap::default(),
			rows: Vec::new(),
			targets: Vec::new(),
			lookup: DispatchMap::default(),
			source_lookup: DispatchMap::default(),
			source_packed_lookup: DispatchMap::default(),
			source_count: 0,
			symbol_count: 0,
			direct_rows: Vec::new(),
		};
		let empty_closure = ClosureFlow {
			rows: Vec::new(),
			steps: Vec::new(),
			lookup: DispatchMap::default(),
			source_lookup: DispatchMap::default(),
			source_packed_lookup: DispatchMap::default(),
			direct_rows: Vec::new(),
			source_count: 0,
			facts: Vec::new(),
		};
		assert_storage_types(&empty_dispatch, &empty_flow, &empty_closure);
	}

	#[test]
	#[cfg(feature = "elr-diagnostics")]
	fn diagnostic_read_out_reports_numeric_id_order_and_cross_consistent_shapes() {
		// Names are deliberately ordered opposite to their numeric ids, so a
		// BTreeMap name-order iteration cannot masquerade as id order.
		let term = |n: &str| SimpleSymbol::terminal(n);
		let nt = |n: &str| SimpleSymbol::non_terminal(n);
		let dispatch = Elr1Dispatch {
			state_count: 2,
			terminal_ids: BTreeMap::from([(term("z"), 0usize), (term("a"), 1usize)]),
			nonterminal_ids: BTreeMap::from([(nt("Z"), 0usize), (nt("A"), 1usize)]),
			terminal_lookup: DispatchMap::default(),
			nonterminal_lookup: DispatchMap::default(),
			terminals: vec![0, 2, 0, 0],
			nonterminals: vec![0, 3, 0, 0],
			actions: vec![0; 2 * 3],
			reductions: Vec::new(),
			reduction_initial: Vec::new(),
			reduction_lhs: Vec::new(),
			reduction_dispatch_ids: Vec::new(),
			reduction_flow_ids: Vec::new(),
		};
		assert_eq!(
			dispatch.diagnostic_terminal_columns().iter().map(|s| s.name()).collect::<Vec<_>>(),
			vec!["z", "a"],
			"action columns must follow numeric id order, not symbol name order"
		);
		assert_eq!(
			dispatch.diagnostic_nonterminal_columns().iter().map(|s| s.name()).collect::<Vec<_>>(),
			vec!["Z", "A"]
		);
		assert_eq!(dispatch.action_width(), 3);
		assert_eq!(dispatch.eof_column(), 2);
		assert_eq!(
			dispatch.diagnostic_action_cells().len(),
			dispatch.state_count() * dispatch.action_width()
		);
		assert_eq!(dispatch.diagnostic_terminal_target_cells().len(), 2 * 2);
		assert_eq!(dispatch.diagnostic_nonterminal_target_cells().len(), 2 * 2);

		let flow = CandidateFlow {
			symbol_ids: BTreeMap::from([(term("z"), 0usize), (nt("A"), 1usize), (term("a"), 2usize)]),
			symbol_lookup: DispatchMap::default(),
			rows: vec![
				FlowRow { state: 0, symbol: 0, source: key(1, 1), start: 0, len: 2 },
				FlowRow { state: 0, symbol: 2, source: key(1, 1), start: 2, len: 1 },
				FlowRow { state: 1, symbol: 0, source: key(2, 1), start: 3, len: 1 },
			],
			targets: vec![key(9, 1), key(9, 2), key(9, 3), key(9, 4)],
			lookup: DispatchMap::default(),
			source_lookup: DispatchMap::default(),
			source_packed_lookup: DispatchMap::default(),
			source_count: 2,
			symbol_count: 3,
			direct_rows: vec![1, 2, 3],
		};
		assert_eq!(
			flow.diagnostic_symbols().iter().map(|s| s.name()).collect::<Vec<_>>(),
			vec!["z", "A", "a"],
			"candidate-flow symbol domain must follow numeric id order"
		);
		let rows = flow.diagnostic_rows();
		assert_eq!(rows.len(), 3);
		// `source` is part of the physical row key; two rows sharing
		// (state, symbol) with different sources stay physically distinct.
		assert_eq!(rows[0].3, vec![key(9, 1), key(9, 2)]);
		assert_eq!(rows[2].3, vec![key(9, 4)]);
		let (dense, row_count, target_slots, symbol_count, direct_slots) = flow.diagnostic_storage();
		assert!(dense);
		assert_eq!((row_count, target_slots, symbol_count, direct_slots), (3, 4, 3, 3));

		let closure = ClosureFlow {
			rows: vec![
				ClosureRow { state: 0, source: key(1, 1), start: 0, len: 2 },
				ClosureRow { state: 0, source: key(2, 1), start: 2, len: 1 },
			],
			steps: vec![
				ClosureStep { callee: key(3, 0), fact_id: 0 },
				ClosureStep { callee: key(4, 0), fact_id: 1 },
				ClosureStep { callee: key(5, 0), fact_id: 0 },
			],
			lookup: DispatchMap::default(),
			source_lookup: DispatchMap::default(),
			source_packed_lookup: DispatchMap::default(),
			direct_rows: vec![1, 2],
			source_count: 2,
			facts: vec![
				ClosureFact {
					ini: CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput),
					nullable: false,
				},
				ClosureFact { ini: CanonicalLookaheadSet::new(), nullable: true },
			],
		};
		let crows = closure.diagnostic_rows();
		assert_eq!(crows.len(), 2);
		assert_eq!((crows[0].0, crows[0].1), (0, key(1, 1)));
		assert_eq!(crows[0].2.len(), 2);
		assert!(crows[0].2[1].1, "interned fact nullability must project onto its steps");
		assert_eq!(crows[1].2[0].2.len(), 1, "the shared interned Ini fact must preserve its contents");
		let (cdense, crow_count, step_count, fact_count, cdirect, csource) =
			closure.diagnostic_storage();
		let step_total: usize = crows.iter().map(|(_, _, steps)| steps.len()).sum();
		assert_eq!(cdense, !closure.direct_rows.is_empty());
		assert_eq!((step_total, crow_count, step_count, fact_count, csource), (3, 2, 3, 2, 2));
		assert_eq!(cdirect, 2);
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
			reduction_initial: vec![false],
			reduction_lhs: vec![SimpleSymbol::non_terminal("S")],
			reduction_dispatch_ids: vec![None],
			reduction_flow_ids: vec![None],
		};
		assert_eq!(dispatch.action_code_by_id(0, 0), 1);
		assert_eq!(dispatch.action_code_by_id(0, 1), 3);
		assert_eq!(dispatch.action_code_by_id(0, 2), ActionCode::MAX);
		assert_eq!(unsafe { dispatch.action_code_by_id_unchecked(0, 0, 3) }, 1);
		assert_eq!(unsafe { dispatch.action_code_by_id_unchecked(0, 1, 3) }, 3);
		assert_eq!(unsafe { dispatch.action_code_by_id_unchecked(0, 2, 3) }, ActionCode::MAX);
		assert_eq!(dispatch.action_by_id(0, 0), LogicalAction::Shift(0));
		assert_eq!(dispatch.action_by_id(0, 1), LogicalAction::Reduce(reduction, false, 0));
		assert_eq!(dispatch.action_by_id(0, 2), LogicalAction::Error);
		assert_eq!(dispatch.action_by_id(usize::MAX, 0), LogicalAction::Error);
	}

	#[test]
	fn coordinate_lookups_return_absent_on_arithmetic_overflow() {
		let terminal = SimpleSymbol::terminal("a");
		let nonterminal = SimpleSymbol::non_terminal("S");
		let dispatch = Elr1Dispatch {
			state_count: 1,
			terminal_ids: BTreeMap::from([(terminal, 0)]),
			nonterminal_ids: BTreeMap::from([(nonterminal, 0)]),
			terminal_lookup: DispatchMap::default(),
			nonterminal_lookup: DispatchMap::default(),
			terminals: vec![0],
			nonterminals: vec![0],
			actions: vec![0, 0],
			reductions: Vec::new(),
			reduction_initial: Vec::new(),
			reduction_lhs: Vec::new(),
			reduction_dispatch_ids: Vec::new(),
			reduction_flow_ids: Vec::new(),
		};
		assert_eq!(dispatch.terminal_target_by_id(usize::MAX, 0), None);
		assert_eq!(dispatch.terminal_target_by_id(0, usize::MAX), None);
		assert_eq!(dispatch.nonterminal_target_by_id(usize::MAX, 0), None);
		assert_eq!(dispatch.nonterminal_target_by_id(0, usize::MAX), None);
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
			reduction_initial: Vec::new(),
			reduction_lhs: Vec::new(),
			reduction_dispatch_ids: Vec::new(),
			reduction_flow_ids: Vec::new(),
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
			source_lookup: DispatchMap::from_iter([(source, 0)]),
			source_packed_lookup: DispatchMap::from_iter([(packed_source_key(source), 0)]),
			source_count: 1,
			symbol_count: 1,
			direct_rows: vec![pack_range(0, 1)],
		};
		let flow_hash = hash_flow(&flow);
		flow.rows[0].len = 0;
		assert_ne!(hash_flow(&flow), flow_hash);

		let ini = CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput);
		let mut closure = ClosureFlow {
			rows: vec![ClosureRow { state: 0, source, start: 0, len: 1 }],
			steps: vec![ClosureStep { callee: key(2, 1), fact_id: 0 }],
			lookup: DispatchMap::from_iter([(ClosureKey { state: 0, source }, (0, 1))]),
			source_lookup: DispatchMap::from_iter([(source, 0)]),
			source_packed_lookup: DispatchMap::from_iter([(packed_source_key(source), 0)]),
			direct_rows: vec![pack_range(0, 1)],
			source_count: 1,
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
			reduction_initial: vec![false],
			reduction_lhs: vec![SimpleSymbol::non_terminal("S")],
			reduction_dispatch_ids: vec![None],
			reduction_flow_ids: vec![None],
		};
		assert!(dispatch.validate(&states).is_ok());
		dispatch.actions[0] = 3;
		assert!(dispatch.validate(&states).is_err(), "unknown reduction must be rejected");
		let first = SimpleSymbol::terminal("a");
		let second = SimpleSymbol::terminal("b");
		let duplicate_ids = Elr1Dispatch {
			state_count: 1,
			terminal_ids: BTreeMap::from([(first.clone(), 0), (second.clone(), 0)]),
			nonterminal_ids: BTreeMap::new(),
			terminal_lookup: DispatchMap::from_iter([(first, 0), (second, 0)]),
			nonterminal_lookup: DispatchMap::default(),
			terminals: vec![0, 0],
			nonterminals: Vec::new(),
			actions: vec![0, 0, 0],
			reductions: Vec::new(),
			reduction_initial: Vec::new(),
			reduction_lhs: Vec::new(),
			reduction_dispatch_ids: Vec::new(),
			reduction_flow_ids: Vec::new(),
		};
		assert!(duplicate_ids.validate(&states).is_err(), "duplicate symbol ids must be rejected");
		let mismatched_lookup = Elr1Dispatch {
			state_count: 1,
			terminal_ids: BTreeMap::from([(SimpleSymbol::terminal("a"), 0)]),
			nonterminal_ids: BTreeMap::new(),
			terminal_lookup: DispatchMap::from_iter([(SimpleSymbol::terminal("stale"), 0)]),
			nonterminal_lookup: DispatchMap::default(),
			terminals: vec![0],
			nonterminals: Vec::new(),
			actions: vec![0, 0],
			reductions: Vec::new(),
			reduction_initial: Vec::new(),
			reduction_lhs: Vec::new(),
			reduction_dispatch_ids: Vec::new(),
			reduction_flow_ids: Vec::new(),
		};
		assert!(
			mismatched_lookup.validate(&states).is_err(),
			"replacement symbol lookup must be rejected"
		);

		let symbol = SimpleSymbol::terminal("a");
		let mut candidate = CandidateFlow {
			symbol_ids: BTreeMap::from([(symbol.clone(), 0)]),
			symbol_lookup: DispatchMap::from_iter([(symbol, 0)]),
			rows: vec![FlowRow { state: 0, symbol: 0, source, start: 0, len: 1 }],
			targets: vec![target],
			lookup: DispatchMap::from_iter([(FlowKey { state: 0, symbol: 0, source }, (0, 1))]),
			source_lookup: DispatchMap::from_iter([(source, 0)]),
			source_packed_lookup: DispatchMap::from_iter([(packed_source_key(source), 0)]),
			source_count: 1,
			symbol_count: 1,
			direct_rows: vec![pack_range(0, 1)],
		};
		assert!(candidate.validate(&states).is_err(), "unknown target must be rejected");
		candidate.targets[0] = source;
		assert!(candidate.validate(&states).is_ok());
		candidate.symbol_lookup.clear();
		assert!(candidate.validate(&states).is_err(), "missing hot symbol lookup must be rejected");
		candidate.symbol_lookup.insert(SimpleSymbol::terminal("a"), 0);
		candidate.symbol_lookup.insert(SimpleSymbol::terminal("stale"), 1);
		assert!(candidate.validate(&states).is_err(), "extraneous hot symbol lookup must be rejected");
		candidate.symbol_lookup.remove(&SimpleSymbol::terminal("stale"));
		candidate.symbol_lookup.remove(&SimpleSymbol::terminal("a"));
		candidate.symbol_lookup.insert(SimpleSymbol::terminal("stale"), 0);
		assert!(candidate.validate(&states).is_err(), "replacement symbol lookup must be rejected");
		candidate.symbol_lookup.remove(&SimpleSymbol::terminal("stale"));
		candidate.symbol_lookup.insert(SimpleSymbol::terminal("a"), 0);
		candidate.lookup.insert(FlowKey { state: 0, symbol: 0, source }, (1, 1));
		assert!(candidate.validate(&states).is_err(), "lookup mismatch must be rejected");
		candidate.lookup.insert(FlowKey { state: 0, symbol: 0, source }, (0, 1));
		candidate.lookup.remove(&FlowKey { state: 0, symbol: 0, source });
		candidate.lookup.insert(FlowKey { state: 0, symbol: 1, source }, (0, 1));
		assert!(candidate.validate(&states).is_err(), "replacement flow key must be rejected");
		candidate.lookup.remove(&FlowKey { state: 0, symbol: 1, source });
		candidate.lookup.insert(FlowKey { state: 0, symbol: 0, source }, (0, 1));
		candidate.rows[0].start = 1;
		assert!(candidate.validate(&states).is_err(), "out-of-range row must be rejected");

		let mut closure = ClosureFlow {
			rows: vec![ClosureRow { state: 0, source, start: 0, len: 1 }],
			steps: vec![ClosureStep { callee: source, fact_id: 0 }],
			lookup: DispatchMap::from_iter([(ClosureKey { state: 0, source }, (0, 1))]),
			source_lookup: DispatchMap::from_iter([(source, 0)]),
			source_packed_lookup: DispatchMap::from_iter([(packed_source_key(source), 0)]),
			direct_rows: vec![pack_range(0, 1)],
			source_count: 1,
			facts: vec![ClosureFact { ini: CanonicalLookaheadSet::new(), nullable: false }],
		};
		assert!(closure.validate(&states).is_ok());
		closure.lookup.remove(&ClosureKey { state: 0, source });
		closure.lookup.insert(ClosureKey { state: 0, source: target }, (0, 1));
		assert!(closure.validate(&states).is_err(), "replacement closure key must be rejected");
		closure.lookup.remove(&ClosureKey { state: 0, source: target });
		closure.lookup.insert(ClosureKey { state: 0, source }, (0, 1));
		closure.steps[0].fact_id = 1;
		assert!(closure.validate(&states).is_err(), "unknown fact must be rejected");
		closure.steps[0].fact_id = 0;
		closure.direct_rows[0] = pack_range(1, 1);
		assert!(closure.validate(&states).is_err(), "unreferenced direct range must stay in bounds");
		closure.direct_rows[0] = pack_range(0, 1);
		closure.source_count = 0;
		assert!(closure.validate(&states).is_err(), "source count must match source lookup");
		closure.source_count = 1;
		closure.source_lookup.insert(source, 1);
		assert!(closure.validate(&states).is_err(), "source ids must stay in bounds");
		closure.source_lookup.insert(source, 0);
		closure.source_lookup.insert(target, 0);
		assert!(closure.validate(&states).is_err(), "extraneous or duplicate sources must be rejected");
	}

	#[test]
	fn packed_direct_ranges_round_trip_and_reserve_absent_sentinel() {
		assert_eq!(unpack_range(pack_range(0, 0)), Some((0, 0)));
		assert_eq!(unpack_range(pack_range(ArtifactIndex::MAX, ArtifactIndex::MAX)), None);
		assert_eq!(unpack_range(u64::MAX), None);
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
			symbol_ids: BTreeMap::from([(SimpleSymbol::terminal("a"), 0)]),
			symbol_lookup: DispatchMap::from_iter([(SimpleSymbol::terminal("a"), 0)]),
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
			source_lookup: DispatchMap::from_iter([(sources[0], 0), (sources[1], 1), (sources[2], 2)]),
			source_packed_lookup: DispatchMap::from_iter([
				(packed_source_key(sources[0]), 0),
				(packed_source_key(sources[1]), 1),
				(packed_source_key(sources[2]), 2),
			]),
			source_count: 3,
			symbol_count: 1,
			direct_rows: vec![pack_range(0, 1), pack_range(1, 1), pack_range(2, 1)],
		};
		assert_eq!(flow.steps_by_id(0, 0, sources[0]), &[key(2, 1)]);
		assert_eq!(flow.steps_by_id_with_source_slot_base_source_fast(0, 0), &[key(2, 1)]);
		assert_eq!(flow.steps_by_id_with_source_slot_base_source_fast(0, 1), &[key(2, 2)]);
		assert_eq!(flow.steps_by_id(0, 0, sources[1]), &[key(2, 2)]);
		assert_eq!(flow.steps_by_id(0, 0, sources[2]), &[key(2, 3)]);
		assert!(flow.steps_by_id(0, 1, sources[1]).is_empty());
		// Sparse artifacts intentionally omit the dense source-coordinate index;
		// the collision-safe packed-key map must remain a complete fallback.
		let mut sparse = flow.clone();
		sparse.source_lookup.clear();
		sparse.source_count = 0;
		sparse.direct_rows.clear();
		assert_eq!(sparse.steps_by_id(0, 0, sources[1]), &[key(2, 2)]);
		assert!(sparse.steps_by_id(0, 1, sources[1]).is_empty());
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
			source_lookup: DispatchMap::from_iter([(first, 0), (second, 1)]),
			source_packed_lookup: DispatchMap::from_iter([
				(packed_source_key(first), 0),
				(packed_source_key(second), 1),
			]),
			direct_rows: vec![pack_range(0, 1), pack_range(1, 1)],
			source_count: 2,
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
		assert!(flow.is_dense());
		assert_eq!(flow.source_slot(first), Some(0));
		assert_eq!(flow.source_slot(second), Some(1));
		assert_eq!(flow.steps_by_source_slot(0, 0)[0].callee, flow.steps(0, first)[0].callee);
		assert_eq!(
			unsafe { flow.steps_by_source_slot_base_unchecked(0, 0) }[0].callee,
			flow.steps(0, first)[0].callee
		);
		assert_eq!(flow.steps_by_source_slot(0, 0)[0].fact_id, flow.steps(0, first)[0].fact_id);
		assert_eq!(flow.steps_by_source_slot(0, 1)[0].callee, flow.steps(0, second)[0].callee);
		assert_eq!(flow.steps_by_source_slot(0, 1)[0].fact_id, flow.steps(0, second)[0].fact_id);
		assert!(!flow.fact(0).1);
		assert!(flow.fact(1).1);
		assert!(flow.steps(1, first).is_empty());
		let mut sparse = flow.clone();
		sparse.source_lookup.clear();
		sparse.source_count = 0;
		sparse.direct_rows.clear();
		assert!(!sparse.is_dense());
		assert_eq!(sparse.steps(0, first)[0].fact_id, 0);
		assert_eq!(sparse.steps(0, second)[0].fact_id, 1);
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
