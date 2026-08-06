use crate::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use crate::graph::symbol::SimpleSymbol;
use crate::pilot::types::NodeId;
use std::collections::BTreeMap;

use super::candidate::{
	ComponentCandidate, EntryReason, FinalRecord, PositionState, PositionSymbol,
};

use super::lowering::{LoweringError, reject_nullable_repetition, validate_deterministic};
use super::positions::RelationCause;
use super::resolve::ValidatedGrammarSource;
use super::span::{OccurrenceId, SourceRuleId};

/// Transactional graph publication and snapshot-local, forward-complete source witness.
/// Source artifacts map to generated entries/states; transition and final causes map
/// forward to generated artifacts. Reverse cause indexes are intentionally not stored.
pub(super) struct LoweredGrammar {
	pub(super) grammar: BasicGrammar,
	pub(super) rules: Vec<crate::pilot::types::RuleId>,
	pub(super) source_to_rule: BTreeMap<SourceRuleId, crate::pilot::types::RuleId>,
	pub(super) rule_to_source: BTreeMap<crate::pilot::types::RuleId, SourceRuleId>,
	pub(super) entries: BTreeMap<SourceRuleId, GrammarNodeKey>,
	pub(super) entry_origins: BTreeMap<GrammarNodeKey, EntryReason>,
	pub(super) states: BTreeMap<OccurrenceId, GrammarNodeKey>,
	pub(super) state_origins: BTreeMap<GrammarNodeKey, PositionState>,
	pub(super) transitions:
		BTreeMap<(GrammarNodeKey, PositionSymbol, GrammarNodeKey), Vec<RelationCause>>,
	pub(super) finals: BTreeMap<GrammarNodeKey, Vec<FinalRecord>>,
}

/// Publication retains complete diagnostics rather than discarding source evidence.
#[allow(clippy::result_large_err)]
pub(super) fn lower(source: &ValidatedGrammarSource) -> Result<LoweredGrammar, LoweringError> {
	let mut candidates = Vec::new();
	for (index, rule) in source.rules.iter().enumerate() {
		reject_nullable_repetition(&rule.name, &rule.expression, source.references.len())?;
		let source_id = SourceRuleId(index);
		let candidate = ComponentCandidate::construct_for(source_id, rule, &source.references)
			.map_err(LoweringError::Candidate)?;
		validate_deterministic(&candidate)?;
		candidates.push(candidate);
	}
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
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
	for candidate in &candidates {
		let nt = SimpleSymbol::non_terminal(&candidate.rule_name);
		let entry = BasicGrammarNode::new(BasicGrammarNodePayload::new(
			nt.clone(),
			0,
			candidate.finals.contains(&0),
		));
		let rule = BasicGrammarRule::new(&candidate.rule_name, entry).map_err(|error| {
			LoweringError::Publication { operation: "create rule", message: error.to_string() }
		})?;
		let id = grammar.add_rule(&nt, rule).map_err(|error| LoweringError::Publication {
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
		let entry_finals: Vec<_> =
			candidate.final_records.iter().filter(|record| record.state == 0).cloned().collect();
		if !entry_finals.is_empty() {
			finals.insert(entry_key, entry_finals);
		}
		for (node, state) in candidate.states.iter().enumerate().skip(1) {
			let node_id = u32::try_from(node)
				.map_err(|_| LoweringError::NodeIdOverflow { rule: candidate.rule_name.clone(), node })?;
			grammar
				.add_node(
					id,
					BasicGrammarNode::new(BasicGrammarNodePayload::new(
						nt.clone(),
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
			let records: Vec<_> =
				candidate.final_records.iter().filter(|record| record.state == node).cloned().collect();
			if !records.is_empty() {
				finals.insert(key, records);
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
			})?;
			let to = u32::try_from(edge.to).map_err(|_| LoweringError::NodeIdOverflow {
				rule: candidate.rule_name.clone(),
				node: edge.to,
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
	Ok(LoweredGrammar {
		grammar,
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
