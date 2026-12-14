#![cfg(feature = "legacy-elr1-reference")]

//! Participation versus admissibility: an explicit dominance edge does not put the
//! dominant rule's token in front of the parser.
//!
//! # The counterexample this pins
//!
//! ```text
//! CLASS = "class"          CLASS > ID
//! ID    = [a-zA-Z]+
//! Start = CLASS ID
//! input classExample
//! ```
//!
//! The reader's mistake this test exists to prevent is the inference "CLASS
//! dominates ID, therefore the scanner hands the parser a `CLASS` token here."
//! It does not. Dominance is an *equal-endpoint* arbitration rule: it selects
//! between candidates that accept exactly the same extent. Here the two rules do
//! not compete at all. `ID` accepts the whole 12-byte run `classExample` while
//! `CLASS` accepts only the 5-byte prefix `class`, so maximal munch takes the
//! furthest endpoint, the candidate set there is `{ID}` alone, dominance has
//! nothing to arbitrate, and the scanner emits one `ID` token spanning the entire
//! input. Recognition therefore *succeeds* — the scanner is not wrong and reports
//! no lexical failure — while the parse then fails because the sentence the
//! grammar needs (`CLASS` followed by `ID`) was never admissible from this input:
//! no `CLASS` token was ever produced and none could have been, because `CLASS`
//! can only win at an endpoint `ID` also reaches and outranks.
//!
//! So the two claims must stay distinct, and one input separates them:
//!
//! - **participation** (does a rule accept here, and does it win the endpoint):
//!   a lexical property, decided by acceptance plus furthest-endpoint selection
//!   plus equal-endpoint dominance;
//! - **admissibility** (can the parser be handed the token sequence its rule
//!   requires): a grammatical property over the token sequence participation
//!   actually produced.
//!
//! # What a diagnostic may and may not say
//!
//! The failure is reported at the first token, as an unexpected terminal. It must
//! not be reported as a lexical failure: the token source reaches genuine
//! end-of-input (`NoTokenCause::EndOfInput`), every byte of the input was
//! consumed by a valid token, and nothing about the input is malformed. The
//! assertion below pins that distinction so a future diagnostic change cannot
//! collapse "the grammar wanted a token the lexicon never emits" into "the input
//! failed to lex". Nor does the failure license any conclusion about authored
//! intent: the observable facts are only that `ID` outranked a shorter `CLASS`
//! prefix and that the resulting token sentence is not in the grammar's language.
//!
//! # Controls that keep the fixture honest
//!
//! The negative result is only meaningful because neighbouring inputs show each
//! mechanism working: `class` is the *equal-endpoint* case where both rules
//! accept the same extent and dominance genuinely resolves to `CLASS`; `clas` is
//! the case where `CLASS` does not participate at all; and `class Example` is the
//! same grammar and same plan accepting, which rules out a broken fixture as the
//! explanation for the failure above.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::pilot::elr1::driver::recognize_elr1_reference;
use pyglot::pilot::elr1::pilot::{Elr1Build, build_elr_1};
use pyglot::pilot::types::{NoTokenCause, ParseErrorKind, ParseEvent, ParseObserver, TokenSource};

/// The authored rule set from the counterexample, plus a whitespace skip rule so
/// the positive control can separate the two tokens.
///
/// Rule order and the dominance edge are exactly the ones in the recorded
/// example; the skip rule is the only addition and it cannot affect the endpoint
/// arithmetic at offset 0, because a space matches neither `CLASS` nor `ID`.
fn class_id_fixture() -> (LexicalSpec, GlobalScannerPlan) {
	let mut builder = LexicalSpec::builder();
	let CLASS = builder.emit_literal("class", "CLASS");
	let ID = builder.emit_regex("[a-zA-Z]+", "ID");
	builder.skip_regex("[ \\t\\r\\n]+");
	builder.dominates(CLASS, ID);
	let spec = builder.build();
	let plan = GlobalScannerPlan::build_default(&spec).expect("two-rule fixture must validate");
	(spec, plan)
}

/// The validated plan alone, for the cases that never inspect authored rules.
fn class_id_plan() -> GlobalScannerPlan { class_id_fixture().1 }

/// `Start = CLASS ID`.
fn class_id_grammar() -> BasicGrammar {
	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}
	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }
	fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
		g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
	}
	let Start = SimpleSymbol::non_terminal("Start");
	let CLASS = SimpleSymbol::terminal("CLASS");
	let ID = SimpleSymbol::terminal("ID");

	let mut grammar = BasicGrammar::new();
	let mut rule = BasicGrammarRule::new(Start.clone(), node(0, false)).unwrap();
	rule.add_node(node(1, false)).unwrap();
	rule.add_node(node(2, true)).unwrap();
	let rule = grammar.add_rule(rule).unwrap();
	grammar.set_axiom(&Start).unwrap();
	edge(&mut grammar, rule, 0, &CLASS, 1);
	edge(&mut grammar, rule, 1, &ID, 2);
	grammar
}

/// Tokenises `source` with the production global scanner, recording each emitted
/// terminal together with its committed extent and the reason scanning stopped.
fn scan(plan: &GlobalScannerPlan, source: &str) -> (Vec<(String, usize, usize)>, NoTokenCause) {
	let mut scanner = GlobalScanner::new(source, plan);
	let mut tokens = Vec::new();
	loop {
		let Some(terminal) = scanner.peek() else {
			return (tokens, scanner.no_token_cause());
		};
		let span = scanner.token_span().expect("a peeked token has a span");
		tokens.push((terminal.name().to_string(), span.start, span.end));
		scanner.bump();
	}
}

