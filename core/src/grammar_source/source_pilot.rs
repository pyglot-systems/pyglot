use std::collections::BTreeMap;

use crate::graph::grammar::GrammarNodeKey;
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::driver::recognize_elr0;
use crate::pilot::elr0::builder::build_elr_0;
use crate::pilot::elr0::pilot_graph::PilotGraph;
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
	pub(crate) action_call_origins: BTreeMap<ItemKey, Vec<OriginSetId>>,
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
pub(crate) struct SourceConflictParticipant {
	pub(crate) action: JustificationId,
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
	let mut action_call_origins = BTreeMap::new();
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
					let source_rule = lowered.rule_to_source[&candidate.key.rule];
					let calls = lowered
						.semantics
						.transitions
						.iter()
						.filter_map(|((_, symbol, _), origin)| match symbol {
							PositionSymbol::Nonterminal { target, .. } if *target == source_rule => Some(*origin),
							_ => None,
						})
						.collect::<Vec<_>>();
					if !calls.is_empty() {
						action_call_origins.insert(candidate.key, calls);
					}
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
			action_call_origins,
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
	recognize_elr0(&pilot.graph, tokens, None).map_err(|parse| {
		let participants = conflict_participants(pilot, &parse);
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
	parse: &ParseError,
) -> Vec<SourceConflictParticipant> {
	let state = &pilot.graph.states[parse.state_id as usize];
	let mut participants = Vec::new();
	for item in state
		.base_items
		.items
		.iter()
		.chain(state.closure_items.items.iter())
		.filter(|item| item.key.reducible)
	{
		let Some(origin) = pilot.semantics.action_origins.get(&item.key) else { continue };
		for action in pilot.semantics.justifications.alternatives(*origin) {
			let mut entities = pilot.semantics.justifications.entities_for_justification(*action);
			for caller in pilot.semantics.action_call_origins.get(&item.key).into_iter().flatten() {
				entities.extend(pilot.semantics.justifications.entities(*caller));
			}
			entities.sort();
			entities.dedup();
			participants.push(SourceConflictParticipant { action: *action, entities });
		}
	}
	participants.sort_by_key(|participant| participant.action);
	participants.dedup_by_key(|participant| participant.action);
	participants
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
