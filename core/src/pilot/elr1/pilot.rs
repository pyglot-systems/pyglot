//! Canonical ELR(1) pilot construction and conflict classification.
//!
//! Builds the deterministic pilot over the recursive machine net with one-symbol
//! lookahead. A macro-state is interned by the *complete normalized assignment*
//! of canonical machine states to non-empty lookahead sets (`CandidateContext`),
//! never by the bare machine-state kernel, so kernel-equivalent states with
//! different lookahead remain distinct.
//!
//! During construction the three canonical conflict classes are classified
//! separately:
//! - shift/reduce (a final candidate admits a terminal that is also shifted);
//! - reduce/reduce (two distinct final candidates admit a common terminal);
//! - convergence (two distinct source candidates shift the same symbol to the
//!   same target machine state with overlapping source lookahead).
//!
//! The [`Elr1Pilot`] keeps, per state, the full candidate context plus the
//! shifted-in (`base`) node set, so the runtime can distinguish preserved
//! origin-specific lookahead (`rho`) from closure-seeded lookahead.

use crate::graph::grammar::{
	BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload, NodeId, RuleId,
};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::analysis::InitialTerminalSets;
use super::lookahead::{CanonicalLookaheadSet, LookaheadAtom};

/// A canonical ELR(1) macro-state: the complete normalized assignment of
/// canonical machine states to non-empty lookahead sets.
pub type CandidateContext = BTreeMap<GrammarNodeKey, CanonicalLookaheadSet>;

/// One canonical ELR(1) macro-state.
#[derive(Clone, Debug)]
pub struct Elr1State {
	/// Artifact-local state index within this built pilot.
	pub id: usize,
	/// Complete grouped candidate context (base union closure); the canonical
	/// control identity of the state. The node key remains source-qualified;
	/// equal destination nodes from distinct physical origins are not equivalent
	/// runtime candidates merely because their logical action is equal.
	pub candidates: CandidateContext,
	/// The nodes that entered this state by a shift (the paper's `base`). The
	/// remaining candidates are the closure (initial-state) candidates.
	pub base_nodes: BTreeSet<GrammarNodeKey>,
}

/// A pilot transition labeled by a grammar symbol (terminal or nonterminal).
/// EOF is never a transition label.
#[derive(Clone, Debug)]
pub struct Elr1Transition {
	/// Artifact-local source state index within this built pilot.
	pub from: usize,
	/// Artifact-local target state index within this built pilot.
	pub to: usize,
	/// The shifted grammar symbol.
	pub symbol: SimpleSymbol,
}

/// Canonical ELR(1) pilot graph.
#[derive(Clone, Debug)]
pub struct Elr1Pilot {
	pub states: Vec<Elr1State>,
	pub transitions: Vec<Elr1Transition>,
	pub axiom_rule: Option<RuleId>,
	pub rule_symbols: BTreeMap<RuleId, SimpleSymbol>,
	pub rule_start_nodes: BTreeMap<RuleId, NodeId>,
	/// Static candidate-envelope capacities indexed by artifact state. Keeping
	/// this scalar projection beside the canonical states avoids touching the
	/// B-tree state map on every token entry; it is only a reservation hint and
	/// never participates in runtime semantics.
	#[allow(dead_code)]
	pub(crate) state_candidate_capacities: Vec<usize>,
	pub start_state: usize,
	/// Snapshot-local `Ini` and nullability facts used to derive caller-local
	/// runtime lookahead without recomputing whole-grammar analysis per parse.
	pub(crate) initial_terminals: InitialTerminalSets,
	/// Binds grammar-local rule/node identities and runtime adjacency to the
	/// exact immutable grammar snapshot used for construction.
	pub(crate) grammar_snapshot: Arc<()>,
	pub(crate) dispatch: super::dispatch::Elr1Dispatch,
	pub(crate) candidate_flow: super::dispatch::CandidateFlow,
	pub(crate) closure_flow: super::dispatch::ClosureFlow,
}

impl Elr1Pilot {
	/// The single transition on `symbol` from state `from`, if any.
	pub fn transition(&self, from: usize, symbol: &SimpleSymbol) -> Option<&Elr1Transition> {
		self.transitions.iter().find(|t| t.from == from && &t.symbol == symbol)
	}

	/// Terminal-labelled transitions leaving `from`.
	pub fn terminal_edges<'a>(
		&'a self,
		from: usize,
	) -> impl Iterator<Item = &'a Elr1Transition> + 'a {
		self.transitions.iter().filter(move |t| t.from == from && t.symbol.is_terminal())
	}

	/// Nonterminal-labelled transitions leaving `from` (goto/closure calls).
	pub fn nonterminal_edges<'a>(
		&'a self,
		from: usize,
	) -> impl Iterator<Item = &'a Elr1Transition> + 'a {
		self.transitions.iter().filter(move |t| t.from == from && !t.symbol.is_terminal())
	}

	/// Logical retained-payload estimate for backend measurements. This includes
	/// canonical ELR control data because the runtime still reads candidates,
	/// base nodes, and rule metadata; it is not a process allocator/RSS measure.
	#[cfg(feature = "backend-bench")]
	pub(crate) fn retained_bytes(&self) -> usize {
		let mut bytes = std::mem::size_of::<Self>()
			+ self.states.len() * std::mem::size_of::<Elr1State>()
			+ self.transitions.len() * std::mem::size_of::<Elr1Transition>()
			+ self.rule_symbols.len() * std::mem::size_of::<(RuleId, SimpleSymbol)>()
			+ self.rule_start_nodes.len() * std::mem::size_of::<(RuleId, NodeId)>()
			+ self.state_candidate_capacities.len() * std::mem::size_of::<usize>()
			+ self.initial_terminals.retained_bytes();
		for state in &self.states {
			bytes +=
				state.candidates.len() * std::mem::size_of::<(GrammarNodeKey, CanonicalLookaheadSet)>();
			bytes += state.base_nodes.len() * std::mem::size_of::<GrammarNodeKey>();
			bytes += state
				.candidates
				.values()
				.map(|set| set.len() * std::mem::size_of::<LookaheadAtom>())
				.sum::<usize>();
		}
		bytes
			+ self.dispatch.retained_bytes()
			+ self.candidate_flow.retained_bytes()
			+ self.closure_flow.retained_bytes()
	}
}

/// The three canonical ELR(1) conflict classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elr1ConflictKind {
	/// A final candidate admits a terminal that is also shifted.
	ShiftReduce,
	/// Two distinct final candidates admit a common lookahead.
	ReduceReduce,
	/// Two distinct source candidates converge to one machine state with
	/// overlapping source lookahead.
	Convergence,
}

