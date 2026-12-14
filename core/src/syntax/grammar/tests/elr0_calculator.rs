//! Fully-parenthesized infix calculator under the ELR(0) path.
//!
//! Grammar (surface adapted to Pyglot syntax; `NUMBER` is a named target-token):
//!
//!   axiom E;
//!   terminal NUMBER;
//!   E = NUMBER | "(" E Op E ")";
//!   Op = "+" | "-" | "*" | "/";
//!
//! This is a cross-component vertical source-to-runtime witness: it composes
//! grammar-source parsing/resolution, lowering, ELR(0) pilot construction,
//! runtime recognition, derivation-level `ParseEvent`s, and `SemanticFold`,
//! and the handwritten calculator lexer.
//!
//! The grammar is conflict-free under the current lookahead-less ELR(0) subset.
//! The fully-parenthesized binary form keeps the enclosing expression *not
//! complete* until the closing `")"` is shifted (it still requires `Op`, another
//! `Expr`, and `")"`), so no state is simultaneously reducible and shiftable;
//! after the first `Expr` the parser shifts an operator into a separate
//! reduce-only `Op` state before a nonterminal goto. Ordinary unparenthesized
//! precedence (`1 + 2 * 3`) is intentionally out of scope for this ELR(0) path.

use super::super::parse_and_resolve;
use super::super::publish::lower;
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::lexer::reference::calculator::CalculatorLexer;
use crate::pilot::driver::recognize_elr0;
use crate::pilot::elr0::builder::build_elr_0;
use crate::pilot::elr0::pilot_graph::PilotGraph;
use crate::pilot::token::TargetSpan;
use crate::pilot::types::{NoTokenCause, ParseErrorKind, ParseEvent, ParseObserver, TokenSource};
use crate::pilot::value::SemanticFold;

/// Small directed semantic value for direct evaluation.
#[derive(Clone, Debug, PartialEq)]
enum V {
	Nul,
	Num(i64),
	Op(Op),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
	Add,
	Sub,
	Mul,
	Div,
}

fn apply(op: Op, a: i64, b: i64) -> i64 {
	match op {
		Op::Add => a + b,
		Op::Sub => a - b,
		Op::Mul => a * b,
		Op::Div => a / b,
	}
}

const GRAMMAR: &str =
	"axiom E; terminal NUMBER; E = NUMBER | \"(\" E Op E \")\"; Op = \"+\" | \"-\" | \"*\" | \"/\";";

/// Parse, lower, and build the ELR(0) pilot once for all cases.
fn setup() -> PilotGraph {
	let source = parse_and_resolve(GRAMMAR).unwrap();
	let lowered = lower(&source).unwrap();
	build_elr_0(&lowered.grammar)
}

/// Parses one input and evaluates it, or returns the runtime error.
fn evaluate(pilot: &PilotGraph, input: &str) -> Result<Option<V>, crate::pilot::types::ParseError> {
	let source = input.to_string();
	let slice_src = source.clone();
	let mut fold = SemanticFold::new(
		move |s: &SimpleSymbol, span: Option<TargetSpan>| -> V {
			match s.name() {
				"NUMBER" => {
					span.and_then(|sp| slice_src[sp.start..sp.end].parse().ok()).map(V::Num).unwrap_or(V::Nul)
				}
				"+" => V::Op(Op::Add),
				"-" => V::Op(Op::Sub),
				"*" => V::Op(Op::Mul),
				"/" => V::Op(Op::Div),
				_ => V::Nul,
			}
		},
		move |node, children: Vec<V>| -> V {
			// Dispatch the reduce by the reduced rule's nonterminal symbol name
			// (E combines operands via Op; Op yields the operator). This avoids
			// depending on source-internal rule identity mappings.
			let name = pilot.rule_symbols.get(&node.rule).map(|s| s.name()).unwrap_or("");
			if name == "E" {
				let mut nums =
					children.iter().filter_map(|c| if let V::Num(n) = c { Some(*n) } else { None });
				let op = children.iter().find_map(|c| if let V::Op(o) = c { Some(*o) } else { None });
				let a = nums.next();
				let b = nums.next();
				match (a, b, op) {
					(Some(a), Some(b), Some(o)) => V::Num(apply(o, a, b)),
					(Some(a), None, None) => V::Num(a),
					_ => V::Nul,
				}
			} else if name == "Op" {
				children
					.iter()
					.find_map(|c| if let V::Op(_) = c { Some(c.clone()) } else { None })
					.unwrap_or(V::Nul)
			} else {
				V::Nul
			}
		},
	);
	let mut lexer = CalculatorLexer::new(&source);
	recognize_elr0(pilot, &mut lexer, Some(&mut fold))?;
	Ok(fold.into_value())
}

#[test]
fn fully_parenthesized_calculator_is_elr0_conflict_free_and_evaluates() {
	let pilot = setup();
	let cases: &[(&str, i64)] = &[
		("42", 42),
		("(2 + 3)", 5),
		("((2 + 3) * 4)", 20),
		("(10 - (2 * 3))", 4),
		("((1 + 2) / 3)", 1),
	];
	for &(input, expected) in cases {
		let value = evaluate(&pilot, input);
		match value {
			Ok(Some(V::Num(n))) => assert_eq!(n, expected, "input {input:?}"),
			other => panic!("input {input:?}: expected Num({expected}), got {other:?}"),
		}
	}
}

