use std::collections::{BTreeMap, BTreeSet};

use crate::graph::grammar::{GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::driver::{RuntimeConflict, recognize_elr0_with_conflict};
use crate::pilot::elr0::builder::build_elr_0;
use crate::pilot::elr0::pilot_graph::PilotGraph;
use crate::pilot::elr1::lookahead::LookaheadAtom;
use crate::pilot::elr1::pilot::{Elr1Build, Elr1Pilot};
#[cfg(test)]
use crate::pilot::types::ParseObserver;
use crate::pilot::types::{ItemKey, ParseError, ParseErrorKind, TokenSource};

use super::candidate::PositionSymbol;
use super::publish::LoweredGrammar;
use super::semantics::{JustificationGraph, JustificationId, OriginSetId, SourceEntity};

/// A state-qualified pilot item position used only by source semantic maps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PilotItemPosition {
	pub(crate) state: usize,
	pub(crate) base: bool,
	pub(crate) item: usize,
}

/// Operational semantic companion for a source-aware pilot.
#[derive(Clone, Debug)]
pub(crate) struct PilotSemantics {
	pub(crate) justifications: JustificationGraph,
	pub(crate) item_origins: BTreeMap<PilotItemPosition, OriginSetId>,
	pub(crate) mapping_origins: BTreeMap<(usize, usize), OriginSetId>,
	pub(crate) action_origins: BTreeMap<ItemKey, OriginSetId>,
}

/// A source-lowered pilot cannot be confused with a bare topology-only pilot.
#[derive(Clone, Debug)]
pub(crate) struct SourcePilot {
	pub(crate) graph: PilotGraph,
	pub(crate) semantics: PilotSemantics,
}

