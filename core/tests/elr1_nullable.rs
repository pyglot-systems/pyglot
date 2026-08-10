//! Exact ELR(1) nullable-reduction and axiom token/event contract, plus real
//! non-root `reduce -> restore -> goto` witnesses.
//!
//! Breveglieri Algorithm 3.11 distinguishes the initial-state / null-reduction
//! branch: a selected final-and-initial candidate reduces epsilon to `A`, pops
//! no non-empty handle, performs the nonterminal goto on `A`, and does NOT read
//! the current token. Acceptance is the axiom case at genuine end-of-input.
//!
//! These witnesses correct the earlier `S = "a" "b"` axiom-only test, which did
//! not traverse the ordinary non-root `reduce()` path. Here `A` (not the axiom)
//! reduces and is restored through the goto, for both a non-nullable and a
//! nullable callee. They also pin the token-consumption contract: how many
//! tokens the whole parse reads in each nullable configuration.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr1::pilot::{Elr1Build, build_elr_1};
use pyglot::pilot::types::{ParseErrorKind, ParseEvent, ParseObserver, TokenSource};

fn node(symbol: &SimpleSymbol, id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), id, reducible))
}
fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }
fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
	g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
}
fn t(n: &str) -> SimpleSymbol { SimpleSymbol::terminal(n) }
fn nt(n: &str) -> SimpleSymbol { SimpleSymbol::non_terminal(n) }

/// A token source that counts how many tokens were actually consumed (`reads`),
/// so token-consumption the whole parse performs is observable.
struct Counting(Vec<SimpleSymbol>, usize, usize);

impl TokenSource for Counting {
	fn peek(&self) -> Option<pyglot::pilot::token::TerminalSymbol> {
		self.0.get(self.1).cloned().map(|s| {
			pyglot::pilot::token::TerminalSymbol::from_terminal(s).expect("terminal fixture token")
		})
	}
	fn bump(&mut self) {
		if self.1 < self.0.len() {
			self.1 += 1;
			self.2 += 1;
		}
	}
}

fn words(input: &str) -> Vec<SimpleSymbol> {
	input.chars().filter(|c| !c.is_whitespace()).map(|c| t(&c.to_string())).collect()
}

#[derive(Default)]
struct Trace {
	events: Vec<String>,
	accepted: bool,
}

impl ParseObserver for Trace {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::TerminalRead { terminal, .. } => {
				self.events.push(format!("T:{}", terminal.name()));
			}
			ParseEvent::ProductionReduced { rule, arity } => {
				self.events.push(format!("R:{}:{}", rule.0, arity));
			}
			ParseEvent::Accepted => {
				self.accepted = true;
				self.events.push("ACCEPT".into());
			}
			ParseEvent::Failed { .. } => {}
		}
	}
}

struct Run {
	result: Result<(), ParseErrorKind>,
	trace: Trace,
	reads: usize,
}

fn exec(grammar: &BasicGrammar, input: &str) -> Run {
	let build = build_elr_1(grammar).expect("fixture must be a valid normalized net");
	let pilot = match &build {
		Elr1Build::Ready(p) => p,
		Elr1Build::Conflict(_) => panic!("fixture must be canonical ELR(1)"),
	};
	let mut src = Counting(words(input), 0, 0);
	let mut trace = Trace::default();
	let result =
		pyglot::pilot::elr1::driver::recognize_elr1(pilot, grammar, &mut src, Some(&mut trace))
			.map(|_| ())
			.map_err(|e| e.kind);
	Run { result, trace, reads: src.2 }
}

/// S = A "b" ; A = "a" : a non-nullable callee `A` reduced in a non-root
/// position.
fn non_nullable() -> BasicGrammar {
	let s = nt("S");
	let a_nt = nt("A");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	sr.add_node(node(&s, 1, false)).unwrap();
	sr.add_node(node(&s, 2, true)).unwrap();
	let sr = g.add_rule(&s, sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &a_nt, 1);
	edge(&mut g, sr, 1, &t("b"), 2);
	let mut ar = BasicGrammarRule::new("A", node(&a_nt, 0, false)).unwrap();
	ar.add_node(node(&a_nt, 1, true)).unwrap();
	let ar = g.add_rule(&a_nt, ar).unwrap();
	edge(&mut g, ar, 0, &t("a"), 1);
	g
}

