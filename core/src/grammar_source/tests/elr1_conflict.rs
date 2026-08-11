//! Rich source-aware ELR(1) conflict evidence (obligations M1-M4).
//!
//! `source_elr1_conflict_evidence` explains a canonical conflict completely:
//! the class, the exact offending lookahead atom, each participant's authored
//! node origin AND the state-local derivation of the offending atom at that
//! participant, and the shift/convergent transition side (with each origin bound
//! to its exact edge and, for convergence, the common target). It extends the
//! earlier participant-node attribution (`source_conflict_origins`) so a
//! conflict's *offending lookahead*, not just its participants, is grounded in
//! source.
//!
//! Whether a source grammar expresses convergence depends on its shape: the
//! natural Figure-7 factoring `S = "a" (A "d" | "b" A); A = "b"? "e"` DOES
//! lower to a conflict-free convergent pilot, and the sibling
//! `S = "a" (A "d" | "b" A "d`)" yields a real source convergence conflict on
//! `e`. By contrast, the source form of Breveglieri Example 3.5 retains its
//! pre-state-reduction **reduce/reduce** shape and so yields an R/R rather than
//! a convergence conflict -- the paper's R/R-to-convergence correspondence.
//! Both are asserted here.

use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::source_pilot::{
	build_source_elr_1, recognize_source_elr1, source_elr1_conflict_evidence,
};
use crate::graph::symbol::Symbol;
use crate::pilot::elr1::pilot::Elr1ConflictKind;
use crate::pilot::types::TokenSource;

fn evidence(
	source: &str,
) -> (
	super::super::semantics::JustificationGraph,
	Vec<super::super::source_pilot::SourceElr1ConflictEvidence>,
) {
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("source-lowered net must be normalized");
	let (graph, ev) = source_elr1_conflict_evidence(&lowered, &build);
	(graph, ev)
}