/// A source-facing conflict keeps parser control errors distinct from their
/// authored participants. The bounded ELR(0) slice may leave a category open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SourceConflictClass {
	Unclassified,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceHistoryAlternative {
	/// Source entities projected from one runtime mapping path. Distinct runtime
	/// paths that project to the same source explanation may deduplicate later;
	/// one alternative never unions different path projections.
	pub(crate) entities: Vec<SourceEntity>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceConflictParticipant {
	pub(crate) action: JustificationId,
	/// Source-projected alternatives built one runtime history at a time. Distinct
	/// histories that project to identical entities may coalesce during source-level
	/// deduplication; no alternative is formed by unioning different histories.
	pub(crate) alternatives: Vec<SourceHistoryAlternative>,
	/// Convenience aggregate across `alternatives`. Use `alternatives` to retain
	/// distinct source-projected explanations; exact runtime-history identity remains
	/// in the runtime conflict evidence rather than this aggregate.
	pub(crate) entities: Vec<SourceEntity>,
}

#[derive(Clone, Debug)]
pub(crate) struct SourceParseError {
	pub(crate) parse: ParseError,
	pub(crate) class: Option<SourceConflictClass>,
	pub(crate) participants: Vec<SourceConflictParticipant>,
}

/// Builds source-aware semantics through the same `build_elr_0` topology core
/// used by hand-built graphs. No source identity enters graph or kernel equality.
pub(crate) fn build_source_elr_0(lowered: &LoweredGrammar) -> SourcePilot {
	let graph = build_elr_0(&lowered.grammar);
	let mut item_origins = BTreeMap::new();
	let mut action_origins = BTreeMap::new();
	for (state, macro_state) in graph.states.iter().enumerate() {
		for (base, items) in
			[(true, &macro_state.base_items.items), (false, &macro_state.closure_items.items)]
		{
			for (item, candidate) in items.iter().enumerate() {
				let key = GrammarNodeKey::new(candidate.key.rule, candidate.key.node);
				let origin = lowered
					.semantics
					.states
					.get(&key)
					.or_else(|| lowered.semantics.entries.get(&key))
					.expect("source-lowered pilot item must have a canonical origin");
				item_origins.insert(PilotItemPosition { state, base, item }, *origin);
				if let Some(origin) = lowered.semantics.finals.get(&key) {
					action_origins.insert(candidate.key, *origin);
				}
			}
		}
	}
	let mut mapping_origins = BTreeMap::new();
	for (edge_index, edge) in graph.edges.iter().enumerate() {
		for (mapping_index, mapping) in edge.payload.vms_surjunctive_mappings.iter().enumerate() {
			let source = graph_item_key(
				&graph,
				edge.from,
				mapping.is_from_base_item,
				mapping.source_candidate_item_number,
			);
			let target = graph_item_key(&graph, edge.to, true, mapping.target_candidate_item_id);
			let origin = lowered
				.semantics
				.transitions
				.iter()
				.find_map(|((from, symbol, to), origin)| {
					(*from == source && *to == target && matches_symbol(symbol, &edge.payload.symbol))
						.then_some(*origin)
				})
				.expect("source-lowered pilot mapping must have a canonical transition origin");
			mapping_origins.insert((edge_index, mapping_index), origin);
		}
	}
	SourcePilot {
		graph,
		semantics: PilotSemantics {
			justifications: lowered.semantics.justifications.clone(),
			item_origins,
			mapping_origins,
			action_origins,
		},
	}
}

/// Runs the existing driver, then projects its conflict decision through the
/// source-aware pilot. It deliberately does not change control-candidate
/// equality or restoration semantics.
///
/// `SourceParseError` retains the complete projected conflict evidence (class
/// plus per-participant source-projected alternatives) rather than a reduced
/// summary, so the error type stays large; it is only constructed on a failing
/// recognition path.
#[allow(clippy::result_large_err)]
pub(crate) fn recognize_source_elr0(
	pilot: &SourcePilot,
	tokens: &mut dyn TokenSource,
) -> Result<(), SourceParseError> {
	recognize_elr0_with_conflict(&pilot.graph, tokens, None).map_err(|(parse, conflict)| {
		let participants = conflict_participants(pilot, conflict.as_ref());
		let class = match parse.kind {
			ParseErrorKind::ShiftReduceConflict
			| ParseErrorKind::ReduceReduceConflict
			| ParseErrorKind::AmbiguousReduction => Some(SourceConflictClass::Unclassified),
			_ => None,
		};
		SourceParseError { parse, class, participants }
	})
}

fn conflict_participants(
	pilot: &SourcePilot,
	conflict: Option<&RuntimeConflict>,
) -> Vec<SourceConflictParticipant> {
	let mut participants = Vec::new();
	for participant in conflict.into_iter().flat_map(|conflict| &conflict.participants) {
		let item = &participant.item;
		let position = PilotItemPosition {
			state: item.state as usize,
			base: item.is_from_base_item,
			item: item.item_index,
		};
		let Some(origin) = pilot.semantics.action_origins.get(&item.key) else { continue };
		if !pilot.semantics.item_origins.contains_key(&position) {
			continue;
		}
		// Local action-justification alternatives and runtime mapping histories
		// are independent evidence dimensions. Project each action together with
		// each runtime history; equal source projections may deduplicate below,
		// but distinct runtime histories are never flattened before projection.
		for action in pilot.semantics.justifications.alternatives(*origin) {
			let alternatives = participant
				.histories
				.iter()
				.map(|history| {
					let mut entities = pilot.semantics.justifications.entities_for_justification(*action);
					for mapping in history {
						if let Some(origin) = pilot.semantics.mapping_origins.get(mapping) {
							entities.extend(pilot.semantics.justifications.entities(*origin));
						}
					}
					entities.sort();
					entities.dedup();
					SourceHistoryAlternative { entities }
				})
				.collect::<Vec<_>>();
			let mut entities = alternatives
				.iter()
				.flat_map(|alternative| alternative.entities.iter().cloned())
				.collect::<Vec<_>>();
			entities.sort();
			entities.dedup();
			participants.push(SourceConflictParticipant { action: *action, alternatives, entities });
		}
	}
	let mut merged = BTreeMap::<JustificationId, SourceConflictParticipant>::new();
	for participant in participants {
		let entry = merged.entry(participant.action).or_insert_with(|| SourceConflictParticipant {
			action: participant.action,
			alternatives: Vec::new(),
			entities: Vec::new(),
		});
		entry.alternatives.extend(participant.alternatives);
	}
	for participant in merged.values_mut() {
		participant.alternatives.sort_by(|left, right| left.entities.cmp(&right.entities));
		participant.alternatives.dedup();
		participant.entities = participant
			.alternatives
			.iter()
			.flat_map(|alternative| alternative.entities.iter().cloned())
			.collect();
		participant.entities.sort();
		participant.entities.dedup();
	}
	merged.into_values().collect()
}

fn graph_item_key(graph: &PilotGraph, state: usize, base: bool, item: usize) -> GrammarNodeKey {
	let items = if base {
		&graph.states[state].base_items.items
	} else {
		&graph.states[state].closure_items.items
	};
	let key = items[item].key;
	GrammarNodeKey::new(key.rule, key.node)
}

fn matches_symbol(position: &PositionSymbol, symbol: &SimpleSymbol) -> bool {
	match position {
		PositionSymbol::Terminal(name) => symbol.is_terminal() && symbol.name() == name,
		PositionSymbol::Nonterminal { name, .. } => !symbol.is_terminal() && symbol.name() == name,
	}
}

/// Source-aware canonical ELR(1) construction.
///
/// Builds the canonical conflict-free ELR(1) pilot from a lowered source grammar
/// through the same `build_elr_1` used by hand-built nets. This is the parser
/// family the source frontend routes ELR(1)-only grammars such as `E = T*`
/// through, while ELR(0) remains independently available.
pub(crate) fn build_source_elr_1(
	lowered: &LoweredGrammar,
) -> Result<crate::pilot::elr1::pilot::Elr1Build, crate::pilot::elr1::pilot::Elr1ValidationError> {
	crate::pilot::elr1::pilot::build_elr_1(&lowered.grammar)
}

/// Runs the legacy source-aware ELR(1) reference recognizer on a conflict-free pilot.
///
/// Returns the derivation-level parse result; a conflict-free construction is
/// required (a conflicted grammar should be inspected via `build_source_elr_1`).
#[cfg(test)]
pub(crate) fn recognize_source_elr1(
	lowered: &LoweredGrammar,
	tokens: &mut dyn TokenSource,
) -> Result<(), ParseError> {
	recognize_source_elr1_with_observer(lowered, tokens, None)
}

/// Runs source-aware canonical ELR(1) while publishing derivation events.
#[cfg(test)]
pub(crate) fn recognize_source_elr1_with_observer(
	lowered: &LoweredGrammar,
	tokens: &mut dyn TokenSource,
	observer: Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	let build = build_source_elr_1(lowered)
		.map_err(|_| internal_source_elr1("source grammar is not a normalized machine net"))?;
	let pilot =
		build.ready().ok_or_else(|| internal_source_elr1("source grammar is not canonical ELR(1)"))?;
	crate::pilot::elr1::driver::recognize_elr1_reference(pilot, &lowered.grammar, tokens, observer)
}

#[cfg(test)]
fn internal_source_elr1(message: &'static str) -> ParseError {
	ParseError {
		kind: ParseErrorKind::Internal(message.to_string()),
		span: None,
		state_id: 0,
		expected: Vec::new(),
		expected_atoms: Vec::new(),
	}
}

fn pilot_ref(build: &Elr1Build) -> &Elr1Pilot {
	match build {
		Elr1Build::Ready(p) => p.inner(),
		Elr1Build::Conflict(result) => &result.pilot,
	}
}

fn source_pilot_ref<'a>(lowered: &LoweredGrammar, build: &'a Elr1Build) -> &'a Elr1Pilot {
	let pilot = pilot_ref(build);
	assert!(
		lowered.grammar.matches_snapshot(&pilot.grammar_snapshot),
		"source provenance and ELR(1) pilot snapshots do not match"
	);
	pilot
}

