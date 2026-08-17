//! Source-to-pilot lookahead derivation provenance tests (obligations L1-L8,
//! re-audit of the `(node, atom)` key).
//!
//! `state_local_elr1_lookahead_derivations` explains *how* each real
//! `(state, node, lookahead-atom)` control fact arises, not just which authored
//! node it belongs to. The key is state-qualified because the same
//! `(node, atom)` can appear in distinct canonical states with different
//! contexts/derivations; a global union would cross-contaminate those
//! explanations. All witnesses go through the real source grammar -> resolve ->
//! lower -> ELR1 analysis path.

use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::semantics::{ProofSignature, SourceEntityKind};
use super::super::source_pilot::{build_source_elr_1, state_local_elr1_lookahead_derivations};
use crate::graph::grammar::GrammarNodeKey;
use crate::pilot::elr1::lookahead::LookaheadAtom;
use std::collections::{BTreeMap, BTreeSet};

type ProvMap = std::collections::BTreeMap<
	(usize, GrammarNodeKey, LookaheadAtom),
	super::super::semantics::OriginSetId,
>;
type ProvResult = (
	super::super::semantics::JustificationGraph,
	crate::graph::grammar::BasicGrammar,
	crate::pilot::elr1::pilot::Elr1Build,
	ProvMap,
);

fn lower_facts(source: &str) -> ProvResult {
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("source-lowered net must be normalized");
	let (graph, prov) = state_local_elr1_lookahead_derivations(&lowered, &build);
	(graph, lowered.grammar, build, prov)
}

