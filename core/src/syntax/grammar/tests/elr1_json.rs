//! Complete-JSON ELR(1) construction and pretokenized-runtime witnesses.
//!
//! The checked-in grammar is a real ELR(1)-over-ELR(0) capability witness in
//! its authored machine-net shape. `Members = Member ("," Member)*` and
//! `Elements = Value ("," Value)*` end in a repeat: after a completed element,
//! ELR(0) cannot choose between reducing the component and shifting `,`, while
//! ELR(1) uses lookahead to distinguish repeat from exit.
//!
//! Runtime witnesses deliberately start after target lexing so parser execution
//! is validated independently of the future JSON lexer.

use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::source_pilot::{
	build_source_elr_0, build_source_elr_1, recognize_source_elr0, recognize_source_elr1,
};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::lexer::reference::json::JsonLexer;
use crate::pilot::elr1::pilot::Elr1Build;
use crate::pilot::token::{TargetSpan, TerminalSymbol};
use crate::pilot::types::{ParseError, ParseErrorKind, TokenSource};
use std::collections::BTreeSet;

const JSON_GRAMMAR: &str = include_str!("../../../../tests/fixtures/json/json.pyglot");

#[test]
fn complete_json_syntax_builds_ready_elr1() {
	let source = parse_and_resolve(JSON_GRAMMAR).expect("complete JSON grammar source must validate");
	let lowered = lower(&source).expect("complete JSON grammar must lower to a machine net");
	let build = build_source_elr_1(&lowered)
		.expect("complete JSON machine net must satisfy ELR(1) build preconditions");

	let ready = match build {
		Elr1Build::Ready(ready) => ready,
		Elr1Build::Conflict(conflicted) => {
			panic!(
				"complete JSON syntax must be conflict-free ELR(1); conflicts: {:?}",
				conflicted.conflicts
			)
		}
	};

	let pilot = ready.inner();
	assert!(pilot.states.len() > 1, "JSON must build a nontrivial pilot");
	assert!(!pilot.transitions.is_empty(), "JSON must build pilot transitions");

	let first: BTreeSet<String> = pilot
		.terminal_edges(pilot.start_state)
		.map(|transition| transition.symbol.name().to_owned())
		.collect();
	let expected: BTreeSet<String> = ["{", "[", "STRING", "NUMBER", "true", "false", "null"]
		.into_iter()
		.map(str::to_owned)
		.collect();

	assert_eq!(
		first, expected,
		"the axiom closure must expose every and only complete-JSON value starter"
	);
}

#[derive(Clone)]
struct Pretokenized {
	symbols: Vec<SimpleSymbol>,
	index: usize,
}

impl Pretokenized {
	fn new(names: &[&str]) -> Self {
		Self { symbols: names.iter().map(|name| SimpleSymbol::terminal(*name)).collect(), index: 0 }
	}

	fn current_name(&self) -> Option<&str> { self.symbols.get(self.index).map(Symbol::name) }
}

impl TokenSource for Pretokenized {
	fn peek(&self) -> Option<TerminalSymbol> {
		self
			.symbols
			.get(self.index)
			.cloned()
			.map(|symbol| TerminalSymbol::from_terminal(symbol).expect("JSON fixture token is terminal"))
	}

	fn bump(&mut self) {
		if self.index < self.symbols.len() {
			self.index += 1;
		}
	}
}

fn run_json_tokens_elr0(names: &[&str]) -> (Result<(), ParseErrorKind>, Pretokenized) {
	let source = parse_and_resolve(JSON_GRAMMAR).expect("complete JSON grammar source must validate");
	let lowered = lower(&source).expect("complete JSON grammar must lower to a machine net");
	let pilot = build_source_elr_0(&lowered);
	let mut tokens = Pretokenized::new(names);
	let result =
		recognize_source_elr0(&pilot, &mut tokens).map(|_| ()).map_err(|error| error.parse.kind);
	(result, tokens)
}

fn run_json_tokens_elr1(names: &[&str]) -> (Result<(), ParseErrorKind>, Pretokenized) {
	let source = parse_and_resolve(JSON_GRAMMAR).expect("complete JSON grammar source must validate");
	let lowered = lower(&source).expect("complete JSON grammar must lower to a machine net");
	let mut tokens = Pretokenized::new(names);
	let result = recognize_source_elr1(&lowered, &mut tokens).map_err(|error| error.kind);
	(result, tokens)
}

fn run_json_text_elr1(input: &str) -> (Result<(), ParseError>, JsonLexer<'_>) {
	let source = parse_and_resolve(JSON_GRAMMAR).expect("complete JSON grammar source must validate");
	let lowered = lower(&source).expect("complete JSON grammar must lower to a machine net");
	let mut lexer = JsonLexer::new(input);
	let result = recognize_source_elr1(&lowered, &mut lexer);
	(result, lexer)
}

#[test]
fn json_common_elr0_subset_agrees_for_scalars_and_empty_containers() {
	for case in [
		&["STRING"][..],
		&["NUMBER"][..],
		&["true"][..],
		&["false"][..],
		&["null"][..],
		&["{", "}"][..],
		&["[", "]"][..],
	] {
		let (elr0, tokens0) = run_json_tokens_elr0(case);
		let (elr1, tokens1) = run_json_tokens_elr1(case);
		assert_eq!(elr0, Ok(()), "ELR(0) rejected common-subset case {case:?}");
		assert_eq!(elr1, Ok(()), "ELR(1) rejected common-subset case {case:?}");
		assert_eq!(tokens0.index, case.len());
		assert_eq!(tokens1.index, case.len());
	}
}

