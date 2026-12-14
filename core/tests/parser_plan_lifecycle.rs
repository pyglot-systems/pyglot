//! Public generated-parser lifecycle evidence.
//!
//! This integration test is a separate crate from `pyglot`, so it can use only
//! public API. It proves that parser generation and scanner generation produce
//! independent reusable artifacts, while each input gets fresh runtime state.

use pyglot::lex::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::parser::{
	ParseFailure, ParseFailureKind, ParserBuildError, ParserPlan, RecoveryOutcome, SourceErrorKind,
	SourceParseEvent, SourceParseObserver,
};
use pyglot::pilot::token::TerminalSymbol;

const LIST_GRAMMAR: &str = r#"
axiom List;
terminal ID;
List = ID ("," ID)*;
"#;

const RECURSIVE_GRAMMAR: &str = r#"
axiom Expr;
Expr = "a" | "(" Expr ")";
"#;

const NULLABLE_GRAMMAR: &str = r#"
axiom Items;
Items = "a"*;
"#;

fn list_lexical_spec() -> LexicalSpec {
	let mut builder = LexicalSpec::builder();
	builder.emit_regex(r"[A-Za-z_][A-Za-z0-9_]*", "ID");
	builder.emit_literal(",", ",");
	builder.skip_regex(r"\s+");
	builder.build()
}

fn recursive_lexical_spec() -> LexicalSpec {
	let mut builder = LexicalSpec::builder();
	for literal in ["a", "(", ")"] {
		builder.emit_literal(literal, literal);
	}
	builder.skip_regex(r"\s+");
	builder.build()
}

struct NoopObserver;
impl pyglot::parser::SourceParseObserver for NoopObserver {}

fn parse_text(
	parser: &ParserPlan,
	scanner_plan: &GlobalScannerPlan,
	source: &str,
) -> Result<(), pyglot::parser::ParseFailure> {
	let mut scanner = GlobalScanner::new(source, scanner_plan);
	parser.parse(&mut scanner)
}

#[derive(Default)]
struct TraceObserver {
	events: Vec<String>,
}

impl SourceParseObserver for TraceObserver {
	fn on_event(&mut self, event: SourceParseEvent<'_>) {
		self.events.push(match event {
			SourceParseEvent::TerminalRead { terminal, span } => match span {
				Some(span) => format!("terminal:{terminal}:{}-{}", span.start, span.end),
				None => format!("terminal:{terminal}:none"),
			},
			SourceParseEvent::ComponentReduced { component, arity } => {
				format!("reduce:{component}:{arity}")
			}
			SourceParseEvent::Accepted => "accepted".to_string(),
			SourceParseEvent::Failed { .. } => "failed".to_string(),
		});
	}
}

fn observed_text(
	parser: &ParserPlan,
	scanner_plan: &GlobalScannerPlan,
	source: &str,
) -> (Result<(), ParseFailure>, Vec<String>) {
	let mut scanner = GlobalScanner::new(source, scanner_plan);
	let mut observer = TraceObserver::default();
	let result = parser.parse_observed(&mut scanner, &mut observer);
	(result, observer.events)
}

#[test]
fn regenerated_backend_matches_fresh_plan_on_success_failure_and_trace_contract() {
	// This is intentionally always-on (rather than backend-bench gated): an
	// imported canonical grammar regenerates the private pilot independently of
	// the original source snapshot. Their public behavior, including diagnostics
	// and observer ordering, must remain identical.
	let fresh = ParserPlan::build(RECURSIVE_GRAMMAR).expect("recursive parser must build");
	let imported = ParserPlan::from_artifact_bytes(&fresh.artifact_bytes())
		.expect("regenerated parser artifact must import");
	let scanner_plan =
		GlobalScannerPlan::build_default(&recursive_lexical_spec()).expect("scanner must build");

	for source in ["a", "((a))", "", "(", "a)", "@", "((a)"] {
		let (fresh_result, fresh_events) = observed_text(&fresh, &scanner_plan, source);
		let (imported_result, imported_events) = observed_text(&imported, &scanner_plan, source);
		assert_eq!(fresh_result, imported_result, "result drift for {source:?}");
		assert_eq!(fresh_events, imported_events, "observer drift for {source:?}");
		if let Err(_error) = fresh_result {
			assert_eq!(fresh_events.last().map(String::as_str), Some("failed"));
		} else {
			assert_eq!(fresh_events.last().map(String::as_str), Some("accepted"));
		}
	}
}