/// Source-aware ELR(1) lookahead sidecar (node attribution).
///
/// Maps each real `(GrammarNodeKey, LookaheadAtom)` fact recorded by the
/// canonical pilot to the authored source origin of that candidate node. The
/// atom domain comes from the pilot's grouped `pi`, so the sidecar contains only
/// genuine canonical lookahead facts and never synthesizes extra atoms.
///
/// This is deliberately node attribution, not derivation provenance: it does not
/// explain why the atom occurs in a particular ELR(1) state. Use
/// [`state_local_elr1_lookahead_derivations`] for that.
///
/// The sidecar remains outside canonical pilot/candidate equality.
pub(crate) fn source_lookahead_origins(
	lowered: &LoweredGrammar,
	build: &Elr1Build,
) -> BTreeMap<(GrammarNodeKey, LookaheadAtom), OriginSetId> {
	let pilot = source_pilot_ref(lowered, build);
	let mut out = BTreeMap::new();
	for state in &pilot.states {
		for (node, pi) in &state.candidates {
			let origin = lowered
				.semantics
				.states
				.get(node)
				.or_else(|| lowered.semantics.entries.get(node))
				.expect("source-lowered pilot candidate must have a canonical source origin");
			for atom in pi.iter() {
				out.insert((*node, atom.clone()), *origin);
			}
		}
	}
	out
}

fn position_symbol(lowered: &LoweredGrammar, sym: &SimpleSymbol) -> Option<PositionSymbol> {
	if sym.is_terminal() {
		Some(PositionSymbol::Terminal(sym.name().to_string()))
	} else {
		let entry = lowered.grammar.start_node_key_of(sym)?;
		let source = *lowered.rule_to_source.get(&entry.rule)?;
		Some(PositionSymbol::Nonterminal { name: sym.name().to_string(), target: source })
	}
}

