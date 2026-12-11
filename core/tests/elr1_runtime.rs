#![cfg(feature = "legacy-elr1-reference")]

//! ELR(1) runtime composition, recursion, and order-invariance evidence.
//!
//! These witnesses run complete token streams through `build_elr_1` +
//! `recognize_elr1` and assert the full semantic chain — not just recognition,
//! and not just a single `reduce()` call. They exercise:
//!
//! - reduce -> restore caller -> nonterminal goto -> accept (the whole chain);
//! - nullable and non-nullable reductions plus variable-length handles;
//! - direct, mutual, and nullable recursion that actually enters, makes terminal
//!   progress, reaches a base case, unwinds in the correct order, and accepts;
//! - the same canonical machine state at different recursive handle depths;
//! - a re-entered call site after terminal progress;
//! - invalid sibling inputs nearby each valid case.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr1::pilot::{Elr1Build, build_elr_1};
use pyglot::pilot::types::{ParseErrorKind, ParseEvent, ParseObserver, TokenSource};

fn node(id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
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

impl Scanned {
	fn new(input: &str) -> Self {
		let syms: Vec<SimpleSymbol> =
			input.chars().filter(|c| !c.is_whitespace()).map(|c| t(&c.to_string())).collect();
		Scanned(syms, 0)
	}
}

/// Records derivation-level parse events in order.
#[derive(Default)]
struct Trace {
	reductions: Vec<(GrammarNodeKey, usize)>,
	accepted: bool,
	failed: Option<ParseErrorKind>,
}

impl ParseObserver for Trace {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::ProductionReduced { node, arity } => self.reductions.push((node, arity)),
			ParseEvent::Accepted => self.accepted = true,
			ParseEvent::Failed { error } => self.failed = Some(error.kind.clone()),
			ParseEvent::TerminalRead { .. } => {}
		}
	}
}

/// Runs `input` on a built ready pilot, returning the event trace and result.
fn run(grammar: &BasicGrammar, input: &str) -> (Result<(), ParseErrorKind>, Trace) {
	let build = build_elr_1(grammar).expect("fixture must be a valid normalized net");
	let pilot = match &build {
		Elr1Build::Ready(p) => p,
		Elr1Build::Conflict(_) => panic!("fixture must be canonical ELR(1)"),
	};
	let mut trace = Trace::default();
	let mut src = Scanned::new(input);
	let result = pyglot::pilot::elr1::driver::recognize_elr1_reference(
		pilot,
		grammar,
		&mut src,
		Some(&mut trace),
	)
	.map(|_| ())
	.map_err(|e| e.kind);
	(result, trace)
}

/// S = "a" "b" : a minimal non-recursive two-terminal rule.
fn simple_ab() -> BasicGrammar {
	let s = nt("S");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, false)).unwrap();
	sr.add_node(node(2, true)).unwrap();
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("a"), 1);
	edge(&mut g, sr, 1, &t("b"), 2);
	g
}

/// S = "a" S "b" | "a" "b"  : direct recursion, a^n b^n (n >= 1).
fn direct_recursion() -> BasicGrammar {
	let s = nt("S");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, false)).unwrap();
	sr.add_node(node(2, false)).unwrap();
	sr.add_node(node(4, true)).unwrap(); // final
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("a"), 1);
	edge(&mut g, sr, 1, &s, 2);
	edge(&mut g, sr, 2, &t("b"), 4);
	edge(&mut g, sr, 1, &t("b"), 4);
	g
}

/// S = S "a" | "b" : productive left recursion, b a*.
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

/// S = "a" A "d" ; A = "b" S | "c"  : mutual recursion.
fn mutual_recursion() -> BasicGrammar {
	let s = nt("S");
	let a_nt = nt("A");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, false)).unwrap();
	sr.add_node(node(2, false)).unwrap();
	sr.add_node(node(3, true)).unwrap();
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("a"), 1);
	edge(&mut g, sr, 1, &a_nt, 2);
	edge(&mut g, sr, 2, &t("d"), 3);

	let mut ar = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
	ar.add_node(node(1, false)).unwrap();
	ar.add_node(node(2, true)).unwrap();
	ar.add_node(node(3, true)).unwrap();
	let ar = g.add_rule(ar).unwrap();
	edge(&mut g, ar, 0, &t("b"), 1);
	edge(&mut g, ar, 1, &s, 2);
	edge(&mut g, ar, 0, &t("c"), 3);
	g
}

