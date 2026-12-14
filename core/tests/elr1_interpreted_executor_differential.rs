//! Pinned cross-engine differential: the interpreted legacy reference and the one
//! canonical production executor, driven from the *same* ELR(1) net, must agree on
//! recognition **and** on the ordered reduction-arity sequence.
//!
//! This is the gate that justifies retiring the legacy direct ELR(1) engine down to an
//! independent interpreted reference (decision step 4): once every witness here is green,
//! the interpreted reference and the executor are certified to observe the same language
//! and the same handle-restoration structure, so reducing the legacy engine can never
//! silently change an observable ELR(1) verdict.
//!
//! Why the *same net* and not two grammars for one language: a reduction's arity is the
//! number of machine-net stack frames its handle occupies, which is a property of the net
//! shape, not of the language. Two different nets for one language can reduce with
//! different arity sequences while recognising identically. So a sound event-trace
//! differential must feed both engines the identical net. The old engine takes it directly
//! (`build_elr_1`); the executor takes it through the public
//! `ParserPlan::from_canonical_grammar_bytes` bridge into a validated runtime artifact.
//!
//! What is compared, and what is deliberately not:
//!   * recognition (`Accepted` / rejection, and the rejected input) — the LR(1 oracle's
//!     domain, re-pinned here for these witnesses;
//!   * the ordered *arity* sequence — the engine-independent projection of the reduction
//!     event trace (each engine emits its own event type naming a plan-local node id; the
//!     node identity is plan-specific, so it is the arity sequence that is comparable).
//!   * NOT compared: the plan-local final-node ids (different identity domains), nor the
//!     internal origin/rho bookkeeping (the executor keeps those plan-local; the value of
//!     the interpreted reference is that it reaches the same arities by an independent
//!     graph-propagation route, not that it exposes the same internals).

#![cfg(feature = "legacy-elr1-reference")]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::parser::ParserPlan;
use pyglot::pilot::elr1::pilot::{Elr1Build, build_elr_1};
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::{ParseEvent, ParseObserver, TokenSource};
use pyglot::recognizer::{
	RuntimeEvent, RuntimeObserver, RuntimeTokenSource, ValidatedPlan, parse_runtime_plan,
};

fn node(id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
}
fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }
fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
	g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
}
fn t(n: &str) -> SimpleSymbol { SimpleSymbol::terminal(n) }
fn nt(n: &str) -> SimpleSymbol { SimpleSymbol::non_terminal(n) }

/// `S = S "a" | "b"` — productive left recursion, the language `b a*`. Each `S → S a`
/// reduction has a two-frame handle, so the arity sequence distinguishes a correct
/// origin-restoring reduction from a collapsed one.
fn left_recursion() -> BasicGrammar {
	let s = nt("S");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, false)).unwrap();
	sr.add_node(node(2, true)).unwrap();
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &s, 1);
	edge(&mut g, sr, 1, &t("a"), 2);
	edge(&mut g, sr, 0, &t("b"), 2);
	g
}

/// `S = "a" S "b" | "a" "b"` — direct recursion, `a^n b^n`. The nested reduction restores
/// the caller across a growing handle, exercising a different restoration geometry from
/// left recursion.
fn direct_recursion() -> BasicGrammar {
	let s = nt("S");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, false)).unwrap();
	sr.add_node(node(2, false)).unwrap();
	sr.add_node(node(4, true)).unwrap();
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("a"), 1);
	edge(&mut g, sr, 1, &s, 2);
	edge(&mut g, sr, 2, &t("b"), 4);
	edge(&mut g, sr, 1, &t("b"), 4);
	g
}

/// Old-engine token source: the terminal names in order (peek is by immutable reference).
struct OldSource {
	tokens: Vec<SimpleSymbol>,
	index: usize,
}
impl OldSource {
	fn new(tokens: &[&str]) -> Self {
		Self { tokens: tokens.iter().map(|name| t(name)).collect(), index: 0 }
	}
}
impl TokenSource for OldSource {
	fn peek(&self) -> Option<TerminalSymbol> {
		self.tokens.get(self.index).cloned().map(|s| {
			TerminalSymbol::from_terminal(s).expect("differential fixture token must be a terminal")
		})
	}
	fn bump(&mut self) { self.index += 1; }
}