/// One detected canonical ELR(1) conflict, with participants and overlap.
#[derive(Clone, Debug)]
pub struct Elr1Conflict {
	pub kind: Elr1ConflictKind,
	pub state: usize,
	/// One lookahead atom involved in the conflict.
	pub lookahead: LookaheadAtom,
	/// S/R: the final candidate node; R/R and convergence: participant nodes.
	pub participants: Vec<GrammarNodeKey>,
	/// The shift symbol (present for convergence conflicts).
	pub symbol: Option<SimpleSymbol>,
	/// The overlapping lookahead set.
	pub overlap: CanonicalLookaheadSet,
}

/// Result of a canonical ELR(1) construction: the pilot plus any conflicts.
#[derive(Clone, Debug)]
pub struct Elr1BuildResult {
	pub pilot: Elr1Pilot,
	pub conflicts: Vec<Elr1Conflict>,
}

impl Elr1BuildResult {
	pub fn has_conflicts(&self) -> bool { !self.conflicts.is_empty() }

	pub fn conflicts_of(&self, kind: Elr1ConflictKind) -> impl Iterator<Item = &Elr1Conflict> {
		self.conflicts.iter().filter(move |c| c.kind == kind)
	}
}

/// A canonical ELR(1) pilot whose construction established deterministic
/// (conflict-free) parsing. This is the only representation the runtime
/// `recognize_elr1` accepts, so a conflicted pilot cannot be run accidentally.
#[derive(Clone, Debug)]
pub struct ConflictFreeElr1Pilot {
	pub(crate) inner: Elr1Pilot,
}

impl ConflictFreeElr1Pilot {
	/// Borrows the underlying pilot graph.
	pub fn inner(&self) -> &Elr1Pilot { &self.inner }
}

/// Immutable compiled ELR artifact owned by a parser plan.
///
/// Construction validates the conflict-free pilot once and records a
/// deterministic same-build structural fingerprint. The fingerprint is an
/// integrity/debug identity, not a persisted or cross-platform cache key.
/// Parsing borrows this artifact while allocating fresh runtime candidates,
/// stacks, and observer state per input.
#[derive(Clone, Debug)]
pub(crate) struct CompiledElr1Artifact {
	grammar: BasicGrammar,
	pilot: ConflictFreeElr1Pilot,
	fingerprint: u64,
	runtime_plan: std::sync::Arc<crate::recognizer::ValidatedPlan>,
	/// Inverse of the runtime node coordinate assignment, in exact `RuntimeGrammar::nodes`
	/// order. This is the single projection-time correspondence used to translate
	/// runtime reduction observations back to canonical grammar item keys.
	runtime_node_keys: Vec<GrammarNodeKey>,
	/// Authored diagnostic records keyed by the deployed plan's edge ordinals,
	/// derived at the moment those ordinals were assigned. Empty exactly when this
	/// artifact was built without a lowering companion (ordinary recognition,
	/// imported canonical grammar); emptiness deploys as an absent capability.
	diagnostic_entries: Vec<crate::recognizer::ProjectionEntry>,
	/// Identity of the authored grammar source the diagnostic records were derived
	/// from, present exactly when a lowering companion drove construction. This is
	/// *source-snapshot* identity — deliberately distinct from the plan payload
	/// digest, which identifies executable topology only: two different authored
	/// sources can lower to one identical plan with different spans, and an excerpt
	/// renderer must check against this digest, not the plan's.
	diagnostic_source_digest: Option<crate::recognizer::ArtifactDigest>,
}

