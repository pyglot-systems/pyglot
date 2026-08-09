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
//! runtime recognition, derivation-level `ParseEvent`s, and `SemanticFold`.
//! It lives here rather than under a neutral integration owner only because a
//! crate-internal neutral owner would require broadening crate-internal
//! grammar-source visibility; its contract is composition, not ownership by
//! `grammar_source`.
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
use crate::lexer::calculator::CalculatorLexer;
use crate::pilot::driver::recognize_elr0;
use crate::pilot::elr0::builder::build_elr_0;
use crate::pilot::elr0::pilot_graph::PilotGraph;
use crate::pilot::token::TargetSpan;
use crate::pilot::types::ParseErrorKind;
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
		move |rule, children: &[V]| -> V {
			// Dispatch the reduce by the reduced rule's nonterminal symbol name
			// (E combines operands via Op; Op yields the operator). This avoids
			// depending on source-internal rule identity mappings.
			let name = pilot.rule_symbols.get(&rule).map(|s| s.name()).unwrap_or("");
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
	Ok(fold.value().cloned())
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
