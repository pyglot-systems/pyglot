use super::super::candidate::{
	CandidateError, ComponentCandidate, FinalKind, PositionSymbol, StateReason,
};
use super::super::parse_and_resolve;

#[test]
fn candidate_has_dedicated_entry_and_destination_labelled_topology() {
	let source = parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap();
	let candidate = ComponentCandidate::construct(&source.rules[0], &source.references).unwrap();
	assert_eq!(candidate.entry, 0);
	assert_eq!(candidate.states.len(), 3);
	assert_eq!(candidate.transitions.len(), 2);
	assert!(candidate.transitions.iter().all(|edge| edge.to != candidate.entry));
	assert_eq!(candidate.finals.iter().copied().collect::<Vec<_>>(), vec![2]);
}

#[test]
fn nullable_candidate_marks_its_entry_final() {
	let source = parse_and_resolve("axiom A; A = \"a\"?;").unwrap();
	let candidate = ComponentCandidate::construct(&source.rules[0], &source.references).unwrap();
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
fn malformed_candidates_report_typed_invariant_errors() {
	let source = parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap();
	let base = ComponentCandidate::construct(&source.rules[0], &source.references).unwrap();
	let mut candidate = base.clone();
	candidate.transitions[0].to = 99;
	assert!(matches!(candidate.validate(), Err(CandidateError::TransitionOutOfBounds { .. })));
	let mut candidate = base.clone();
	candidate.transitions[0].symbol = PositionSymbol::Terminal("wrong".into());
	assert!(matches!(candidate.validate(), Err(CandidateError::TransitionSymbolMismatch { .. })));
	let mut candidate = base.clone();
	candidate.final_records.clear();
	assert!(matches!(candidate.validate(), Err(CandidateError::FinalRecordMismatch { .. })));
	let mut candidate = base.clone();
	candidate.authored_positions.pop();
	assert!(matches!(candidate.validate(), Err(CandidateError::AuthoredPositionMismatch { .. })));
	let mut candidate = base.clone();
	candidate.states[1].reason = StateReason::AuthoredReferencePosition;
	assert!(matches!(candidate.validate(), Err(CandidateError::StateReasonMismatch { .. })));
	let mut candidate = base;
	candidate.transitions.swap(0, 1);
	assert!(matches!(
		candidate.validate(),
		Err(CandidateError::NondeterministicTransitionOrder { .. })
	));
}

#[test]
fn entry_and_edge_malformed_shapes_are_rejected() {
	let source = parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap();
	let base = ComponentCandidate::construct(&source.rules[0], &source.references).unwrap();
	let mut candidate = base.clone();
	candidate.entry = 1;
	assert_eq!(candidate.validate(), Err(CandidateError::InvalidEntry { entry: 1 }));
	let mut candidate = base.clone();
	candidate.states[0].occurrence = candidate.states[1].occurrence;
	assert_eq!(candidate.validate(), Err(CandidateError::InvalidEntry { entry: 0 }));
	let mut candidate = base.clone();
	candidate.transitions[0].from = 99;
	assert!(matches!(
		candidate.validate(),
		Err(CandidateError::TransitionOutOfBounds { edge: 0, from: 99, .. })
	));
	let mut candidate = base.clone();
	candidate.transitions[0].to = 0;
	candidate.transitions[0].symbol =
		candidate.states[0].symbol.clone().unwrap_or(PositionSymbol::Terminal("a".into()));
	assert!(matches!(
		candidate.validate(),
		Err(CandidateError::TransitionSymbolMismatch { .. })
			| Err(CandidateError::TransitionTargetsEntry)
	));
	let mut candidate = base;
	candidate.transitions[0].causes.clear();
	assert!(matches!(
		candidate.validate(),
		Err(CandidateError::MissingTransitionCause { from: 0, to: 1 })
	));
}