impl CompiledElr1Artifact {
	/// Projects the validated compiled artifact into generator-independent static
	/// executor input. It copies already-compiled tables and facts; it does not
	/// rerun pilot construction or rederive the fixed points.
	///
	/// With a lowering companion it additionally derives diagnostic evidence at the
	/// edge emission loop itself: every deployed edge ordinal is assigned here, and
	/// the authored `(from, terminal, to)` triple it deploys is in scope at the same
	/// instant, so authored and deployed identity are joined where they are made —
	/// no re-derived ordinal, no parallel walk, no cross-check needed against drift.
	/// `None` (the ordinary recognition path) never consults the lowering and returns
	/// an empty, never-allocated record vector.
	fn project_runtime_plan(
		grammar: &BasicGrammar,
		compiled_pilot: &ConflictFreeElr1Pilot,
		lowered: Option<&crate::syntax::grammar::LoweredGrammar>,
	) -> Result<
		(
			crate::recognizer::ValidatedPlan,
			Vec<crate::recognizer::ProjectionEntry>,
			Vec<GrammarNodeKey>,
		),
		String,
	> {
		let pilot = &compiled_pilot.inner;
		// These compact u32 coordinates are local to the projected runtime artifact.
		// They encode canonical GrammarNodeKey/RuleId lookup results, not authored
		// source-occurrence IDs or public structural identities.
		let keys: Vec<_> = grammar.node_keys().collect();
		let node_ids: BTreeMap<_, u32> =
			keys.iter().enumerate().map(|(i, &key)| (key, i as u32)).collect();
		let rule_keys: BTreeSet<_> = keys.iter().map(|key| key.rule).collect();
		let rule_ids: BTreeMap<_, _> =
			rule_keys.iter().enumerate().map(|(i, &id)| (id, i as u32)).collect();
		let node_id = |key: GrammarNodeKey| {
			*node_ids.get(&key).expect("runtime topology contains every pilot node")
		};
		let rule_id = |symbol: &SimpleSymbol| {
			rule_ids[&grammar.rule_id_for_symbol(symbol).expect("compiled nonterminal resolves")]
		};
		let runtime_symbol = |symbol: &SimpleSymbol| {
			if symbol.is_terminal() {
				crate::recognizer::RuntimeSymbol::Terminal(symbol.name().to_owned())
			} else {
				crate::recognizer::RuntimeSymbol::Nonterminal(rule_id(symbol))
			}
		};
		let mut rules = Vec::with_capacity(rule_keys.len());
		for &key in &rule_keys {
			let symbol = grammar.symbol_of_rule(key).expect("canonical rule name resolves");
			let entry = grammar.start_node_key_of_rule(key).expect("canonical rule entry resolves");
			rules.push(crate::recognizer::RuntimeRule {
				name: symbol.name().to_owned(),
				entry_node: node_id(entry),
			});
		}
		// Node counts of inverted `LoweredGrammar::states` once per deployment, not
		// per edge: they decide source-correspondence uniqueness for grading.
		let occurrences = lowered.map(crate::syntax::grammar::authored_occurrence_counts);
		let mut evidence: Vec<crate::recognizer::ProjectionEntry> = Vec::new();
		let mut nodes = Vec::with_capacity(keys.len());
		let mut edges = Vec::new();
		for &key in &keys {
			let node = grammar.node(key).expect("canonical topology node resolves");
			nodes.push(crate::recognizer::RuntimeNode {
				rule: rule_ids[&key.rule],
				reducible: node.payload().is_reducible(),
			});
			for edge in node.out_edges() {
				// The graph owns this iteration order: `out_edges` is maintained in
				// canonical `(symbol, target)` order, so the deployed edge array is
				// canonical with no local sort here and the graph route deploys the
				// same adjacency bytes as the canonical-byte route.
				// The deployed ordinal is `edges.len()` and the authored triple is
				// `(key, symbol, target)` — the join point for diagnostics exists
				// because both are simultaneously true right here. Keys iterate in
				// node order and edges push in canonical order, so `evidence` comes
				// out non-decreasing in edge ordinal by construction, exactly what
				// the sidecar codec promises.
				if let (Some(lowered), Some(occurrences)) = (lowered, occurrences.as_ref()) {
					let symbol = edge.symbol();
					if symbol.is_terminal() {
						evidence.extend(crate::syntax::grammar::authored_records(
							lowered,
							occurrences,
							key,
							symbol.name(),
							edge.target(),
							edges.len() as u32,
						));
					}
				}
				edges.push(crate::recognizer::RuntimeEdge {
					from: node_id(key),
					symbol: runtime_symbol(edge.symbol()),
					to: node_id(edge.target()),
				});
			}
		}
		let runtime_grammar = crate::recognizer::RuntimeGrammar {
			rules,
			nodes,
			edges,
			axiom_rule: rule_ids[&grammar
				.start_node_key()
				.ok_or_else(|| "compiled grammar has no axiom".to_string())?
				.rule],
		};
		let states = pilot
			.states
			.iter()
			.map(|state| crate::recognizer::RuntimeState {
				id: state.id as u32,
				candidates: state
					.candidates
					.iter()
					.map(|(key, lookahead)| crate::recognizer::RuntimeCandidate {
						node: node_id(*key),
						lookahead: lookahead
							.iter()
							.map(|atom| match atom {
								LookaheadAtom::Terminal(terminal) => {
									crate::recognizer::RuntimeLookahead::Terminal(terminal.name().to_owned())
								}
								LookaheadAtom::EndOfInput => crate::recognizer::RuntimeLookahead::EndOfInput,
							})
							.collect(),
					})
					.collect(),
				base_nodes: state.base_nodes.iter().map(|key| node_id(*key)).collect(),
			})
			.collect();
		let transitions = pilot
			.transitions
			.iter()
			.map(|transition| crate::recognizer::RuntimeTransition {
				from: transition.from as u32,
				to: transition.to as u32,
				symbol: runtime_symbol(&transition.symbol),
			})
			.collect();
		let plan = crate::recognizer::RuntimePlan {
			grammar: runtime_grammar,
			start_state: pilot.start_state as u32,
			states,
			transitions,
			dispatch: pilot.dispatch.runtime_projection(&rule_id, &node_id),
			initial_terminals: pilot.initial_terminals.runtime_projection(&node_id),
			candidate_flows: pilot.candidate_flow.runtime_projection(&node_id, &runtime_symbol),
			closure_recipes: pilot.closure_flow.runtime_projection(&node_id),
		};
		crate::recognizer::ValidatedPlan::new(plan)
			.map(|plan| (plan, evidence, keys))
			.map_err(|error| error.to_string())
	}

	pub(crate) fn new(grammar: BasicGrammar, pilot: ConflictFreeElr1Pilot) -> Result<Self, String> {
		// The ordinary construction: no lowering companion is consulted, no evidence
		// is derived, and the record vector is never allocated.
		if !grammar.matches_snapshot(&pilot.inner.grammar_snapshot) {
			return Err("compiled ELR artifact grammar/pilot snapshot mismatch".to_string());
		}
		let fingerprint = pilot_fingerprint(&grammar, &pilot);
		let (runtime_plan, diagnostic_entries, runtime_node_keys) =
			Self::project_runtime_plan(&grammar, &pilot, None)?;
		let artifact = Self {
			grammar,
			pilot,
			fingerprint,
			runtime_plan: std::sync::Arc::new(runtime_plan),
			runtime_node_keys,
			diagnostic_entries,
			diagnostic_source_digest: None,
		};
		artifact.validate()?;
		Ok(artifact)
	}

	/// Builds the artifact from the full lowering companion of one authored source
	/// snapshot, deriving diagnostic evidence at the runtime projection's edge
	/// emission loop (see [`Self::project_runtime_plan`]).
	///
	/// `authored_source` is the exact grammar source text the lowering came from;
	/// only its digest is retained, as the source-snapshot identity that
	/// [`crate::recognizer::LoadedArtifact::authored_excerpt`] later checks before
	/// carving spans out of a caller-supplied text. The topology moves out of the
	/// lowering only after projection has read every transition record it needs.
	pub(crate) fn new_with_diagnostics(
		pilot: ConflictFreeElr1Pilot,
		lowered: crate::syntax::grammar::LoweredGrammar,
		authored_source: &str,
	) -> Result<Self, String> {
		let (runtime_plan, diagnostic_entries, runtime_node_keys) =
			Self::project_runtime_plan(&lowered.grammar, &pilot, Some(&lowered))?;
		let grammar = lowered.grammar;
		if !grammar.matches_snapshot(&pilot.inner.grammar_snapshot) {
			return Err("compiled ELR artifact grammar/pilot snapshot mismatch".to_string());
		}
		let fingerprint = pilot_fingerprint(&grammar, &pilot);
		let artifact = Self {
			grammar,
			pilot,
			fingerprint,
			runtime_plan: std::sync::Arc::new(runtime_plan),
			runtime_node_keys,
			diagnostic_entries,
			diagnostic_source_digest: Some(crate::recognizer::content_digest(authored_source.as_bytes())),
		};
		artifact.validate()?;
		Ok(artifact)
	}

	pub(crate) fn pilot(&self) -> &ConflictFreeElr1Pilot { &self.pilot }

	pub(crate) fn grammar(&self) -> &BasicGrammar { &self.grammar }

	pub(crate) fn runtime_plan(&self) -> &crate::recognizer::RuntimePlan {
		self.runtime_plan.as_plan()
	}

	/// Exact inverse node-coordinate map in the projected runtime grammar's node order.
	pub(crate) fn runtime_node_keys(&self) -> &[GrammarNodeKey] { &self.runtime_node_keys }

