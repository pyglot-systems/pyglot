use super::ast::{Expression, ExpressionKind, SourceRule};
use super::positions::{PositionRelations, RelationCause};
use super::resolve::ReferenceTarget;
use super::span::{OccurrenceId, SourceRuleId, Span};
use std::collections::{BTreeMap, BTreeSet};

/// Typed construction or topology failure. Candidate identities are snapshot-local.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CandidateError {
	MissingReferenceTarget { occurrence: OccurrenceId },
	MissingState { occurrence: OccurrenceId },
	SourceRuleMismatch,
	InvalidEntry { entry: usize },
	TransitionOutOfBounds { edge: usize, from: usize, to: usize, state_count: usize },
	TransitionSymbolMismatch { edge: usize, destination: usize },
	TransitionOccurrenceMismatch { edge: usize, destination: usize },
	NonCanonicalTransitionOrder { edge: usize },
	TransitionTopologyMismatch,
	TransitionCauseMismatch { from: usize, to: usize },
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
/// Canonically ordered source-position component with dedicated entry state zero.
///
/// Same-symbol branching may still require the separate lowering determinism gate; canonical
/// reproducibility and machine determinism are different invariants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComponentCandidate {
	pub(super) source_rule: SourceRuleId,
	pub(super) rule_name: String,
	pub(super) rule_name_span: Span,
	pub(super) entry: usize,
	pub(super) entry_reason: EntryReason,
	pub(super) states: Vec<PositionState>,
	pub(super) transitions: Vec<PositionTransition>,
	pub(super) finals: BTreeSet<usize>,
	pub(super) final_records: Vec<FinalRecord>,
}
/// Semantic destination identity: the two label kinds of the local component.
///
/// `Terminal` consumes one terminal atom — a quoted literal or a named target-terminal
/// reference denotes a single terminal identity, never an embedded scanner regular
/// expression. `Nonterminal` is an atomic recursive call: the call position stays atomic
/// even when the callee's language is nullable, because recursive call/return nullability
/// belongs to parser analysis, not to the caller's authored position algebra.
///
/// This is the grammar instantiation of the component-compiler label domain. A lexical
/// instantiation would consume scalar-set atoms and instantiate acyclic fragment
/// references per occurrence — local regular-expression semantics, not calls — so the
/// two label domains must not be conflated in a shared component construction.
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
/// Source identity carried by the synthetic component-entry boundary.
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

/// Source-derived identity that one non-entry candidate state must reproduce exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AuthoredPosition {
	pub(super) occurrence: OccurrenceId,
	pub(super) span: Span,
	pub(super) symbol: PositionSymbol,
	pub(super) reason: StateReason,
}
/// Edge labelled by its destination position's semantic symbol.
///
/// `occurrence` is the authored destination occurrence, while `causes` are the complete
/// source-position first/follow witnesses that explain why the edge exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PositionTransition {
	pub(super) from: usize,
	pub(super) to: usize,
	pub(super) occurrence: OccurrenceId,
	pub(super) symbol: PositionSymbol,
	pub(super) causes: Vec<RelationCause>,
}

