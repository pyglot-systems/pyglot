use super::super::candidate::{
	CandidateError, ComponentCandidate, FinalKind, PositionSymbol, StateReason,
};
use super::super::parse_and_resolve;
use super::super::resolve::ValidatedGrammarSource;
use super::super::span::{OccurrenceId, SourceRuleId};

fn candidate_fixture(text: &str) -> (ValidatedGrammarSource, ComponentCandidate) {
	let source = parse_and_resolve(text).unwrap();
	let candidate =
		ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
			.unwrap();
	(source, candidate)
}

fn validate(
	candidate: &ComponentCandidate,
	source: &ValidatedGrammarSource,
) -> Result<(), CandidateError> {
	candidate.validate(SourceRuleId(0), &source.rules[0], &source.references)
}

#[test]
fn candidate_has_dedicated_entry_and_destination_labelled_topology() {
	let source = parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap();
	let candidate =
		ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
			.unwrap();
	assert_eq!(candidate.entry, 0);
	assert_eq!(candidate.states.len(), 3);
	assert_eq!(candidate.transitions.len(), 2);
	assert!(candidate.transitions.iter().all(|edge| edge.to != candidate.entry));
	assert_eq!(candidate.finals.iter().copied().collect::<Vec<_>>(), vec![2]);
}

#[test]
fn nullable_candidate_marks_its_entry_final() {
	let source = parse_and_resolve("axiom A; A = \"a\"?;").unwrap();
	let candidate =
		ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
			.unwrap();
	assert!(candidate.finals.contains(&candidate.entry));
}

#[test]
fn candidate_retains_exact_position_and_final_provenance() {
	let source = parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap();
	let candidate = ComponentCandidate::construct_for(
		super::super::span::SourceRuleId(0),
		&source.rules[0],
		&source.references,
	)
	.unwrap();
	assert_eq!(candidate.entry_reason.source_rule, super::super::span::SourceRuleId(0));
	assert_eq!(candidate.states[0].reason, StateReason::DedicatedEntry);
	assert_eq!(candidate.states[1].reason, StateReason::AuthoredLiteralPosition);
	assert_eq!(candidate.states[2].reason, StateReason::AuthoredLiteralPosition);
	assert_eq!(
		candidate
			.transitions
			.iter()
			.map(|edge| (&edge.from, &edge.to, &edge.symbol))
			.collect::<Vec<_>>(),
		vec![
			(&0, &1, &PositionSymbol::Terminal("a".into())),
			(&1, &2, &PositionSymbol::Terminal("b".into()))
		]
	);
	assert_eq!(candidate.final_records.len(), 1);
	assert_eq!(candidate.final_records[0].kind, FinalKind::PositionLast);
	assert_eq!(candidate.final_records[0].occurrence, candidate.states[2].occurrence);
	assert_eq!(candidate.final_records[0].span, candidate.states[2].span);
}

#[test]
fn candidate_construction_is_reproducible() {
	let source = parse_and_resolve("axiom A; A = (\"a\" | \"b\")+ \"c\"?;").unwrap();
	let first =
		ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
			.unwrap();
	let second =
		ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
			.unwrap();
	assert_eq!(first, second);
}

#[test]
fn malformed_candidates_report_typed_invariant_errors() {
	let (source, base) = candidate_fixture("axiom A; A = \"a\" \"b\";");
	let mut candidate = base.clone();
	candidate.transitions[0].to = 99;
	assert!(matches!(
		validate(&candidate, &source),
		Err(CandidateError::TransitionOutOfBounds { .. })
	));
	let mut candidate = base.clone();
	candidate.transitions[0].symbol = PositionSymbol::Terminal("wrong".into());
	assert!(matches!(
		validate(&candidate, &source),
		Err(CandidateError::TransitionSymbolMismatch { .. })
	));
	let mut candidate = base.clone();
	candidate.final_records.clear();
	assert!(matches!(validate(&candidate, &source), Err(CandidateError::FinalRecordMismatch { .. })));
	let mut candidate = base.clone();
	candidate.states[1].span = candidate.states[2].span;
	assert!(matches!(
		validate(&candidate, &source),
		Err(CandidateError::AuthoredPositionMismatch { .. })
	));
	let mut candidate = base.clone();
	candidate.states[1].reason = StateReason::AuthoredReferencePosition;
	assert!(matches!(validate(&candidate, &source), Err(CandidateError::StateReasonMismatch { .. })));
	let mut candidate = base;
	candidate.transitions.swap(0, 1);
	assert!(matches!(
		validate(&candidate, &source),
		Err(CandidateError::NonCanonicalTransitionOrder { .. })
	));
}