#[derive(Default)]
struct OldTrace {
	arities: Vec<usize>,
	accepted: bool,
}
impl ParseObserver for OldTrace {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::ProductionReduced { arity, .. } => self.arities.push(arity),
			ParseEvent::Accepted => self.accepted = true,
			ParseEvent::Failed { .. } | ParseEvent::TerminalRead { .. } => {}
		}
	}
}

struct ExecSource<'a> {
	tokens: &'a [&'a str],
	index: usize,
}
impl RuntimeTokenSource for ExecSource<'_> {
	fn peek(&mut self) -> Option<&str> { self.tokens.get(self.index).copied() }
	fn bump(&mut self) { self.index += 1; }
}

#[derive(Default)]
struct ExecTrace {
	arities: Vec<usize>,
	accepted: bool,
}
impl RuntimeObserver for ExecTrace {
	fn on_event(&mut self, event: RuntimeEvent) {
		match event {
			RuntimeEvent::ProductionReduced { arity, .. } => self.arities.push(arity),
			RuntimeEvent::Accepted => self.accepted = true,
			RuntimeEvent::Failed { .. } | RuntimeEvent::TerminalRead { .. } => {}
		}
	}
}

/// Runs one input through both engines on the same net and asserts the two observable
/// projections agree: the same accept/reject verdict and the same ordered reduction-arity
/// sequence.
fn assert_engines_agree(grammar: &BasicGrammar, tokens: &[&str]) {
	// Legacy interpreted reference, driven from the net directly.
	let build = build_elr_1(grammar).expect("fixture must be a valid normalized net");
	let pilot = match &build {
		Elr1Build::Ready(pilot) => pilot,
		Elr1Build::Conflict(_) => panic!("fixture must be canonical ELR(1)"),
	};
	let mut old_trace = OldTrace::default();
	let mut old_src = OldSource::new(tokens);
	let old_result = pyglot::pilot::elr1::driver::recognize_elr1_reference(
		pilot,
		grammar,
		&mut old_src,
		Some(&mut old_trace),
	)
	.map_err(|error| error.kind);

	// Canonical production executor, driven from the same net via the public bridge.
	let artifact = ParserPlan::from_canonical_grammar_bytes(&grammar.to_bytes())
		.expect("net must build an executable parser plan")
		.runtime_artifact_bytes()
		.expect("plan must encode a runtime artifact");
	let plan = ValidatedPlan::from_bytes(&artifact).expect("artifact must decode and validate");
	let mut exec_trace = ExecTrace::default();
	let mut exec_src = ExecSource { tokens, index: 0 };
	let exec_result =
		parse_runtime_plan(&plan, &mut exec_src, Some(&mut exec_trace)).map_err(|error| error.kind);

	assert_eq!(
		old_result.is_ok(),
		exec_result.is_ok(),
		"recognition verdicts must agree on {tokens:?}"
	);
	assert_eq!(
		old_trace.arities, exec_trace.arities,
		"reduction-arity sequences must agree on {tokens:?}"
	);
	assert_eq!(old_trace.accepted, exec_trace.accepted, "acceptance flag must agree on {tokens:?}");
	// The rejection *class* is deliberately not compared: each engine exposes its own
	// `ParseErrorKind` enum in its own error domain (the legacy `pilot::types` one and
	// the executor's `runtime` one), just as the final-node ids are plan-local. Whether a
	// given input is accepted at all, and the arity sequence that led there, are the
	// engine-independent projections this differential can and does pin.
}

#[test]
fn left_recursion_engines_agree_on_recognition_and_reduction_arities() {
	let grammar = left_recursion();
	for tokens in [
		&["b"][..],
		&["b", "a"][..],
		&["b", "a", "a"][..],
		&["b", "a", "a", "a", "a"][..],
		&[][..],
		&["a"][..],
		&["b", "b"][..],
		&["a", "b"][..],
	] {
		assert_engines_agree(&grammar, tokens);
	}
}

#[test]
fn direct_recursion_engines_agree_on_recognition_and_reduction_arities() {
	let grammar = direct_recursion();
	for tokens in [
		&["a", "b"][..],
		&["a", "a", "b", "b"][..],
		&["a", "a", "a", "b", "b", "b"][..],
		&[][..],
		&["a"][..],
		&["b"][..],
		&["a", "a", "b"][..],
		&["a", "b", "b"][..],
	] {
		assert_engines_agree(&grammar, tokens);
	}
}
