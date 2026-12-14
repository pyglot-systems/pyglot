//! Public generated-parser source-facing observation evidence.
//!
//! This integration test is a separate crate from `pyglot`, so it uses only
//! public API. It proves that [`ParserPlan::parse_observed`] projects the
//! already-existing derivation observation as source-facing events (authored
//! terminal names, authored component/rule names, arities, accept/fail) through
//! the reusable high-level boundary.
//!
//! The span contract is the real `TokenSource` invariant: a `TerminalRead`
//! preserves the **optional** target-input span supplied by the token source.
//! A byte-accurate source such as [`GlobalScanner`] yields exact spans; a source
//! that supplies no locations yields `None`, and absence must never be
//! fabricated into a coordinate. Both directions are covered below.

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::parser::{ParserPlan, SourceParseEvent, SourceParseObserver};
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::TokenSource;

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

/// A minimal compatible token source that supplies **no** locations: the default
/// `token_span`/`eof_location` accessors return `None`. Used to prove that
/// `TerminalRead { span: None }` is observed truthfully and is not turned into a
/// coordinate.
struct NoSpans(Vec<TerminalSymbol>, usize);

impl TokenSource for NoSpans {
	fn peek(&self) -> Option<TerminalSymbol> { self.0.get(self.1).cloned() }
	fn bump(&mut self) {
		if self.1 < self.0.len() {
			self.1 += 1;
		}
	}
}

/// A consumer observer that records the source-facing derivation as an ordered
/// list of (kind, span) observations, exactly as a caller-owned fold would.
/// The span is recorded truthfully: `T(name,a-b)` for a supplied span and
/// `T(name,none)` for an absent one, so the `None`/coordinate distinction is
/// never erased.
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
				self.events.push(match span {
					Some(s) => format!("T({terminal},{}-{})", s.start, s.end),
					None => format!("T({terminal},none)"),
				});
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
fn parse_observed_preserves_absent_spans_as_absent() {
	// A compatible TokenSource that supplies no locations: TerminalRead must
	// observe `span: None`, never a fabricated coordinate.
	let parser = ParserPlan::build(LIST_GRAMMAR).expect("list parser must build");
	let id = TerminalSymbol::terminal("ID");
	let comma = TerminalSymbol::terminal(",");
	let mut tokens = NoSpans(vec![id.clone(), comma, id], 0);

	let mut recorder = Recorder::default();
	parser.parse_observed(&mut tokens, &mut recorder).expect("valid list must parse");

	assert!(recorder.accepted);
	assert_eq!(
		recorder.events,
		vec!["T(ID,none)".to_string(), "T(,,none)".to_string(), "T(ID,none)".to_string(),],
		"absence of a span must remain None, not become a coordinate"
	);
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

	// A byte-accurate source (GlobalScanner): TerminalRead carries the exact
	// target spans.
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
		// Every terminal observation carries a real span from GlobalScanner,
		// never "none".
		for terminal_obs in &recorder.events {
			assert!(terminal_obs.starts_with("T("));
			assert!(!terminal_obs.ends_with(",none)"));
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