#[test]
fn parser_and_scanner_plans_are_generated_once_and_reused_across_inputs() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let scanner_plan =
		GlobalScannerPlan::build_default(&list_lexical_spec()).expect("list scanner must build");

	assert!(parse_text(&parser, &scanner_plan, "alpha, beta").is_ok());
	assert!(parse_text(&parser, &scanner_plan, "x, y, z").is_ok());
	assert!(parse_text(&parser, &scanner_plan, "solo").is_ok());
}

#[test]
fn canonical_grammar_artifact_round_trips_and_regenerates_parser_state() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let bytes = parser.canonical_grammar_bytes();
	let imported = ParserPlan::from_canonical_grammar_bytes(&bytes).expect("artifact must import");
	let scanner_plan = GlobalScannerPlan::build_default(&list_lexical_spec()).expect("scanner");
	assert!(parse_text(&imported, &scanner_plan, "alpha, beta").is_ok());
	assert_eq!(parser.canonical_grammar_bytes(), imported.canonical_grammar_bytes());
	let mut corrupted = bytes;
	corrupted.push(0);
	assert!(matches!(
		ParserPlan::from_canonical_grammar_bytes(&corrupted),
		Err(ParserBuildError::Artifact(_))
	));
}

/// The deployed runtime edge triples of an exported artifact, in deployed order.
///
/// `ValidatedPlan::as_plan` exposes `grammar.edges`, so this order is consumer-
/// visible: naming it in a failure message beats diffing a 13 KB byte vector.
fn deployed_edges(parser: &ParserPlan) -> Vec<(u32, String, u32)> {
	use pyglot::runtime::{RuntimeSymbol, ValidatedPlan};

	let bytes = parser.runtime_artifact_bytes().expect("plan exports executable artifact bytes");
	let decoded = ValidatedPlan::from_bytes(&bytes).expect("exported bytes decode and validate");
	decoded
		.as_plan()
		.grammar
		.edges
		.iter()
		.map(|edge| {
			(
				edge.from,
				match &edge.symbol {
					RuntimeSymbol::Terminal(name) => name.clone(),
					RuntimeSymbol::Nonterminal(rule) => format!("<rule {rule}>"),
				},
				edge.to,
			)
		})
		.collect()
}

#[test]
fn authored_route_and_canonical_byte_route_deploy_identical_artifact_bytes() {
	// The authored frontend publishes a node's transitions in authored position
	// order, which is not the graph's canonical `(symbol, target)` order: in the
	// JSON fixture the entry node interleaves a component call with its terminals,
	// so a projection that deployed the graph's raw adjacency order emitted
	// different executable bytes than the same graph imported from its own
	// canonical bytes. Both routes describe one machine net and must deploy one
	// byte string, with one deployed edge array.
	//
	// The JSON fixture is the discriminating workload here: a grammar whose every
	// multi-edge node already happens to be authored in canonical order cannot
	// tell the two orders apart.
	for (name, grammar) in [
		("list", LIST_GRAMMAR),
		("recursive", RECURSIVE_GRAMMAR),
		("nullable", NULLABLE_GRAMMAR),
		("json", include_str!("fixtures/json/json.pyglot")),
	] {
		let parser = ParserPlan::build(grammar).expect("authored grammar builds a parser plan");
		let imported = ParserPlan::from_canonical_grammar_bytes(&parser.canonical_grammar_bytes())
			.expect("canonical grammar bytes must import");
		assert_eq!(
			parser.runtime_artifact_bytes().unwrap(),
			imported.runtime_artifact_bytes().unwrap(),
			"authored route and canonical-byte route deployed different bytes for {name}"
		);
		assert_eq!(
			deployed_edges(&parser),
			deployed_edges(&imported),
			"deployed edge order differs between routes for {name}"
		);
	}
}

