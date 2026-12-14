//! Programmatic graph construction as a first-class parser route.
//!
//! This example builds a grammar graph directly with the public
//! [`pyglot::graph::grammar::BasicGrammar`] constructors — no authored grammar
//! text, no lexer frontend, no serialization round trip — and reaches the
//! reusable parser through [`pyglot::parser::ParserPlan::from_grammar`], the
//! same canonical ELR(1) authority the authored and byte routes call. It then
//! proves the deployment half: the plan's `runtime_artifact_bytes` decode back
//! through `pyglot::recognizer::ValidatedPlan` and recognize exactly the same
//! inputs, so build-once/export/reload/execute works end to end.
//!
//! ```text
//! cargo run -p pyglot --example programmatic_graph_parser
//! ```
//!
//! The graph is intentionally minimal and total to read: one component `S`
//! with two nodes, `S0 --NUMBER--> S1(reducible)`, and `S` selected as the
//! axiom. The accepted language is exactly one `NUMBER` terminal. Token inputs
//! are pretokenized terminal names through a hand-written [`pyglot::pilot::types::TokenSource`],
//! so no scanner is involved on either route.
//!
//! The refusals at the bottom are the typed contract for graph input: a graph
//! that names no axiom is `ParserBuildError::GraphValidation(MissingAxiom)`,
//! not an opaque internal error.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey, NodeId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::parser::{ParseFailureKind, ParserBuildError, ParserPlan};
use pyglot::pilot::elr1::pilot::Elr1ValidationError;
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::TokenSource;
use pyglot::recognizer::{RuntimeTokenSource, ValidatedPlan, parse_runtime_plan};

/// Builds the two-node graph accepting exactly one `NUMBER`:
/// `S0 --NUMBER--> S1(reducible)` with `S` as the explicit axiom.
fn number_graph() -> BasicGrammar {
	let axiom = SimpleSymbol::non_terminal("S");
	let mut grammar = BasicGrammar::new();
	// A component is created with its entry node; the final node is added
	// separately, and the terminal edge connects them inside the component.
	let rule = grammar
		.add_rule(
			BasicGrammarRule::new(
				axiom.clone(),
				BasicGrammarNode::new(BasicGrammarNodePayload::new(0, false)),
			)
			.expect("entry node id is in range"),
		)
		.expect("S registers");
	grammar
		.add_node(rule, BasicGrammarNode::new(BasicGrammarNodePayload::new(1, true)))
		.expect("S1 registers");
	grammar
		.add_edge(
			GrammarNodeKey::new(rule, NodeId(0)),
			SimpleSymbol::terminal("NUMBER"),
			GrammarNodeKey::new(rule, NodeId(1)),
		)
		.expect("edge endpoints exist");
	// Rule registration never selects the axiom; construction requires this
	// explicit step, and its absence is a typed refusal, never a guess.
	grammar.set_axiom(&axiom).expect("S is registered");
	grammar
}

/// A pretokenized parser-control source: names map to terminal identities,
/// exhausts to genuine end-of-input. No spans are supplied, and absent spans
/// stay absent — they are never fabricated.
struct Names<'a> {
	names: &'a [&'a str],
	position: usize,
}

impl TokenSource for Names<'_> {
	fn peek(&self) -> Option<TerminalSymbol> {
		self.names.get(self.position).map(|name| TerminalSymbol::terminal(*name))
	}

	fn bump(&mut self) { self.position += 1; }
}

/// The same pretokenized stream through the recognizer module's execution-only
/// token contract, used to re-execute the exported artifact bytes.
struct RuntimeNames<'a> {
	names: &'a [&'a str],
	position: usize,
}

impl RuntimeTokenSource for RuntimeNames<'_> {
	fn peek(&mut self) -> Option<&str> { self.names.get(self.position).copied() }

	fn bump(&mut self) { self.position += 1; }
}