/// Source-position reason why a candidate state accepts the authored RHS.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum FinalKind {
	/// An authored position belongs to LAST(root).
	PositionLast,
	/// The synthetic entry accepts because the complete RHS is structurally nullable.
	NullableEntry,
}
/// One final marker with its complete authored last-position or nullable-entry witness set.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct FinalRecord {
	pub(super) state: usize,
	pub(super) kind: FinalKind,
	pub(super) occurrence: Option<OccurrenceId>,
	pub(super) span: Span,
	pub(super) causes: Vec<RelationCause>,
}
impl ComponentCandidate {
	pub(super) fn construct_for(
		source_rule: SourceRuleId,
		rule: &SourceRule,
		references: &[Option<ReferenceTarget>],
	) -> Result<Self, CandidateError> {
		// Lower the authored RHS through source-position semantics rather than by
		// desugaring structural EBNF nodes into helper states/rules. Authored
		// literal/reference leaves become positions; FIRST/FOLLOW define edges;
		// LAST/root-nullability define acceptance; structural operators survive in
		// the attached relation causes.
		let relations = PositionRelations::derive(&rule.expression, references.len());
		let authored_positions = source_positions(rule, references)?;

		// State zero is the synthetic component entry. Every subsequent state is
		// the snapshot-local machine representative of exactly one authored
		// terminal/reference occurrence, in the canonical occurrence order used
		// for reproducible construction.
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

		// OccurrenceId is source identity, not machine-state identity. This bridge
		// maps an authored position into this candidate's snapshot-local state
		// numbering; +1 accounts for the synthetic entry at state zero.
		let state_of = |id| {
			authored_positions
				.binary_search_by_key(&id, |position| position.occurrence)
				.map(|x| x + 1)
				.map_err(|_| CandidateError::MissingState { occurrence: id })
		};

		// The position automaton has exactly two edge sources:
		//   entry -> every FIRST position
		//   position p -> every FOLLOW(p) position
		// Each edge is labelled by its destination position's semantic symbol and
		// carries the source relation causes that justify that edge.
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

		// The vector order is only the canonical publication/construction order;
		// it is not source-language meaning. It makes generated snapshot-local
		// identities and witnesses reproducible for identical source/configuration.
		transitions.sort_by_key(|edge| (edge.from, edge.symbol.clone(), edge.to, edge.occurrence));

		// Acceptance is the source-position dual of transition construction:
		// every LAST position is final, and the synthetic entry is additionally
		// final exactly when the complete authored RHS is structurally nullable.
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
			transitions,
			finals,
			final_records,
		};
		candidate.validate(source_rule, rule, references)?;
		Ok(candidate)
	}
	/// Certifies this candidate against the resolved source rule rather than candidate-local data.
	///
	/// The validator re-derives position descriptors and relations to check the dedicated entry,
	/// one-to-one authored-position states, exact first/follow topology and witnesses, destination
	/// labels and occurrences, exact final witnesses, canonical edge order, and entry/final
	/// reducedness. Numeric identities remain local to this source snapshot. Same-symbol transition
	/// collisions belong to the subsequent lowering determinism gate.
	pub(super) fn validate(
		&self,
		source_rule: SourceRuleId,
		rule: &SourceRule,
		references: &[Option<ReferenceTarget>],
	) -> Result<(), CandidateError> {
		// Candidate metadata is rule-scoped source identity, not decorative naming:
		// validating against a different rule/snapshot would make otherwise plausible
		// state and provenance coordinates refer to the wrong authored construct.
		if self.source_rule != source_rule
			|| self.rule_name != rule.name
			|| self.rule_name_span != rule.name_span
		{
			return Err(CandidateError::SourceRuleMismatch);
		}

		// Validate against independently re-derived source facts, not against a
		// second mutable copy embedded in the candidate. This is what turns the
		// validator from an internal-consistency check into a source-correspondence
		// check.
		let source_positions = source_positions(rule, references)?;
		let relations = PositionRelations::derive(&rule.expression, references.len());
		if self.entry != 0 || self.states.get(self.entry).is_none() {
			return Err(CandidateError::InvalidEntry { entry: self.entry });
		}
		let entry = &self.states[self.entry];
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

		// Establish the candidate-side half of the authored-position bijection.
		// Besides making later source-relation reconstruction possible, this
		// rejects anonymous, duplicate, or symbol-less non-entry states before
		// their identities can be consumed as provenance.
		let mut state_by_occurrence = BTreeMap::new();
		for (index, state) in self.states.iter().enumerate().skip(1) {
			let occurrence = state.occurrence.ok_or(CandidateError::MissingOccurrence { index })?;
			if state.symbol.is_none() {
				return Err(CandidateError::MissingSymbol { index });
			}
			if state_by_occurrence.insert(occurrence, index).is_some() {
				return Err(CandidateError::DuplicateOccurrence { occurrence });
			}
		}
		// StateReason records how a position entered the machine, while PositionSymbol
		// records what the parser sees there. Their categories must agree: rule
		// references are nonterminals; literals and named target-terminal references
		// are terminals, but retain distinct authored reasons.
		for (index, state) in self.states.iter().enumerate().skip(1) {
			match (state.symbol.as_ref(), &state.reason) {
				(Some(PositionSymbol::Terminal(_)), StateReason::AuthoredLiteralPosition)
				| (Some(PositionSymbol::Nonterminal { .. }), StateReason::AuthoredReferencePosition)
				| (Some(PositionSymbol::Terminal(_)), StateReason::AuthoredNamedTerminalReference) => {}
				_ => return Err(CandidateError::StateReasonMismatch { index }),
			}
		}
		// The map above proves uniqueness on the candidate side; this source-derived
		// cardinality/order comparison completes the bijection and checks that no
		// authored position was omitted, invented, or reassigned different
		// occurrence/span/symbol/reason metadata.
		if self.states.len().saturating_sub(1) != source_positions.len() {
			return Err(CandidateError::AuthoredPositionMismatch { index: 0, occurrence: None });
		}
		for (index, (state, authored)) in self.states.iter().skip(1).zip(&source_positions).enumerate()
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

		// A final marker is not merely a state number: it is an acceptance claim
		// with a source witness. Normalize only the cause collection to set
		// semantics while preserving the one-marker-per-final-state contract.
		let mut final_causes: BTreeMap<usize, BTreeSet<RelationCause>> = BTreeMap::new();
		for record in &self.final_records {
			if record.causes.is_empty() {
				return Err(CandidateError::MissingFinalCause { index: record.state });
			}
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

			// One final state has one semantic marker carrying the complete source witness.
			// Cause ordering is representation detail; missing, invented, or duplicate causes
			// are not. Converting to a set validates semantic content without promoting
			// today's Vec order into the architecture contract.
			let causes: BTreeSet<_> = record.causes.iter().cloned().collect();
			if causes.len() != record.causes.len() || final_causes.insert(record.state, causes).is_some()
			{
				return Err(CandidateError::FinalRecordMismatch { state: record.state });
			}
		}
		let record_states: BTreeSet<_> = final_causes.keys().copied().collect();
		if record_states != self.finals {
			return Err(CandidateError::FinalRecordMismatch { state: self.entry });
		}

		// Validate edge-local correspondence before graph traversal. Reachability
		// below may then assume every edge is safe to follow and already names the
		// same authored destination occurrence/symbol as its target state.
		// Canonical ordering is checked separately from same-symbol machine
		// determinism, which belongs to the later lowering gate.
		let mut previous_key = None;
		for (edge_index, edge) in self.transitions.iter().enumerate() {
			if edge.from >= self.states.len() || edge.to >= self.states.len() {
				return Err(CandidateError::TransitionOutOfBounds {
					edge: edge_index,
					from: edge.from,
					to: edge.to,
					state_count: self.states.len(),
				});
			}
			if edge.to == self.entry {
				return Err(CandidateError::TransitionTargetsEntry);
			}
			if self.states[edge.to].occurrence != Some(edge.occurrence) {
				return Err(CandidateError::TransitionOccurrenceMismatch {
					edge: edge_index,
					destination: edge.to,
				});
			}
			if self.states[edge.to].symbol.as_ref() != Some(&edge.symbol) {
				return Err(CandidateError::TransitionSymbolMismatch {
					edge: edge_index,
					destination: edge.to,
				});
			}
			let key = (edge.from, edge.symbol.clone(), edge.to, edge.occurrence);
			if let Some(previous) = &previous_key {
				if previous >= &key {
					return Err(CandidateError::NonCanonicalTransitionOrder { edge: edge_index });
				}
			}
			previous_key = Some(key);
			if edge.causes.is_empty() {
				return Err(CandidateError::MissingTransitionCause { from: edge.from, to: edge.to });
			}
		}

		// Forward closure proves entry-reducedness: every retained candidate state
		// must actually participate in some path beginning at this component's
		// dedicated entry. This is component-local; an entire rule need not be
		// reachable from the grammar axiom.
		let mut reachable = BTreeSet::from([self.entry]);
		let mut changed = true;
		while changed {
			changed = false;
			for edge in &self.transitions {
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

		// Reverse closure from the finals proves co-reducedness: every retained
		// state must lie on at least one path that can complete this component.
		// Cycles are fine; only states with no route to acceptance are dead.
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

		// Reducedness alone misses language-changing omissions such as a repeat back-edge.
		// Re-derive the source-position machine instead of asking whether the candidate is
		// merely a well-formed graph: entry edges are exactly FIRST positions, and every
		// non-entry edge is exactly one authored FOLLOW relation. The occurrence->state map
		// reconnects those source relations to this candidate's snapshot-local state indices.
		let mut expected_transitions = Vec::new();

		// FIRST(root) is exactly the set of positions reachable directly from the
		// synthetic entry. Reconstruct those entry edges from source occurrences,
		// then translate each occurrence into this candidate's snapshot-local state.
		for occurrence in &relations.first_positions {
			let to = *state_by_occurrence
				.get(occurrence)
				.ok_or(CandidateError::MissingState { occurrence: *occurrence })?;
			expected_transitions.push((
				self.entry,
				to,
				*occurrence,
				state_symbol(&self.states, to)?,
				relations.first_causes.get(occurrence).cloned().unwrap_or_default(),
			));
		}

		// FOLLOW is source-occurrence indexed, not candidate-state indexed:
		// follow_positions[p] contains the authored positions that may immediately
		// follow authored occurrence p. Map both source occurrences through
		// state_by_occurrence before comparing with candidate edges, and retain the
		// complete FOLLOW cause set as the edge witness.
		for (from_index, destinations) in relations.follow_positions.iter().enumerate() {
			for occurrence in destinations {
				let from_occurrence = OccurrenceId(from_index);
				let from = *state_by_occurrence
					.get(&from_occurrence)
					.ok_or(CandidateError::MissingState { occurrence: from_occurrence })?;
				let to = *state_by_occurrence
					.get(occurrence)
					.ok_or(CandidateError::MissingState { occurrence: *occurrence })?;
				expected_transitions.push((
					from,
					to,
					*occurrence,
					state_symbol(&self.states, to)?,
					relations.follow_causes.get(&(from_occurrence, *occurrence)).cloned().unwrap_or_default(),
				));
			}
		}
		// Put the independently derived edges into the candidate's canonical
		// representation order only so the exact topology can be compared
		// pairwise. The semantic requirement is no missing or unexplained edge;
		// this Vec order is the reproducible representation, not language meaning.
		expected_transitions
			.sort_by_key(|(from, to, occurrence, symbol, _)| (*from, symbol.clone(), *to, *occurrence));
		if self.transitions.len() != expected_transitions.len() {
			return Err(CandidateError::TransitionTopologyMismatch);
		}
		for (edge, (from, to, occurrence, symbol, causes)) in
			self.transitions.iter().zip(&expected_transitions)
		{
			if (edge.from, edge.to, edge.occurrence, &edge.symbol) != (*from, *to, *occurrence, symbol) {
				return Err(CandidateError::TransitionTopologyMismatch);
			}

			// A transition's witness is semantic set-valued evidence. Construction may choose
			// a deterministic Vec order for reproducibility, but validation cares that the
			// complete source-derived cause set is present exactly once.
			let actual_causes: BTreeSet<_> = edge.causes.iter().cloned().collect();
			if actual_causes.len() != edge.causes.len() || &actual_causes != causes {
				return Err(CandidateError::TransitionCauseMismatch { from: edge.from, to: edge.to });
			}
		}

		// Acceptance is equally source-derived: every authored LAST position is final,
		// and the dedicated entry is final exactly for structurally nullable source.
		// The marker witness must match the complete corresponding source cause set.
		let mut expected_finals = BTreeSet::new();
		let mut expected_final_causes = BTreeMap::new();
		for occurrence in &relations.last_positions {
			let state = *state_by_occurrence
				.get(occurrence)
				.ok_or(CandidateError::MissingState { occurrence: *occurrence })?;
			expected_finals.insert(state);
			expected_final_causes
				.insert(state, relations.last_causes.get(occurrence).cloned().unwrap_or_default());
		}
		if relations.position_nullable {
			expected_finals.insert(self.entry);
			expected_final_causes.insert(self.entry, relations.nullable_causes.clone());
		}
		if self.finals != expected_finals {
			let state =
				self.finals.symmetric_difference(&expected_finals).next().copied().unwrap_or(self.entry);
			return Err(CandidateError::FinalRecordMismatch { state });
		}
		for (state, causes) in expected_final_causes {
			if final_causes.get(&state) != Some(&causes) {
				return Err(CandidateError::FinalRecordMismatch { state });
			}
		}
		Ok(())
	}
}

/// Derives the authoritative terminal/reference positions for construction and validation.
///
/// Structural expression nodes contribute relations and provenance, not states. Resolved
/// references stay atomic positions whose semantic symbol records whether they call a source rule
/// or name a target terminal.
fn source_positions(
	rule: &SourceRule,
	references: &[Option<ReferenceTarget>],
) -> Result<Vec<AuthoredPosition>, CandidateError> {
	let mut expressions = Vec::new();
	collect_positions(&rule.expression, &mut expressions);

	// Canonical occurrence order is used only to assign reproducible snapshot-local
	// state positions; the numeric order itself is not source-language semantics.
	expressions.sort_by_key(|expression| expression.id);
	expressions
		.into_iter()
		.map(|expression| {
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
			Ok(AuthoredPosition { occurrence: expression.id, span: expression.span, symbol, reason })
		})
		.collect()
}

/// Returns the semantic label of a position state.
///
/// The dedicated entry intentionally has no symbol, so it cannot supply an edge label.
fn state_symbol(states: &[PositionState], index: usize) -> Result<PositionSymbol, CandidateError> {
	states
		.get(index)
		.and_then(|state| state.symbol.clone())
		.ok_or(CandidateError::MissingSymbol { index })
}
/// Collects only position-bearing authored leaves.
///
/// Structural EBNF nodes shape FIRST/LAST/FOLLOW relations and provenance; they do not
/// allocate candidate states of their own.
fn collect_positions<'a>(expression: &'a Expression, positions: &mut Vec<&'a Expression>) {
	match &expression.kind {
		ExpressionKind::Literal(_) | ExpressionKind::Reference { .. } => positions.push(expression),
		ExpressionKind::Group(x)
		| ExpressionKind::Optional(x)
		| ExpressionKind::ZeroOrMore(x)
		| ExpressionKind::OneOrMore(x) => collect_positions(x, positions),
		ExpressionKind::Sequence(xs) | ExpressionKind::Alternation(xs) => {
			for x in xs {
				collect_positions(x, positions)
			}
		}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}