fn edge_origin(
	lowered: &LoweredGrammar,
	from: GrammarNodeKey,
	sym: &SimpleSymbol,
	to: GrammarNodeKey,
) -> Option<OriginSetId> {
	let position = position_symbol(lowered, sym)?;
	lowered.semantics.transitions.get(&(from, position, to)).copied()
}

fn node_source_origin(lowered: &LoweredGrammar, node: GrammarNodeKey) -> OriginSetId {
	lowered
		.semantics
		.states
		.get(&node)
		.or_else(|| lowered.semantics.entries.get(&node))
		.copied()
		.expect("source-lowered node must have a canonical source origin")
}

/// One finite canonical derivation. `causal` is the authored operation that
/// produces this step; `premises` are the unordered facts it requires
/// conjunctively. A repeated causal origin is removed from its own premise set,
/// so recursive traversal collapses to the finite simple-proof domain.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Derivation {
	causal: OriginSetId,
	premises: BTreeSet<OriginSetId>,
}

impl Derivation {
	fn new(causal: OriginSetId, mut premises: BTreeSet<OriginSetId>) -> Self {
		premises.remove(&causal);
		Self { causal, premises }
	}

	fn causes(&self) -> BTreeSet<OriginSetId> {
		let mut causes = self.premises.clone();
		causes.insert(self.causal);
		causes
	}
}

#[derive(Clone, PartialEq, Eq)]
struct Derivs {
	set: BTreeSet<Derivation>,
}

impl Derivs {
	fn new() -> Self { Derivs { set: BTreeSet::new() } }
	fn add(&mut self, d: Derivation) { self.set.insert(d); }
}

