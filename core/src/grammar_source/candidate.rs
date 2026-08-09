use super::ast::{Expression, ExpressionKind, SourceRule};
use super::positions::{PositionRelations, RelationCause};
use super::resolve::ReferenceTarget;
use super::span::{OccurrenceId, SourceRuleId, Span};
use std::collections::BTreeSet;

/// Typed construction or topology failure. Candidate identities are snapshot-local.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CandidateError {
	MissingReferenceTarget { occurrence: OccurrenceId },
	MissingState { occurrence: OccurrenceId },
	InvalidEntry { entry: usize },
	TransitionOutOfBounds { edge: usize, from: usize, to: usize, state_count: usize },
	TransitionSymbolMismatch { edge: usize, destination: usize },
	NondeterministicTransitionOrder { edge: usize },
	FinalRecordMismatch { state: usize },
	TransitionTargetsEntry,
	NoFinal,
	FinalOutOfBounds { index: usize },
	UnreachableState { index: usize },
	DeadState { index: usize },
	MissingOccurrence { index: usize },
	MissingSymbol { index: usize },
	DuplicateOccurrence { occurrence: OccurrenceId },
	MissingTransitionCause { from: usize, to: usize },
	MissingFinalCause { index: usize },
	AuthoredPositionMismatch { index: usize, occurrence: Option<OccurrenceId> },
	StateReasonMismatch { index: usize },
}
/// Deterministic source-position component with dedicated entry state zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComponentCandidate {
	pub(super) source_rule: SourceRuleId,
	pub(super) rule_name: String,
	pub(super) rule_name_span: Span,
	pub(super) entry: usize,
	pub(super) entry_reason: EntryReason,
	pub(super) states: Vec<PositionState>,
	pub(super) authored_positions: Vec<AuthoredPosition>,
	pub(super) transitions: Vec<PositionTransition>,
	pub(super) finals: BTreeSet<usize>,
	pub(super) final_records: Vec<FinalRecord>,
}
/// Semantic destination identity.
///
/// Terminal spelling never collides with a nonterminal, and nonterminal identity includes its
/// resolved source-rule target rather than relying on the authored name alone.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum PositionSymbol {
	Terminal(String),
	Nonterminal { name: String, target: SourceRuleId },
}
/// Dedicated entry and authored-position generation reasons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StateReason {
	DedicatedEntry,
	AuthoredLiteralPosition,
	AuthoredReferencePosition,
	AuthoredNamedTerminalReference,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EntryReason {
	pub(super) source_rule: SourceRuleId,
	pub(super) span: Span,
}
/// One state for each authored literal/reference, plus the unlabelled entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PositionState {
	pub(super) occurrence: Option<OccurrenceId>,
	pub(super) span: Span,
	pub(super) symbol: Option<PositionSymbol>,
	pub(super) reason: StateReason,
}