	/// Diagnostic records derived at deployment; empty for evidence-free artifacts.
	/// Authored-source identity to stamp into the deployed projection header,
	/// present exactly when a lowering companion derived the entries.
	pub(crate) fn diagnostic_source_digest(&self) -> Option<crate::recognizer::ArtifactDigest> {
		self.diagnostic_source_digest
	}

	pub(crate) fn diagnostic_entries(&self) -> &[crate::recognizer::ProjectionEntry] {
		&self.diagnostic_entries
	}

	#[cfg(test)]
	pub(crate) fn fingerprint(&self) -> u64 { self.fingerprint }

	pub(crate) fn fingerprint_value(&self) -> u64 { self.fingerprint }

	fn validate(&self) -> Result<(), String> {
		if !self.grammar.matches_snapshot(&self.pilot.inner.grammar_snapshot) {
			return Err("compiled ELR artifact grammar/pilot snapshot mismatch".to_string());
		}
		if self.fingerprint != pilot_fingerprint(&self.grammar, &self.pilot) {
			return Err("compiled ELR artifact integrity fingerprint mismatch".to_string());
		}
		if self.runtime_node_keys.len() != self.runtime_plan.as_plan().grammar.nodes.len() {
			return Err("runtime node inverse map does not match the projected grammar".to_string());
		}
		let inner = &self.pilot.inner;
		if inner.start_state >= inner.states.len() {
			return Err("compiled ELR artifact start state is outside its states".to_string());
		}
		if inner.states.iter().enumerate().any(|(id, state)| state.id != id) {
			return Err("compiled ELR artifact state ids are not contiguous".to_string());
		}
		if inner.transitions.iter().any(|transition| {
			transition.from >= inner.states.len() || transition.to >= inner.states.len()
		}) {
			return Err("compiled ELR artifact transition points outside its states".to_string());
		}
		inner.dispatch.validate(&inner.states)?;
		inner.dispatch.validate_transitions(&inner.transitions)?;
		inner.candidate_flow.validate(&inner.states)?;
		inner.closure_flow.validate(&inner.states)?;
		Ok(())
	}
}

impl crate::recognizer::ExecutionPlan for CompiledElr1Artifact {
	fn execution_input(&self) -> crate::recognizer::ExecutionPlanInput<'_> {
		crate::recognizer::ExecutionPlanInput::Validated(&self.runtime_plan)
	}
}

fn pilot_fingerprint(grammar: &BasicGrammar, pilot: &ConflictFreeElr1Pilot) -> u64 {
	let mut hasher = StableHasher::default();
	grammar.hash_content(&mut hasher);
	let inner = &pilot.inner;
	inner.states.len().hash(&mut hasher);
	for state in &inner.states {
		state.id.hash(&mut hasher);
		state.candidates.len().hash(&mut hasher);
		for (node, lookahead) in &state.candidates {
			node.hash(&mut hasher);
			lookahead.hash(&mut hasher);
		}
		state.base_nodes.hash(&mut hasher);
	}
	inner.transitions.len().hash(&mut hasher);
	for transition in &inner.transitions {
		transition.from.hash(&mut hasher);
		transition.to.hash(&mut hasher);
		transition.symbol.hash(&mut hasher);
	}
	inner.axiom_rule.hash(&mut hasher);
	inner.rule_symbols.hash(&mut hasher);
	inner.rule_start_nodes.hash(&mut hasher);
	inner.start_state.hash(&mut hasher);
	inner.initial_terminals.hash_content(&mut hasher);
	inner.dispatch.hash_content(&mut hasher);
	inner.candidate_flow.hash_content(&mut hasher);
	inner.closure_flow.hash_content(&mut hasher);
	hasher.finish()
}

struct StableHasher(u64);

impl Default for StableHasher {
	fn default() -> Self { Self(0xcbf29ce484222325) }
}

impl Hasher for StableHasher {
	fn finish(&self) -> u64 { self.0 }

	fn write(&mut self, bytes: &[u8]) {
		for byte in bytes {
			self.0 ^= u64::from(*byte);
			self.0 = self.0.wrapping_mul(0x100000001b3);
		}
	}

	// `Hasher`'s default integer writers use the host representation. The
	// pilot fingerprint is embedded in a durable envelope, so its identity
	// evidence must not change merely because the importer is big-endian.
	fn write_u8(&mut self, value: u8) { self.write(&[value]); }
	fn write_u16(&mut self, value: u16) { self.write(&value.to_le_bytes()); }
	fn write_u32(&mut self, value: u32) { self.write(&value.to_le_bytes()); }
	fn write_u64(&mut self, value: u64) { self.write(&value.to_le_bytes()); }
	fn write_u128(&mut self, value: u128) { self.write(&value.to_le_bytes()); }
	fn write_usize(&mut self, value: usize) { self.write(&value.to_le_bytes()); }
	fn write_i8(&mut self, value: i8) { self.write(&[value as u8]); }
	fn write_i16(&mut self, value: i16) { self.write(&value.to_le_bytes()); }
	fn write_i32(&mut self, value: i32) { self.write(&value.to_le_bytes()); }
	fn write_i64(&mut self, value: i64) { self.write(&value.to_le_bytes()); }
	fn write_i128(&mut self, value: i128) { self.write(&value.to_le_bytes()); }
	fn write_isize(&mut self, value: isize) { self.write(&value.to_le_bytes()); }
}

/// Outcome of building a canonical ELR(1) pilot over a *valid normalized*
/// machine net: either a conflict-free executable pilot, or a deterministic
/// parser-class conflict report.
#[derive(Clone, Debug)]
pub enum Elr1Build {
	/// No canonical conflicts: an executable conflict-free pilot.
	Ready(ConflictFreeElr1Pilot),
	/// The normalized grammar is not ELR(1): the pilot and its conflicts remain
	/// available for diagnostics.
	Conflict(Elr1BuildResult),
}

impl Elr1Build {
	/// Whether any canonical conflict was detected.
	pub fn has_conflicts(&self) -> bool { matches!(self, Elr1Build::Conflict(_)) }

	/// The conflict-free executable pilot, if construction was ready.
	pub fn ready(&self) -> Option<&ConflictFreeElr1Pilot> {
		match self {
			Elr1Build::Ready(pilot) => Some(pilot),
			Elr1Build::Conflict(_) => None,
		}
	}

	/// All detected conflicts (empty when ready).
	pub fn conflicts(&self) -> &[Elr1Conflict] {
		match self {
			Elr1Build::Ready(_) => &[],
			Elr1Build::Conflict(result) => &result.conflicts,
		}
	}