fn main() {
	// Build the reusable plan once from the graph — the line that replaces the
	// former workaround `from_canonical_grammar_bytes(&grammar.to_bytes())`,
	// which serialized the graph only to reach the same construction.
	let parser =
		ParserPlan::from_grammar(number_graph()).expect("normalized ELR(1) graph builds a plan");

	// (input, expected acceptance) covering both positive and discriminating
	// negative cases: the accepted sentence, a wrong terminal, actual
	// end-of-input, and a trailing terminal after the complete sentence.
	let cases: &[(&[&str], bool)] =
		&[(&["NUMBER"], true), (&["OTHER"], false), (&[], false), (&["NUMBER", "NUMBER"], false)];

	for &(names, expected) in cases {
		let result = parser.parse(&mut Names { names, position: 0 });
		assert_eq!(result.is_ok(), expected, "graph-route recognition drift for {names:?}");
		if let Err(failure) = &result {
			match names {
				// The rejection kinds distinguish a present wrong terminal
				// from genuine end-of-input, preserving the genuine-EOF
				// distinction at the parser boundary.
				["OTHER"] => assert_eq!(failure.kind, ParseFailureKind::UnexpectedToken),
				[] => assert_eq!(failure.kind, ParseFailureKind::EarlyEof),
				["NUMBER", "NUMBER"] => assert_eq!(failure.kind, ParseFailureKind::UnexpectedToken),
				_ => unreachable!("table holds one entry per rejected shape"),
			}
			println!("graph route   {names:?} -> rejected {:?}", failure.kind);
		} else {
			println!("graph route   {names:?} -> accepted");
		}
	}

	// A raw programmatic graph carries no authored occurrence roles and no
	// source spans; the plan reports them as absent, never fabricated.
	assert!(parser.authored_roles().is_none(), "a programmatic graph has no authored roles");
	assert!(
		parser.diagnostic_entries().is_empty(),
		"a programmatic graph has no authored diagnostic evidence"
	);

	// Deployment half: export the executable artifact bytes and re-execute
	// them through the generator-free runtime API, with no generator in the
	// decode step and recognition identical to the in-memory plan.
	let bytes = parser.runtime_artifact_bytes().expect("plan exports a runtime artifact");
	let loaded = ValidatedPlan::from_bytes(&bytes).expect("exported bytes decode and validate");
	for &(names, expected) in cases {
		let mut source = RuntimeNames { names, position: 0 };
		let result = parse_runtime_plan(&loaded, &mut source, None);
		assert_eq!(result.is_ok(), expected, "runtime-route recognition drift for {names:?}");
	}
	println!(
		"runtime route re-executed {} artifact bytes through ValidatedPlan with identical recognition",
		bytes.len()
	);

	// The typed-refusal half: the same entry point refuses an invalid graph
	// with the canonical validation error — here, a missing explicit axiom —
	// instead of an opaque internal failure or a guessed starting component.
	// The same two-node topology, built without the `set_axiom` step: rule
	// registration never selects the axiom, so nothing can be guessed here.
	let mut graph_without_axiom = BasicGrammar::new();
	let rule = graph_without_axiom
		.add_rule(
			BasicGrammarRule::new(
				SimpleSymbol::non_terminal("S"),
				BasicGrammarNode::new(BasicGrammarNodePayload::new(0, false)),
			)
			.expect("entry node id is in range"),
		)
		.expect("S registers");
	graph_without_axiom
		.add_node(rule, BasicGrammarNode::new(BasicGrammarNodePayload::new(1, true)))
		.expect("S1 registers");
	graph_without_axiom
		.add_edge(
			GrammarNodeKey::new(rule, NodeId(0)),
			SimpleSymbol::terminal("NUMBER"),
			GrammarNodeKey::new(rule, NodeId(1)),
		)
		.expect("edge endpoints exist");
	let refusal = ParserPlan::from_grammar(graph_without_axiom)
		.err()
		.expect("a graph with no explicit axiom is refused");
	assert_eq!(
		refusal,
		ParserBuildError::GraphValidation(Elr1ValidationError::MissingAxiom),
		"missing axiom must be the typed validation refusal"
	);
	println!("graph route   no-axiom graph -> refused: {refusal:?}");
}