#[test]
#[should_panic(expected = "source provenance and ELR(1) pilot snapshots do not match")]
fn provenance_rejects_an_equivalent_but_distinct_lowering_snapshot() {
	let first = lower(&parse_and_resolve(r#"axiom S; S = "a";"#).unwrap()).unwrap();
	let second = lower(&parse_and_resolve(r#"axiom S; S = "a";"#).unwrap()).unwrap();
	let build = build_source_elr_1(&first).unwrap();
	let _ = state_local_elr1_lookahead_derivations(&second, &build);
}

/// The running shape `E = T* ; T = "a" | "(" E ")"`, which recurses and has
/// multiple canonical states with the same machine node under different
/// lookahead contexts.
const RUNNING: &str = r#"axiom E; E = T*; T = "a" | "(" E ")";"#;

#[test]
fn lookahead_derivations_are_state_local_and_exact() {
	let (graph, grammar, build, prov) = lower_facts(RUNNING);
	let pilot = match &build {
		crate::pilot::elr1::pilot::Elr1Build::Ready(p) => p.inner(),
		crate::pilot::elr1::pilot::Elr1Build::Conflict(_) => panic!("must be Ready"),
	};

	// The recorded atom set per (state, node) is EXACTLY that state's pilot pi:
	// the sidecar never unions facts across states.
	for (si, state) in pilot.states.iter().enumerate() {
		for (node, pi) in &state.candidates {
			let recorded: std::collections::BTreeSet<LookaheadAtom> =
				prov.keys().filter(|(s, n, _)| *s == si && n == node).map(|(_, _, a)| a.clone()).collect();
			let expected: std::collections::BTreeSet<LookaheadAtom> = pi.iter().cloned().collect();
			if recorded != expected {
				println!("MISMATCH state {si} node {:?} pi={:?} recorded={:?}", node, expected, recorded);
			}
			assert_eq!(recorded, expected, "state-local provenance exactly matches that state's pi");
		}
	}
	let _ = graph;
	let _ = grammar;

	// Discriminating case: the SAME machine node appears in two distinct states
	// with different lookahead atom sets. A global (node, atom) sidecar (the
	// pre-v9 `source_lookahead_origins`) would have conflated these into one
	// per-node union; the state-qualified sidecar keeps them exact.
	let t_node = pilot
		.states
		.iter()
		.flat_map(|s| s.candidates.keys())
		.find(|n| n.rule.0 == 1)
		.copied()
		.expect("a T node occurs");
	let mut distinct_sets: std::collections::BTreeSet<Vec<LookaheadAtom>> = BTreeSet::new();
	for state in pilot.states.iter() {
		if let Some(pi) = state.candidates.get(&t_node) {
			distinct_sets.insert(pi.iter().cloned().collect());
		}
	}
	assert!(
		distinct_sets.len() >= 2,
		"the same node must have different per-state lookahead sets (state-local exactness)"
	);
}

/// A T-component entry node (`T` in `E = T* ; T = "a" | "(" E ")"`).
fn t_entry() -> GrammarNodeKey {
	crate::graph::grammar::GrammarNodeKey::new(
		crate::graph::grammar::RuleId(1),
		crate::graph::grammar::NodeId(0),
	)
}

/// Finds the origin of the first `(state, node, atom)` fact in `prov`.
fn origin_of(
	prov: &ProvMap,
	node: &GrammarNodeKey,
	atom: &LookaheadAtom,
) -> super::super::semantics::OriginSetId {
	prov
		.iter()
		.find(|((_, n, a), _)| n == node && a == atom)
		.map(|(_, o)| *o)
		.expect("a (node, atom) lookahead fact must exist")
}

fn pin(atom: LookaheadAtom) -> LookaheadAtom { atom }

#[test]
fn direct_ini_contribution_cites_a_literal() {
	// T's entry carries '(' in its closure lookahead. Its permission for '(' is
	// ultimately the direct quoted literal `"("` in `T = "(" E ")"`, so the
	// state-local provenance of the `(T-entry, '(')` fact must cite a Literal
	// source entity -- not merely the node's origin.
	let (graph, _g, _b, prov) = lower_facts(RUNNING);
	let origin = origin_of(
		&prov,
		&t_entry(),
		&pin(LookaheadAtom::Terminal(crate::pilot::token::TerminalSymbol::terminal("("))),
	);
	assert!(
		graph.entities(origin).iter().any(|e| e.kind == SourceEntityKind::Literal),
		"direct Ini contribution must cite the authored quoted literal"
	);
}

#[test]
fn callee_entry_derivation_cites_the_call_and_the_literal() {
	// T-entry ('a') arrives through the E call site's closure: provenance cites
	// BOTH the direct literal "a" AND a Reference (the call whose return/initial
	// propagates T into the closure). This is the conjunctive callee-entry
	// derivation (L2 with L1 together), not node attribution.
	let (graph, _g, _b, prov) = lower_facts(RUNNING);
	let origin = origin_of(
		&prov,
		&t_entry(),
		&pin(LookaheadAtom::Terminal(crate::pilot::token::TerminalSymbol::terminal("a"))),
	);
	let entities = graph.entities(origin);
	assert!(
		entities.iter().any(|e| e.kind == SourceEntityKind::Literal),
		"callee-entry derivation retains the direct literal cause"
	);
	assert!(
		entities.iter().any(|e| e.kind == SourceEntityKind::Reference),
		"callee-entry derivation cites the calling reference"
	);
}

#[test]
fn eof_lookahead_fact_is_parser_control_not_an_authored_terminal() {
	// The axiom entry's initial EOF fact is real parser control: EndOfInput with
	// provenance from the axiom declaration, never an authored terminal spelling
	// (no Literal).
	let (graph, _g, _b, prov) = lower_facts(RUNNING);
	let e_entry =
		GrammarNodeKey::new(crate::graph::grammar::RuleId(0), crate::graph::grammar::NodeId(0));
	let origin = origin_of(&prov, &e_entry, &pin(LookaheadAtom::EndOfInput));
	assert!(
		!graph.entities(origin).iter().any(|e| e.kind == SourceEntityKind::Literal),
		"EOF provenance must not be an authored terminal spelling"
	);
	// EOF-looking spellings stay ordinary terminals elsewhere.
	for (_, _, atom) in prov.keys() {
		if let LookaheadAtom::Terminal(t) = atom {
			let name = t.name();
			assert!(name != "$" && name != "EOF" && name != "⊣");
		}
	}
}

#[test]
fn one_exact_state_local_fact_with_two_independent_derivations() {
	// In the running shape, T's mid node (RuleId 1, NodeId 2) is reached through
	// more than one context, so a single (node, `(`) lookahead fact has two
	// independent source derivations. The OriginSetId retains both (OR), never
	// collapsing to one arbitrary justification (L6/L7).
	let (graph, _g, _b, prov) = lower_facts(RUNNING);
	let t_mid =
		GrammarNodeKey::new(crate::graph::grammar::RuleId(1), crate::graph::grammar::NodeId(2));
	let origin = origin_of(
		&prov,
		&t_mid,
		&pin(LookaheadAtom::Terminal(crate::pilot::token::TerminalSymbol::terminal("("))),
	);
	assert!(
		graph.alternatives(origin).len() >= 2,
		"two independent derivations of the same state-local lookahead fact retained"
	);
}

#[test]
fn provenance_is_rebuild_deterministic() {
	// L8 / M5 / K4: rebuilding the same grammar yields the identical
	// derivation provenance (and identical canonical pilot), so construction
	// order never leaks into the semantic justification signature or control
	// equality.
	let (_, _, build, prov) = lower_facts(RUNNING);
	let (_, _, build2, prov2) = lower_facts(RUNNING);
	assert_eq!(pilot_state_count(&build), pilot_state_count(&build2));
	assert_eq!(prov, prov2, "provenance construction is deterministic");
}

fn pilot_has_any_candidates(build: &crate::pilot::elr1::pilot::Elr1Build) -> bool {
	match build {
		crate::pilot::elr1::pilot::Elr1Build::Ready(p) => {
			p.inner().states.iter().any(|s| !s.candidates.is_empty())
		}
		crate::pilot::elr1::pilot::Elr1Build::Conflict(r) => {
			r.pilot.states.iter().any(|s| !s.candidates.is_empty())
		}
	}
}

fn pilot_state_count(build: &crate::pilot::elr1::pilot::Elr1Build) -> usize {
	match build {
		crate::pilot::elr1::pilot::Elr1Build::Ready(p) => p.inner().states.len(),
		crate::pilot::elr1::pilot::Elr1Build::Conflict(r) => r.pilot.states.len(),
	}
}

#[test]
fn recursive_nullable_provenance_terminates_and_is_stable() {
	// A right-recursive self-loop is the hard case for provenance propagation: a
	// naive nesting of conjunctive justifications grows without bound. The finite
	// simple-proof domain must terminate and stabilize rather than silently
	// truncate, even though this unanchored cycle itself does not derive epsilon.
	let source = r#"axiom S; S = A; A = "a"? A;"#;
	let (graph, _, build, prov) = lower_facts(source);
	// The provenance pass completes (the finite simple-proof domain terminates,
	// where a naive nested-justification encoding would hang) and records real
	// control facts when the pilot has any.
	assert!(pilot_state_count(&build) > 0);
	assert_eq!(
		prov.is_empty(),
		!(pilot_state_count(&build) > 0) || !pilot_has_any_candidates(&build),
		"termination + complete fact recording"
	);
	assert!(
		prov.values().all(|origin| !graph.proof_signature(*origin).is_empty()),
		"every boolean-established lookahead fact has a finite source proof"
	);
	// Stability: a second independent construction yields the identical
	// state-qualified provenance map (the fixed point, not a truncated one).
	let (_, _, build2, prov2) = lower_facts(source);
	assert_eq!(pilot_state_count(&build), pilot_state_count(&build2));
	assert_eq!(prov, prov2, "recursive-nullable provenance is a stable fixed point");
}

#[test]
fn mutually_recursive_nullable_proofs_reach_the_finite_anchor() {
	// C and D form a nullable SCC, with D's optional branch as the finite epsilon
	// anchor. B receives `z` only through the nullable return suffix C, so that
	// exact derivation must retain a finite proof reaching the anchor.
	let source = r#"axiom S; S = A "z"; A = B C; B = "b"; C = D; D = C | "d"?;"#;
	let (graph, grammar, build, prov) = lower_facts(source);
	let b_entry = entry_of(&grammar, "B");
	let origin = origin_at(
		&prov,
		pilot(&build).start_state,
		b_entry,
		LookaheadAtom::Terminal(crate::pilot::token::TerminalSymbol::terminal("z")),
	);
	assert!(
		proof_has_alternative_with_premise_kinds(
			&graph.proof_signature(origin),
			&[SourceEntityKind::OptionalBypass],
		),
		"recursive nullable proof reaches B's finite optional anchor"
	);
	assert!(prov.values().all(|origin| !graph.proof_signature(*origin).is_empty()));
}

#[test]
fn recursive_nullable_proofs_retain_all_independent_anchors() {
	// While proving S nullable, A recursively visits B while A is guarded. B must
	// not be permanently memoized with only its local "b"? anchor: when B is
	// later used as C's nullable return, its proof also has the finite path
	// through A's independent "a"? anchor.
	let source = r#"
		axiom S;
		S = A | C "z";
		A = B | "a"?;
		B = A | "b"?;
		C = X B;
		X = "x";
	"#;
	let (graph, grammar, build, prov) = lower_facts(source);
	let x_entry = entry_of(&grammar, "X");
	let origin = origin_at(
		&prov,
		pilot(&build).start_state,
		x_entry,
		LookaheadAtom::Terminal(crate::pilot::token::TerminalSymbol::terminal("z")),
	);
	let signature = graph.proof_signature(origin);
	let optional_rules = signature
		.iter()
		.filter(|alternative| alternative.causal.kind == SourceEntityKind::RootFirst)
		.flat_map(|alternative| &alternative.premises)
		.map(optional_bypass_rules)
		.find(|rules| rules.len() >= 2)
		.expect("one nullable-return premise retains both recursive anchors");
	assert_eq!(optional_rules.len(), 2, "A and B contribute independent nullable alternatives");
}

fn optional_bypass_rules(proof: &ProofSignature) -> BTreeSet<super::super::span::SourceRuleId> {
	let mut rules = BTreeSet::new();
	for alternative in proof {
		if alternative.causal.kind == SourceEntityKind::OptionalBypass {
			rules.insert(alternative.causal.source_rule);
		}
		for premise in &alternative.premises {
			rules.extend(optional_bypass_rules(premise));
		}
	}
	rules
}

#[test]
fn provenance_is_an_idempotent_fixed_point_across_states() {
	// Recomputation produces the same value as the previous round for every state
	// once stabilized. Observable: the per-(state,node) recorded atom set exactly
	// equals that state's pilot pi (so derivation never invents or drops facts),
	// and a redundant extra rebuild changes nothing.
	let (graph, grammar, build, prov) = lower_facts(RUNNING);
	let pilot = match &build {
		crate::pilot::elr1::pilot::Elr1Build::Ready(p) => p.inner(),
		crate::pilot::elr1::pilot::Elr1Build::Conflict(_) => unreachable!(),
	};
	for (si, state) in pilot.states.iter().enumerate() {
		for (node, pi) in &state.candidates {
			let recorded: BTreeSet<LookaheadAtom> =
				prov.keys().filter(|(s, n, _)| *s == si && n == node).map(|(_, _, a)| a.clone()).collect();
			let expected: BTreeSet<LookaheadAtom> = pi.iter().cloned().collect();
			assert_eq!(recorded, expected);
		}
	}
	let _ = graph;
	let _ = grammar;
	// Redundant rebuild is a semantic no-op (idempotent fixed point).
	let (_, _, _, prov2) = lower_facts(RUNNING);
	assert_eq!(prov, prov2);
}

/// The grammar-rule entry node for the nonterminal `name` (used to locate
/// callee-entry facts semantically rather than by incidental rule id).
fn entry_of(grammar: &crate::graph::grammar::BasicGrammar, name: &str) -> GrammarNodeKey {
	grammar
		.start_node_key_of(&crate::graph::symbol::SimpleSymbol::non_terminal(name))
		.expect("named rule exists")
}

#[test]
fn l3_nullable_callee_continuation_retains_nullable_cause() {
	// L3: S = P B ; P = "p" ; B = A "x" ; A = "a"?. Because A is nullable, B-entry's
	// Ini contains 'x' (the continuation), which then propagates to P-entry via
	// Ini(return). The P-entry 'x' fact's provenance must retain BOTH the authored
	// 'x' literal AND the A-nullability proof (OptionalBypass) -- the nullable
	// continuation is a source-cited cause, not a bare boolean gate.
	let source = r#"axiom S; S = P B; P = "p"; B = A "x"; A = "a"?;"#;
	let (graph, g, build, prov) = lower_facts(source);
	let p_entry = entry_of(&g, "P");
	let start = pilot(&build).start_state;
	let origin = origin_at(
		&prov,
		start,
		p_entry,
		LookaheadAtom::Terminal(crate::pilot::token::TerminalSymbol::terminal("x")),
	);
	assert!(proof_has_alternative_with_premise_kinds(
		&graph.proof_signature(origin),
		&[SourceEntityKind::OptionalBypass, SourceEntityKind::Literal],
	));

	// Falsification: with A NON-nullable (A = "a"), the nullable continuation
	// vanishes, so the caller no longer receives 'x' via it.
	let source2 = r#"axiom S; S = P B; P = "p"; B = A "x"; A = "a";"#;
	let (_, g2, _b2, prov2) = lower_facts(source2);
	assert!(
		!prov2.iter().any(|((_, node, atom), _)| {
			*node == entry_of(&g2, "P") && matches!(&atom, LookaheadAtom::Terminal(t) if t.name() == "x")
		}),
		"removing the nullable continuation must remove P-entry 'x'"
	);
}

#[test]
fn l4_nullable_return_propagates_caller_lookahead_with_cause() {
	// L4: S = A "z" ; A = B C ; B = "b" ; C = "c"?. B-entry receives the caller
	// lookahead 'z' only because the return suffix C is nullable; the provenance
	// must cite the upstream 'z' cause, the B call, AND the C nullability proof.
	let source = r#"axiom S; S = A "z"; A = B C; B = "b"; C = "c"?;"#;
	let (graph, g, build, prov) = lower_facts(source);
	let b_entry = entry_of(&g, "B");
	let origin = origin_at(
		&prov,
		pilot(&build).start_state,
		b_entry,
		LookaheadAtom::Terminal(crate::pilot::token::TerminalSymbol::terminal("z")),
	);
	assert!(
		proof_has_alternative_with_cause_and_premise_kinds(
			&graph.proof_signature(origin),
			SourceEntityKind::RootFirst,
			&[SourceEntityKind::Reference, SourceEntityKind::Literal, SourceEntityKind::OptionalBypass,],
		),
		"one B-entry derivation conjoins the call, upstream cause, and nullable-return proof"
	);

	// Falsification: with C NON-nullable (C = "c"), the nullable return is gone,
	// so B-entry must NOT receive 'z'.
	let source2 = r#"axiom S; S = A "z"; A = B C; B = "b"; C = "c";"#;
	let (_, g2, _b2, prov2) = lower_facts(source2);
	assert!(
		!prov2.iter().any(|((_, node, atom), _)| {
			*node == entry_of(&g2, "B") && matches!(&atom, LookaheadAtom::Terminal(t) if t.name() == "z")
		}),
		"removing the nullable return must remove B-entry 'z'"
	);
}

#[test]
fn l5_eof_propagates_through_nullable_call_context() {
	// L5: S = A ; A = B C ; B = "b" ; C = "c"?. EOF must propagate from the axiom
	// seed through the nullable return to an inner entry (B or C), explained as
	// parser control (EndOfInput), never an authored terminal.
	let source = r#"axiom S; S = A; A = B C; B = "b"; C = "c"?;"#;
	let (graph, g, build, prov) = lower_facts(source);
	let b_entry = entry_of(&g, "B");
	let origin = origin_at(&prov, pilot(&build).start_state, b_entry, LookaheadAtom::EndOfInput);
	let signature = graph.proof_signature(origin);
	assert!(proof_has_alternative_with_cause_and_premise_kinds(
		&signature,
		SourceEntityKind::RootFirst,
		&[SourceEntityKind::Reference, SourceEntityKind::OptionalBypass],
	));
	assert!(
		!graph.entities(origin).iter().any(|e| e.kind == SourceEntityKind::Literal),
		"propagated EOF is parser control, not an authored terminal"
	);
}

fn proof_contains_kind(proof: &ProofSignature, kind: SourceEntityKind) -> bool {
	proof.iter().any(|alternative| {
		alternative.causal.kind == kind
			|| alternative.premises.iter().any(|premise| proof_contains_kind(premise, kind.clone()))
	})
}

fn proof_has_alternative_with_premise_kinds(
	proof: &ProofSignature,
	kinds: &[SourceEntityKind],
) -> bool {
	proof.iter().any(|alternative| {
		kinds.iter().all(|kind| {
			alternative.premises.iter().any(|premise| proof_contains_kind(premise, kind.clone()))
		})
	})
}

fn proof_has_alternative_with_cause_and_premise_kinds(
	proof: &ProofSignature,
	causal_kind: SourceEntityKind,
	premise_kinds: &[SourceEntityKind],
) -> bool {
	proof.iter().any(|alternative| {
		alternative.causal.kind == causal_kind
			&& premise_kinds.iter().all(|kind| {
				alternative.premises.iter().any(|premise| proof_contains_kind(premise, kind.clone()))
			})
	})
}

fn pilot(build: &crate::pilot::elr1::pilot::Elr1Build) -> &crate::pilot::elr1::pilot::Elr1Pilot {
	match build {
		crate::pilot::elr1::pilot::Elr1Build::Ready(pilot) => pilot.inner(),
		crate::pilot::elr1::pilot::Elr1Build::Conflict(result) => &result.pilot,
	}
}

/// Exact state-qualified provenance lookup.
fn origin_at(
	prov: &ProvMap,
	state: usize,
	node: GrammarNodeKey,
	atom: LookaheadAtom,
) -> super::super::semantics::OriginSetId {
	*prov.get(&(state, node, atom)).expect("exact state-local provenance fact")
}

/// Navigates the canonical pilot from a starting state along a symbol sequence,
/// returning the resulting state (semantic discovery rather than hard-coded ids).
fn state_after(
	build: &crate::pilot::elr1::pilot::Elr1Build,
	start: usize,
	symbols: &[crate::graph::symbol::SimpleSymbol],
) -> Option<usize> {
	let pilot = match build {
		crate::pilot::elr1::pilot::Elr1Build::Ready(p) => p.inner(),
		crate::pilot::elr1::pilot::Elr1Build::Conflict(r) => &r.pilot,
	};
	let mut s = start;
	for sym in symbols {
		let tr = pilot.transitions.iter().find(|t| t.from == s && &t.symbol == sym)?;
		s = tr.to;
	}
	Some(s)
}

#[test]
fn same_node_same_atom_different_state_stays_exact() {
	// S = "a" B "t" | "b" B "t" ; B = "c": the SAME canonical node B-entry and
	// the SAME lookahead atom 't' occur in two distinct canonical states, reached
	// through the two different call sites (after 'a' and after 'b'). The
	// state-qualified provenance must keep the two explanations separate and
	// NOT cross-contaminate them into a global union.
	let source = r#"axiom S; S = "a" B "t" | "b" B "t"; B = "c";"#;
	let (graph, g, build, prov) = lower_facts(source);
	let b_entry = entry_of(&g, "B");
	let atom = LookaheadAtom::Terminal(crate::pilot::token::TerminalSymbol::terminal("t"));

	// Discover the two states by the pilots' symbol paths.
	let start = match &build {
		crate::pilot::elr1::pilot::Elr1Build::Ready(p) => p.inner().start_state,
		crate::pilot::elr1::pilot::Elr1Build::Conflict(r) => r.pilot.start_state,
	};
	let s_after_a = state_after(&build, start, &[crate::graph::symbol::SimpleSymbol::terminal("a")])
		.expect("a-path");
	let s_after_b = state_after(&build, start, &[crate::graph::symbol::SimpleSymbol::terminal("b")])
		.expect("b-path");
	assert_ne!(s_after_a, s_after_b);

	// Both states record the exact same (B-entry, 't') fact, under their own
	// state keys.
	let o_a = origin_at(&prov, s_after_a, b_entry, atom.clone());
	let o_b = origin_at(&prov, s_after_b, b_entry, atom.clone());

	// The two state-local derivations are genuinely different (different call
	// sites), so their cause sets differ.
	let ea = graph.proof_signature(o_a);
	let eb = graph.proof_signature(o_b);
	assert_ne!(ea, eb, "distinct states derive the same B-entry 't' differently");
	assert!(!ea.is_empty() && !eb.is_empty());
}

#[test]
fn multi_derivation_fact_is_pinned_state_exactly() {
	// In the running shape, a fixed T node carries '(' in some canonical state
	// through more than one independent context. Locate that state
	// semantically, then pin the fact with the exact state-qualified lookup and
	// assert both derivations are retained (not collapsed).
	let (graph, _g, _build, prov) = lower_facts(RUNNING);
	let t_mid = crate::graph::grammar::GrammarNodeKey::new(
		crate::graph::grammar::RuleId(1),
		crate::graph::grammar::NodeId(2),
	);
	let atom = LookaheadAtom::Terminal(crate::pilot::token::TerminalSymbol::terminal("("));
	let state = prov
		.keys()
		.find(|(_, node, a)| node == &t_mid && a == &atom)
		.map(|(s, _, _)| *s)
		.expect("a state-local T-mid '(' fact exists");
	let origin = origin_at(&prov, state, t_mid, atom);
	let signature = graph.proof_signature(origin);
	assert!(signature.len() >= 2, "pinned state-local fact retains independent OR derivations");
	let causal_entities =
		signature.iter().map(|alternative| &alternative.causal).collect::<BTreeSet<_>>();
	assert_eq!(
		causal_entities.len(),
		signature.len(),
		"the alternatives retain distinct authored causal operations"
	);
}

/// A normalized semantic provenance signature: for each state-local fact, the
/// normalized AND/OR proof. Compares semantic proof roles and grouping, not
/// incidental raw OriginSetId/JustificationId numbers.
fn semantic_signature(
	graph: &super::super::semantics::JustificationGraph,
	prov: &ProvMap,
) -> BTreeMap<(usize, GrammarNodeKey, LookaheadAtom), ProofSignature> {
	prov.iter().map(|(fact, origin)| (fact.clone(), graph.proof_signature(*origin))).collect()
}

#[test]
fn l8_provenance_is_semantically_deterministic() {
	// Two independent provenance constructions over the same source grammar must
	// agree on causal entities, AND premises, and OR alternatives per exact
	// state-local fact, not just flattened entities or similar raw ids.
	let (graph1, _, build1, prov1) = lower_facts(RUNNING);
	let (graph2, _, build2, prov2) = lower_facts(RUNNING);
	if let (
		crate::pilot::elr1::pilot::Elr1Build::Ready(p1),
		crate::pilot::elr1::pilot::Elr1Build::Ready(p2),
	) = (&build1, &build2)
	{
		assert_eq!(p1.inner().states.len(), p2.inner().states.len());
	}
	let sig1 = semantic_signature(&graph1, &prov1);
	let sig2 = semantic_signature(&graph2, &prov2);
	assert_eq!(sig1, sig2, "provenance construction is semantically deterministic");
}

#[test]
fn m5_provenance_is_control_orthogonal() {
	// Canonical control and provenance are separate: Elr1State / candidate
	// equality carries no provenance field, provenance lives only in the returned
	// sidecar map, and constructing provenance does not change the canonical
	// pilot (identical state/transition shape across independent builds).
	let source = parse_and_resolve(RUNNING).expect("source must validate");
	let lowered = lower(&source).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("source-lowered net must be normalized");
	let before = control_signature(&build);
	let (_, provenance) = state_local_elr1_lookahead_derivations(&lowered, &build);
	let after = control_signature(&build);
	assert_eq!(before, after, "constructing the sidecar cannot mutate canonical control");

	let rebuild = build_source_elr_1(&lowered).expect("source-lowered net must be normalized");
	assert_eq!(after, control_signature(&rebuild), "canonical reconstruction is deterministic");
	assert!(!provenance.is_empty());
}

type ControlSignature = (
	usize,
	Vec<(crate::pilot::elr1::pilot::CandidateContext, BTreeSet<GrammarNodeKey>)>,
	Vec<(
		crate::pilot::elr1::pilot::CandidateContext,
		crate::graph::symbol::SimpleSymbol,
		crate::pilot::elr1::pilot::CandidateContext,
	)>,
);

fn control_signature(build: &crate::pilot::elr1::pilot::Elr1Build) -> ControlSignature {
	let pilot = match build {
		crate::pilot::elr1::pilot::Elr1Build::Ready(pilot) => pilot.inner(),
		crate::pilot::elr1::pilot::Elr1Build::Conflict(result) => &result.pilot,
	};
	let states =
		pilot.states.iter().map(|state| (state.candidates.clone(), state.base_nodes.clone())).collect();
	let mut transitions = pilot
		.transitions
		.iter()
		.map(|transition| {
			(
				pilot.states[transition.from].candidates.clone(),
				transition.symbol.clone(),
				pilot.states[transition.to].candidates.clone(),
			)
		})
		.collect::<Vec<_>>();
	transitions.sort();
	(pilot.start_state, states, transitions)
}