	pub fn conflicts_of(&self, kind: Elr1ConflictKind) -> impl Iterator<Item = &Elr1Conflict> {
		self.conflicts().iter().filter(move |c| c.kind == kind)
	}
}

/// Invalid input to canonical ELR(1) construction. Distinct from a parser-class
/// conflict (valid but not ELR(1)) and from an executable conflict-free pilot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Elr1ValidationError {
	/// No explicit grammar axiom was selected for pilot generation.
	MissingAxiom,
	/// A machine node has duplicate outgoing transitions on one symbol, violating
	/// deterministic component-machine normalization.
	NondeterministicNode { from: GrammarNodeKey, symbol: SimpleSymbol },
	/// An edge re-enters a component's initial state, violating normalization.
	EdgeIntoStart { from: GrammarNodeKey, target: GrammarNodeKey },
	/// A machine edge leaves its source component. Nonterminal calls are labels;
	/// their continuation targets remain in the caller's component.
	CrossComponentEdge { from: GrammarNodeKey, target: GrammarNodeKey },
	/// A nonterminal-labelled edge names no registered rule.
	UnresolvedCall { from: GrammarNodeKey, symbol: SimpleSymbol },
	/// A machine node cannot reach any final (reducible) state within its
	/// component. Breveglieri Def. 2.1 assumes *reduced* component machines
	/// (every state can reach a final state); a non-co-reachable edge can yield a
	/// spurious parser conflict (e.g. a reducible state that also shifts a
	/// terminal into a dead state), so it is rejected as a normalization
	/// violation rather than silently altering conflict classification.
	NonCoreachableState { node: GrammarNodeKey },
	/// A machine node is not reachable from its own component's initial state.
	/// This is the independent entry-reachability half of Breveglieri Def. 2.1,
	/// not whole-grammar reachability from the axiom.
	UnreachableFromComponentEntry { node: GrammarNodeKey },
}

/// The set of canonical nodes that can reach some final (reducible) state via
/// their component's outgoing edges (ignoring edge symbols). A state is
/// co-reachable if it is reducible or has an outgoing edge to a co-reachable
/// state: the least fixed point of Breveglieri's reduced-component condition.
fn co_reachable_nodes(grammar: &BasicGrammar) -> BTreeSet<GrammarNodeKey> {
	let mut reach = BTreeSet::new();
	loop {
		let mut changed = false;
		for q in grammar.node_keys() {
			if reach.contains(&q) {
				continue;
			}
			let node = grammar.node(q).expect("canonical node must resolve");
			let ok = node.payload().is_reducible()
				|| node
					.out_edges()
					.iter()
					.any(|e| e.target().rule == q.rule && reach.contains(&e.target()));
			if ok {
				changed |= reach.insert(q);
			}
		}
		if !changed {
			break;
		}
	}
	reach
}

/// Nodes reachable from each component's own initial state. Every registered
/// component entry seeds the fixed point, including components not called from
/// the grammar axiom.
fn entry_reachable_nodes(
	grammar: &BasicGrammar,
	start_nodes: &BTreeSet<GrammarNodeKey>,
) -> BTreeSet<GrammarNodeKey> {
	let mut reachable = start_nodes.clone();
	loop {
		let mut changed = false;
		let snapshot = reachable.iter().copied().collect::<Vec<_>>();
		for q in snapshot {
			let node = grammar.node(q).expect("canonical node must resolve");
			for edge in node.out_edges() {
				if edge.target().rule == q.rule {
					changed |= reachable.insert(edge.target());
				}
			}
		}
		if !changed {
			break;
		}
	}
	reachable
}

/// Validates the normalized deterministic machine-net preconditions that the
/// canonical construction relies on (Breveglieri Def. 2.1): deterministic
/// single-symbol transitions, no edge entering a component's initial state,
/// every nonterminal call resolving to a registered rule, and every component
/// fully reduced: each state is reachable from that component's own entry and
/// can reach one of that component's finals. Component-local entry reachability
/// is independent of whether the component is called from the grammar axiom.
pub fn validate_normalized(grammar: &BasicGrammar) -> Result<(), Elr1ValidationError> {
	let start_nodes: BTreeSet<GrammarNodeKey> = grammar
		.node_keys()
		.map(|key| key.rule)
		.collect::<BTreeSet<_>>()
		.into_iter()
		.filter_map(|rule| grammar.start_node_key_of_rule(rule))
		.collect();

	for q in grammar.node_keys() {
		let node = grammar.node(q).expect("canonical node must resolve");
		let mut seen: BTreeSet<SimpleSymbol> = BTreeSet::new();
		for edge in node.out_edges() {
			let symbol = edge.symbol().clone();
			if edge.target().rule != q.rule {
				return Err(Elr1ValidationError::CrossComponentEdge { from: q, target: edge.target() });
			}
			if !seen.insert(symbol.clone()) {
				return Err(Elr1ValidationError::NondeterministicNode { from: q, symbol });
			}
			if !symbol.is_terminal() && grammar.start_node_key_of(&symbol).is_none() {
				return Err(Elr1ValidationError::UnresolvedCall { from: q, symbol });
			}
			if start_nodes.contains(&edge.target()) {
				return Err(Elr1ValidationError::EdgeIntoStart { from: q, target: edge.target() });
			}
		}
	}

	// Reduced-component assumption: every state can reach some final state.
	let coreachable = co_reachable_nodes(grammar);
	for q in grammar.node_keys() {
		if !coreachable.contains(&q) {
			return Err(Elr1ValidationError::NonCoreachableState { node: q });
		}
	}

	// Independent reduced-component half: every state is reachable from its own
	// component entry, including states in components uncalled by the axiom.
	let entry_reachable = entry_reachable_nodes(grammar, &start_nodes);
	for q in grammar.node_keys() {
		if !entry_reachable.contains(&q) {
			return Err(Elr1ValidationError::UnreachableFromComponentEntry { node: q });
		}
	}
	Ok(())
}