#[test]
fn candidate_rule_identity_is_source_validated() {
	let source = parse_and_resolve("axiom B; A = \"a\"; B = A;").unwrap();
	let candidate =
		ComponentCandidate::construct_for(SourceRuleId(1), &source.rules[1], &source.references)
			.unwrap();
	assert!(candidate.validate(SourceRuleId(1), &source.rules[1], &source.references).is_ok());
	assert_eq!(candidate.source_rule, SourceRuleId(1));
	assert_eq!(candidate.entry_reason.source_rule, SourceRuleId(1));

	let (source, base) = candidate_fixture("axiom A; A = \"a\";");
	let mut candidate = base.clone();
	candidate.rule_name = "wrong".into();
	assert_eq!(validate(&candidate, &source), Err(CandidateError::SourceRuleMismatch));

	let mut candidate = base.clone();
	candidate.source_rule = SourceRuleId(1);
	candidate.entry_reason.source_rule = SourceRuleId(1);
	assert_eq!(validate(&candidate, &source), Err(CandidateError::SourceRuleMismatch));

	let mut candidate = base;
	candidate.rule_name_span = candidate.states[1].span;
	candidate.states[0].span = candidate.rule_name_span;
	candidate.entry_reason.span = candidate.rule_name_span;
	assert_eq!(validate(&candidate, &source), Err(CandidateError::SourceRuleMismatch));
}

#[test]
fn entry_and_edge_malformed_shapes_are_rejected() {
	let (source, base) = candidate_fixture("axiom A; A = \"a\" \"b\";");
	let mut candidate = base.clone();
	candidate.entry = 1;
	assert_eq!(validate(&candidate, &source), Err(CandidateError::InvalidEntry { entry: 1 }));
	let mut candidate = base.clone();
	candidate.states[0].occurrence = candidate.states[1].occurrence;
	assert_eq!(validate(&candidate, &source), Err(CandidateError::InvalidEntry { entry: 0 }));
	let mut candidate = base.clone();
	candidate.transitions[0].from = 99;
	assert!(matches!(
		validate(&candidate, &source),
		Err(CandidateError::TransitionOutOfBounds { edge: 0, from: 99, .. })
	));
	let mut candidate = base.clone();
	candidate.transitions[0].to = 0;
	assert_eq!(validate(&candidate, &source), Err(CandidateError::TransitionTargetsEntry));
	let mut candidate = base.clone();
	candidate.transitions[0].occurrence = candidate.states[2].occurrence.unwrap();
	assert_eq!(
		validate(&candidate, &source),
		Err(CandidateError::TransitionOccurrenceMismatch { edge: 0, destination: 1 })
	);
	let mut candidate = base;
	candidate.transitions[0].causes.clear();
	assert!(matches!(
		validate(&candidate, &source),
		Err(CandidateError::MissingTransitionCause { from: 0, to: 1 })
	));
}

#[test]
fn final_bounds_and_acceptance_witnesses_are_validated() {
	let (source, base) = candidate_fixture("axiom A; A = \"a\" \"b\";");
	let mut candidate = base.clone();
	candidate.finals.insert(99);
	assert_eq!(validate(&candidate, &source), Err(CandidateError::FinalOutOfBounds { index: 99 }));

	let mut candidate = base.clone();
	candidate.final_records[0].causes.clear();
	assert_eq!(validate(&candidate, &source), Err(CandidateError::MissingFinalCause { index: 2 }));

	let mut candidate = base;
	candidate.final_records[0].causes = candidate.transitions[0].causes.clone();
	assert_eq!(validate(&candidate, &source), Err(CandidateError::FinalRecordMismatch { state: 2 }));

	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\"*;");
	let cause = candidate.final_records[0].causes.pop().unwrap();
	let mut split_record = candidate.final_records[0].clone();
	split_record.causes = vec![cause];
	candidate.final_records.push(split_record);
	assert_eq!(validate(&candidate, &source), Err(CandidateError::FinalRecordMismatch { state: 1 }));

	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\"*;");
	let duplicate = candidate.final_records[0].causes[0].clone();
	candidate.final_records[0].causes.push(duplicate);
	assert_eq!(validate(&candidate, &source), Err(CandidateError::FinalRecordMismatch { state: 1 }));
}