/// S = A "b" ; A = eps : a nullable callee reduced in a non-root position.
fn nullable_sub() -> BasicGrammar {
	let s = nt("S");
	let a_nt = nt("A");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	sr.add_node(node(&s, 1, false)).unwrap();
	sr.add_node(node(&s, 2, true)).unwrap();
	let sr = g.add_rule(&s, sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &a_nt, 1);
	edge(&mut g, sr, 1, &t("b"), 2);
	let _ = g.add_rule(&a_nt, BasicGrammarRule::new("A", node(&a_nt, 0, true)).unwrap());
	g
}

/// S = "x" A "b" ; A = eps : nullable reduction restored from a base/shifted
/// runtime context.
fn nullable_after_base() -> BasicGrammar {
	let s = nt("S");
	let a_nt = nt("A");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	for id in 1..=3 {
		sr.add_node(node(&s, id, id == 3)).unwrap();
	}
	let sr = g.add_rule(&s, sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("x"), 1);
	edge(&mut g, sr, 1, &a_nt, 2);
	edge(&mut g, sr, 2, &t("b"), 3);
	let _ = g.add_rule(&a_nt, BasicGrammarRule::new("A", node(&a_nt, 0, true)).unwrap());
	g
}

/// S = eps : an empty nullable axiom.
fn empty_axiom() -> BasicGrammar {
	let s = nt("S");
	let mut g = BasicGrammar::new();
	let _ = g.add_rule(&s, BasicGrammarRule::new("S", node(&s, 0, true)).unwrap());
	g.set_axiom(&s).unwrap();
	g
}

#[test]
fn non_nullable_callee_reduce_restore_goto() {
	// S = A "b" ; A = "a", input "ab": the runtime must shift a, reduce A in a
	// non-root position, restore the S caller, goto on A, shift b, then reduce
	// and accept S. This is the real ordinary reduce -> restore -> goto path the
	// axiom-only S="a b" test could not exercise.
	let grammar = non_nullable();
	let run = exec(&grammar, "ab");
	assert!(run.result.is_ok(), "ab must parse");
	assert!(run.trace.accepted);
	assert_eq!(
		run.trace.events,
		vec!["T:a", "R:1:1", "T:b", "R:0:2", "ACCEPT"],
		"A reduces over arity 1, then S reduces over arity 2"
	);
	// Upstream regression: an unclosed A is rejected.
	assert!(exec(&grammar, "a").result.is_err());
}

#[test]
fn nullable_callee_reduce_restore_goto() {
	// S = A "b" ; A = eps, input "b": the A epsilon reduction and its goto
	// consume ZERO tokens; the whole parse reads exactly one token ('b'). The
	// R:A:0 event precedes the first terminal read.
	let grammar = nullable_sub();
	let run = exec(&grammar, "b");
	assert!(run.result.is_ok(), "b must parse");
	assert!(run.trace.accepted);
	assert_eq!(run.reads, 1, "the whole parse consumes exactly one token");
	assert_eq!(
		run.trace.events,
		vec!["R:1:0", "T:b", "R:0:2", "ACCEPT"],
		"A epsilon-reduces (arity 0) then S reduces (A b: arity 2)"
	);
}

#[test]
fn nullable_reduction_after_shifted_prefix() {
	// S = "x" A "b" ; A = eps, input "xb": the nullable A is restored/goto'd from
	// a base/shifted context; the parse consumes exactly two tokens.
	let grammar = nullable_after_base();
	let run = exec(&grammar, "xb");
	assert!(run.result.is_ok(), "xb must parse");
	assert!(run.trace.accepted);
	assert_eq!(run.reads, 2, "the whole parse consumes exactly two tokens");
	assert_eq!(
		run.trace.events,
		vec!["T:x", "R:1:0", "T:b", "R:0:3", "ACCEPT"],
		"A epsilon-reduces between the x and b reads, then S reduces (x A b: arity 3)"
	);
}