/// Records the parse outcome, including whether the driver blamed the token
/// source rather than the grammar.
#[derive(Default)]
struct Failure {
	kind: Option<ParseErrorKind>,
	accepted: bool,
}

impl ParseObserver for Failure {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::Accepted => self.accepted = true,
			ParseEvent::Failed { error } => self.kind = Some(error.kind.clone()),
			ParseEvent::TerminalRead { .. } | ParseEvent::ProductionReduced { .. } => {}
		}
	}
}

/// Runs the production ELR(1) driver directly over the production scanner.
///
/// The scanner is the parser's token source, so this is the real composition:
/// nothing here paraphrases the lexical decision into a hand-built token list.
fn parse_scanned(grammar: &BasicGrammar, plan: &GlobalScannerPlan, source: &str) -> Failure {
	let build = build_elr_1(grammar).expect("two-terminal fixture must be a valid net");
	let pilot = match &build {
		Elr1Build::Ready(pilot) => pilot,
		Elr1Build::Conflict(_) => panic!("fixture must be conflict free"),
	};
	let mut scanner = GlobalScanner::new(source, plan);
	let mut failure = Failure::default();
	let result =
		recognize_elr1_reference(pilot, grammar, &mut scanner, Some(&mut failure)).map(|_| ());
	assert_eq!(result.is_ok(), failure.accepted, "driver result and observer event must agree");
	failure
}

#[test]
fn dominance_does_not_engage_when_the_two_rules_reach_different_endpoints() {
	let plan = class_id_plan();

	// Maximal munch reaches byte 12, where `ID` is the only candidate, so the
	// scanner emits a single `ID` token and the input is fully consumed.
	let (tokens, cause) = scan(&plan, "classExample");
	assert_eq!(tokens, vec![("ID".to_string(), 0, 12)]);
	assert_eq!(cause, NoTokenCause::EndOfInput, "the input lexes completely");
}

#[test]
fn recognition_succeeds_and_reports_no_lexical_failure() {
	let (spec, plan) = class_id_fixture();
	let mut scanner = GlobalScanner::new("classExample", &plan);

	// Recognition through the scanner succeeds: a token with a committed extent
	// exists, produced by the rule that emitted ID.
	let span = scanner.token_span().expect("recognition must produce a token");
	assert_eq!((span.start, span.end), (0, 12));
	assert_eq!(scanner.current_lexeme(), Some("classExample"));
	let rule = scanner.current_rule().expect("the token has an authored producing rule");
	let producing = spec.rule(rule).expect("producing rule is in the spec");
	assert_eq!(producing.disposition.name(), Some("ID"));

	// And the source is not malformed: after the single token the scanner is at
	// genuine end of input, not at a lexical failure.
	scanner.bump();
	assert_eq!(scanner.peek(), None);
	assert_eq!(scanner.no_token_cause(), NoTokenCause::EndOfInput);
	assert_eq!(scanner.offset(), "classExample".len());
}

#[test]
fn the_parse_fails_as_an_unexpected_terminal_and_never_as_a_lexical_failure() {
	let plan = class_id_plan();
	let grammar = class_id_grammar();

	let failure = parse_scanned(&grammar, &plan, "classExample");
	assert!(!failure.accepted, "CLASS ID is not the sentence the scanner produced");
	assert_eq!(
		failure.kind,
		Some(ParseErrorKind::UnexpectedToken),
		"the parser rejects the only token it was given; it must not blame the token source"
	);
	assert_ne!(
		failure.kind,
		Some(ParseErrorKind::LexicalFailure),
		"the input lexes completely, so a lexical-failure diagnosis would be false"
	);
}

#[test]
fn the_equal_endpoint_case_is_exactly_where_dominance_does_resolve_to_CLASS() {
	let plan = class_id_plan();

	// `class` is accepted by both rules at the same endpoint 5, so this is the
	// case the dominance edge is for, and it resolves to CLASS. The contrast with
	// the 12-byte case is what shows the mechanism is live rather than absent:
	// the difference between the two inputs is endpoint length, not dominance.
	let (tokens, cause) = scan(&plan, "class");
	assert_eq!(tokens, vec![("CLASS".to_string(), 0, 5)]);
	assert_eq!(cause, NoTokenCause::EndOfInput);

	// `clas` is accepted by ID only: CLASS does not participate at that endpoint
	// at all, so no arbitration takes place there either.
	let (tokens, cause) = scan(&plan, "clas");
	assert_eq!(tokens, vec![("ID".to_string(), 0, 4)]);
	assert_eq!(cause, NoTokenCause::EndOfInput);
}

#[test]
fn the_same_plan_and_grammar_accept_when_CLASS_is_actually_admissible() {
	let plan = class_id_plan();
	let grammar = class_id_grammar();

	// Positive control: with a boundary the lexicon can exploit, the very same
	// plan and grammar produce CLASS ID and the parse is accepted. This rules out
	// a malformed fixture as the explanation for the rejection above.
	let (tokens, cause) = scan(&plan, "class Example");
	// `Example` is seven bytes, so the second token ends at 13, not at the
	// input length minus one: the extents below are measured, not inferred.
	assert_eq!(tokens, vec![("CLASS".to_string(), 0, 5), ("ID".to_string(), 6, 13)]);
	assert_eq!(cause, NoTokenCause::EndOfInput);

	let failure = parse_scanned(&grammar, &plan, "class Example");
	assert!(failure.accepted, "CLASS ID is in the grammar's language");
	assert_eq!(failure.kind, None);
}
