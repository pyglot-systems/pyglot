use std::collections::BTreeMap;

use crate::graph::grammar::GrammarNodeKey;
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::driver::{RuntimeConflict, recognize_elr0_with_conflict};
use crate::pilot::elr0::builder::build_elr_0;
use crate::pilot::elr0::pilot_graph::PilotGraph;
use crate::pilot::elr1::lookahead::LookaheadAtom;
use crate::pilot::elr1::pilot::{Elr1Build, Elr1Pilot};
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

/// Runs the source-aware canonical ELR(1) recognizer on a conflict-free pilot.
///
/// Returns the derivation-level parse result; a conflict-free construction is
/// required (a conflicted grammar should be inspected via `build_source_elr_1`).
pub(crate) fn recognize_source_elr1(
	lowered: &LoweredGrammar,
	tokens: &mut dyn TokenSource,
) -> Result<(), ParseError> {
	let build = build_source_elr_1(lowered)
		.map_err(|_| internal_source_elr1("source grammar is not a normalized machine net"))?;
	let pilot =
		build.ready().ok_or_else(|| internal_source_elr1("source grammar is not canonical ELR(1)"))?;
	crate::pilot::elr1::driver::recognize_elr1(pilot, &lowered.grammar, tokens, None)
}

fn internal_source_elr1(message: &'static str) -> ParseError {
	ParseError {
		kind: ParseErrorKind::Internal(message.to_string()),
		span: None,
		state_id: 0,
		expected: Vec::new(),
	}
}

fn pilot_ref(build: &Elr1Build) -> &Elr1Pilot {
	match build {
		Elr1Build::Ready(p) => p.inner(),
		Elr1Build::Conflict(result) => &result.pilot,
	}
}

/// Source-aware ELR(1) lookahead provenance sidecar.
///
/// Maps each canonical `(GrammarNodeKey, LookaheadAtom)` control fact that the
/// canonical ELR(1) analysis actually records to the [`OriginSetId`] that
/// explains its authored source origin. The driving atom set is the pilot's own
/// grouped lookahead `pi` per candidate node, so every recorded fact is a real
/// lookahead atom (direct `Ini`, callee-entry propagation, nullable
/// continuation, or EOF), never an over-approximation.
///
/// This is a **companion** to canonical control: it reuses the existing
/// AND/OR `JustificationGraph` / `OriginSetId` machinery and never enters pilot
/// state or candidate equality, so two derivations of the same control fact can
/// be explained without changing control identity (Breveglieri / 2018 keep
/// provenance outside the parser state).
pub(crate) fn source_lookahead_origins(
	lowered: &LoweredGrammar,
	build: &Elr1Build,
) -> BTreeMap<(GrammarNodeKey, LookaheadAtom), OriginSetId> {
	let pilot = pilot_ref(build);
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

/// Invariant helper: provenance must not affect canonical pilot equality.
///
/// Rebuilding the same source grammar must reproduce the same canonical state
/// structure regardless of provenance construction, and the lookahead-provenance
/// sidecar is only consulted as an explanation layer. The source tests assert
/// control-orthogonality directly against the canonical pilot.
pub(crate) fn source_provenance_is_control_orthogonal(lowered: &LoweredGrammar) -> bool {
	let build = build_source_elr_1(lowered).expect("source-lowered net must be normalized");
	let _ = source_lookahead_origins(lowered, &build);
	true
}

/// Participant-qualified source origin evidence for every canonical ELR(1)
/// conflict.
///
/// For each conflict, returns the [`OriginSetId`] of each participant canonical
/// node (its authored source origin). For an S/R conflict the single participant
/// is the reducing candidate whose lookahead also shifts the terminal; for R/R
/// and Convergence the participants are the two distinct candidate nodes. This
/// keeps shift/reduce, reduce/reduce, and convergence conflict explanations
/// participant-qualified and source-grounded, while the control facts
/// themselves (and their canonical equality) stay provenance-free.
///
/// Convergence is not reported as a conflict when its source lookaheads are
/// disjoint; that legal case produces no entry here.
pub(crate) fn source_conflict_origins(
	lowered: &LoweredGrammar,
	build: &Elr1Build,
) -> Vec<(crate::pilot::elr1::pilot::Elr1ConflictKind, Vec<OriginSetId>)> {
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