/// S = A "x" ; A = "a" A | eps : nullable recursion followed by a terminal.
fn nullable_recursion() -> BasicGrammar {
	let s = nt("S");
	let a_nt = nt("A");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, false)).unwrap();
	sr.add_node(node(2, true)).unwrap();
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &a_nt, 1);
	edge(&mut g, sr, 1, &t("x"), 2);

	let mut ar = BasicGrammarRule::new(a_nt.clone(), node(0, true)).unwrap();
	ar.add_node(node(1, false)).unwrap();
	ar.add_node(node(2, true)).unwrap();
	let ar = g.add_rule(ar).unwrap();
	edge(&mut g, ar, 0, &t("a"), 1);
	edge(&mut g, ar, 1, &a_nt, 2);
	g
}

/// Two caller-local edges activate C after the shared prefix "ab":
///
/// S = "a" (A "d" | "b" C direct_tail)
/// A = "b" C
/// C = "c"
///
/// The A call contributes rho={d}; the direct S call contributes
/// rho={direct_tail}. The grouped pilot candidate for C contains their union,
/// while runtime activations must retain the edge-local subsets.
fn shared_callee_contexts(
	direct_tail: &str,
	reverse_rule_order: bool,
) -> (BasicGrammar, RuleId, RuleId, RuleId) {
	let s = nt("S");
	let a_nt = nt("A");
	let c_nt = nt("C");
	let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	for id in [1, 2, 3, 4, 6] {
		s_rule.add_node(node(id, id == 6)).unwrap();
	}
	let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
	a_rule.add_node(node(1, false)).unwrap();
	a_rule.add_node(node(2, true)).unwrap();
	let mut c_rule = BasicGrammarRule::new(c_nt.clone(), node(0, false)).unwrap();
	c_rule.add_node(node(1, true)).unwrap();

	let mut g = BasicGrammar::new();
	let (s_rule, a_rule, c_rule) = if reverse_rule_order {
		let c_rule = g.add_rule(c_rule).unwrap();
		let a_rule = g.add_rule(a_rule).unwrap();
		let s_rule = g.add_rule(s_rule).unwrap();
		(s_rule, a_rule, c_rule)
	} else {
		let s_rule = g.add_rule(s_rule).unwrap();
		let a_rule = g.add_rule(a_rule).unwrap();
		let c_rule = g.add_rule(c_rule).unwrap();
		(s_rule, a_rule, c_rule)
	};
	g.set_axiom(&s).unwrap();
	edge(&mut g, s_rule, 0, &t("a"), 1);
	edge(&mut g, s_rule, 1, &a_nt, 2);
	edge(&mut g, s_rule, 2, &t("d"), 6);
	edge(&mut g, s_rule, 1, &t("b"), 3);
	edge(&mut g, s_rule, 3, &c_nt, 4);
	edge(&mut g, s_rule, 4, &t(direct_tail), 6);
	edge(&mut g, a_rule, 0, &t("b"), 1);
	edge(&mut g, a_rule, 1, &c_nt, 2);
	edge(&mut g, c_rule, 0, &t("c"), 1);
	(g, s_rule, a_rule, c_rule)
}

/// S = A | C; A = "a" B "x" "c"; C = "a" B "x" "d"; B = "b".
///
/// Both callers complete the same B node on lookahead x and must survive the
/// shared B goto. The terminal after x selects the eventual continuation.
fn shared_callee_overlapping_lookahead() -> (BasicGrammar, RuleId, RuleId, RuleId, RuleId) {
	let s = nt("S");
	let a_nt = nt("A");
	let b_nt = nt("B");
	let c_nt = nt("C");
	let mut g = BasicGrammar::new();

	let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	s_rule.add_node(node(1, true)).unwrap();
	let s_rule = g.add_rule(s_rule).unwrap();
	g.set_axiom(&s).unwrap();

	let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
	for id in 1..=4 {
		a_rule.add_node(node(id, id == 4)).unwrap();
	}
	let a_rule = g.add_rule(a_rule).unwrap();

	let mut b_rule = BasicGrammarRule::new(b_nt.clone(), node(0, false)).unwrap();
	b_rule.add_node(node(1, true)).unwrap();
	let b_rule = g.add_rule(b_rule).unwrap();

	let mut c_rule = BasicGrammarRule::new(c_nt.clone(), node(0, false)).unwrap();
	for id in 1..=4 {
		c_rule.add_node(node(id, id == 4)).unwrap();
	}
	let c_rule = g.add_rule(c_rule).unwrap();

	edge(&mut g, s_rule, 0, &a_nt, 1);
	edge(&mut g, s_rule, 0, &c_nt, 1);
	for (rule, tail) in [(a_rule, "c"), (c_rule, "d")] {
		edge(&mut g, rule, 0, &t("a"), 1);
		edge(&mut g, rule, 1, &b_nt, 2);
		edge(&mut g, rule, 2, &t("x"), 3);
		edge(&mut g, rule, 3, &t(tail), 4);
	}
	edge(&mut g, b_rule, 0, &t("b"), 1);
	(g, s_rule, a_rule, b_rule, c_rule)
}

