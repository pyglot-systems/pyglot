use crate::graph::grammar::NodeId;
use crate::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use crate::graph::symbol::SimpleSymbol;
use std::collections::BTreeMap;

use super::candidate::{
	ComponentCandidate, EntryReason, FinalRecord, PositionState, PositionSymbol,
};

use super::lowering::{LoweringError, reject_nullable_repetition, validate_deterministic};
use super::positions::RelationCause;
use super::resolve::ValidatedGrammarSource;
use super::semantics::{JustificationGraph, OriginSetId, derive_rule, transition_origin};
use super::span::{OccurrenceId, SourceRuleId};

/// Transactional graph publication and snapshot-local, forward-complete source witness.
/// Source artifacts map to generated entries/states; transition and final causes map
/// forward to generated artifacts. Reverse cause indexes are intentionally not stored.
pub(crate) struct LoweredGrammar {
	pub(crate) grammar: BasicGrammar,
	/// Required semantic companion for source-aware construction. `BasicGrammar`
	/// stays structurally generic; source-lowered callers must consume this map.
	pub(super) semantics: LoweringSemantics,
	pub(super) rules: Vec<crate::graph::grammar::RuleId>,
	pub(crate) source_to_rule: BTreeMap<SourceRuleId, crate::graph::grammar::RuleId>,
	pub(super) rule_to_source: BTreeMap<crate::graph::grammar::RuleId, SourceRuleId>,
	pub(crate) entries: BTreeMap<SourceRuleId, GrammarNodeKey>,
	pub(super) entry_origins: BTreeMap<GrammarNodeKey, EntryReason>,
	pub(crate) states: BTreeMap<OccurrenceId, GrammarNodeKey>,
	pub(super) state_origins: BTreeMap<GrammarNodeKey, PositionState>,
	pub(crate) transitions:
		BTreeMap<(GrammarNodeKey, PositionSymbol, GrammarNodeKey), Vec<RelationCause>>,
	pub(super) finals: BTreeMap<GrammarNodeKey, Vec<FinalRecord>>,
}

/// Complete snapshot-local origin mapping for canonical lowering artifacts.
#[derive(Clone, Debug)]
pub(super) struct LoweringSemantics {
	pub(super) justifications: JustificationGraph,
	pub(super) entries: BTreeMap<GrammarNodeKey, OriginSetId>,
	pub(super) states: BTreeMap<GrammarNodeKey, OriginSetId>,
	pub(super) transitions: BTreeMap<(GrammarNodeKey, PositionSymbol, GrammarNodeKey), OriginSetId>,
	pub(super) finals: BTreeMap<GrammarNodeKey, OriginSetId>,
}

impl LoweringSemantics {
	#[allow(clippy::result_large_err, clippy::too_many_arguments)]
	fn validate(
		&self,
		entries: &BTreeMap<SourceRuleId, GrammarNodeKey>,
		entry_origins: &BTreeMap<GrammarNodeKey, EntryReason>,
		states: &BTreeMap<OccurrenceId, GrammarNodeKey>,
		state_origins: &BTreeMap<GrammarNodeKey, PositionState>,
		transitions: &BTreeMap<(GrammarNodeKey, PositionSymbol, GrammarNodeKey), Vec<RelationCause>>,
		finals: &BTreeMap<GrammarNodeKey, Vec<FinalRecord>>,
		source_to_rule: &BTreeMap<SourceRuleId, crate::graph::grammar::RuleId>,
		rule_to_source: &BTreeMap<crate::graph::grammar::RuleId, SourceRuleId>,
	) -> Result<(), LoweringError> {
		if self.entries.len() != entries.len()
			|| self.entries.keys().copied().collect::<Vec<_>>()
				!= entry_origins.keys().copied().collect::<Vec<_>>()
		{
			return Err(LoweringError::SemanticConsistency { operation: "validate entry origins" });
		}
		if self.states.len() != states.len()
			|| self.states.keys().copied().collect::<Vec<_>>()
				!= state_origins.keys().copied().collect::<Vec<_>>()
		{
			return Err(LoweringError::SemanticConsistency { operation: "validate state origins" });
		}
		if self.transitions.keys().ne(transitions.keys()) {
			return Err(LoweringError::SemanticConsistency { operation: "validate transition origins" });
		}
		if self.finals.keys().ne(finals.keys()) {
			return Err(LoweringError::SemanticConsistency { operation: "validate final origins" });
		}
		if source_to_rule.len() != rule_to_source.len()
			|| source_to_rule.iter().any(|(source, rule)| rule_to_source.get(rule) != Some(source))
		{
			return Err(LoweringError::SemanticConsistency { operation: "validate rule mappings" });
		}
		Ok(())
	}
}

