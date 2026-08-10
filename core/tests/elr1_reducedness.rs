//! Reduced-component-machine assumption audit (v9 section 10A).
//!
//! Breveglieri Definition 2.1 assumes each component machine is *reduced*
//! (every state reachable from the component initial state and every state can
//! reach a final state). This is distinct from determinism, no-edge-into-initial
//! normalization, and resolved-call validation (all already covered).
//!
//! Chosen Pyglot contract: **harmless-superfluous-state behavior**, not a new
//! validation rule and not runtime checks. The canonical pilot is built from the
//! axiom via closure/shift over the *reachable* candidate set, so:
//! - an unreachable component (a rule never called from the axiom) never enters
//!   any pilot state and cannot alter executable semantics;
//! - a reachable-but-dead state (one that cannot reach a final) either never
//!   enters the pilot or yields a correct rejection, never a spurious accept,
//!   crash, or validation error.
//!
//! Unlike the intentional whole-net nullability/Ini contract (which computes
//! facts for ALL canonical nodes, including unreachable components), pilot
//! construction only ever sees the reachable core.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr1::pilot::{Elr1Build, build_elr_1};
use pyglot::pilot::types::{ParseErrorKind, TokenSource};

fn node(symbol: &SimpleSymbol, id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), id, reducible))
}
fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }
fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
	g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
}
fn t(n: &str) -> SimpleSymbol { SimpleSymbol::terminal(n) }
fn nt(n: &str) -> SimpleSymbol { SimpleSymbol::non_terminal(n) }

struct Scanned(Vec<SimpleSymbol>, usize);

impl TokenSource for Scanned {
	fn peek(&self) -> Option<pyglot::pilot::token::TerminalSymbol> {
		self.0.get(self.1).cloned().map(|s| {
			pyglot::pilot::token::TerminalSymbol::from_terminal(s).expect("terminal fixture token")
		})
	}
	fn bump(&mut self) {
		if self.1 < self.0.len() {
			self.1 += 1;
		}
	}
}

fn lex(input: &str) -> Vec<SimpleSymbol> {
	input.chars().filter(|c| !c.is_whitespace()).map(|c| t(&c.to_string())).collect()
}

fn run_on(
	grammar: &BasicGrammar,
	pilot: &pyglot::pilot::elr1::pilot::ConflictFreeElr1Pilot,
	input: &str,
) -> Result<(), ParseErrorKind> {
	let mut src = Scanned(lex(input), 0);
	pyglot::pilot::elr1::driver::recognize_elr1(pilot, grammar, &mut src, None)
		.map(|_| ())
		.map_err(|e| e.kind)
}

/// S = "a", plus an unrelated rule `U = "b" "c"` that is never called from the
/// axiom.
fn with_unreachable_component() -> BasicGrammar {
	let s = nt("S");
	let u = nt("U");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	sr.add_node(node(&s, 1, true)).unwrap();
	let sr = g.add_rule(&s, sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("a"), 1);

	let mut ur = BasicGrammarRule::new("U", node(&u, 0, false)).unwrap();
	ur.add_node(node(&u, 1, false)).unwrap();
	ur.add_node(node(&u, 2, true)).unwrap();
	let ur = g.add_rule(&u, ur).unwrap();
	edge(&mut g, ur, 0, &t("b"), 1);
	edge(&mut g, ur, 1, &t("c"), 2);
	g
}

/// S0 --"a"--> S1, where S1 is neither final nor has outgoing edges: a
/// reachable but *dead* state.
fn dead_state() -> BasicGrammar {
	let s = nt("S");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	sr.add_node(node(&s, 1, false)).unwrap();
	let sr = g.add_rule(&s, sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("a"), 1);
	g
}

#[test]
fn unreachable_component_is_harmlessly_outside_the_pilot() {
	let grammar = with_unreachable_component();
	let build = build_elr_1(&grammar).expect("valid normalized net");
	// It builds Ready (conflict-free) and never rejects as a validation error.
	assert!(!build.has_conflicts());
	let pilot = match &build {
		Elr1Build::Ready(p) => p,
		Elr1Build::Conflict(_) => unreachable!(),
	};
	// The unrelated U component (RuleId 1) never enters any pilot state.
	let u_in_pilot =
		pilot.inner().states.iter().any(|s| s.candidates.keys().any(|k| k.rule == RuleId(1)));
	assert!(!u_in_pilot, "unreachable component absent from the pilot");
	// The reachable S= "a" language still parses.
	assert!(run_on(&grammar, pilot, "a").is_ok());
	assert!(run_on(&grammar, pilot, "aa").is_err());
}

#[test]
fn dead_state_is_ready_and_never_wrongly_accepts() {
	let grammar = dead_state();
	let build = build_elr_1(&grammar).expect("valid normalized net");
	// A reachable-but-dead state is not a validation error and the builder does
	// not crash; it is a normal (empty-language) Ready pilot.
	assert!(!build.has_conflicts());
	let pilot = match &build {
		Elr1Build::Ready(p) => p,
		Elr1Build::Conflict(_) => unreachable!(),
	};
	// S cannot complete: S1 is dead, so 'a' is correctly rejected and the empty
	// string too; the dead state never yields a spurious accept.
	assert!(run_on(&grammar, pilot, "").is_err());
	assert!(run_on(&grammar, pilot, "a").is_err());
}
