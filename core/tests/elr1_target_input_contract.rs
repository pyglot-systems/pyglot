#![cfg(feature = "legacy-elr1-reference")]

//! ELR(1) target-input error, span, consumption, and failure-event contract.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey, NodeId,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::TerminalSymbol;
use pyglot::pilot::elr1::{driver::recognize_elr1_reference, pilot::build_elr_1};
use pyglot::pilot::token::TargetSpan;
use pyglot::pilot::types::{
	NoTokenCause, ParseError, ParseErrorKind, ParseEvent, ParseObserver, TokenSource,
};

fn node(id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
}

/// S = "a" "b".
fn grammar() -> BasicGrammar {
	let s = SimpleSymbol::non_terminal("S");
	let mut rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	rule.add_node(node(1, false)).unwrap();
	rule.add_node(node(2, true)).unwrap();
	let mut grammar = BasicGrammar::new();
	let rule = grammar.add_rule(rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(rule, NodeId(0)),
			SimpleSymbol::terminal("a"),
			GrammarNodeKey::new(rule, NodeId(1)),
		)
		.unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(rule, NodeId(1)),
			SimpleSymbol::terminal("b"),
			GrammarNodeKey::new(rule, NodeId(2)),
		)
		.unwrap();
	grammar
}

struct ScriptedSource {
	tokens: Vec<(TerminalSymbol, TargetSpan)>,
	at: usize,
	bumps: usize,
	no_token_cause: NoTokenCause,
	eof_location: TargetSpan,
}

impl ScriptedSource {
	fn new(
		tokens: Vec<(&str, TargetSpan)>,
		no_token_cause: NoTokenCause,
		eof_location: TargetSpan,
	) -> Self {
		Self {
			tokens: tokens
				.into_iter()
				.map(|(name, span)| (TerminalSymbol::terminal(name), span))
				.collect(),
			at: 0,
			bumps: 0,
			no_token_cause,
			eof_location,
		}
	}
}

impl TokenSource for ScriptedSource {
	fn peek(&self) -> Option<TerminalSymbol> {
		self.tokens.get(self.at).map(|(token, _)| token.clone())
	}

	fn bump(&mut self) {
		if self.at < self.tokens.len() {
			self.at += 1;
			self.bumps += 1;
		}
	}

	fn token_span(&self) -> Option<TargetSpan> { self.tokens.get(self.at).map(|(_, span)| *span) }

	fn eof_location(&self) -> Option<TargetSpan> { Some(self.eof_location) }

	fn no_token_cause(&self) -> NoTokenCause { self.no_token_cause }
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
	Read(String, Option<TargetSpan>),
	Reduced,
	Accepted,
	Failed(ParseErrorKind),
}

#[derive(Default)]
struct Recorder(Vec<Event>);

impl ParseObserver for Recorder {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		self.0.push(match event {
			ParseEvent::TerminalRead { terminal, span } => Event::Read(terminal.name().to_string(), span),
			ParseEvent::ProductionReduced { .. } => Event::Reduced,
			ParseEvent::Accepted => Event::Accepted,
			ParseEvent::Failed { error } => Event::Failed(error.kind.clone()),
		});
	}
}

fn run(source: &mut ScriptedSource, recorder: &mut Recorder) -> Result<(), ParseError> {
	let grammar = grammar();
	let build = build_elr_1(&grammar).expect("fixture must be normalized");
	let pilot = build.ready().expect("fixture must be conflict-free ELR(1)");
	recognize_elr1_reference(pilot, &grammar, source, Some(recorder))
}

#[test]
fn premature_eof_reports_its_location_once_without_false_acceptance() {
	let mut source = ScriptedSource::new(
		vec![("a", TargetSpan::new(0, 1))],
		NoTokenCause::EndOfInput,
		TargetSpan::point(9),
	);
	let mut recorder = Recorder::default();

	let error = run(&mut source, &mut recorder).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::EarlyEof);
	assert_eq!(error.span, Some(TargetSpan::point(9)));
	assert_eq!(source.bumps, 1);
	assert_eq!(source.peek(), None);
	assert_eq!(
		recorder.0,
		[Event::Read("a".into(), Some(TargetSpan::new(0, 1))), Event::Failed(ParseErrorKind::EarlyEof),]
	);
}

#[test]
fn unexpected_token_keeps_its_span_and_remains_unread() {
	let mut source = ScriptedSource::new(
		vec![("a", TargetSpan::new(0, 1)), ("x", TargetSpan::new(2, 3))],
		NoTokenCause::EndOfInput,
		TargetSpan::point(3),
	);
	let mut recorder = Recorder::default();

	let error = run(&mut source, &mut recorder).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(error.span, Some(TargetSpan::new(2, 3)));
	assert_eq!(source.bumps, 1);
	assert_eq!(source.peek(), Some(TerminalSymbol::terminal("x")));
	assert_eq!(
		recorder.0,
		[
			Event::Read("a".into(), Some(TargetSpan::new(0, 1))),
			Event::Failed(ParseErrorKind::UnexpectedToken),
		]
	);
}

#[test]
fn lexical_failure_is_not_eof_and_emits_one_failure_with_or_without_a_span() {
	for span in [Some(TargetSpan::new(2, 3)), None] {
		let mut source = ScriptedSource::new(
			vec![("a", TargetSpan::new(0, 1)), ("b", TargetSpan::new(1, 2))],
			NoTokenCause::LexicalFailure { span },
			TargetSpan::point(99),
		);
		let mut recorder = Recorder::default();

		let error = run(&mut source, &mut recorder).unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::LexicalFailure);
		assert_eq!(error.span, span);
		assert_eq!(source.bumps, 2);
		assert_eq!(source.peek(), None);
		assert_eq!(
			recorder.0,
			[
				Event::Read("a".into(), Some(TargetSpan::new(0, 1))),
				Event::Read("b".into(), Some(TargetSpan::new(1, 2))),
				Event::Failed(ParseErrorKind::LexicalFailure),
			]
		);
	}
}

#[test]
fn genuine_eof_after_complete_input_reduces_and_accepts_without_failure() {
	let mut source = ScriptedSource::new(
		vec![("a", TargetSpan::new(0, 1)), ("b", TargetSpan::new(1, 2))],
		NoTokenCause::EndOfInput,
		TargetSpan::point(2),
	);
	let mut recorder = Recorder::default();

	run(&mut source, &mut recorder).expect("complete input must parse");
	assert_eq!(source.bumps, 2);
	assert_eq!(
		recorder.0,
		[
			Event::Read("a".into(), Some(TargetSpan::new(0, 1))),
			Event::Read("b".into(), Some(TargetSpan::new(1, 2))),
			Event::Reduced,
			Event::Accepted,
		]
	);
}