/// Computes the grouped closure of `seed` over the recursive machine net.
///
/// For each candidate `q -> LAq` and each call `q --B--> r`:
///
/// ```text
/// LA(entry(B)) += Ini(r)
/// if nullable(r): LA(entry(B)) += LAq
/// ```
///
/// iterated to a fixed point. This is equivalent to the paper's atomic closure
/// `b in Ini(L(r) · a)`. Candidates with an empty accumulated lookahead are not
/// activated.
fn closure(
	grammar: &BasicGrammar,
	ini: &InitialTerminalSets,
	seed: &CandidateContext,
) -> CandidateContext {
	let mut ctx = seed.clone();
	loop {
		let mut changed = false;
		let snapshot: Vec<(GrammarNodeKey, CanonicalLookaheadSet)> =
			ctx.iter().map(|(k, v)| (*k, v.clone())).collect();

		for (q, laq) in &snapshot {
			let node = grammar.node(*q).expect("candidate node must resolve");
			for edge in node.out_edges() {
				if edge.symbol().is_terminal() {
					continue;
				}
				let callee_entry = grammar
					.start_node_key_of(edge.symbol())
					.expect("nonterminal edge must name a registered grammar rule");
				let ret = edge.target();

				let mut target_la = ini
					.ini(&ret)
					.iter()
					.map(|t| LookaheadAtom::Terminal(t.clone()))
					.collect::<CanonicalLookaheadSet>();
				if ini.nullable(ret) {
					target_la.absorb(laq);
				}

				if !target_la.is_empty() {
					let entry = ctx.entry(callee_entry).or_default();
					changed |= entry.absorb(&target_la);
				}
			}
		}

		if !changed {
			break;
		}
	}
	ctx
}

/// Shifts every candidate of `state` across `symbol`, preserving each source
/// candidate's lookahead. Returns the shifted (base) context and any
/// convergence conflicts detected before targets are merged.
fn shift(
	grammar: &BasicGrammar,
	state: &CandidateContext,
	symbol: &SimpleSymbol,
	state_id: usize,
) -> (CandidateContext, Vec<Elr1Conflict>) {
	let mut base: CandidateContext = BTreeMap::new();
	// Per target, the distinct (source node, source lookahead) contributions.
	let mut by_target: BTreeMap<GrammarNodeKey, Vec<(GrammarNodeKey, CanonicalLookaheadSet)>> =
		BTreeMap::new();

	for (q, laq) in state.iter() {
		let node = grammar.node(*q).expect("candidate node must resolve");
		for edge in node.out_edges() {
			if edge.symbol() != symbol {
				continue;
			}
			base.entry(edge.target()).or_default().absorb(laq);
			by_target.entry(edge.target()).or_default().push((*q, laq.clone()));
		}
	}

	let mut conflicts = Vec::new();
	for (target, sources) in by_target {
		// Distinct source node -> its lookahead (deduplicate repeated edges).
		let mut distinct: BTreeMap<GrammarNodeKey, CanonicalLookaheadSet> = BTreeMap::new();
		for (source, la) in sources {
			distinct.entry(source).or_default().absorb(&la);
		}
		let keys: Vec<GrammarNodeKey> = distinct.keys().copied().collect();
		for i in 0..keys.len() {
			for j in (i + 1)..keys.len() {
				let la_i = &distinct[&keys[i]];
				let la_j = &distinct[&keys[j]];
				let overlap: CanonicalLookaheadSet = la_i.intersection(la_j).cloned().collect();
				if !overlap.is_empty() {
					let lookahead = overlap.iter().next().expect("non-empty overlap").clone();
					conflicts.push(Elr1Conflict {
						kind: Elr1ConflictKind::Convergence,
						state: state_id,
						lookahead,
						participants: vec![keys[i], keys[j]],
						symbol: Some(symbol.clone()),
						overlap,
					});
				}
			}
		}
		let _ = target;
	}
	(base, conflicts)
}

/// Detects shift/reduce and reduce/reduce conflicts in a completed state.
fn detect_state_conflicts(
	grammar: &BasicGrammar,
	state_id: usize,
	context: &CandidateContext,
	terminal_shifts: &[SimpleSymbol],
) -> Vec<Elr1Conflict> {
	let mut conflicts = Vec::new();

	// Reduce/reduce: distinct final candidates with overlapping lookahead.
	let finals: Vec<(GrammarNodeKey, CanonicalLookaheadSet)> = context
		.iter()
		.filter(|(q, _)| {
			grammar.node(**q).expect("candidate node must resolve").payload().is_reducible()
		})
		.map(|(k, v)| (*k, v.clone()))
		.collect();
	let n = finals.len();
	for i in 0..n {
		for j in (i + 1)..n {
			let (a, la_a) = &finals[i];
			let (b, la_b) = &finals[j];
			let overlap: CanonicalLookaheadSet = la_a.intersection(la_b).cloned().collect();
			if !overlap.is_empty() {
				let lookahead = overlap.iter().next().expect("non-empty overlap").clone();
				conflicts.push(Elr1Conflict {
					kind: Elr1ConflictKind::ReduceReduce,
					state: state_id,
					lookahead,
					participants: vec![*a, *b],
					symbol: None,
					overlap,
				});
			}
		}
	}

	// Shift/reduce: a final candidate admits a terminal that is also shifted.
	for (q, la) in &finals {
		for shift_symbol in terminal_shifts {
			let atom = LookaheadAtom::Terminal(
				crate::pilot::token::TerminalSymbol::from_terminal(shift_symbol.clone())
					.expect("terminal shift symbol must project to a terminal"),
			);
			if la.contains(&atom) {
				let lookahead = atom.clone();
				conflicts.push(Elr1Conflict {
					kind: Elr1ConflictKind::ShiftReduce,
					state: state_id,
					lookahead,
					participants: vec![*q],
					symbol: Some(shift_symbol.clone()),
					overlap: CanonicalLookaheadSet::single(atom),
				});
			}
		}
	}

	conflicts
}

