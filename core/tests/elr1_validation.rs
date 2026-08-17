//! Normalized-machine validation and ELR(0)/ELR(1) event differential evidence.
//!
//! Keeps the three failure classes distinct (Breveglieri Def. 2.1 + build
//! boundaries): invalid construction input is a validation error
//! ([`Elr1ValidationError`]), a valid-but-conflicted grammar is a parser-class
//! conflict, and a conflict-free grammar is an executable pilot. Validation
//! requires an explicit axiom and rejects duplicate same-symbol transitions,
//! cross-component targets, edges into a component's initial state, and
//! unresolved nonterminal calls, while accepting legal cycles, multiple finals,
//! initial-and-final states, and shared targets reached from distinct sources.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr1::pilot::{Elr1ValidationError, build_elr_1};

fn node(id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
}
fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }
fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
	g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
}
fn t(n: &str) -> SimpleSymbol { SimpleSymbol::terminal(n) }
fn nt(n: &str) -> SimpleSymbol { SimpleSymbol::non_terminal(n) }

#[test]
fn empty_grammar_without_axiom_is_a_validation_error() {
	assert_eq!(
		build_elr_1(&BasicGrammar::new()).expect_err("empty grammar has no explicit axiom"),
		Elr1ValidationError::MissingAxiom
	);
}

#[test]
fn normalized_nonempty_grammar_without_axiom_is_a_validation_error() {
	let s = nt("S");
	let mut grammar = BasicGrammar::new();
	grammar.add_rule(BasicGrammarRule::new(s, node(0, true)).unwrap()).unwrap();

	assert_eq!(
		build_elr_1(&grammar).expect_err("normalized grammar requires an explicit axiom"),
		Elr1ValidationError::MissingAxiom
	);
}

#[test]
fn machine_normalization_errors_precede_missing_axiom() {
	let s = nt("S");
	let mut rule = BasicGrammarRule::new(s, node(0, true)).unwrap();
	rule.add_node(node(1, false)).unwrap();
	let mut grammar = BasicGrammar::new();
	grammar.add_rule(rule).unwrap();

	assert!(matches!(
		build_elr_1(&grammar).expect_err("machine normalization runs before axiom validation"),
		Elr1ValidationError::NonCoreachableState { .. }
	));
}

#[test]
fn edge_into_component_start_is_a_validation_error() {
	// A = "a" "b" with a back-edge into A0 (the component's initial state)
	// violates the no-reentrance normalization; it must be a validation error,
	// not a parser-class conflict.
	let a = nt("A");
	let mut g = BasicGrammar::new();
	let mut ar = BasicGrammarRule::new(a.clone(), node(0, false)).unwrap();
	ar.add_node(node(1, false)).unwrap();
	ar.add_node(node(2, true)).unwrap();
	let ar = g.add_rule(ar).unwrap();
	g.set_axiom(&a).unwrap();
	edge(&mut g, ar, 0, &t("a"), 1);
	edge(&mut g, ar, 1, &t("b"), 2);
	// Illegal: edge back into A0.
	edge(&mut g, ar, 2, &t("z"), 0);

	let err = build_elr_1(&g).expect_err("edge into a component start must be rejected");
	assert!(matches!(err, Elr1ValidationError::EdgeIntoStart { .. }));
}

#[test]
fn unresolved_nonterminal_call_fails_loudly() {
	// S = X "a"  where X is a nonterminal symbol with no registered rule.
	// An unresolved call must never be silently treated as non-nullable or as
	// contributing nothing; it is a validation error.
	let s = nt("S");
	let unresolved = nt("X");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, false)).unwrap();
	sr.add_node(node(2, true)).unwrap();
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &unresolved, 1);
	edge(&mut g, sr, 1, &t("a"), 2);

	let err = build_elr_1(&g).expect_err("unresolved call must be a validation error");
	assert!(matches!(err, Elr1ValidationError::UnresolvedCall { .. }));
}

#[test]
fn machine_edge_target_must_remain_in_its_source_component() {
	// Calls are represented by nonterminal labels whose return target remains in
	// the caller. A raw edge into another component is neither a call nor a legal
	// component transition, even when both components are otherwise reduced.
	let s = nt("S");
	let u = nt("U");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, true)).unwrap();
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("a"), 1);

	let mut ur = BasicGrammarRule::new(u.clone(), node(0, false)).unwrap();
	ur.add_node(node(1, true)).unwrap();
	let ur = g.add_rule(ur).unwrap();
	edge(&mut g, ur, 0, &t("u"), 1);
	g.add_edge(key(sr, 0), t("x"), key(ur, 1)).unwrap();

	assert_eq!(
		build_elr_1(&g).expect_err("cross-component continuation target must be rejected"),
		Elr1ValidationError::CrossComponentEdge { from: key(sr, 0), target: key(ur, 1) }
	);
}