/// Derivation-aware, state-local ELR(1) lookahead provenance.
///
/// Maps each pilot `(state, GrammarNodeKey, LookaheadAtom)` control fact to an
/// [`OriginSetId`] that explains *how* that specific lookahead atom arises in
/// that canonical state, rather than merely attributing the node's source. It is
/// keyed by state because the same `(node, atom)` can occur in distinct
/// canonical states for different caller/context derivations; a global union
/// would cross-contaminate those explanations.
///
/// The pass mirrors the actual pilot construction (Breveglieri Alg. 3.1 /
/// `build_elr_1`): the initial activation seeds the axiom entry with EOF; a shift
/// preserves the source candidates' lookahead provenance into the base of the
/// successor state (a convergent shift unions converging histories); closure
/// derives callee-entry atoms from `Ini(return)` (conjoined with the call-edge
/// cause) and propagates the caller's lookahead provenance through a nullable
/// return.
///
/// Derivations are computed over a **finite canonical domain**: a causal origin
/// plus an unordered set of premise origins drawn from the fixed pre-projection
/// source, Ini, and nullable-proof universe. Recursive re-proofs that reuse the
/// same origins collapse to one simple proof, so propagation terminates on
/// semantic stabilization with no guessed round count. Only at the end are the derivation sets projected into
/// `JustificationGraph` OR/AND justifications, so no unbounded justification
/// nesting is ever materialized. Provenance stays outside control equality.
pub(crate) fn state_local_elr1_lookahead_derivations(
	lowered: &LoweredGrammar,
	build: &Elr1Build,
) -> (JustificationGraph, BTreeMap<(usize, GrammarNodeKey, LookaheadAtom), OriginSetId>) {
	let pilot = source_pilot_ref(lowered, build);
	let mut graph = lowered.semantics.justifications.clone();
	let ini = crate::pilot::elr1::analysis::InitialTerminalSets::derive(&lowered.grammar);

	// Whole-net nullability provenance: for each node, an OriginSetId proving
	// WHY that node is language-nullable (reducibility/final source cause, or a
	// call whose callee and return state are both nullable). The boolean
	// nullability premise used by closure/L4 is thus itself a source-cited fact,
	// not an unexplained switch.
	let mut nullable_origin: BTreeMap<GrammarNodeKey, OriginSetId> = BTreeMap::new();
	{
		let nodes: Vec<GrammarNodeKey> = lowered.grammar.node_keys().collect();
		for node in nodes {
			if ini.nullable(node) {
				let mut completing = BTreeSet::new();
				let origin = provenance_nullable(&mut graph, lowered, &ini, &mut completing, node)
					.expect("boolean-nullable node must have a finite source proof");
				let nk = node;
				nullable_origin.insert(nk, origin);
			}
		}
	}

	// Node-level Ini derivation provenance (for the closure clauses
	// `Ini(return)` / `Ini(entry(B))`). Ini is a node-level least fixed point, so
	// a recursive revisit that carries no new terminal contributes no new
	// independent derivation; the simple-path guard is exactly that. The L3
	// nullable-callee continuation clause conjoins the callee's nullability proof
	// as an explicit cause.
	let mut ini_prov: BTreeMap<(GrammarNodeKey, crate::pilot::token::TerminalSymbol), OriginSetId> =
		BTreeMap::new();
	{
		let nodes: Vec<GrammarNodeKey> = lowered.grammar.node_keys().collect();
		for node in nodes {
			for term in ini.ini(&node) {
				let mut completing = BTreeSet::new();
				let origin =
					provenance_ini(&mut graph, lowered, &ini, &nullable_origin, &mut completing, node, term)
						.expect("boolean Ini fact must have a finite source proof");
				ini_prov.insert((node, term.clone()), origin);
			}
		}
	}

	let n = pilot.states.len();
	let empty: Vec<BTreeMap<(GrammarNodeKey, LookaheadAtom), Derivs>> =
		(0..n).map(|_| BTreeMap::new()).collect();
	let mut cur = empty.clone();
	let axiom_entry = lowered.grammar.start_node_key().expect("axiom entry exists");
	let seed_origin = node_source_origin(lowered, axiom_entry);
	cur[pilot.start_state].insert(
		(axiom_entry, LookaheadAtom::EndOfInput),
		Derivs { set: BTreeSet::from([Derivation::new(seed_origin, BTreeSet::new())]) },
	);

	loop {
		let mut next = empty.clone();

		// Initial EOF seed (fixed base) is always present.
		next[pilot.start_state].insert(
			(axiom_entry, LookaheadAtom::EndOfInput),
			Derivs { set: BTreeSet::from([Derivation::new(seed_origin, BTreeSet::new())]) },
		);

		// Base inheritance: each source candidate shifting `tr.symbol` to a base
		// target carries its atom derivations (shift preserves provenance;
		// convergence unions). Self-loop shifts (from == to) are fine because we
		// read `cur` and write `next`.
		#[allow(clippy::needless_range_loop)]
		for si in 0..n {
			for incoming in pilot.transitions.iter().filter(|tr| tr.to == si) {
				for q in pilot.states[incoming.from].candidates.keys().copied().collect::<Vec<_>>() {
					let qn = lowered.grammar.node(q).expect("node must resolve");
					for e in qn.out_edges() {
						if e.symbol() != &incoming.symbol {
							continue;
						}
						let target = e.target();
						let Some(pi) = pilot.states[si].candidates.get(&target) else {
							continue;
						};
						for atom in pi.iter() {
							if let Some(sf) = cur[incoming.from].get(&(q, atom.clone())) {
								let entry = next[si].entry((target, atom.clone())).or_insert_with(Derivs::new);
								for d in &sf.set {
									entry.add(d.clone());
								}
							}
						}
					}
				}
			}
		}

		// Closure: callee-entry Ini + nullable-return caller-lookahead.
		#[allow(clippy::needless_range_loop)]
		for si in 0..n {
			let snapshot: Vec<(GrammarNodeKey, LookaheadAtom, Derivs)> =
				cur[si].iter().map(|((nd, at), f)| (*nd, at.clone(), f.clone())).collect();
			for (q, qatom, qderivs) in snapshot {
				let qn = lowered.grammar.node(q).expect("node must resolve");
				for e in qn.out_edges() {
					if e.symbol().is_terminal() {
						continue;
					}
					let callee =
						lowered.grammar.start_node_key_of(e.symbol()).expect("nonterminal edge must resolve");
					let ret = e.target();
					let edge = edge_origin(lowered, q, e.symbol(), ret)
						.expect("source-lowered call edge must have a semantic origin");
					if !ini.ini(&ret).is_empty() {
						for term in ini.ini(&ret) {
							let ini_cause = *ini_prov
								.get(&(ret, term.clone()))
								.expect("boolean Ini return fact must have a source proof");
							let deriv = Derivation::new(edge, BTreeSet::from([ini_cause]));
							next[si]
								.entry((callee, LookaheadAtom::Terminal(term.clone())))
								.or_insert_with(Derivs::new)
								.add(deriv);
						}
					}
					if ini.nullable(ret) {
						let nullable_return =
							*nullable_origin.get(&ret).expect("boolean-nullable return must have a source proof");
						for d in &qderivs.set {
							// Crossing a nullable return creates a new causal step: the
							// call edge. The complete caller-lookahead derivation and the
							// return state's nullability proof become conjunctive premises;
							// nullability is source-cited evidence, never a hidden boolean gate.
							let mut premises = d.causes();
							premises.insert(nullable_return);
							let d2 = Derivation::new(edge, premises);
							next[si].entry((callee, qatom.clone())).or_insert_with(Derivs::new).add(d2);
						}
					}
				}
			}
		}

		if next == cur {
			cur = next;
			break;
		}
		cur = next;
	}

	// Project the finite derivation sets into JustificationGraph OR/AND
	// justifications (one alternative per distinct derivation; a multi-cause
	// derivation becomes a conjunctive justification over its causes).
	let mut out: BTreeMap<(usize, GrammarNodeKey, LookaheadAtom), OriginSetId> = BTreeMap::new();
	for (si, state) in pilot.states.iter().enumerate() {
		for (node, pi) in &state.candidates {
			for atom in pi.iter() {
				if let Some(f) = cur[si].get(&(*node, atom.clone())) {
					let origin = project_derivations(&mut graph, &f.set);
					out.insert((si, *node, atom.clone()), origin);
				}
			}
		}
	}
	(graph, out)
}

