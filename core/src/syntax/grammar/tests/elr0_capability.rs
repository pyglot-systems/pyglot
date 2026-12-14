//! Source-level ELR(0) capability evidence, kept separate from machine language.
//!
//! Machine-language semantics are covered independently by the whole-net
//! reference; this file asserts the *parser-capability* side.
//!
//! Note on the classic shift/reduce grammar `S = "a" | "a" "b"` (and same-tail
//! `"a"* "a"` / `"a"? "a"`): these are rejected at lowering with
//! `RequiresDeterminization`, because two alternatives/shapes begin with the
//! same entry symbol. Source-level shift/reduce capability is therefore covered
//! by the `S = "a"+` fixture in the source-pilot tests instead. Here we record
//! the boundaries that *are* source-representable.

use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::source_pilot::{build_source_elr_0, recognize_source_elr0};
use crate::graph::symbol::SimpleSymbol;
use crate::pilot::driver::recognize_elr0;
use crate::pilot::elr0::builder::build_elr_0;
use crate::pilot::types::{ParseErrorKind, ParseEvent, ParseObserver, TokenSource};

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

/// Runs the source-aware recognizer: `Ok(())` on accept, else the error kind.
fn outcome(grammar: &str, input: &str) -> Result<(), ParseErrorKind> {
	let source = parse_and_resolve(grammar).unwrap();
	let lowered = lower(&source).unwrap();
	let pilot = build_source_elr_0(&lowered);
	let mut tokens = Syms(lex_symbols(input), 0);
	recognize_source_elr0(&pilot, &mut tokens).map(|_| ()).map_err(|e| e.parse.kind)
}

/// True if parsing ever emitted `Accepted` (a conflict must not do so).
fn accepted(grammar: &str, input: &str) -> bool {
	let source = parse_and_resolve(grammar).unwrap();
	let lowered = lower(&source).unwrap();
	let graph = build_elr_0(&lowered.grammar);
	let mut tokens = Syms(lex_symbols(input), 0);
	struct Guard(bool);
	impl ParseObserver for Guard {
		fn on_event(&mut self, event: ParseEvent<'_>) {
			if matches!(event, ParseEvent::Accepted) {
				self.0 = true;
			}
		}
	}
	let mut guard = Guard(false);
	let _ = recognize_elr0(&graph, &mut tokens, Some(&mut guard));
	guard.0
}

#[test]
fn machine_e_t_is_language_valid_but_not_elr0_deterministic() {
	// E = T* ; T = "a" | "(" E ")". The whole-net reference proves the machine
	// language ({""} U {"a" | "(" L ")"} sequences). Because E is nullable, the
	// empty input belongs to the language and is especially relevant here: at
	// the E/T boundary the "*" loop is a genuine decide-repeat-vs-exit point
	// that lookahead-free ELR(0) cannot choose, so each parse attempt below
	// (including the empty/nullable one) reaches ShiftReduceConflict and must
	// not Accept. The claim is recorded for these representative attempts,
	// including the nullable case; it is not an assertion about other grammars
	// or about lookahead capability.
	let grammar = r#"axiom E; E = T*; T = "a" | "(" E ")";"#;
	for input in ["", "a", "(a)", "()", "a a", "((a))"] {
		assert_eq!(
			outcome(grammar, input),
			Err(ParseErrorKind::ShiftReduceConflict),
			"input {input:?}: the * loop is an ELR(0) capability conflict"
		);
		assert!(!accepted(grammar, input), "a conflict must not emit Accepted");
	}
}

#[test]
fn repeat_with_distinct_tail_is_elr0_deterministic() {
	// S = "a"* "b": machine language {b, ab, aab, ...}. The loop terminal "a"
	// differs from the exit/tail "b", so actions are decidable without lookahead.
	let grammar = r#"axiom S; S = "a"* "b";"#;
	assert!(outcome(grammar, "b").is_ok(), "zero repetitions");
	assert!(outcome(grammar, "ab").is_ok(), "one repetition");
	assert!(outcome(grammar, "aab").is_ok(), "repeated loop execution");
	assert!(outcome(grammar, "a").is_err(), "bare 'a' is not in the language");
	assert!(outcome(grammar, "aa").is_err(), "unterminated repeat is rejected");
}

#[test]
fn optional_with_distinct_tail_is_elr0_deterministic() {
	// S = "a"? "b": machine language {b, ab}. Optional skip/take are decidable
	// because the tail "b" is distinct.
	let grammar = r#"axiom S; S = "a"? "b";"#;
	assert!(outcome(grammar, "b").is_ok(), "optional skipped");
	assert!(outcome(grammar, "ab").is_ok(), "optional taken");
	assert!(outcome(grammar, "a").is_err(), "bare 'a' is not in the language");
	assert!(outcome(grammar, "aa").is_err(), "extra 'a' is rejected");
}