fn assert_elr1_only_due_to_elr0_shift_reduce(names: &[&str], consumed_before_conflict: usize) {
	let (elr0, tokens0) = run_json_tokens_elr0(names);
	let (elr1, tokens1) = run_json_tokens_elr1(names);

	assert_eq!(
		elr0,
		Err(ParseErrorKind::ShiftReduceConflict),
		"authored JSON list boundary must expose the ELR(0) capability conflict: {names:?}"
	);
	assert_eq!(
		tokens0.index, consumed_before_conflict,
		"ELR(0) must not consume the lookahead that exposes repeat-vs-exit: {names:?}"
	);
	assert_eq!(elr1, Ok(()), "ELR(1) must resolve the same valid JSON input: {names:?}");
	assert_eq!(tokens1.index, names.len(), "ELR(1) must consume the complete valid input");
}

#[test]
fn nonempty_json_collections_are_a_real_elr1_over_elr0_runtime_witness() {
	// At `}` / `]`, ELR(1) chooses component completion; ELR(0) sees the
	// final-vs-comma-loop shift/reduce choice without lookahead.
	assert_elr1_only_due_to_elr0_shift_reduce(&["{", "STRING", ":", "NUMBER", "}"], 4);
	assert_elr1_only_due_to_elr0_shift_reduce(&["[", "NUMBER", "]"], 2);

	// At `,`, ELR(1) chooses another repetition; ELR(0) has the same undecidable
	// final-vs-loop choice before consuming the comma.
	assert_elr1_only_due_to_elr0_shift_reduce(&["[", "NUMBER", ",", "NUMBER", "]"], 2);
}

#[test]
fn complete_json_elr1_runtime_accepts_representative_nested_shape() {
	let case = &[
		"{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "null", ",", "{", "STRING", ":", "false",
		"}", "]", "}",
	];
	let (result, tokens) = run_json_tokens_elr1(case);
	assert_eq!(result, Ok(()));
	assert_eq!(tokens.index, case.len());
}

#[test]
fn complete_json_elr1_runtime_handles_long_lists_and_deep_recursion() {
	let mut many = vec!["["];
	for index in 0..128 {
		if index != 0 {
			many.push(",");
		}
		many.push("NUMBER");
	}
	many.push("]");
	let (result, tokens) = run_json_tokens_elr1(&many);
	assert_eq!(result, Ok(()), "ELR(1) rejected a long valid JSON array");
	assert_eq!(tokens.index, many.len());

	let depth = 64;
	let mut deep = Vec::with_capacity(depth * 2 + 1);
	deep.extend(std::iter::repeat_n("[", depth));
	deep.push("null");
	deep.extend(std::iter::repeat_n("]", depth));
	let (result, tokens) = run_json_tokens_elr1(&deep);
	assert_eq!(result, Ok(()), "ELR(1) rejected deeply nested valid JSON");
	assert_eq!(tokens.index, deep.len());
}

fn assert_elr1_unexpected_without_consuming(names: &[&str], consumed: usize, offending: &str) {
	let (result, tokens) = run_json_tokens_elr1(names);
	assert_eq!(result, Err(ParseErrorKind::UnexpectedToken), "wrong ELR(1) parser error: {names:?}");
	assert_eq!(tokens.index, consumed, "ELR(1) consumed past the offending token: {names:?}");
	assert_eq!(
		tokens.current_name(),
		Some(offending),
		"ELR(1) must leave the offending token unread: {names:?}"
	);
}

#[test]
fn complete_json_elr1_runtime_rejects_invalid_syntax_without_overconsuming() {
	assert_elr1_unexpected_without_consuming(&["{", "STRING", ":", "NUMBER", ",", "}"], 5, "}");
	assert_elr1_unexpected_without_consuming(&["[", "null", ",", "]"], 3, "]");
	assert_elr1_unexpected_without_consuming(&["{", "STRING", "NUMBER", "}"], 2, "NUMBER");
	assert_elr1_unexpected_without_consuming(&["{", "STRING", ":", "[", "null", "}"], 5, "}");
	assert_elr1_unexpected_without_consuming(&["null", "true"], 1, "true");
}

#[test]
fn real_json_lexer_preserves_failure_domains_and_unread_input() {
	let (result, lexer) = run_json_text_elr1("[1,]");
	let error = result.unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(error.span, Some(TargetSpan::new(3, 4)));
	assert_eq!(lexer.offset(), 3);
	assert_eq!(lexer.current_lexeme(), Some("]"));

	let (result, lexer) = run_json_text_elr1("[1");
	let error = result.unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::EarlyEof);
	assert_eq!(error.span, Some(TargetSpan::point(2)));
	assert_eq!(lexer.offset(), 2);

	let (result, lexer) = run_json_text_elr1("null@");
	let error = result.unwrap_err();
	assert_eq!(error.kind, ParseErrorKind::LexicalFailure);
	assert_eq!(error.span, Some(TargetSpan::new(4, 5)));
	assert_eq!(lexer.offset(), 4);
	assert_eq!(lexer.error().unwrap().span, TargetSpan::new(4, 5));
}