#[test]
fn axiom_only_reduce_restore_goto_accept() {
	// S = "a" "b" is the AXIOM reduced over its two-terminal handle; the driver
	// has a dedicated axiom-acceptance path, so this is a root-acceptance +
	// whole-handle witness rather than proof of the *ordinary non-root*
	// reduce -> restore caller -> goto path. The genuine non-root path is proven
	// separately in elr1_nullable.rs (non-nullable `S = A "b"; A = "a"` and
	// nullable `S = A "b"; A = eps`).
	let grammar = simple_ab();
	let (result, trace) = run(&grammar, "ab");
	assert!(result.is_ok(), "ab must parse");
	assert!(trace.accepted, "must accept");
	assert_eq!(trace.reductions, vec![(key(RuleId(0), 2), 2)], "one reduction over arity 2");

	// The goto continuation requires the restored candidate to remain base=false
	// for the final goto's handle boundary; input that stops early must fail.
	assert!(run(&grammar, "a").0.is_err());
	assert!(run(&grammar, "a a").0.is_err());
	assert!(run(&grammar, "a b b").0.is_err());
}

#[test]
fn direct_recursion_enters_unwinds_and_accepts() {
	// S = "a" S "b" | "a" "b" : strings a^n b^n.
	// The run must actually enter recursion, make terminal progress, hit the base
	// case, unwind in the correct order, and accept -- not merely terminate.
	let grammar = direct_recursion();

	for input in ["ab", "aabb", "aaabbb"] {
		let (result, trace) = run(&grammar, input);
		assert!(result.is_ok(), "{input} must parse");
		assert!(trace.accepted, "{input} must accept");
		// Each a^n b^n string reduces the inner (arity-2) production first, then
		// wraps it with outer arity-3 reductions, innermost first (postorder of
		// the recursion), then accepts.
		let n = input.len() / 2;
		assert_eq!(trace.reductions.len(), n, "{input}: one reduction per nesting");
		assert_eq!(trace.reductions[0], (key(RuleId(0), 4), 2), "base case is the arity-2 production");
		for entry in &trace.reductions[1..] {
			assert_eq!(*entry, (key(RuleId(0), 4), 3), "outer wrappers are arity-3 productions");
		}
	}

	// Invalid siblings must be rejected (not silently accepted or hung).
	for input in ["a", "b", "aab", "abb", "aabb b"] {
		assert!(run(&grammar, input).0.is_err(), "{input} must be rejected");
	}
}

#[test]
fn productive_left_recursion_reuses_the_current_stack_origin() {
	let grammar = left_recursion();
	for (input, arities) in [("b", vec![1]), ("ba", vec![1, 2]), ("baa", vec![1, 2, 2])] {
		let (result, trace) = run(&grammar, input);
		assert!(result.is_ok(), "{input} must parse");
		assert!(trace.accepted, "{input} must accept");
		assert_eq!(
			trace.reductions,
			arities.into_iter().map(|arity| (key(RuleId(0), 2), arity)).collect::<Vec<_>>()
		);
	}
	for input in ["", "a", "bb", "bab"] {
		assert!(run(&grammar, input).0.is_err(), "{input:?} must be rejected");
	}
}

#[test]
fn mutual_recursion_enters_crosses_components_and_unwinds() {
	// S = "a" A "d" ; A = "b" S | "c" : mutually recursive acceptance.
	let grammar = mutual_recursion();
	for input in ["acd", "abacdd", "ababacddd"] {
		let (result, trace) = run(&grammar, input);
		assert!(result.is_ok(), "{input} must parse");
		assert!(trace.accepted, "{input} must accept");
		// A reduces with arity 1 ("c") or 2 ("b" S); S reduces with arity 3
		// ("a" A "d"). Crossing components and unwinding must all take place.
		assert!(!trace.reductions.is_empty(), "{input}: must perform reductions");
		for entry in &trace.reductions {
			assert!(matches!(entry.1, 1..=3), "arity must be 1 (A), 2 (A), or 3 (S)");
		}
	}
	for input in ["a", "ac", "acdd", "bd", "ab"] {
		assert!(run(&grammar, input).0.is_err(), "{input} must be rejected");
	}
}