/// Builds the canonical ELR(1) pilot for a valid normalized `grammar`.
///
/// Machine-net normalization is validated first. A normalized grammar without
/// an explicit axiom returns [`Elr1ValidationError::MissingAxiom`]. A valid
/// normalized grammar that is nonetheless not canonical ELR(1) yields
/// [`Elr1Build::Conflict`] with diagnostic conflicts; a conflict-free grammar
/// yields [`Elr1Build::Ready`] with the executable pilot.
pub fn build_elr_1(grammar: &BasicGrammar) -> Result<Elr1Build, Elr1ValidationError> {
	validate_normalized(grammar)?;

	let axiom_entry = grammar.start_node_key().ok_or(Elr1ValidationError::MissingAxiom)?;
	let ini = InitialTerminalSets::derive(grammar);

	let start_context: CandidateContext =
		BTreeMap::from([(axiom_entry, CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput))]);
	let start_closure = closure(grammar, &ini, &start_context);

	let mut states: Vec<Elr1State> = Vec::new();
	let mut intern: BTreeMap<CandidateContext, usize> = BTreeMap::new();
	let mut transitions: Vec<Elr1Transition> = Vec::new();
	let mut conflicts: Vec<Elr1Conflict> = Vec::new();

	let root_id = 0;
	intern.insert(start_closure.clone(), root_id);
	states.push(Elr1State { id: root_id, candidates: start_closure, base_nodes: BTreeSet::new() });

	let mut work: Vec<usize> = vec![root_id];
	while let Some(state_id) = work.pop() {
		let context = states[state_id].candidates.clone();

		// Deterministically collect all shiftable symbols.
		let mut symbols: BTreeSet<SimpleSymbol> = BTreeSet::new();
		for q in context.keys() {
			let node = grammar.node(*q).expect("candidate node must resolve");
			for edge in node.out_edges() {
				symbols.insert(edge.symbol().clone());
			}
		}
		let symbols: Vec<SimpleSymbol> = symbols.into_iter().collect();
		let terminal_shifts: Vec<SimpleSymbol> =
			symbols.iter().filter(|s| s.is_terminal()).cloned().collect();

		// State-local conflicts (S/R and R/R) before transitions.
		conflicts.extend(detect_state_conflicts(grammar, state_id, &context, &terminal_shifts));

		for symbol in symbols {
			let (base, mut shift_conflicts) = shift(grammar, &context, &symbol, state_id);
			conflicts.append(&mut shift_conflicts);
			if base.is_empty() {
				continue;
			}
			let target_context = closure(grammar, &ini, &base);
			let to_id = match intern.get(&target_context) {
				Some(id) => *id,
				None => {
					let id = states.len();
					intern.insert(target_context.clone(), id);
					states.push(Elr1State {
						id,
						candidates: target_context,
						base_nodes: base.keys().copied().collect(),
					});
					work.push(id);
					id
				}
			};
			transitions.push(Elr1Transition { from: state_id, to: to_id, symbol });
		}
	}

	let rules: BTreeSet<RuleId> =
		states.iter().flat_map(|s| s.candidates.keys().map(|k| k.rule)).collect();
	let rule_symbols: BTreeMap<RuleId, SimpleSymbol> = rules
		.iter()
		.copied()
		.map(|rule| {
			let symbol = grammar
				.symbol_of_rule(rule)
				.expect("reachable ELR item rule must resolve to a nonterminal")
				.clone();
			(rule, symbol)
		})
		.collect();
	let rule_start_nodes: BTreeMap<RuleId, NodeId> = rules
		.into_iter()
		.map(|rule| {
			let start = grammar
				.start_node_key_of_rule(rule)
				.expect("reachable ELR item rule must resolve to an entry node");
			(rule, start.node)
		})
		.collect();
	let dispatch = super::dispatch::Elr1Dispatch::build(states.len(), &transitions);
	let mut dispatch = dispatch;
	dispatch.add_reductions(&states, grammar);
	let candidate_flow = super::dispatch::CandidateFlow::build(grammar, &states);
	// Complete reduction descriptors only after candidate-flow coordinates exist;
	// this keeps all static LHS projections beside the action descriptor.
	dispatch.set_reduction_flow_ids(&candidate_flow);
	let closure_flow = super::dispatch::ClosureFlow::build(grammar, &states, &ini);
	let state_candidate_capacities = states.iter().map(|state| state.candidates.len()).collect();
	let pilot = Elr1Pilot {
		states,
		transitions,
		axiom_rule: Some(axiom_entry.rule),
		rule_symbols,
		rule_start_nodes,
		state_candidate_capacities,
		start_state: root_id,
		initial_terminals: ini,
		grammar_snapshot: grammar.snapshot_token(),
		dispatch,
		candidate_flow,
		closure_flow,
	};

	let result = Elr1BuildResult { pilot, conflicts };
	if result.has_conflicts() {
		Ok(Elr1Build::Conflict(result))
	} else {
		Ok(Elr1Build::Ready(ConflictFreeElr1Pilot { inner: result.pilot }))
	}
}