#[test]
fn duplicate_same_symbol_outgoing_is_a_validation_error() {
	// A0 --"a"--> A1 and A0 --"a"--> A2 is nondeterminism, a normalization
	// violation (not ELR convergence).
	let a = nt("A");
	let mut g = BasicGrammar::new();
	let mut ar = BasicGrammarRule::new(a.clone(), node(0, false)).unwrap();
	for id in 1..=3 {
		ar.add_node(node(id, id == 3)).unwrap();
	}
	let ar = g.add_rule(ar).unwrap();
	g.set_axiom(&a).unwrap();
	edge(&mut g, ar, 0, &t("a"), 1);
	edge(&mut g, ar, 0, &t("a"), 2);
	edge(&mut g, ar, 1, &t("b"), 3);
	edge(&mut g, ar, 2, &t("b"), 3);

	let err = build_elr_1(&g).expect_err("nondeterministic node must be rejected");
	assert!(matches!(err, Elr1ValidationError::NondeterministicNode { .. }));
}

#[test]
fn cycles_multiple_finals_and_initial_final_are_accepted() {
	// A doubly-final recursive net with a graph-native loop (cycle) and multiple
	// finals is legal normalized ELR(1), so long as it is otherwise normalized
	// and conflict-free. The running shape E = T* has an initial-and-final axiom
	// entry and recursive cycles; build_elr_1 accepts it as Ready.
	let e_nt = nt("E");
	let t_nt = nt("T");
	let mut g = BasicGrammar::new();
	let mut er = BasicGrammarRule::new(e_nt.clone(), node(0, true)).unwrap();
	er.add_node(node(1, true)).unwrap();
	let er = g.add_rule(er).unwrap();
	g.set_axiom(&e_nt).unwrap();
	edge(&mut g, er, 0, &t_nt, 1);
	edge(&mut g, er, 1, &t_nt, 1); // self-loop: graph-native cycle
	let mut tr = BasicGrammarRule::new(t_nt.clone(), node(0, false)).unwrap();
	for id in 1..=3 {
		tr.add_node(node(id, id == 3)).unwrap();
	}
	let tr = g.add_rule(tr).unwrap();
	edge(&mut g, tr, 0, &t("a"), 3);
	edge(&mut g, tr, 0, &t("("), 1);
	edge(&mut g, tr, 1, &e_nt, 2);
	edge(&mut g, tr, 2, &t(")"), 3);

	let build = build_elr_1(&g).expect("cycles + multiple + initial finals are legal");
	assert!(!build.has_conflicts(), "E=T* is canonical ELR(1)");
}

#[test]
fn shared_target_from_distinct_sources_is_not_nondeterminism() {
	// Two distinct source states both shifting the same terminal to a shared
	// target is ELR convergence, not machine nondeterminism. This is the
	// Example 3.5 structure (2S/4S -> 3S); it must pass normalization and be
	// classified as pilot convergence, never rejected as a NondeterministicNode.
	// (Full convergence classification is asserted in elr1_convergence.rs.)
	let s = nt("S");
	let a_nt = nt("A");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	for id in 1..=5 {
		sr.add_node(node(id, id == 3)).unwrap();
	}
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &t("a"), 1);
	edge(&mut g, sr, 1, &t("b"), 2);
	edge(&mut g, sr, 2, &t("c"), 3);
	edge(&mut g, sr, 2, &t("d"), 3);
	edge(&mut g, sr, 0, &t("b"), 4);
	edge(&mut g, sr, 4, &t("c"), 3);
	edge(&mut g, sr, 0, &a_nt, 5);
	edge(&mut g, sr, 5, &t("e"), 3);
	let mut ar = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
	ar.add_node(node(1, false)).unwrap();
	ar.add_node(node(2, true)).unwrap();
	let ar = g.add_rule(ar).unwrap();
	edge(&mut g, ar, 0, &t("a"), 1);
	edge(&mut g, ar, 1, &s, 2);

	// Normalization passes (no NondeterministicNode / EdgeIntoStart /
	// UnresolvedCall); the result is a Convergence-classified build.
	let build = build_elr_1(&g).expect("shared targets are legal, not nondeterminism");
	assert!(
		build
			.conflicts()
			.iter()
			.any(|c| { matches!(c.kind, pyglot::pilot::elr1::pilot::Elr1ConflictKind::Convergence) }),
		"shared-target topology is convergence, not a validation error"
	);
}