#[test]
fn candidate_topology_and_provenance_match_source_relations() {
	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\"*;");
	candidate.transitions.pop();
	assert_eq!(validate(&candidate, &source), Err(CandidateError::TransitionTopologyMismatch));

	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\"?;");
	candidate.finals.remove(&candidate.entry);
	candidate.final_records.retain(|record| record.state != candidate.entry);
	assert_eq!(validate(&candidate, &source), Err(CandidateError::FinalRecordMismatch { state: 0 }));

	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\" \"b\";");
	candidate.transitions[1].causes = candidate.transitions[0].causes.clone();
	assert_eq!(
		validate(&candidate, &source),
		Err(CandidateError::TransitionCauseMismatch { from: 1, to: 2 })
	);

	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\"*;");
	let duplicate = candidate.transitions[0].causes[0].clone();
	candidate.transitions[0].causes.push(duplicate);
	assert_eq!(
		validate(&candidate, &source),
		Err(CandidateError::TransitionCauseMismatch { from: 0, to: 1 })
	);
}

#[test]
fn candidate_rejects_unexplained_transition_and_final() {
	let (source, base) = candidate_fixture("axiom A; A = \"a\" \"b\";");

	// This edge is locally well-formed and keeps the graph reduced, but the
	// authored source has no FOLLOW relation justifying b -> b.
	let mut candidate = base.clone();
	let mut extra_edge = candidate.transitions[1].clone();
	extra_edge.from = 2;
	candidate.transitions.push(extra_edge);
	assert_eq!(validate(&candidate, &source), Err(CandidateError::TransitionTopologyMismatch));

	// Likewise, a structurally plausible final marker is invalid when its
	// state is not a source-derived LAST position.
	let mut candidate = base;
	let mut extra_final = candidate.final_records[0].clone();
	extra_final.state = 1;
	extra_final.occurrence = candidate.states[1].occurrence;
	extra_final.span = candidate.states[1].span;
	candidate.finals.insert(1);
	candidate.final_records.push(extra_final);
	assert_eq!(validate(&candidate, &source), Err(CandidateError::FinalRecordMismatch { state: 1 }));
}

#[test]
fn candidate_witness_cause_order_is_not_semantic() {
	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\"*;");

	// Construction is deterministic, but cause-vector order is not part of the
	// source-position correspondence contract. Reordering the same complete,
	// duplicate-free witness set must therefore remain valid.
	candidate.transitions[0].causes.reverse();
	candidate.final_records[0].causes.reverse();

	assert_eq!(validate(&candidate, &source), Ok(()));
}

#[test]
fn authored_position_identity_and_reducedness_are_validated() {
	let (source, base) = candidate_fixture("axiom A; A = \"a\" \"b\";");
	let mut candidate = base.clone();
	candidate.states[1].occurrence = None;
	assert_eq!(validate(&candidate, &source), Err(CandidateError::MissingOccurrence { index: 1 }));

	let mut candidate = base.clone();
	candidate.states[2].occurrence = candidate.states[1].occurrence;
	assert!(matches!(validate(&candidate, &source), Err(CandidateError::DuplicateOccurrence { .. })));

	let mut candidate = base.clone();
	let symbol = PositionSymbol::Terminal("wrong".into());
	candidate.states[1].symbol = Some(symbol);
	assert!(matches!(
		validate(&candidate, &source),
		Err(CandidateError::AuthoredPositionMismatch { .. })
	));

	let mut candidate = base.clone();
	candidate.transitions.remove(0);
	assert_eq!(validate(&candidate, &source), Err(CandidateError::UnreachableState { index: 1 }));

	let mut candidate = base;
	candidate.transitions[1].from = candidate.entry;
	assert_eq!(validate(&candidate, &source), Err(CandidateError::DeadState { index: 1 }));
}

#[test]
fn dedicated_entry_carries_only_rule_boundary_identity() {
	let (source, candidate) = candidate_fixture("axiom A; A = \"a\";");
	let entry = &candidate.states[candidate.entry];

	assert_eq!(entry.occurrence, None);
	assert_eq!(entry.symbol, None);
	assert_eq!(entry.reason, StateReason::DedicatedEntry);
	assert_eq!(entry.span, source.rules[0].name_span);
	assert_eq!(candidate.entry_reason.source_rule, SourceRuleId(0));
	assert_eq!(candidate.entry_reason.span, source.rules[0].name_span);

	// Entry provenance is part of the source correspondence: a structurally
	// plausible entry that claims another source rule is still invalid.
	let mut wrong_source = candidate.clone();
	wrong_source.entry_reason.source_rule = SourceRuleId(1);
	assert!(validate(&wrong_source, &source).is_err());

	let mut wrong_boundary = candidate;
	wrong_boundary.entry_reason.span = wrong_boundary.states[1].span;
	assert!(validate(&wrong_boundary, &source).is_err());
}

