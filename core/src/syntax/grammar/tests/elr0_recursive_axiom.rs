//! Focused derivation-event witness for recursive-axiom acceptance.
//!
//! The axiom rule may be recursively invoked (`S = "a" | "(" S ")"`), so a
//! reduction of the axiom `RuleId` is *not* itself whole-parse acceptance: an
//! inner `S` reduction is an ordinary constituent reduction that must (a) not
//! emit `Accepted`, (b) restore the suspended caller, and (c) continue through
//! the nonterminal goto so the enclosing `")"` is read. Only the outermost/root
//! `S` reduction at complete input emits `Accepted`.
//!
//! This is a cross-component vertical witness (grammar-source -> lowering ->
//! ELR(0) pilot -> runtime -> derivation `ParseEvent`). It intentionally
//! asserts derivation-level *event causal order*, which the evaluation-focused
//! calculator tests do not pin down. The calculator suite owns general
//! result-level trailing/malformed-input rejection; this module additionally
//! owns the recursive-axiom causal-order witness that trailing input fails
//! before a root reduction or `Accepted` can be emitted.

use super::super::parse_and_resolve;
use super::super::publish::lower;
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::driver::recognize_elr0;
use crate::pilot::elr0::builder::build_elr_0;
use crate::pilot::types::{ParseErrorKind, ParseEvent, ParseObserver, TokenSource};

const GRAMMAR: &str = r#"axiom S; S = "a" | "(" S ")";"#;

#[derive(Clone, Debug, PartialEq)]
enum Ev {
	Read(String),
	Reduce,
	Accept,
	Fail,
}

/// Tokenizes the literal terminals used by this grammar (`a`, `(`, `)`),
/// skipping whitespace (which the calculator lexer cannot tokenize).
fn lex_symbols(input: &str) -> Vec<SimpleSymbol> {
	input
		.chars()
		.filter(|c| !c.is_whitespace())
		.map(|c| SimpleSymbol::terminal(c.to_string()))
		.collect()
}

struct Syms(Vec<SimpleSymbol>, usize);

impl TokenSource for Syms {
	fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
		let symbol: Option<SimpleSymbol> = self.0.get(self.1).cloned();
		symbol.map(|symbol| {
			crate::pilot::token::TerminalSymbol::from_terminal(symbol)
				.expect("TokenSource fixture contains only authored terminals")
		})
	}
	fn bump(&mut self) {
		if self.1 < self.0.len() {
			self.1 += 1;
		}
	}
}

#[derive(Default)]
struct Recorder(Vec<Ev>);

impl ParseObserver for Recorder {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::TerminalRead { terminal, .. } => {
				self.0.push(Ev::Read(terminal.name().to_string()));
			}
			ParseEvent::ProductionReduced { .. } => self.0.push(Ev::Reduce),
			ParseEvent::Accepted => self.0.push(Ev::Accept),
			ParseEvent::Failed { .. } => self.0.push(Ev::Fail),
		}
	}
}

fn run(input: &str) -> (Result<(), crate::pilot::types::ParseError>, Recorder) {
	let source = parse_and_resolve(GRAMMAR).unwrap();
	let lowered = lower(&source).unwrap();
	let pilot = build_elr_0(&lowered.grammar);
	let mut tokens = Syms(lex_symbols(input), 0);
	let mut recorder = Recorder::default();
	let result = recognize_elr0(&pilot, &mut tokens, Some(&mut recorder));
	(result, recorder)
}

#[test]
fn inner_axiom_reduction_does_not_prematurely_accept() {
	let (result, recorder) = run("(a)");
	assert!(result.is_ok(), "recursive-axiom input must parse");
	assert_eq!(
		recorder.0,
		vec![
			// shift "(" ; shift "a"
			Ev::Read("(".to_string()),
			Ev::Read("a".to_string()),
			// inner S reduces (ordinary constituent); nothing may be Accepted here
			Ev::Reduce,
			// caller resumes specifically to the still-required ")"; it is read
			Ev::Read(")".to_string()),
			// root S reduces and only then accepts
			Ev::Reduce,
			Ev::Accept,
		],
		"derivation-event order must be: Read( Read(a) Reduce(inner) Read()) Reduce(root) Accept"
	);
	assert_eq!(
		recorder.0.iter().filter(|e| **e == Ev::Accept).count(),
		1,
		"Accepted must be emitted exactly once, at the outermost/root completion"
	);
}

#[test]
fn plain_root_axiom_accepts_normally() {
	// The root path emits the canonical read/reduce/accept order, complementing
	// the nested case above.
	let (result, recorder) = run("a");
	assert!(result.is_ok());
	assert_eq!(recorder.0, vec![Ev::Read("a".to_string()), Ev::Reduce, Ev::Accept]);
}

#[test]
fn trailing_input_rejects_before_root_reduction_or_acceptance() {
	// "(a)" has completed the recursive axiom syntactically, but the following
	// "a" means the root activation has not completed the whole input. The inner
	// S->a reduction is committed; the outer/root S->(S) reduction and Accepted
	// must not be emitted before the trailing-input failure.
	let (result, recorder) = run("(a) a");
	let error = result.expect_err("trailing input must reject the completed root prefix");
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(
		recorder.0,
		vec![
			Ev::Read("(".to_string()),
			Ev::Read("a".to_string()),
			Ev::Reduce,
			Ev::Read(")".to_string()),
			Ev::Fail,
		],
		"unread input must fail before committing the root reduction or emitting Accepted"
	);
}

#[test]
fn double_nesting_recovers_both_suspended_callers_in_lifo_order() {
	// "((a))": the innermost S completes, then each ")" resumes the appropriate
	// suspended caller in LIFO order; Accepted only after the final ")".
	let (result, recorder) = run("((a))");
	assert!(result.is_ok());
	// A Reduce after the first ')' and a Reduce after the second ')', plus the
	// initial S->a: three S reductions total, one final Accept.
	assert_eq!(
		recorder.0.iter().filter(|e| **e == Ev::Reduce).count(),
		3,
		"three S reductions: S->a, S->(S), S->(S)"
	);
	assert_eq!(recorder.0.last(), Some(&Ev::Accept));
	assert_eq!(recorder.0.iter().filter(|e| **e == Ev::Accept).count(), 1);
	// After each ")" is read, a reduction must follow (a suspended caller is
	// resumed), so Accepted never precedes the final ")".
	let mut saw_accept = false;
	for e in &recorder.0 {
		if matches!(e, Ev::Accept) {
			saw_accept = true;
		} else if *e == Ev::Read(")".to_string()) {
			assert!(!saw_accept, "a suspended caller cannot be resumed after Accepted");
		}
	}
}