/// Projects finite derivations while retaining causal and premise roles.
fn project_derivations(
	graph: &mut JustificationGraph,
	derivs: &BTreeSet<Derivation>,
) -> OriginSetId {
	let mut ids = Vec::new();
	for d in derivs {
		let alt = graph.derive(d.causal, d.premises.iter().copied());
		ids.extend(graph.alternatives(alt).iter().copied());
	}
	graph.origin_set(ids)
}

/// Whole-net nullability provenance: an OriginSetId explaining why `node` is
/// language-nullable. Either a reducibility/final source cause, or a call edge
/// whose callee and return-state are both nullable (conjoined with the
/// call-edge cause and each side's nullability proof). Mirrors the whole-net
/// nullability law. Each requested root is enumerated with its own simple-path
/// guard: caching a recursive subproof discovered under an ancestor guard would
/// permanently discard alternatives that become valid when that subproof is a
/// root itself.
fn provenance_nullable(
	graph: &mut JustificationGraph,
	lowered: &LoweredGrammar,
	ini: &crate::pilot::elr1::analysis::InitialTerminalSets,
	completing: &mut BTreeSet<GrammarNodeKey>,
	node: GrammarNodeKey,
) -> Option<OriginSetId> {
	if !completing.insert(node) {
		return None;
	}
	let mut alts: Vec<OriginSetId> = Vec::new();
	let grams = lowered.grammar.node(node).expect("node must resolve");
	// Reducible / final cause.
	if grams.payload().is_reducible() {
		alts.push(
			*lowered
				.semantics
				.finals
				.get(&node)
				.expect("source-lowered reducible node must have a final origin"),
		);
	}
	// Call rule: nullable(callee) AND nullable(ret).
	for e in grams.out_edges() {
		if e.symbol().is_terminal() {
			continue;
		}
		let callee =
			lowered.grammar.start_node_key_of(e.symbol()).expect("nonterminal edge must resolve");
		let ret = e.target();
		if ini.nullable(callee) && ini.nullable(ret) {
			let edge = edge_origin(lowered, node, e.symbol(), ret)
				.expect("source-lowered nullable call edge must have a semantic origin");
			let nb = provenance_nullable(graph, lowered, ini, completing, callee);
			let nr = provenance_nullable(graph, lowered, ini, completing, ret);
			if let (Some(nb), Some(nr)) = (nb, nr) {
				alts.push(graph.derive(edge, [nb, nr]));
			}
		}
	}
	completing.remove(&node);
	if alts.is_empty() {
		return None;
	}
	let origin = alts.into_iter().reduce(|acc, o| graph.union_origins(acc, o)).unwrap();
	Some(origin)
}