#[cfg(test)]
mod tests {
	use super::{CompiledElr1Artifact, Elr1Build, Elr1ConflictKind, build_elr_1};
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;
	use std::collections::BTreeSet;

	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}

	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }

	fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
		g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
	}

	fn running_example() -> BasicGrammar {
		let e_nt = SimpleSymbol::non_terminal("E");
		let t_nt = SimpleSymbol::non_terminal("T");
		let a = SimpleSymbol::terminal("a");
		let lp = SimpleSymbol::terminal("(");
		let rp = SimpleSymbol::terminal(")");
		let mut g = BasicGrammar::new();
		let mut e_rule = BasicGrammarRule::new(e_nt.clone(), node(0, true)).unwrap();
		e_rule.add_node(node(1, true)).unwrap();
		let e_rule = g.add_rule(e_rule).unwrap();
		g.set_axiom(&e_nt).unwrap();
		edge(&mut g, e_rule, 0, &t_nt, 1);
		edge(&mut g, e_rule, 1, &t_nt, 1);
		let mut t_rule = BasicGrammarRule::new(t_nt.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			t_rule.add_node(node(id, id == 3)).unwrap();
		}
		let t_rule = g.add_rule(t_rule).unwrap();
		edge(&mut g, t_rule, 0, &a, 3);
		edge(&mut g, t_rule, 0, &lp, 1);
		edge(&mut g, t_rule, 1, &e_nt, 2);
		edge(&mut g, t_rule, 2, &rp, 3);
		g
	}

	#[test]
	fn running_example_is_canonical_elr1_no_conflicts() {
		let build = build_elr_1(&running_example()).expect("valid normalized net");
		assert!(!build.has_conflicts(), "E=T* is deterministic under one-symbol lookahead");
		assert!(!build.ready().expect("ready pilot").inner().states.is_empty());
	}

	#[test]
	fn compiled_artifact_is_reusable_and_detects_structural_mutation() {
		let first_grammar = running_example();
		let first_build = build_elr_1(&first_grammar).expect("valid normalized net");
		let first_pilot = match first_build {
			Elr1Build::Ready(pilot) => pilot,
			Elr1Build::Conflict(_) => panic!("running example must be conflict-free"),
		};
		let second_grammar = running_example();
		let second_build = build_elr_1(&second_grammar).expect("valid normalized net");
		let second_pilot = match second_build {
			Elr1Build::Ready(pilot) => pilot,
			Elr1Build::Conflict(_) => panic!("running example must be conflict-free"),
		};
		assert!(CompiledElr1Artifact::new(running_example(), first_pilot.clone()).is_err());
		let first =
			CompiledElr1Artifact::new(first_grammar, first_pilot.clone()).expect("artifact validates");
		let second =
			CompiledElr1Artifact::new(second_grammar, second_pilot).expect("artifact validates");
		assert_eq!(first.fingerprint(), second.fingerprint());
		assert!(first.validate().is_ok());

		let mut corrupted = first.clone();
		corrupted.pilot.inner.states[0].id = usize::MAX;
		assert!(corrupted.validate().is_err());
	}

	#[test]
	fn kernel_equivalent_states_with_distinct_lookahead_remain_distinct() {
		let build = build_elr_1(&running_example()).expect("valid normalized net");
		let pilot = build.ready().expect("ready pilot").inner();
		let states = &pilot.states;
		let mut saw_context_distinct = false;
		for i in 0..states.len() {
			for j in (i + 1)..states.len() {
				let kernel_i: BTreeSet<GrammarNodeKey> = states[i].candidates.keys().copied().collect();
				let kernel_j: BTreeSet<GrammarNodeKey> = states[j].candidates.keys().copied().collect();
				if kernel_i == kernel_j && states[i].candidates != states[j].candidates {
					saw_context_distinct = true;
				}
			}
		}
		assert!(
			saw_context_distinct,
			"canonical ELR(1) must not merge kernel-equivalent distinct-context states"
		);
	}

	// S = A "b"; A = "b"?  -- A0 is final (epsilon) and also shifts 'b', and its
	// lookahead contains 'b', so the state has a genuine shift/reduce conflict.
	fn shift_reduce_grammar() -> BasicGrammar {
		let s = SimpleSymbol::non_terminal("S");
		let a_nt = SimpleSymbol::non_terminal("A");
		let b = SimpleSymbol::terminal("b");
		let mut g = BasicGrammar::new();
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, false)).unwrap();
		s_rule.add_node(node(2, true)).unwrap();
		let s_rule = g.add_rule(s_rule).unwrap();
		g.set_axiom(&s).unwrap();
		let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, true)).unwrap();
		a_rule.add_node(node(1, true)).unwrap();
		let a_rule = g.add_rule(a_rule).unwrap();
		edge(&mut g, s_rule, 0, &a_nt, 1);
		edge(&mut g, s_rule, 1, &b, 2);
		edge(&mut g, a_rule, 0, &b, 1);
		g
	}

	#[test]
	fn shift_reduce_conflict_is_classified() {
		let build = build_elr_1(&shift_reduce_grammar()).expect("valid normalized net");
		assert!(
			build.conflicts_of(Elr1ConflictKind::ShiftReduce).next().is_some(),
			"expected a shift/reduce conflict"
		);
	}

	// S = A | B ; A = eps ; B = eps -- two distinct final candidates share EOF.
	fn reduce_reduce_grammar() -> BasicGrammar {
		let s = SimpleSymbol::non_terminal("S");
		let a_nt = SimpleSymbol::non_terminal("A");
		let b_nt = SimpleSymbol::non_terminal("B");
		let mut g = BasicGrammar::new();
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, true)).unwrap();
		let s_rule = g.add_rule(s_rule).unwrap();
		g.set_axiom(&s).unwrap();
		let a_rule = g.add_rule(BasicGrammarRule::new(a_nt.clone(), node(0, true)).unwrap()).unwrap();
		let b_rule = g.add_rule(BasicGrammarRule::new(b_nt.clone(), node(0, true)).unwrap()).unwrap();
		edge(&mut g, s_rule, 0, &a_nt, 1);
		edge(&mut g, s_rule, 0, &b_nt, 1);
		_ = (a_rule, b_rule);
		g
	}

	#[test]
	fn reduce_reduce_conflict_is_classified() {
		let build = build_elr_1(&reduce_reduce_grammar()).expect("valid normalized net");
		assert!(
			build.conflicts_of(Elr1ConflictKind::ReduceReduce).next().is_some(),
			"expected a reduce/reduce conflict"
		);
	}

	// Non-deterministic machine nets (a node with duplicate same-symbol outgoing
	// transitions) must be rejected as normalization violations, not classified
	// as a deterministic parser-class conflict.
	#[test]
	fn nondeterministic_machine_is_rejected() {
		let s_nt = SimpleSymbol::non_terminal("S");
		let a_nt = SimpleSymbol::non_terminal("A");
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");
		let mut g = BasicGrammar::new();
		let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			a_rule.add_node(node(id, id == 3)).unwrap();
		}
		let a_rule = g.add_rule(a_rule).unwrap();
		let mut s_rule = BasicGrammarRule::new(s_nt.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, true)).unwrap();
		let s_rule = g.add_rule(s_rule).unwrap();
		g.set_axiom(&s_nt).unwrap();
		edge(&mut g, s_rule, 0, &a_nt, 1);
		// A0 has two 'a' edges: nondeterministic.
		edge(&mut g, a_rule, 0, &a, 1);
		edge(&mut g, a_rule, 0, &a, 2);
		edge(&mut g, a_rule, 1, &b, 3);
		edge(&mut g, a_rule, 2, &b, 3);

		let err = build_elr_1(&g).unwrap_err();
		assert!(matches!(err, super::Elr1ValidationError::NondeterministicNode { .. }));
	}

	// shift() detects a convergence conflict directly: two co-active sources at
	// the same target with overlapping lookahead. This exercises the overlap
	// detection on a normalized deterministic structure without needing a full
	// grammar to synthesize convergence.
	#[test]
	fn shift_detects_convergence_conflict_on_overlapping_sources() {
		use super::{CandidateContext, shift};
		use crate::pilot::elr1::lookahead::{CanonicalLookaheadSet, LookaheadAtom};
		use crate::pilot::token::TerminalSymbol;
		use std::collections::BTreeMap;

		let a_nt = SimpleSymbol::non_terminal("A");
		let b = SimpleSymbol::terminal("b");
		let mut g = BasicGrammar::new();
		let mut a_rule = BasicGrammarRule::new(a_nt, node(0, false)).unwrap();
		for id in 1..=4 {
			a_rule.add_node(node(id, id == 4)).unwrap();
		}
		let a_rule = g.add_rule(a_rule).unwrap();
		// q1 (node1) and q2 (node2) both shift "b" to the same target (node3).
		edge(&mut g, a_rule, 1, &b, 3);
		edge(&mut g, a_rule, 2, &b, 3);
		edge(&mut g, a_rule, 3, &b, 4);

		let la =
			CanonicalLookaheadSet::from_atoms([LookaheadAtom::Terminal(TerminalSymbol::terminal("b"))]);
		let mut ctx: CandidateContext = BTreeMap::new();
		ctx.insert(key(a_rule, 1), la.clone());
		ctx.insert(key(a_rule, 2), la.clone());

		let (_, conflicts) = shift(&g, &ctx, &b, 0);
		assert_eq!(conflicts.len(), 1);
		assert_eq!(conflicts[0].kind, Elr1ConflictKind::Convergence);
	}
}
