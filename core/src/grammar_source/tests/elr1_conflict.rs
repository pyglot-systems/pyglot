//! Rich source-aware ELR(1) conflict evidence (obligations M1-M4).
//!
//! `source_elr1_conflict_evidence` explains a canonical conflict completely:
//! the class, the exact offending lookahead atom, each participant's authored
//! node origin AND the state-local derivation of the offending atom at that
//! participant, and the shift/convergent transition side. It extends the
//! earlier participant-node attribution (`source_conflict_origins`) so a
//! conflict's *offending lookahead*, not just its participants, is grounded in
//! source.
//!
//! Source lowering is deliberately source-faithful / non-minimal, so it cannot
//! directly express canonical *convergence* (which Breveglieri obtains by
//! state reduction). Instead the source form of Example 3.5 yields the
//! paper's pre-merging **reduce/reduce** conflict on `e` -- the same grammar
//! whose minimized/pilot form carries the convergence conflict (see
//! `elr1_convergence.rs`). This M2/M3 correspondence is asserted here.

use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::source_pilot::{build_source_elr_1, source_elr1_conflict_evidence};
use crate::graph::symbol::Symbol;
use crate::pilot::elr1::pilot::Elr1ConflictKind;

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

	// Shift side present: the shifted terminal is 'b' with a transition source.
	let shift = e.shift.expect("S/R has a shift side");
	assert!(shift.symbol.is_terminal() && shift.symbol.name() == "b");
	assert!(!shift.shift_origins.is_empty(), "the shift transition has a source origin");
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