#[allow(clippy::too_many_arguments)]
fn provenance_ini(
	graph: &mut JustificationGraph,
	lowered: &LoweredGrammar,
	ini: &crate::pilot::elr1::analysis::InitialTerminalSets,
	nullable_origin: &BTreeMap<GrammarNodeKey, OriginSetId>,
	completing: &mut BTreeSet<GrammarNodeKey>,
	node: GrammarNodeKey,
	term: &crate::pilot::token::TerminalSymbol,
) -> Option<OriginSetId> {
	if !completing.insert(node) {
		// A cycle with no base contributes no finite derivation here.
		return None;
	}
	let mut alts: Vec<OriginSetId> = Vec::new();
	let grams = lowered.grammar.node(node).expect("node must resolve");
	// Clause 1: direct terminal contribution.
	for e in grams.out_edges() {
		if e.symbol().is_terminal() && e.symbol().name() == term.name() {
			alts.push(
				edge_origin(lowered, node, e.symbol(), e.target())
					.expect("source-lowered terminal edge must have a semantic origin"),
			);
		}
	}
	// Clauses 2 & 3: callee-entry Ini and nullable continuation (simple paths).
	for e in grams.out_edges() {
		if e.symbol().is_terminal() {
			continue;
		}
		let callee =
			lowered.grammar.start_node_key_of(e.symbol()).expect("nonterminal edge must resolve");
		let ret = e.target();
		let edge = edge_origin(lowered, node, e.symbol(), ret)
			.expect("source-lowered call edge must have a semantic origin");
		if ini.ini(&callee).contains(term) {
			if let Some(prev) =
				provenance_ini(graph, lowered, ini, nullable_origin, completing, callee, term)
			{
				alts.push(graph.derive(edge, [prev]));
			}
		}
		if ini.nullable(callee) && ini.ini(&ret).contains(term) {
			if let Some(prev) =
				provenance_ini(graph, lowered, ini, nullable_origin, completing, ret, term)
			{
				// L3: the nullable-callee continuation retains the callee's
				// nullability proof as an explicit cause.
				let nc =
					*nullable_origin.get(&callee).expect("boolean-nullable callee must have a source proof");
				alts.push(graph.derive(edge, [prev, nc]));
			}
		}
	}
	completing.remove(&node);
	if alts.is_empty() {
		return None;
	}
	let origin = alts.into_iter().reduce(|acc, o| graph.union_origins(acc, o)).unwrap();
	Some(origin)
}

/// Participant-qualified source origin evidence for every canonical ELR(1)
/// conflict (**participant-node attribution**).
///
/// For each conflict, returns the [`OriginSetId`] of each participant canonical
/// node (its authored source origin). For an S/R conflict the single participant
/// is the reducing candidate whose lookahead also shifts the terminal; for R/R
/// and Convergence the participants are the two distinct candidate nodes. This
/// attributes each participant to source while keeping control facts
/// provenance-free. It does NOT explain the offending lookahead or the shift /
/// convergent transition side: use [`source_elr1_conflict_evidence`] for
/// complete conflict provenance.
///
/// Convergence is not reported as a conflict when its source lookaheads are
/// disjoint; that legal case produces no entry here.
pub(crate) fn source_conflict_origins(
	lowered: &LoweredGrammar,
	build: &Elr1Build,
) -> Vec<(crate::pilot::elr1::pilot::Elr1ConflictKind, Vec<OriginSetId>)> {
	let _ = source_pilot_ref(lowered, build);
	build
		.conflicts()
		.iter()
		.map(|c| {
			let origins = c
				.participants
				.iter()
				.map(|node| {
					lowered
						.semantics
						.states
						.get(node)
						.or_else(|| lowered.semantics.entries.get(node))
						.copied()
						.expect("conflict participant must have a canonical source origin")
				})
				.collect::<Vec<_>>();
			(c.kind, origins)
		})
		.collect()
}

/// One participant of a source ELR(1) conflict, with both its authored node
/// origin and the state-local derivation of the exact offending lookahead atom.
pub(crate) struct SourceConflictParticipantEvidence {
	pub(crate) node: GrammarNodeKey,
	pub(crate) node_origin: OriginSetId,
	pub(crate) offending_derivation: OriginSetId,
}

/// One shift/converging transition edge bound to its exact source coordinates,
/// so an origin can never become detached from the edge it explains.
#[allow(dead_code)]
pub(crate) struct SourceShiftEdgeEvidence {
	pub(crate) from: GrammarNodeKey,
	pub(crate) symbol: SimpleSymbol,
	pub(crate) to: GrammarNodeKey,
	pub(crate) origin: OriginSetId,
}

/// The shift side of a conflict, structurally binding origins to their edges.
///
/// - S/R: the offending terminal and each shift transition's edge evidence.
/// - Convergence: the converging symbol, the COMMON TARGET of both converging
///   source candidates, and each converging edge's evidence -- so the relation
///   "distinct sources --same symbol--> same target" is retained, not flattened.
pub(crate) enum SourceConflictShiftEvidence {
	ShiftReduce { terminal: crate::pilot::token::TerminalSymbol, edges: Vec<SourceShiftEdgeEvidence> },
	Convergence { symbol: SimpleSymbol, target: GrammarNodeKey, edges: Vec<SourceShiftEdgeEvidence> },
}