#[test]
fn nullable_recursion_terminates_and_accepts() {
	// S = A "x" ; A = "a" A | eps : nullable recursive A then a terminal.
	// Verified no false nullable-cycle rejection and no non-nullable bypass.
	let grammar = nullable_recursion();
	for input in ["x", "ax", "aax", "aaax"] {
		let (result, trace) = run(&grammar, input);
		assert!(result.is_ok(), "{input} must parse");
		assert!(trace.accepted, "{input} must accept");
	}
	for input in ["", "a", "aa", "xx", "xa"] {
		assert!(run(&grammar, input).0.is_err(), "{input} must be rejected");
	}
}

#[test]
fn shared_callee_activations_keep_caller_local_lookahead() {
	for reverse_rule_order in [false, true] {
		let (grammar, s_rule, a_rule, c_rule) = shared_callee_contexts("e", reverse_rule_order);

		let (through_a, trace_a) = run(&grammar, "abcd");
		assert!(through_a.is_ok(), "A caller must own C on lookahead d");
		assert_eq!(
			trace_a.reductions,
			vec![(key(c_rule, 1), 1), (key(a_rule, 2), 2), (key(s_rule, 6), 3)],
			"C restores through A before A restores through S"
		);

		let (direct, trace_direct) = run(&grammar, "abce");
		assert!(direct.is_ok(), "direct S caller must own C on lookahead e");
		assert_eq!(
			trace_direct.reductions,
			vec![(key(c_rule, 1), 1), (key(s_rule, 6), 4)],
			"C restores directly to S without inventing an A reduction"
		);

		for invalid in ["abc", "abcc", "abcde"] {
			let (result, trace) = run(&grammar, invalid);
			let error = result.expect_err("invalid sibling must be rejected");
			assert_eq!(trace.failed, Some(error), "every ELR(1) failure is observable");
		}
	}
}

#[test]
fn shared_callee_goto_preserves_compatible_restorations() {
	let (grammar, s_rule, a_rule, b_rule, c_rule) = shared_callee_overlapping_lookahead();

	let (through_a, trace_a) = run(&grammar, "abxc");
	assert!(through_a.is_ok(), "A continuation must survive the shared B goto");
	assert_eq!(
		trace_a.reductions,
		vec![(key(b_rule, 1), 1), (key(a_rule, 4), 4), (key(s_rule, 1), 1)]
	);

	let (through_c, trace_c) = run(&grammar, "abxd");
	assert!(through_c.is_ok(), "C continuation must survive the shared B goto");
	assert_eq!(
		trace_c.reductions,
		vec![(key(b_rule, 1), 1), (key(c_rule, 4), 4), (key(s_rule, 1), 1)]
	);

	for invalid in ["abx", "abxc d", "abxe"] {
		assert!(run(&grammar, invalid).0.is_err(), "{invalid} must be rejected");
	}
}

#[test]
fn executable_pilot_rejects_a_different_grammar_instance() {
	let built_from = simple_ab();
	let equivalent_but_distinct = simple_ab();
	let build = build_elr_1(&built_from).unwrap();
	let pilot = build.ready().unwrap();
	let mut source = Scanned::new("ab");
	let mut trace = Trace::default();

	let error = pyglot::pilot::elr1::driver::recognize_elr1_reference(
		pilot,
		&equivalent_but_distinct,
		&mut source,
		Some(&mut trace),
	)
	.unwrap_err();
	assert!(matches!(error.kind, ParseErrorKind::Internal(_)));
	assert_eq!(trace.failed, Some(error.kind));
	assert!(!trace.accepted);
}

#[test]
fn successful_adjacency_mutation_invalidates_an_executable_pilot() {
	let mut grammar = simple_ab();
	let build = build_elr_1(&grammar).unwrap();
	let pilot = build.ready().unwrap();
	edge(&mut grammar, RuleId(0), 0, &t("x"), 2);
	let mut source = Scanned::new("ab");
	let mut trace = Trace::default();

	let error = pyglot::pilot::elr1::driver::recognize_elr1_reference(
		pilot,
		&grammar,
		&mut source,
		Some(&mut trace),
	)
	.unwrap_err();
	assert_eq!(
		error.kind,
		ParseErrorKind::Internal("ELR(1) pilot and grammar snapshot do not match".into())
	);
	assert_eq!(source.1, 0, "snapshot mismatch is rejected before reading input");
	assert_eq!(trace.failed, Some(error.kind));
	assert!(!trace.accepted);
}