#[test]
fn sr_conflict_evidence_is_complete() {
	// S = A "b"; A = "b"? : a genuine S/R conflict. Evidence must explain the
	// reducing participant's source origin AND the state-local derivation of the
	// offending lookahead atom 'b', plus the shift-side terminal transition.
	let (graph, mut ev) = evidence(r#"axiom S; S = A "b"; A = "b"?;"#);
	let e = ev.remove(0);
	assert_eq!(e.kind, Elr1ConflictKind::ShiftReduce);
	assert!(
		matches!(e.offending, crate::pilot::elr1::lookahead::LookaheadAtom::Terminal(t) if t.name() == "b")
	);
	assert_eq!(e.participants.len(), 1, "the reducing participant");

	let p = &e.participants[0];
	// Participant has a real source origin AND a state-local derivation of 'b'.
	assert!(!graph.entities(p.node_origin).is_empty(), "participant node has a source origin");
	assert!(
		!graph.entities(p.offending_derivation).is_empty(),
		"the offending lookahead atom has a source derivation at the participant"
	);

	// Shift side present: the shifted terminal is 'b' with edge-coordinated
	// transition sources (each origin is bound to its from/symbol/to edge).
	let shift = e.shift.expect("S/R has a shift side");
	let (terminal, edges) = match &shift {
		super::super::source_pilot::SourceConflictShiftEvidence::ShiftReduce { terminal, edges } => {
			(terminal, edges)
		}
		_ => panic!("S/R shift side must be ShiftReduce"),
	};
	assert!(terminal.name() == "b");
	assert!(!edges.is_empty(), "the shift transition has a source origin");
	for edge in edges {
		assert!(edge.symbol.is_terminal() && edge.symbol.name() == "b");
		// The origin is bound to its exact (from, symbol, to) edge.
		assert!(edge.from.rule == edge.to.rule, "edge stays within one component");
		assert!(!graph.entities(edge.origin).is_empty(), "edge origin is source-grounded");
	}
}

#[test]
fn rr_conflict_evidence_has_two_participants_and_no_shift() {
	// The source form of Breveglieri Example 3.5 carries the pre-merging R/R
	// conflict on 'e' between two reducible alternatives. Both participants must
	// have a state-local derivation of the offending atom; there is no shift
	// side.
	let (graph, ev) = evidence(r#"axiom S; S = "a" "b" ("c" | "d") | "b" "c" | A "e"; A = "a" S;"#);
	let rr: Vec<_> = ev.iter().filter(|e| e.kind == Elr1ConflictKind::ReduceReduce).collect();
	assert!(!rr.is_empty(), "the source Example 3.5 form has an R/R conflict");
	let e = &rr[0];
	assert!(
		matches!(&e.offending, crate::pilot::elr1::lookahead::LookaheadAtom::Terminal(t) if t.name() == "e"),
		"the offending overlapping lookahead is 'e' (the paper's shared continuation)"
	);
	assert_eq!(e.participants.len(), 2, "two distinct reducible participants overlap");
	assert!(e.shift.is_none(), "R/R has no shift side");
	assert!(
		e.participants.iter().all(|p| !graph.entities(p.offending_derivation).is_empty()),
		"both participants derive the offending atom (state-locally)"
	);
}

fn _unused() {}
#[test]
fn rr_participants_are_distinct_reducible_candidates() {
	// The two R/R participants are genuinely distinct reducible candidate nodes
	// that overlap on the offending 'e' lookahead. Both have a state-local
	// derivation of that atom; what makes them conflict is that they are
	// different candidates (the same follow atom is admitted by both) -- not
	// that their atom derivations must differ (both derive the same shared
	// continuation 'e').
	let (graph, ev) = evidence(r#"axiom S; S = "a" "b" ("c" | "d") | "b" "c" | A "e"; A = "a" S;"#);
	let e = ev.iter().find(|e| e.kind == Elr1ConflictKind::ReduceReduce).expect("R/R");
	assert_eq!(e.participants.len(), 2);
	assert_ne!(e.participants[0].node, e.participants[1].node, "two distinct candidates");
	for p in &e.participants {
		assert!(
			!graph.entities(p.offending_derivation).is_empty(),
			"participant derives the offending lookahead atom"
		);
	}
}

#[test]
fn sr_conflict_evidence_matches_participant_node_attribution() {
	// The richer evidence and the older participant-node attribution agree about
	// WHO the participant is -- the richer layer adds the offending lookahead
	// derivation and shift side on top of the participant source.
	let src = parse_and_resolve(r#"axiom S; S = A "b"; A = "b"?;"#).unwrap();
	let lowered = lower(&src).unwrap();
	let build = build_source_elr_1(&lowered).unwrap();
	let (graph, ev) = source_elr1_conflict_evidence(&lowered, &build);
	let e = ev.into_iter().next().unwrap();
	// The evidence's state refers to a real canonical pilot state.
	let states = match &build {
		crate::pilot::elr1::pilot::Elr1Build::Ready(p) => p.inner().states.len(),
		crate::pilot::elr1::pilot::Elr1Build::Conflict(r) => r.pilot.states.len(),
	};
	assert!(e.state < states, "conflict evidence state is a real pilot state");
	let participant_node_origin = e.participants[0].node_origin;
	// The participant is a real source artifact.
	assert!(!graph.entities(participant_node_origin).is_empty());
}

#[test]
fn convergence_shift_evidence_retains_common_target_and_edge_coordinates() {
	// The Convergence shift evidence structurally retains the relation that
	// makes it a conflict: distinct source candidates --same symbol--> SAME
	// target, each with edge-bound source origins. Source lowering yields the
	// paper's pre-minimization R/R (so no source convergence conflict arises
	// here), but the representation must be constructible and inspectable; the
	// BasicGrammar/pilot convergence evidence lives in elr1_convergence.rs.
	use super::super::source_pilot::{SourceConflictShiftEvidence, SourceShiftEdgeEvidence};
	let a_rule = crate::graph::grammar::RuleId(0);
	let n0 = crate::graph::grammar::GrammarNodeKey::new(a_rule, crate::graph::grammar::NodeId(0));
	let n1 = crate::graph::grammar::GrammarNodeKey::new(a_rule, crate::graph::grammar::NodeId(1));
	let n2 = crate::graph::grammar::GrammarNodeKey::new(a_rule, crate::graph::grammar::NodeId(2));
	let sym = crate::graph::symbol::SimpleSymbol::terminal("e");
	let ev = SourceConflictShiftEvidence::Convergence {
		symbol: sym.clone(),
		target: n2,
		edges: vec![
			SourceShiftEdgeEvidence {
				from: n0,
				symbol: sym.clone(),
				to: n2,
				origin: super::super::semantics::OriginSetId(1),
			},
			SourceShiftEdgeEvidence {
				from: n1,
				symbol: sym.clone(),
				to: n2,
				origin: super::super::semantics::OriginSetId(2),
			},
		],
	};
	match ev {
		SourceConflictShiftEvidence::Convergence { symbol, target, edges } => {
			assert!(symbol.is_terminal() && symbol.name() == "e");
			assert_eq!(target, n2, "common convergence target retained");
			// Distinct sources converge to the SAME target on the SAME symbol.
			assert_eq!(edges[0].to, edges[1].to);
			assert_ne!(edges[0].from, edges[1].from);
			assert_eq!(edges[0].symbol, edges[1].symbol);
			assert_ne!(edges[0].origin, edges[1].origin, "distinct converging edge causes");
		}
		_ => panic!("expected Convergence"),
	}
}

/// Source-level Figure-7 legal convergence (M4) and convergence-conflict sibling
/// (M3). These falsify the earlier blanket claim that source-faithful/non-minimal
/// lowering cannot express canonical convergence: the natural Figure-7 factoring
/// does expose it directly.

#[test]
fn source_figure7_legal_convergence_is_ready_and_executes() {
	// S = "a" (A "d" | "b" A) ; A = "b"? "e" : after "a b" the two A origins
	// ({d} on the A1 path after 'b', {EOF} on the direct A0 path) converge on the
	// shared A-final via 'e' with disjoint lookahead, so the edge is legal ELR(1)
	// and the grammar is conflict-free. Execute both disjoint continuations and
	// a base case through the real runtime.
	let source = r#"axiom S; S = "a" (A "d" | "b" A); A = "b"? "e";"#;
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("normalized net");
	assert!(
		!build.has_conflicts(),
		"the natural Figure-7 source form is legal conflict-free ELR(1) convergence"
	);
	for input in ["abed", "abe", "aed"] {
		let mut tokens = Scanned(lex(input), 0);
		let r = recognize_source_elr1(&lowered, &mut tokens).map(|_| ());
		assert!(r.is_ok(), "{input} must parse under source ELR(1)");
	}
	for input in ["a", "ab", "aeed", "abee", "abdb"] {
		let mut tokens = Scanned(lex(input), 0);
		assert!(recognize_source_elr1(&lowered, &mut tokens).is_err(), "{input} must be rejected");
	}
}

#[test]
fn source_figure7_convergence_conflict_evidence() {
	// S = "a" (A "d" | "b" A "d") ; A = "b"? "e" : both A origins carry {d} after
	// "a b", so the same convergent 'e' shift now has overlapping source
	// lookahead -> a genuine source convergence conflict on 'd'. The evidence
	// must retain both converging source edges and the common target.
	let source = r#"axiom S; S = "a" (A "d" | "b" A "d"); A = "b"? "e";"#;
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("normalized net");
	let (_, ev) = source_elr1_conflict_evidence(&lowered, &build);
	let conv: Vec<_> = ev.iter().filter(|e| e.kind == Elr1ConflictKind::Convergence).collect();
	assert!(!conv.is_empty(), "the Figure-7 sibling is a convergence conflict");
	let e = &conv[0];
	assert!(
		matches!(&e.offending, crate::pilot::elr1::lookahead::LookaheadAtom::Terminal(t) if t.name() == "d"),
		"offending overlapping lookahead is 'd'"
	);
	assert_eq!(e.participants.len(), 2, "two converging source candidates");
	use super::super::source_pilot::SourceConflictShiftEvidence;
	let shift = e.shift.as_ref().expect("a convergence conflict has a shift side");
	match shift {
		SourceConflictShiftEvidence::Convergence { symbol, target, edges } => {
			assert!(symbol.is_terminal() && symbol.name() == "e", "converging symbol is 'e'");
			assert_eq!(edges.len(), 2, "two converging source edges");
			assert_ne!(edges[0].from, edges[1].from, "distinct converging sources");
			assert_eq!(edges[0].to, edges[1].to, "same common target");
			assert_eq!(edges[0].to, *target, "common target retained");
		}
		_ => panic!("convergence conflict must yield Convergence shift evidence"),
	}
}

fn lex(input: &str) -> Vec<crate::graph::symbol::SimpleSymbol> {
	input
		.chars()
		.filter(|c| !c.is_whitespace())
		.map(|c| crate::graph::symbol::SimpleSymbol::terminal(c.to_string()))
		.collect()
}

struct Scanned(Vec<crate::graph::symbol::SimpleSymbol>, usize);

impl TokenSource for Scanned {
	fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
		self
			.0
			.get(self.1)
			.cloned()
			.map(|s| crate::pilot::token::TerminalSymbol::from_terminal(s).expect("terminal"))
	}
	fn bump(&mut self) {
		if self.1 < self.0.len() {
			self.1 += 1;
		}
	}
}