/// Rich source-facing ELR(1) conflict evidence.
///
/// Explains a canonical conflict completely:
/// - the conflict class and the exact offending lookahead atom;
/// - each participant node's authored origin AND the state-local derivation of
///   the offending atom at that participant (so the conflicting lookahead is
///   explained, not just attributed);
/// - the shift side: the shifted terminal's transition source (S/R) or the
///   converging shift symbol and the source cause of each converging edge
///   (convergence). R/R has no shift side.
///
/// This is a companion to canonical control: the raw [`Elr1Conflict`] and pilot
/// equality remain provenance-free.
pub(crate) struct SourceElr1ConflictEvidence {
	pub(crate) kind: crate::pilot::elr1::pilot::Elr1ConflictKind,
	pub(crate) state: usize,
	pub(crate) offending: LookaheadAtom,
	pub(crate) participants: Vec<SourceConflictParticipantEvidence>,
	pub(crate) shift: Option<SourceConflictShiftEvidence>,
}

/// Builds rich source-facing conflict evidence, conjoined with the derivation
/// provenance graph used to interpret its origins.
pub(crate) fn source_elr1_conflict_evidence(
	lowered: &LoweredGrammar,
	build: &Elr1Build,
) -> (JustificationGraph, Vec<SourceElr1ConflictEvidence>) {
	let (graph, deriv) = state_local_elr1_lookahead_derivations(lowered, build);
	let pilot = source_pilot_ref(lowered, build);
	let mut out = Vec::new();
	for c in build.conflicts() {
		let participants = c
			.participants
			.iter()
			.map(|node| {
				let node_origin = node_source_origin(lowered, *node);
				let offending_derivation = deriv
					.get(&(c.state, *node, c.lookahead.clone()))
					.copied()
					.expect("conflict participant must carry the offending atom");
				SourceConflictParticipantEvidence { node: *node, node_origin, offending_derivation }
			})
			.collect();
		let shift = source_shift_side(lowered, pilot, c);
		out.push(SourceElr1ConflictEvidence {
			kind: c.kind,
			state: c.state,
			offending: c.lookahead.clone(),
			participants,
			shift,
		});
	}
	(graph, out)
}

fn source_shift_side(
	lowered: &LoweredGrammar,
	pilot: &Elr1Pilot,
	c: &crate::pilot::elr1::pilot::Elr1Conflict,
) -> Option<SourceConflictShiftEvidence> {
	match c.kind {
		crate::pilot::elr1::pilot::Elr1ConflictKind::ReduceReduce => None,
		crate::pilot::elr1::pilot::Elr1ConflictKind::ShiftReduce => {
			let LookaheadAtom::Terminal(terminal) = &c.lookahead else {
				return None;
			};
			let mut edges = Vec::new();
			let state = pilot.states.get(c.state)?;
			for q in state.candidates.keys() {
				let node = lowered.grammar.node(*q).expect("candidate node must resolve");
				for e in node.out_edges() {
					if e.symbol() == terminal.as_simple() {
						if let Some(origin) = edge_origin(lowered, *q, e.symbol(), e.target()) {
							edges.push(SourceShiftEdgeEvidence {
								from: *q,
								symbol: e.symbol().clone(),
								to: e.target(),
								origin,
							});
						}
					}
				}
			}
			Some(SourceConflictShiftEvidence::ShiftReduce { terminal: terminal.clone(), edges })
		}
		crate::pilot::elr1::pilot::Elr1ConflictKind::Convergence => {
			let symbol = c.symbol.clone()?;
			let first = *c.participants.first()?;
			let target = lowered
				.grammar
				.node(first)
				.expect("participant node must resolve")
				.out_edges()
				.iter()
				.find(|e| e.symbol() == &symbol)
				.map(|e| e.target())?;
			let mut edges = Vec::new();
			for participant in &c.participants {
				let node = lowered.grammar.node(*participant).expect("participant node must resolve");
				for e in node.out_edges() {
					if e.symbol() == &symbol && e.target() == target {
						if let Some(origin) = edge_origin(lowered, *participant, e.symbol(), e.target()) {
							edges.push(SourceShiftEdgeEvidence {
								from: *participant,
								symbol: e.symbol().clone(),
								to: e.target(),
								origin,
							});
						}
					}
				}
			}
			Some(SourceConflictShiftEvidence::Convergence { symbol, target, edges })
		}
	}
}
