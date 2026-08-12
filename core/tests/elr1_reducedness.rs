//! Reduced-component-machine assumption audit (v9 section 10A).
//!
//! Breveglieri Definition 2.1 assumes each component machine is *reduced*
//! (every state reachable from the component initial state and every state can
//! reach a final state). This is distinct from determinism, no-edge-into-initial
//! normalization, and resolved-call validation (all already covered).
//!
//! Pyglot enforces that full paper contract at the parser-builder boundary
//! (source lowering already publishes reduced/normalized components):
//! - every state is reachable from its own component entry, independently of
//!   whether that component is called from the grammar axiom;
//! - a state that is *non-co-reachable* (cannot reach a final) is a
//!   **validation error** ([`Elr1ValidationError::NonCoreachableState`]) under
//!   the paper's reduced-component assumption (Breveglieri Def. 2.1). A single
//!   non-co-reachable edge from a reducible state creates a spurious parser
//!   conflict (a reducible state that also shifts a terminal into a dead state),
//!   so it must be rejected before pilot construction rather than silently
//!   altering conflict classification.
//!
//! - a component that is internally reduced but never called from the axiom is
//!   harmlessly outside the reachable pilot and remains valid.
//!
//! Component-local reducedness is distinct from (a) whole-grammar axiom reachability and (b) the
//! intentional whole-net nullability/Ini contract (which computes facts for ALL
//! canonical nodes, including axiom-unreachable components).

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr1::pilot::{Elr1Build, Elr1ValidationError, build_elr_1};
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
fn non_coreachable_state_is_a_validation_error() {
	// S0 --a--> S1 where S1 is non-final with no outgoing edges: S1 cannot reach
	// a final, so the component violates the paper's reduced-condition. This is
	// a normalization/reducedness validation error, not a parser-class conflict
	// and not a silently-harmless Ready grammar.
	let grammar = dead_state();
	let err = build_elr_1(&grammar).expect_err("non-co-reachable state must be rejected");
	assert!(matches!(err, Elr1ValidationError::NonCoreachableState { .. }));
}

/// S = A "b" ; A0(final) --"b"--> A1(dead, non-final). The dead edge would make
/// A0 reducible-with-lookahead-{b} AND shifting 'b' into a dead state, a
/// spurious S/R conflict; the reduced-component precondition rejects it instead.
fn mixed_live_dead() -> BasicGrammar {
	let s = nt("S");
	let a = nt("A");
	let (a_nt, b) = (nt("A"), t("b"));
	let _ = a_nt;
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	sr.add_node(node(&s, 1, false)).unwrap();
	sr.add_node(node(&s, 2, true)).unwrap();
	let sr = g.add_rule(&s, sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &a, 1);
	edge(&mut g, sr, 1, &b, 2);
	let mut ar = BasicGrammarRule::new("A", node(&a, 0, true)).unwrap();
	ar.add_node(node(&a, 1, false)).unwrap(); // A1 dead
	let ar = g.add_rule(&a, ar).unwrap();
	edge(&mut g, ar, 0, &b, 1);
	g
}

#[test]
fn mixed_live_dead_dead_branch_is_not_a_spurious_conflict() {
	// The live/dead mix is not "harmless": the non-co-reachable edge creates a
	// spurious S/R conflict on a valid normalized-looking net. The reducedness
	// precondition rejects it, so it never poisons conflict classification.
	let grammar = mixed_live_dead();
	let err = build_elr_1(&grammar).expect_err("non-co-reachable dead edge must be rejected");
	assert!(matches!(err, Elr1ValidationError::NonCoreachableState { .. }));

	// The SAME live language expressed with a reduced component (A = eps,
	// S = A "b") builds Ready and parses "b".
	let e_nt = nt("S");
	let a_nt = nt("A");
	let b = t("b");
	let mut g2 = BasicGrammar::new();
	let mut sr2 = BasicGrammarRule::new("S", node(&e_nt, 0, false)).unwrap();
	sr2.add_node(node(&e_nt, 1, false)).unwrap();
	sr2.add_node(node(&e_nt, 2, true)).unwrap();
	let sr2 = g2.add_rule(&e_nt, sr2).unwrap();
	g2.set_axiom(&e_nt).unwrap();
	edge(&mut g2, sr2, 0, &a_nt, 1);
	edge(&mut g2, sr2, 1, &b, 2);
	let _ = g2.add_rule(&a_nt, BasicGrammarRule::new("A", node(&a_nt, 0, true)).unwrap());
	let b2 = build_elr_1(&g2).expect("reduced equivalent is valid ELR(1)");
	let pilot = match &b2 {
		Elr1Build::Ready(p) => p,
		Elr1Build::Conflict(_) => panic!("reduced A=eps; S=A b is conflict-free"),
	};
	assert!(run_on(&g2, pilot, "b").is_ok());
	assert!(run_on(&g2, pilot, "bb").is_err());
}

/// S0 --a--> S1(final); plus S2 --x--> S1 where S2 is NOT reachable from S0.
/// S2 is co-reachable (can reach a final) but violates the independent
/// entry-reachability half of the component-reducedness contract.
#[test]
fn co_reachable_state_unreachable_from_component_entry_is_a_validation_error() {
	let s = nt("S");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	sr.add_node(node(&s, 1, true)).unwrap();
	sr.add_node(node(&s, 2, false)).unwrap();
	let sr = g.add_rule(&s, sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("a"), 1);
	edge(&mut g, sr, 2, &t("x"), 1);

	assert_eq!(
		build_elr_1(&g).expect_err("component-entry orphan must be rejected"),
		Elr1ValidationError::UnreachableFromComponentEntry { node: key(RuleId(0), 2) }
	);
}

#[test]
fn non_coreachability_precedes_entry_unreachability_when_both_fail() {
	// S1 is unreachable from S0 and cannot reach a final. Preserve the existing
	// non-co-reachability classification before the independent entry check.
	let s = nt("S");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, true)).unwrap();
	sr.add_node(node(&s, 1, false)).unwrap();
	let _ = g.add_rule(&s, sr).unwrap();
	g.set_axiom(&s).unwrap();

	assert_eq!(
		build_elr_1(&g).expect_err("dead orphan violates both reducedness halves"),
		Elr1ValidationError::NonCoreachableState { node: key(RuleId(0), 1) }
	);
}
