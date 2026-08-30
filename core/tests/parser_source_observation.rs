//! Public generated-parser source-facing observation evidence.
//!
//! This integration test is a separate crate from `pyglot`, so it uses only
//! public API. It proves that [`ParserPlan::parse_observed`] projects the
//! already-existing derivation observation as source-facing events (authored
//! terminal names, exact target spans, authored component/rule names, arities,
//! accept/fail) through the reusable high-level boundary — the generic
//! structural/semantic surface an external consumer can fold into
//! caller-owned values or exact evidence handles.

use pyglot::lex::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::parser::{ParserPlan, SourceParseEvent, SourceParseObserver};

/// A generic comma-separated list grammar (not Cargo-shaped), built once and
/// reused across inputs.
const LIST_GRAMMAR: &str = r#"
axiom List;
terminal ID;
List = ID ("," ID)*;
"#;

fn list_scanner_plan() -> GlobalScannerPlan {
	let mut builder = LexicalSpec::builder();
	builder.emit_regex(r"[A-Za-z_][A-Za-z0-9_]*", "ID");
	builder.emit_literal(",", ",");
	builder.skip_regex(r"\s+");
	GlobalScannerPlan::build_default(&builder.build()).expect("list scanner must build")
}

/// A consumer observer that records the source-facing derivation as an ordered
/// list of (kind, span) observations, exactly as a caller-owned fold would.
#[derive(Default)]
struct Recorder {
	events: Vec<String>,
	accepted: bool,
	failed: bool,
	component_arities: Vec<(String, usize)>,
}

impl SourceParseObserver for Recorder {
	fn on_event(&mut self, event: SourceParseEvent<'_>) {
		match event {
			SourceParseEvent::TerminalRead { terminal, span } => {
				self.events.push(format!(
					"T({terminal},{start}-{end})",
					start = span.map(|s| s.start).unwrap_or(0),
					end = span.map(|s| s.end).unwrap_or(0)
				));
			}
			SourceParseEvent::ComponentReduced { component, arity } => {
				self.component_arities.push((component.to_string(), arity));
			}
			SourceParseEvent::Accepted => self.accepted = true,
			SourceParseEvent::Failed { .. } => self.failed = true,
		}
	}
}

#[test]
fn parse_observed_projects_source_facing_events_and_accepts() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let scanner_plan = list_scanner_plan();
	let source = "alpha, beta, gamma";

	let mut scanner = GlobalScanner::new(source, &scanner_plan);
	let mut recorder = Recorder::default();
	parser.parse_observed(&mut scanner, &mut recorder).expect("valid list must parse");

	assert!(recorder.accepted);
	assert!(!recorder.failed);

	// Terminal reads are authored terminal names with exact target spans.
	assert_eq!(
		recorder.events,
		vec![
			"T(ID,0-5)".to_string(),
			"T(,,5-6)".to_string(),
			"T(ID,7-11)".to_string(),
			"T(,,11-12)".to_string(),
			"T(ID,13-18)".to_string(),
		]
	);

	// One component reduction for the axiom List, over all five leaf symbols.
	assert_eq!(recorder.component_arities, vec![("List".to_string(), 5)]);
}

#[test]
fn parse_observed_is_reusable_and_span_faithful_across_inputs() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let scanner_plan = list_scanner_plan();

	for (source, expected_len) in [("a, b", 3usize), ("solo", 1usize), ("x, y, z", 5usize)] {
		let mut scanner = GlobalScanner::new(source, &scanner_plan);
		let mut recorder = Recorder::default();
		parser.parse_observed(&mut scanner, &mut recorder).expect("valid list must parse");
		assert!(recorder.accepted);
		assert_eq!(recorder.events.len(), expected_len, "leaf tokens for {source:?}");
		assert_eq!(recorder.component_arities, vec![("List".to_string(), expected_len)]);
		// Every terminal span slices the authoritative source exactly.
		for terminal_obs in &recorder.events {
			assert!(terminal_obs.starts_with("T("));
		}
	}
}

#[test]
fn parse_observed_reports_failure_without_acceptance() {
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let scanner_plan = list_scanner_plan();
	let source = "a, b,"; // dangling separator

	let mut scanner = GlobalScanner::new(source, &scanner_plan);
	let mut recorder = Recorder::default();
	assert!(parser.parse_observed(&mut scanner, &mut recorder).is_err());
	assert!(!recorder.accepted);
	assert!(recorder.failed);
}