#[test]
fn resolved_reference_positions_preserve_semantic_category() {
	let (source, candidate) = candidate_fixture("axiom A; terminal TOKEN; A = B TOKEN; B = \"b\";");

	let rule_reference = candidate
		.states
		.iter()
		.skip(1)
		.find(|state| state.reason == StateReason::AuthoredReferencePosition)
		.expect("rule reference position");
	// Compare against B's identity in this source snapshot rather than a
	// numeric SourceRuleId: rule IDs are snapshot-local, while resolution to
	// the authored rule B is the semantic requirement.
	let b_rule = source
		.rules
		.iter()
		.position(|rule| rule.name == "B")
		.map(SourceRuleId)
		.expect("resolved source rule B");
	assert_eq!(
		rule_reference.symbol.as_ref(),
		Some(&PositionSymbol::Nonterminal { name: "B".into(), target: b_rule })
	);

	let named_terminal = candidate
		.states
		.iter()
		.skip(1)
		.find(|state| state.reason == StateReason::AuthoredNamedTerminalReference)
		.expect("named target-terminal position");
	assert_eq!(named_terminal.symbol.as_ref(), Some(&PositionSymbol::Terminal("TOKEN".into())));

	assert_eq!(validate(&candidate, &source), Ok(()));
}

#[test]
fn nullable_entry_final_has_nullable_entry_source_witness() {
	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\"?;");
	let entry_record = candidate
		.final_records
		.iter()
		.find(|record| record.state == candidate.entry)
		.expect("nullable entry final record");

	assert_eq!(entry_record.kind, FinalKind::NullableEntry);
	assert_eq!(entry_record.occurrence, None);
	assert_eq!(entry_record.span, source.rules[0].name_span);
	assert!(!entry_record.causes.is_empty());

	// The same entry state cannot masquerade as an authored LAST position.
	let entry_record = candidate
		.final_records
		.iter_mut()
		.find(|record| record.state == candidate.entry)
		.expect("nullable entry final record");
	entry_record.kind = FinalKind::PositionLast;
	assert!(validate(&candidate, &source).is_err());
}

#[test]
fn equal_valued_authored_occurrences_remain_distinct_candidate_positions() {
	let (_source, candidate) = candidate_fixture("axiom A; A = \"x\" \"x\";");
	let positions = candidate.states.iter().skip(1).collect::<Vec<_>>();

	// Equality of terminal spelling does not collapse authored source identity:
	// the two source occurrences remain two machine positions.
	assert_eq!(positions.len(), 2);
	assert_eq!(positions[0].symbol, Some(PositionSymbol::Terminal("x".into())));
	assert_eq!(positions[1].symbol, Some(PositionSymbol::Terminal("x".into())));
	assert_ne!(positions[0].occurrence, positions[1].occurrence);
}

#[test]
fn authored_position_bijection_rejects_omissions_and_invented_positions() {
	let (source, base) = candidate_fixture("axiom A; A = \"a\" \"b\";");

	// Every authored position must have a candidate state.
	let mut missing = base.clone();
	missing.states.pop();
	assert!(validate(&missing, &source).is_err());

	// Conversely, every non-entry candidate state must name a real authored
	// position from this source snapshot; a structurally plausible extra state
	// with an invented occurrence is still invalid.
	let mut invented = base;
	let mut extra = invented.states[1].clone();
	extra.occurrence = Some(OccurrenceId(999));
	invented.states.push(extra);
	assert!(validate(&invented, &source).is_err());
}

#[test]
fn candidate_requires_at_least_one_accepting_state() {
	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\";");
	candidate.finals.clear();
	candidate.final_records.clear();

	assert_eq!(validate(&candidate, &source), Err(CandidateError::NoFinal));
}

#[test]
fn structural_ebnf_nodes_shape_relations_without_allocating_positions() {
	let (_source, candidate) = candidate_fixture("axiom A; A = ((\"a\" | \"b\"))?;");

	// Group/alternative/optional nodes affect FIRST/LAST/nullability/provenance,
	// but only the two authored literal leaves are position states.
	let positions = candidate.states.iter().skip(1).collect::<Vec<_>>();
	assert_eq!(positions.len(), 2);
	assert!(positions.iter().all(|state| state.reason == StateReason::AuthoredLiteralPosition));

	// Position membership is semantic here; candidate vector order is not.
	// Structural EBNF nodes must contribute no additional position states.
	assert!(positions.iter().any(|state| state.symbol == Some(PositionSymbol::Terminal("a".into()))));
	assert!(positions.iter().any(|state| state.symbol == Some(PositionSymbol::Terminal("b".into()))));
}

#[test]
fn position_last_final_cannot_masquerade_as_nullable_entry() {
	let (source, mut candidate) = candidate_fixture("axiom A; A = \"a\";");
	assert_eq!(candidate.final_records[0].kind, FinalKind::PositionLast);

	candidate.final_records[0].kind = FinalKind::NullableEntry;
	assert!(validate(&candidate, &source).is_err());
}