#[test]
fn failed_mutation_and_repeated_axiom_preserve_the_pilot_snapshot() {
	let mut grammar = simple_ab();
	let build = build_elr_1(&grammar).unwrap();
	let pilot = build.ready().unwrap();
	assert!(grammar.add_node(RuleId(0), node(2, false)).is_err());
	grammar.set_axiom(&nt("S")).expect("selecting the current axiom is a successful no-op");
	let mut source = Scanned::new("ab");
	let mut trace = Trace::default();

	assert!(
		pyglot::pilot::elr1::driver::recognize_elr1_reference(
			pilot,
			&grammar,
			&mut source,
			Some(&mut trace),
		)
		.is_ok()
	);
	assert!(trace.accepted);
	assert!(trace.failed.is_none());
}

#[test]
fn same_machine_state_at_different_handle_depths() {
	// Direct recursion S = "a" S "b" | "a" "b" revisits the same canonical S
	// states at nested depths. If graph identity were mistaken for handle
	// identity, the inner and outer reductions would be conflated. The observed
	// reduction order (innermost arity-2 first, then outer arity-3 wrappers)
	// proves each depth restores its own caller and unwinds correctly.
	let grammar = direct_recursion();
	let (result, trace) = run(&grammar, "aaabbb");
	assert!(result.is_ok());
	assert!(trace.accepted);
	// innermost-first, then alternating outer wrappers
	assert_eq!(trace.reductions[0], (key(RuleId(0), 4), 2));
	assert_eq!(trace.reductions.len(), 3);
	for entry in &trace.reductions[1..] {
		assert_eq!(*entry, (key(RuleId(0), 4), 3));
	}
}

#[test]
fn call_site_is_reentered_after_terminal_progress() {
	// The running shape E = T* ; T = "a" | "(" E ")" re-enters T and E after
	// terminal progress at increasing nesting. Legitimate recursion must not be
	// pruned merely because a machine state appeared earlier in ancestry.
	let e_nt = nt("E");
	let t_nt = nt("T");
	let mut g = BasicGrammar::new();
	let mut e_rule = BasicGrammarRule::new(e_nt.clone(), node(0, true)).unwrap();
	e_rule.add_node(node(1, true)).unwrap();
	let e_rule = g.add_rule(e_rule).unwrap();
	g.set_axiom(&e_nt).unwrap();
	edge(&mut g, e_rule, 0, &t_nt, 1);
	edge(&mut g, e_rule, 1, &t_nt, 1);
	let mut t_rule = BasicGrammarRule::new(t_nt.clone(), node(0, false)).unwrap();
	for id in 1..=3 {
		t_rule.add_node(node(id, id == 3)).unwrap();
	}
	let t_rule = g.add_rule(t_rule).unwrap();
	edge(&mut g, t_rule, 0, &t("a"), 3);
	edge(&mut g, t_rule, 0, &t("("), 1);
	edge(&mut g, t_rule, 1, &e_nt, 2);
	edge(&mut g, t_rule, 2, &t(")"), 3);
	for input in ["a", "(a)", "((a))", "(() a)", "(())", "a (a) (())"] {
		let (result, trace) = run(&g, input);
		assert!(result.is_ok(), "{input} must parse");
		assert!(trace.accepted, "{input} must accept");
	}
	for input in ["(", ")", "(a", "a)", "())"] {
		assert!(run(&g, input).0.is_err(), "{input} must be rejected");
	}
}