/// Publication retains complete diagnostics rather than discarding source evidence.
#[allow(clippy::result_large_err)]
pub(super) fn lower(source: &ValidatedGrammarSource) -> Result<LoweredGrammar, LoweringError> {
	let mut candidates = Vec::new();
	let mut justifications = JustificationGraph::new();
	let mut rule_semantics = Vec::new();
	for (index, rule) in source.rules.iter().enumerate() {
		// Structural validation first: the repeat fold is a boolean pass over the
		// authored tree and materializes no position relation, so it cannot
		// pre-empt the construction stage's cause budget for an operand it only
		// needs to read nullability of.
		reject_nullable_repetition(&rule.name, &rule.expression)?;
		let source_id = SourceRuleId(index);
		let candidate = ComponentCandidate::construct_for(source_id, rule, &source.references)
			.map_err(LoweringError::Candidate)?;
		validate_deterministic(&candidate)?;
		candidates.push(candidate);
		rule_semantics.push(derive_rule(SourceRuleId(index), rule, &mut justifications));
	}
	let mut grammar = BasicGrammar::new();
	let mut rules = Vec::new();
	let mut source_to_rule = BTreeMap::new();
	let mut rule_to_source = BTreeMap::new();
	let mut entries = BTreeMap::new();
	let mut entry_origins = BTreeMap::new();
	let mut states = BTreeMap::new();
	let mut state_origins = BTreeMap::new();
	let mut transitions: BTreeMap<
		(GrammarNodeKey, PositionSymbol, GrammarNodeKey),
		Vec<RelationCause>,
	> = BTreeMap::new();
	let mut finals = BTreeMap::new();
	let mut semantic_entries = BTreeMap::new();
	let mut semantic_states = BTreeMap::new();
	let mut semantic_transitions = BTreeMap::new();
	let mut semantic_finals = BTreeMap::new();
	for (candidate, rule_semantics) in candidates.iter().zip(&rule_semantics) {
		let nt = SimpleSymbol::non_terminal(&candidate.rule_name);
		let entry =
			BasicGrammarNode::new(BasicGrammarNodePayload::new(0, candidate.finals.contains(&0)));
		let rule = BasicGrammarRule::new(nt, entry).map_err(|error| LoweringError::Publication {
			operation: "create rule",
			message: error.to_string(),
		})?;
		let id = grammar.add_rule(rule).map_err(|error| LoweringError::Publication {
			operation: "add rule",
			message: error.to_string(),
		})?;
		rules.push(id);
		let source_id = candidate.source_rule;
		source_to_rule.insert(source_id, id);
		rule_to_source.insert(id, source_id);
		let entry_key = GrammarNodeKey::new(id, NodeId(0));
		entries.insert(source_id, entry_key);
		entry_origins.insert(entry_key, candidate.entry_reason.clone());
		semantic_entries.insert(entry_key, rule_semantics.entry);
		let entry_finals: Vec<_> =
			candidate.final_records.iter().filter(|record| record.state == 0).cloned().collect();
		if !entry_finals.is_empty() {
			finals.insert(entry_key, entry_finals);
			semantic_finals.insert(entry_key, rule_semantics.nullable);
		}
		for (node, state) in candidate.states.iter().enumerate().skip(1) {
			let node_id = u32::try_from(node).map_err(|_| LoweringError::NodeIdOverflow {
				rule: candidate.rule_name.clone(),
				node,
				rule_name_span: candidate.rule_name_span,
			})?;
			grammar
				.add_node(
					id,
					BasicGrammarNode::new(BasicGrammarNodePayload::new(
						node,
						candidate.finals.contains(&node),
					)),
				)
				.map_err(|error| LoweringError::Publication {
					operation: "add node",
					message: error.to_string(),
				})?;
			let occurrence = state.occurrence.ok_or_else(|| LoweringError::Publication {
				operation: "read state origin",
				message: "non-entry state has no occurrence".into(),
			})?;
			let key = GrammarNodeKey::new(id, NodeId(node_id));
			states.insert(occurrence, key);
			state_origins.insert(key, state.clone());
			let origin = rule_semantics.positions.get(&occurrence).copied().ok_or_else(|| {
				LoweringError::Publication {
					operation: "map state origin",
					message: "authored state has no semantic origin".into(),
				}
			})?;
			semantic_states.insert(key, origin);
			let records: Vec<_> =
				candidate.final_records.iter().filter(|record| record.state == node).cloned().collect();
			if !records.is_empty() {
				finals.insert(key, records);
				semantic_finals.insert(key, origin);
			}
		}
		for edge in &candidate.transitions {
			let symbol = match &edge.symbol {
				PositionSymbol::Terminal(x) => SimpleSymbol::terminal(x),
				PositionSymbol::Nonterminal { name, .. } => SimpleSymbol::non_terminal(name),
			};
			let from = u32::try_from(edge.from).map_err(|_| LoweringError::NodeIdOverflow {
				rule: candidate.rule_name.clone(),
				node: edge.from,
				rule_name_span: candidate.rule_name_span,
			})?;
			let to = u32::try_from(edge.to).map_err(|_| LoweringError::NodeIdOverflow {
				rule: candidate.rule_name.clone(),
				node: edge.to,
				rule_name_span: candidate.rule_name_span,
			})?;
			grammar
				.add_edge(
					GrammarNodeKey::new(id, NodeId(from)),
					symbol,
					GrammarNodeKey::new(id, NodeId(to)),
				)
				.map_err(|error| LoweringError::Publication {
					operation: "add edge",
					message: error.to_string(),
				})?;
			let semantic_symbol = edge.symbol.clone();
			transitions
				.entry((
					GrammarNodeKey::new(id, NodeId(from)),
					semantic_symbol,
					GrammarNodeKey::new(id, NodeId(to)),
				))
				.or_default()
				.extend(edge.causes.iter().cloned());
			let origin = transition_origin(
				candidate.source_rule,
				candidate.states[edge.from].occurrence,
				edge.occurrence,
				&edge.causes,
				rule_semantics,
				&mut justifications,
			);
			semantic_transitions.insert(
				(
					GrammarNodeKey::new(id, NodeId(from)),
					edge.symbol.clone(),
					GrammarNodeKey::new(id, NodeId(to)),
				),
				origin,
			);
		}
	}
	let axiom_rule =
		source_to_rule.get(&source.axiom_rule).copied().ok_or_else(|| LoweringError::Publication {
			operation: "map axiom",
			message: "source axiom rule has no published graph rule".into(),
		})?;
	let axiom_symbol = grammar
		.symbol_of_rule(axiom_rule)
		.ok_or_else(|| LoweringError::Publication {
			operation: "map axiom",
			message: "published axiom rule has no graph symbol".into(),
		})?
		.clone();
	let expected_name = source
		.rules
		.get(source.axiom_rule.0)
		.ok_or_else(|| LoweringError::Publication {
			operation: "map axiom",
			message: "source axiom rule is absent".into(),
		})?
		.name
		.clone();
	if axiom_symbol != SimpleSymbol::non_terminal(&expected_name)
		|| grammar.rule_id_of_symbol(&axiom_symbol) != Some(axiom_rule)
	{
		return Err(LoweringError::Publication {
			operation: "verify axiom",
			message: "source axiom, graph rule, and nonterminal symbol disagree".into(),
		});
	}
	grammar.set_axiom(&axiom_symbol).map_err(|error| LoweringError::Publication {
		operation: "set axiom",
		message: error.to_string(),
	})?;
	let semantics = LoweringSemantics {
		justifications,
		entries: semantic_entries,
		states: semantic_states,
		transitions: semantic_transitions,
		finals: semantic_finals,
	};
	semantics.validate(
		&entries,
		&entry_origins,
		&states,
		&state_origins,
		&transitions,
		&finals,
		&source_to_rule,
		&rule_to_source,
	)?;
	Ok(LoweredGrammar {
		grammar,
		semantics,
		rules,
		source_to_rule,
		rule_to_source,
		entries,
		entry_origins,
		states,
		state_origins,
		transitions,
		finals,
	})
}