#[test]
fn parser_artifact_deploys_from_bytes_and_rejects_identity_corruption() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let bytes = parser.artifact_bytes();
	let imported = ParserPlan::from_artifact_bytes(&bytes).expect("parser artifact must import");
	let scanner_plan = GlobalScannerPlan::build_default(&list_lexical_spec()).expect("scanner");
	assert!(parse_text(&imported, &scanner_plan, "alpha, beta").is_ok());
	assert!(parse_text(&imported, &scanner_plan, "x, y, z").is_ok());

	let mut corrupted = bytes.clone();
	let last = corrupted.len() - 1;
	corrupted[last] ^= 1;
	assert!(matches!(
		ParserPlan::from_artifact_bytes(&corrupted),
		Err(ParserBuildError::Artifact(_))
	));
	let mut unknown_version = bytes;
	unknown_version[8] = 2;
	assert!(matches!(
		ParserPlan::from_artifact_bytes(&unknown_version),
		Err(ParserBuildError::Artifact(_))
	));
}

#[test]
fn bounded_token_recovery_isolated_from_later_valid_parse() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let tokens = ["ID", ",", "ID", ","].into_iter().map(TerminalSymbol::terminal).collect::<Vec<_>>();
	let mut events = Vec::new();
	struct Observer<'a>(&'a mut Vec<&'static str>);
	impl pyglot::parser::SourceParseObserver for Observer<'_> {
		fn on_event(&mut self, event: pyglot::parser::SourceParseEvent<'_>) {
			if matches!(event, pyglot::parser::SourceParseEvent::Accepted) {
				self.0.push("accepted");
			}
		}
	}
	let mut observer = Observer(&mut events);
	let outcome = parser
		.parse_with_single_token_deletion(&tokens, &mut observer)
		.expect("trailing separator is recoverable");
	assert!(matches!(outcome, RecoveryOutcome::Recovered { deleted_index: 3, .. }));
	assert_eq!(events, ["accepted"]);
	let scanner_plan = GlobalScannerPlan::build_default(&list_lexical_spec()).expect("scanner");
	assert!(parse_text(&parser, &scanner_plan, "x, y").is_ok());
}

#[test]
fn parses_use_fresh_per_input_scanner_and_parser_runtime_state() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let scanner_plan =
		GlobalScannerPlan::build_default(&list_lexical_spec()).expect("list scanner must build");

	for source in ["a", "a, b, c, d", "first, second", "again"] {
		assert!(parse_text(&parser, &scanner_plan, source).is_ok(), "{source:?}");
	}
}

#[test]
fn recursive_and_nullable_artifacts_survive_valid_invalid_valid_reuse() {
	let scanner_plan = GlobalScannerPlan::build_default(&recursive_lexical_spec()).unwrap();
	let parser = ParserPlan::build(RECURSIVE_GRAMMAR).expect("recursive parser must build");
	for (source, valid) in [("((a))", true), ("((a)", false), ("a", true), ("(a)", true)] {
		assert_eq!(parse_text(&parser, &scanner_plan, source).is_ok(), valid, "{source:?}");
	}

	let nullable_scanner = GlobalScannerPlan::build_default(&recursive_lexical_spec()).unwrap();
	let nullable = ParserPlan::build(NULLABLE_GRAMMAR).expect("nullable parser must build");
	for (source, valid) in [("", true), ("a", true), ("a a", true), ("(", false), ("", true)] {
		assert_eq!(parse_text(&nullable, &nullable_scanner, source).is_ok(), valid, "{source:?}");
	}
}