#[test]
fn empty_nullable_axiom_reduces_then_accepts() {
	// S = eps, input "": the empty nullable axiom reduces (arity 0) and accepts,
	// with zero token reads.
	let grammar = empty_axiom();
	let run = exec(&grammar, "");
	assert!(run.result.is_ok(), "empty input must parse");
	assert!(run.trace.accepted);
	assert_eq!(run.reads, 0, "no tokens consumed");
	assert_eq!(run.trace.events, vec!["R:0:0", "ACCEPT"], "reduce S (arity 0) then accept");
}

#[test]
fn nullable_axiom_with_unread_input_rejects_without_consuming() {
	// S = eps, input "b": the unread token must be rejected without acceptance
	// and without being consumed. The axiom's lookahead is EOF-only, so the
	// stray 'b' is an unexpected token; nothing is read.
	let grammar = empty_axiom();
	let run = exec(&grammar, "b");
	assert!(run.result.is_err(), "a stray token after an empty nullable axiom must be rejected");
	assert_eq!(run.reads, 0, "the unread token is not consumed");
	assert_eq!(run.result.unwrap_err(), ParseErrorKind::UnexpectedToken);
	assert!(!run.trace.accepted);
}

#[test]
fn no_progress_nullable_cycles_terminate_without_hanging() {
	// A pure nullable recursion with no terminal base could in principle loop
	// forever without consuming input. Canonical ELR(1) analysis makes every
	// such dangerous configuration either non-executable (a parser-class
	// conflict) or terminating.
	//
	// Case 1: S = eps | S (machine S0(final) -S-> S1(final)) is conflict-free
	// READY, accepts the empty string at EOF, and cleanly rejects a non-empty
	// token without hanging.
	let s = nt("S");
	let mut g1 = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, true)).unwrap();
	sr.add_node(node(&s, 1, true)).unwrap();
	let sr = g1.add_rule(&s, sr).unwrap();
	g1.set_axiom(&s).unwrap();
	edge(&mut g1, sr, 0, &s, 1);
	let b1 = build_elr_1(&g1).expect("valid normalized net");
	assert!(!b1.has_conflicts(), "S = eps | S is non-conflicting but must not hang");
	let run_empty = exec(&g1, "");
	assert!(run_empty.result.is_ok() && run_empty.trace.accepted);
	assert!(exec(&g1, "a").result.is_err());

	// Case 2: a pure nullable cycle nested under a terminal base
	// (S = A x ; A = A | eps) is a parser-class ShiftReduce conflict, hence not
	// executable -- no guard needed.
	let a_nt = nt("A");
	let mut g2 = BasicGrammar::new();
	let mut sr2 = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	sr2.add_node(node(&s, 1, false)).unwrap();
	sr2.add_node(node(&s, 2, true)).unwrap();
	let sr2 = g2.add_rule(&s, sr2).unwrap();
	g2.set_axiom(&s).unwrap();
	edge(&mut g2, sr2, 0, &a_nt, 1);
	edge(&mut g2, sr2, 1, &t("x"), 2);
	let mut ar = BasicGrammarRule::new("A", node(&a_nt, 0, true)).unwrap();
	ar.add_node(node(&a_nt, 1, true)).unwrap();
	let ar = g2.add_rule(&a_nt, ar).unwrap();
	edge(&mut g2, ar, 0, &a_nt, 1);
	let b2 = build_elr_1(&g2).expect("valid normalized net");
	assert!(
		b2.conflicts()
			.iter()
			.any(|c| matches!(c.kind, pyglot::pilot::elr1::pilot::Elr1ConflictKind::ShiftReduce)),
		"pure nullable cycle under a terminal is a ShiftReduce conflict (not executable)"
	);
}