/// Source-side descriptor retained independently of generated state storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AuthoredPosition {
	pub(super) occurrence: OccurrenceId,
	pub(super) span: Span,
	pub(super) symbol: PositionSymbol,
	pub(super) reason: StateReason,
}
/// Edge labelled by its destination position's semantic symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PositionTransition {
	pub(super) from: usize,
	pub(super) to: usize,
	pub(super) occurrence: OccurrenceId,
	pub(super) symbol: PositionSymbol,
	pub(super) causes: Vec<RelationCause>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum FinalKind {
	PositionLast,
	NullableEntry,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct FinalRecord {
	pub(super) state: usize,
	pub(super) kind: FinalKind,
	pub(super) occurrence: Option<OccurrenceId>,
	pub(super) span: Span,
	pub(super) causes: Vec<RelationCause>,
}
impl ComponentCandidate {
	pub(super) fn construct(
		rule: &SourceRule,
		references: &[Option<ReferenceTarget>],
	) -> Result<Self, CandidateError> {
		Self::construct_for(SourceRuleId(0), rule, references)
	}
	pub(super) fn construct_for(
		source_rule: SourceRuleId,
		rule: &SourceRule,
		references: &[Option<ReferenceTarget>],
	) -> Result<Self, CandidateError> {
		let relations = PositionRelations::derive(&rule.expression, references.len());
		let mut occurrences = Vec::new();
		collect_positions(&rule.expression, &mut occurrences);
		occurrences.sort_by_key(|x| x.id);
		let mut authored_positions = Vec::new();
		for expression in &occurrences {
			let (symbol, reason) = match &expression.kind {
				ExpressionKind::Literal(value) => {
					(PositionSymbol::Terminal(value.clone()), StateReason::AuthoredLiteralPosition)
				}
				ExpressionKind::Reference { name, .. } => {
					match references.get(expression.id.0).and_then(|target| *target) {
						Some(ReferenceTarget::Rule(target)) => (
							PositionSymbol::Nonterminal { name: name.clone(), target },
							StateReason::AuthoredReferencePosition,
						),
						Some(ReferenceTarget::Terminal) => {
							(PositionSymbol::Terminal(name.clone()), StateReason::AuthoredNamedTerminalReference)
						}
						None => {
							return Err(CandidateError::MissingReferenceTarget { occurrence: expression.id });
						}
					}
				}
				_ => return Err(CandidateError::MissingState { occurrence: expression.id }),
			};
			authored_positions.push(AuthoredPosition {
				occurrence: expression.id,
				span: expression.span,
				symbol,
				reason,
			});
		}
		let mut states = vec![PositionState {
			occurrence: None,
			span: rule.name_span,
			symbol: None,
			reason: StateReason::DedicatedEntry,
		}];
		states.extend(authored_positions.iter().cloned().map(|position| PositionState {
			occurrence: Some(position.occurrence),
			span: position.span,
			symbol: Some(position.symbol),
			reason: position.reason,
		}));
		let state_of = |id| {
			occurrences
				.binary_search_by_key(&id, |x| x.id)
				.map(|x| x + 1)
				.map_err(|_| CandidateError::MissingState { occurrence: id })
		};
		let mut transitions = Vec::new();
		for position in &relations.first_positions {
			let to = state_of(*position)?;
			let symbol = state_symbol(&states, to)?;
			transitions.push(PositionTransition {
				from: 0,
				to,
				occurrence: *position,
				symbol,
				causes: relations
					.first_causes
					.get(position)
					.into_iter()
					.flat_map(|causes| causes.iter().cloned())
					.collect(),
			});
		}
		for (from, destinations) in relations.follow_positions.iter().enumerate() {
			for destination in destinations {
				let to = state_of(*destination)?;
				let symbol = state_symbol(&states, to)?;
				transitions.push(PositionTransition {
					from: state_of(OccurrenceId(from))?,
					to,
					occurrence: *destination,
					symbol,
					causes: relations
						.follow_causes
						.get(&(OccurrenceId(from), *destination))
						.into_iter()
						.flat_map(|causes| causes.iter().cloned())
						.collect(),
				});
			}
		}
		transitions.sort_by_key(|edge| (edge.from, edge.symbol.clone(), edge.to, edge.occurrence));
		let mut finals = BTreeSet::new();
		let mut final_records = Vec::new();
		for position in &relations.last_positions {
			let state = state_of(*position)?;
			let causes: Vec<_> = relations
				.last_causes
				.get(position)
				.into_iter()
				.flat_map(|causes| causes.iter().cloned())
				.collect();
			if causes.is_empty() {
				return Err(CandidateError::MissingFinalCause { index: state });
			}
			finals.insert(state);
			final_records.push(FinalRecord {
				state,
				kind: FinalKind::PositionLast,
				occurrence: Some(*position),
				span: states.get(state).ok_or(CandidateError::MissingState { occurrence: *position })?.span,
				causes,
			});
		}
		if relations.position_nullable {
			let causes: Vec<_> = relations.nullable_causes.iter().cloned().collect();
			if causes.is_empty() {
				return Err(CandidateError::MissingFinalCause { index: 0 });
			}
			finals.insert(0);
			final_records.push(FinalRecord {
				state: 0,
				kind: FinalKind::NullableEntry,
				occurrence: None,
				span: rule.name_span,
				causes,
			});
		}
		let candidate = Self {
			source_rule,
			rule_name: rule.name.clone(),
			rule_name_span: rule.name_span,
			entry: 0,
			entry_reason: EntryReason { source_rule, span: rule.name_span },
			states,
			authored_positions,
			transitions,
			finals,
			final_records,
		};
		candidate.validate()?;
		Ok(candidate)
	}
	/// Checks entry isolation, bounds, reachability, co-reachability, and state origins.
	pub(super) fn validate(&self) -> Result<(), CandidateError> {
		if self.entry != 0 || self.states.get(self.entry).is_none() {
			return Err(CandidateError::InvalidEntry { entry: self.entry });
		}
		let entry =
			self.states.get(self.entry).ok_or(CandidateError::InvalidEntry { entry: self.entry })?;
		if entry.occurrence.is_some()
			|| entry.symbol.is_some()
			|| entry.reason != StateReason::DedicatedEntry
			|| entry.span != self.rule_name_span
			|| self.entry_reason.source_rule != self.source_rule
			|| self.entry_reason.span != self.rule_name_span
		{
			return Err(CandidateError::InvalidEntry { entry: self.entry });
		}
		if self.finals.is_empty() {
			return Err(CandidateError::NoFinal);
		}
		let record_states: BTreeSet<_> = self.final_records.iter().map(|record| record.state).collect();
		if record_states != self.finals
			|| self
				.final_records
				.iter()
				.any(|record| record.state >= self.states.len() || record.causes.is_empty())
		{
			return Err(CandidateError::FinalRecordMismatch { state: self.entry });
		}
		let unique_records: BTreeSet<_> = self.final_records.iter().cloned().collect();
		if unique_records.len() != self.final_records.len() {
			return Err(CandidateError::FinalRecordMismatch { state: self.entry });
		}
		for record in &self.final_records {
			let state = self
				.states
				.get(record.state)
				.ok_or(CandidateError::FinalRecordMismatch { state: record.state })?;
			let valid = match record.kind {
				FinalKind::PositionLast => {
					record.occurrence == state.occurrence
						&& record.occurrence.is_some()
						&& record.span == state.span
				}
				FinalKind::NullableEntry => {
					record.state == self.entry
						&& record.occurrence.is_none()
						&& record.span == self.rule_name_span
				}
			};
			if !valid {
				return Err(CandidateError::FinalRecordMismatch { state: record.state });
			}
		}
		let mut seen = BTreeSet::new();
		for (index, state) in self.states.iter().enumerate().skip(1) {
			let occurrence = state.occurrence.ok_or(CandidateError::MissingOccurrence { index })?;
			if state.symbol.is_none() {
				return Err(CandidateError::MissingSymbol { index });
			}
			if !seen.insert(occurrence) {
				return Err(CandidateError::DuplicateOccurrence { occurrence });
			}
		}
		for (index, state) in self.states.iter().enumerate().skip(1) {
			match (state.symbol.as_ref(), &state.reason) {
				(Some(PositionSymbol::Terminal(_)), StateReason::AuthoredLiteralPosition)
				| (Some(PositionSymbol::Nonterminal { .. }), StateReason::AuthoredReferencePosition)
				| (Some(PositionSymbol::Terminal(_)), StateReason::AuthoredNamedTerminalReference) => {}
				_ => return Err(CandidateError::StateReasonMismatch { index }),
			}
		}
		if self.states.len().saturating_sub(1) != self.authored_positions.len() {
			return Err(CandidateError::AuthoredPositionMismatch { index: 0, occurrence: None });
		}
		for (index, (state, authored)) in
			self.states.iter().skip(1).zip(&self.authored_positions).enumerate()
		{
			if state.occurrence != Some(authored.occurrence)
				|| state.span != authored.span
				|| state.symbol.as_ref() != Some(&authored.symbol)
				|| state.reason != authored.reason
			{
				return Err(CandidateError::AuthoredPositionMismatch {
					index: index + 1,
					occurrence: state.occurrence,
				});
			}
		}
		for final_state in &self.finals {
			if *final_state >= self.states.len() {
				return Err(CandidateError::FinalOutOfBounds { index: *final_state });
			}
		}
		let mut reachable = BTreeSet::from([self.entry]);
		let mut changed = true;
		while changed {
			changed = false;
			let mut previous: Option<&PositionTransition> = None;
			for (edge_index, edge) in self.transitions.iter().enumerate() {
				if edge.from >= self.states.len() || edge.to >= self.states.len() {
					return Err(CandidateError::TransitionOutOfBounds {
						edge: edge_index,
						from: edge.from,
						to: edge.to,
						state_count: self.states.len(),
					});
				}
				if self.states.get(edge.to).and_then(|state| state.symbol.as_ref()) != Some(&edge.symbol) {
					return Err(CandidateError::TransitionSymbolMismatch {
						edge: edge_index,
						destination: edge.to,
					});
				}
				if let Some(previous) = previous {
					if (previous.from, previous.symbol.clone(), previous.to, previous.occurrence)
						> (edge.from, edge.symbol.clone(), edge.to, edge.occurrence)
					{
						return Err(CandidateError::NondeterministicTransitionOrder { edge: edge_index });
					}
				}
				previous = Some(edge);
				if edge.to == self.entry {
					return Err(CandidateError::TransitionTargetsEntry);
				}
				if edge.causes.is_empty() {
					return Err(CandidateError::MissingTransitionCause { from: edge.from, to: edge.to });
				}
				if reachable.contains(&edge.from) && reachable.insert(edge.to) {
					changed = true;
				}
			}
		}
		for index in 0..self.states.len() {
			if !reachable.contains(&index) {
				return Err(CandidateError::UnreachableState { index });
			}
		}
		let mut live = self.finals.clone();
		changed = true;
		while changed {
			changed = false;
			for edge in &self.transitions {
				if live.contains(&edge.to) && live.insert(edge.from) {
					changed = true;
				}
			}
		}
		for index in 0..self.states.len() {
			if !live.contains(&index) {
				return Err(CandidateError::DeadState { index });
			}
		}
		Ok(())
	}
}

fn state_symbol(states: &[PositionState], index: usize) -> Result<PositionSymbol, CandidateError> {
	states
		.get(index)
		.and_then(|state| state.symbol.clone())
		.ok_or(CandidateError::MissingSymbol { index })
}
fn collect_positions<'a>(expression: &'a Expression, positions: &mut Vec<&'a Expression>) {
	match &expression.kind {
		ExpressionKind::Literal(_) | ExpressionKind::Reference { .. } => positions.push(expression),
		ExpressionKind::Group(x)
		| ExpressionKind::Optional(x)
		| ExpressionKind::Repeat(x)
		| ExpressionKind::OneOrMore(x) => collect_positions(x, positions),
		ExpressionKind::Sequence(xs) | ExpressionKind::Alternative(xs) => {
			for x in xs {
				collect_positions(x, positions)
			}
		}
	}
}