#[test]
fn nested_axiom_reductions_continue_without_premature_acceptance() {
	// The axiom `E` is recursive: reducing an inner `E` is an ordinary
	// constituent reduction that must restore the caller and continue through
	// the nonterminal goto; only the outermost/root `E` may produce Accepted at
	// complete input. A premature inner `Accepted` would make this either fail
	// or produce the wrong value.
	let pilot = setup();
	// A right-nested chain `(2 + (2 + ... (2 + 3) ... ))` is accepted at depth.
	// Each layer adds `2 +`, so depth `d` evaluates to `2*d + 5`.
	let mut input = String::from("(2 + 3)");
	for depth in 0..5 {
		let value = evaluate(&pilot, &input);
		match value {
			Ok(Some(V::Num(n))) => assert_eq!(n, 2 * depth + 5, "depth {depth} input {input:?}"),
			other => panic!("depth {depth} input {input:?}: {other:?}"),
		}
		input = format!("(2 + {input})");
	}
}

#[test]
fn complete_root_expression_with_trailing_input_does_not_false_accept() {
	// Completion of the root axiom requires the whole input: a fully parsed root
	// expression followed by extra tokens must be rejected, not accepted.
	let pilot = setup();
	for input in ["42 42", "(2 + 3) 5", "2 + 3"] {
		let err = evaluate(&pilot, input).expect_err("trailing input must be rejected, not accepted");
		assert!(
			matches!(err.kind, ParseErrorKind::UnexpectedToken),
			"input {input:?}: expected trailing-input rejection, got {err:?}"
		);
	}
}

#[test]
fn malformed_input_is_rejected_by_intended_parse_semantics() {
	// Structurally invalid inputs are rejected by the ordinary parse semantics
	// (UnexpectedToken / EarlyEof), not misreported as a shift/reduce conflict
	// or surfaced through an incidental internal error.
	let pilot = setup();
	for input in ["(2 3)", "( + 3)", "(2 + )", "(2 + 3"] {
		let err = evaluate(&pilot, input).unwrap_err();
		assert!(
			matches!(err.kind, ParseErrorKind::UnexpectedToken | ParseErrorKind::EarlyEof),
			"input {input:?}: expected an ordinary parse rejection, got {err:?}"
		);
	}
}

/// Records derivation events to assert high-level outcomes (not mechanism
/// internals).
#[derive(Default)]
struct Recorder {
	accepted: bool,
}

impl ParseObserver for Recorder {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		if matches!(event, ParseEvent::Accepted) {
			self.accepted = true;
		}
	}
}

#[test]
fn invalid_character_is_a_lexical_failure_not_a_false_acceptance() {
	// A trailing invalid character after an otherwise-complete root expression
	// must be surfaced as a lexical failure and must never be mistaken for
	// end-of-input (which would otherwise fabricate an Accepted for the
	// complete prefix). This guards the parser/token-source contract directly:
	// the runtime consults the generic no-token cause, not a calculator-specific
	// error field.
	let pilot = setup();
	for input in ["42x", "(2 + 3)x", "42 x"] {
		let source = input.to_string();
		let mut lexer = CalculatorLexer::new(&source);
		let mut recorder = Recorder::default();
		let error = recognize_elr0(&pilot, &mut lexer, Some(&mut recorder)).unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::LexicalFailure, "input {input:?}");
		assert!(
			!recorder.accepted,
			"input {input:?}: invalid character must not be accepted as if it were EOF"
		);
	}
	let invalid = "42x";
	let mut lexer = CalculatorLexer::new(invalid);
	let mut _recorder = Recorder::default();
	let error = recognize_elr0(&pilot, &mut lexer, Some(&mut _recorder)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::LexicalFailure);
	// Coherent target-input location for the offending character.
	assert_eq!(error.span, Some(TargetSpan::new(2, 3)));
	assert_eq!(&invalid[error.span.unwrap().start..error.span.unwrap().end], "x");
}

/// A token source that yields one `NUMBER` (enough to complete the root axiom)
/// and then reports a lexical failure *without* a span. This pins the invariant
/// that a lexical failure is distinct from end-of-input regardless of whether
/// an error span is available, so it must never reach root acceptance.
struct NumberThenNoSpanFailure {
	consumed: bool,
}

impl TokenSource for NumberThenNoSpanFailure {
	fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
		let symbol: Option<SimpleSymbol> =
			if self.consumed { None } else { Some(SimpleSymbol::terminal("NUMBER")) };
		symbol.map(|symbol| {
			crate::pilot::token::TerminalSymbol::from_terminal(symbol)
				.expect("TokenSource fixture contains only authored terminals")
		})
	}
	fn bump(&mut self) {
		if !self.consumed {
			self.consumed = true;
		}
	}
	fn no_token_cause(&self) -> NoTokenCause {
		if self.consumed {
			NoTokenCause::LexicalFailure { span: None }
		} else {
			NoTokenCause::EndOfInput
		}
	}
}

#[test]
fn lexical_failure_without_a_span_is_not_treated_as_end_of_input() {
	// At the point the root axiom is otherwise complete (a single `NUMBER`), a
	// token source reporting `LexicalFailure { span: None }` on `peek() == None`
	// must be surfaced as a lexical failure and must not emit Accepted. A span is
	// a locator, not the failure signal; the absent span must not collapse this
	// case into genuine end-of-input.
	let pilot = setup();
	let mut tokens = NumberThenNoSpanFailure { consumed: false };
	let mut recorder = Recorder::default();
	let error = recognize_elr0(&pilot, &mut tokens, Some(&mut recorder)).unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::LexicalFailure);
	assert!(error.span.is_none(), "an absent error span must not fabricate a location");
	assert!(!recorder.accepted, "a spanless lexical failure must not be accepted as EOF");
}