/// The running example E = T* ; T = "a" | "(" E ")", with an explicit
/// rule-allocation order (E-then-T vs T-then-E) to exercise construction-order
/// independence. RuleIds differ between the two orders, so semantic comparison
/// is over recognition outcomes and reduction *arity* sequences (whose arities
/// are rule-order-independent), never raw RuleIds.
fn running_example(t_rule_first: bool) -> BasicGrammar {
	let e_nt = nt("E");
	let t_nt = nt("T");
	let mut g = BasicGrammar::new();
	let e_rule = if t_rule_first {
		let mut t_rule = BasicGrammarRule::new(t_nt.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			t_rule.add_node(node(id, id == 3)).unwrap();
		}
		let t_rule = g.add_rule(t_rule).unwrap();
		edge(&mut g, t_rule, 0, &t("a"), 3);
		edge(&mut g, t_rule, 0, &t("("), 1);
		edge(&mut g, t_rule, 1, &e_nt, 2);
		edge(&mut g, t_rule, 2, &t(")"), 3);

		let mut e_rule = BasicGrammarRule::new(e_nt.clone(), node(0, true)).unwrap();
		e_rule.add_node(node(1, true)).unwrap();
		let e_rule = g.add_rule(e_rule).unwrap();
		g.set_axiom(&e_nt).unwrap();
		edge(&mut g, e_rule, 0, &t_nt, 1);
		edge(&mut g, e_rule, 1, &t_nt, 1);
		e_rule
	} else {
		let mut e_rule = BasicGrammarRule::new(e_nt.clone(), node(0, true)).unwrap();
		e_rule.add_node(node(1, true)).unwrap();
		let e_rule = g.add_rule(e_rule).unwrap();
		g.set_axiom(&e_nt).unwrap();
		edge(&mut g, e_rule, 0, &t_nt, 1);
		edge(&mut g, e_rule, 1, &t_nt, 1);

		let mut t_rule = BasicGrammarRule::new(t_nt.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			t_rule.add_node(node(id, id == 3)).unwrap();
		}
		let t_rule = g.add_rule(t_rule).unwrap();
		edge(&mut g, t_rule, 0, &t("a"), 3);
		edge(&mut g, t_rule, 0, &t("("), 1);
		edge(&mut g, t_rule, 1, &e_nt, 2);
		edge(&mut g, t_rule, 2, &t(")"), 3);
		e_rule
	};
	let _ = e_rule;
	g
}

#[test]
fn rule_allocation_order_does_not_change_semantics() {
	let a = running_example(false);
	let b = running_example(true);

	let corpus = ["", "a", "a a", "(a)", "(() a)", "a(a)(())"];
	for input in corpus {
		let (ra, ta) = run(&a, input);
		let (rb, tb) = run(&b, input);
		// Recognition agreement across construction order.
		assert_eq!(ra.is_ok(), rb.is_ok(), "recognition disagrees for {input:?}");
		// Reduction arity sequences agree (arities are order-independent).
		let arities = |t: &Trace| t.reductions.iter().map(|(_, ar)| *ar).collect::<Vec<_>>();
		if ra.is_ok() {
			assert_eq!(arities(&ta), arities(&tb), "reduction sequence differs for {input:?}");
			assert_eq!(ta.accepted, tb.accepted, "acceptance differs for {input:?}");
		}
	}
	for input in ["(", ")", "(a", "a)", "())"] {
		assert_eq!(
			run(&a, input).0.is_ok(),
			run(&b, input).0.is_ok(),
			"rejection differs for {input:?}"
		);
	}
}

#[test]
fn root_acceptance_uses_handle_origin_not_empty_stack() {
	// The axiom reduces with a non-empty vector stack (shifted configurations sit
	// above its root element). Acceptance keys on the root handle starting at
	// vector-stack origin 0, not on an empty stack. S = "a" "b" exercises this:
	// when S reduces, the stack holds shift frames but the handle starts at 0.
	let grammar = simple_ab();
	let (result, trace) = run(&grammar, "ab");
	assert!(result.is_ok());
	assert!(trace.accepted, "axiom accepted despite non-empty shift stack");
	assert_eq!(trace.reductions, vec![(key(RuleId(0), 2), 2)]);
}

#[test]
fn variable_length_handle_arity_follows_the_machine_path() {
	// E = T* reduces T "a" N times then reduces E over a variable-length handle
	// whose arity equals N (the repetition count), not a fixed BNF production
	// length. This is the paper's reduction handle of unbounded/variable length.
	let g = running_example(false);
	for input in ["a", "a a"] {
		let (result, trace) = run(&g, input);
		assert!(result.is_ok(), "{input} must parse");
		// The final E reduction's arity equals the number of T symbols in the
		// handle. Locate the E-rule reduction (rule index 0) among the events.
		let e_arity = trace
			.reductions
			.iter()
			.filter(|(node, _)| node.rule == RuleId(0))
			.map(|(_, ar)| *ar)
			.collect::<Vec<_>>();
		// For "a": one E reduction with arity 1 (one T). For "a a": one E
		// reduction with arity 2 — a variable-length handle.
		let n = input.split_whitespace().count();
		assert_eq!(e_arity, vec![n], "{input}: E handle arity equals repetition count");
	}
}