#[test]
fn malformed_grammar_yields_a_structured_source_diagnostic() {
	let error = match ParserPlan::build(r#"axiom List; List = "x" | ;"#) {
		Err(error) => error,
		Ok(_) => panic!("empty alternative must fail"),
	};

	match error {
		ParserBuildError::Source(source) => {
			assert_eq!(source.kind, SourceErrorKind::EmptyAlternative);
			assert!(source.span.start < source.span.end);
		}
		other => panic!("expected grammar-source diagnostic, got {other:?}"),
	}
}

#[test]
fn parser_conflict_is_reported_without_claiming_its_semantic_cause() {
	let error = match ParserPlan::build(r#"axiom S; S = A "b"; A = "b"?;"#) {
		Err(error) => error,
		Ok(_) => panic!("conflicted grammar must fail to build"),
	};

	match error {
		ParserBuildError::Conflict { diagnostics } => {
			assert!(!diagnostics.is_empty());
			// Every diagnostic must be actionable: named participants and a
			// non-empty overlap; a projection that drops either is a regression.
			assert!(
				diagnostics
					.iter()
					.all(|diagnostic| !diagnostic.participants.is_empty() && !diagnostic.overlap.is_empty())
			);
		}
		other => panic!("expected conflict diagnostics, got {other:?}"),
	}
}

#[test]
fn invalid_target_input_yields_backend_independent_parse_failure() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let scanner_plan =
		GlobalScannerPlan::build_default(&list_lexical_spec()).expect("list scanner must build");

	let error = parse_text(&parser, &scanner_plan, "a, b,").unwrap_err();
	assert!(
		matches!(error.kind, ParseFailureKind::UnexpectedToken | ParseFailureKind::EarlyEof),
		"dangling separator should be an ordinary input parse failure: {:?}",
		error.kind
	);

	let error = parse_text(&parser, &scanner_plan, "@").unwrap_err();
	assert_eq!(error.kind, ParseFailureKind::LexicalFailure);
}

#[test]
fn empty_recovery_returns_structured_failure_without_observing_speculation() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let mut observer = NoopObserver;
	let error = parser
		.parse_with_single_token_deletion(&[], &mut observer)
		.expect_err("empty list is not valid for the non-nullable grammar");
	assert_eq!(error.kind, ParseFailureKind::EarlyEof);
}

#[test]
fn recovery_uses_lowest_successful_duplicate_token_index() {
	let parser = ParserPlan::build(r#"axiom S; S = "a";"#).expect("parser");
	let tokens = ["a", "a"].into_iter().map(TerminalSymbol::terminal).collect::<Vec<_>>();
	let mut observer = NoopObserver;
	let outcome = parser
		.parse_with_single_token_deletion(&tokens, &mut observer)
		.expect("one duplicate must be deleted");
	assert!(matches!(outcome, RecoveryOutcome::Recovered { deleted_index: 0, .. }));
}

#[test]
fn parser_envelope_rejects_oversized_embedded_grammar_before_copying() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("parser");
	let mut bytes = parser.artifact_bytes();
	// Envelope layout: magic, version, kind, two fingerprints, then u32 length.
	bytes[27..31].copy_from_slice(&(u32::MAX).to_le_bytes());
	assert!(matches!(ParserPlan::from_artifact_bytes(&bytes), Err(ParserBuildError::Artifact(_))));
}

#[test]
fn scanner_plan_remains_an_independent_lexer_generator_artifact() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");

	let mut first = LexicalSpec::builder();
	first.emit_regex(r"[A-Za-z]+", "ID");
	first.emit_literal(",", ",");
	let first = GlobalScannerPlan::build_default(&first.build()).unwrap();

	let mut second = LexicalSpec::builder();
	second.emit_regex(r"[0-9]+", "ID");
	second.emit_literal(",", ",");
	let second = GlobalScannerPlan::build_default(&second.build()).unwrap();

	assert!(parse_text(&parser, &first, "a,b").is_ok());
	assert!(parse_text(&parser, &second, "1,2").is_ok());
}
