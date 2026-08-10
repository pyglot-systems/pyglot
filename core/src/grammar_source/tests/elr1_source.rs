//! Source-aware canonical ELR(1) vertical witnesses.
//!
//! These route an authored EBNF grammar through source parse/resolve, lowering,
//! canonical ELR(1) pilot construction, and the ELR(1) runtime, and keep the
//! ELR(0)-vs-ELR(1) capability differential observable at the source level.

use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::source_pilot::{
	build_source_elr_1, recognize_source_elr0, recognize_source_elr1, source_conflict_origins,
	source_lookahead_origins, source_provenance_is_control_orthogonal,
};
use crate::graph::symbol::SimpleSymbol;
use crate::pilot::elr1::lookahead::LookaheadAtom;
use crate::pilot::elr1::pilot::{Elr1Build, Elr1ConflictKind, Elr1Pilot};
use crate::pilot::types::{ParseErrorKind, TokenSource};

struct Scanned(Vec<SimpleSymbol>, usize);

impl TokenSource for Scanned {
	fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
		self.0.get(self.1).cloned().map(|s| {
			crate::pilot::token::TerminalSymbol::from_terminal(s).expect("terminal fixture token")
		})
	}
	fn bump(&mut self) {
		if self.1 < self.0.len() {
			self.1 += 1;
		}
	}
}

fn lex(input: &str) -> Vec<SimpleSymbol> {
	input
		.chars()
		.filter(|c| !c.is_whitespace())
		.map(|c| SimpleSymbol::terminal(c.to_string()))
		.collect()
}

fn elr1_accepts(source: &str, input: &str) -> Result<(), ParseErrorKind> {
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("source-lowered net must be normalized");
	assert!(!build.has_conflicts(), "fixture must be canonical ELR(1): {source:?}");
	let mut tokens = Scanned(lex(input), 0);
	recognize_source_elr1(&lowered, &mut tokens).map(|_| ()).map_err(|e| e.kind)
}

fn elr0_accepts(source: &str, input: &str) -> Result<(), ParseErrorKind> {
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let pilot = super::super::source_pilot::build_source_elr_0(&lowered);
	let mut tokens = Scanned(lex(input), 0);
	recognize_source_elr0(&pilot, &mut tokens).map(|_| ()).map_err(|e| e.parse.kind)
}

#[test]
fn running_shape_is_source_elr1_only() {
	// E = T* : ELR(0) reports the repeat-vs-exit parser-class conflict; source
	// ELR(1) resolves it with one-symbol lookahead and executes.
	let source = r#"axiom E; E = T*; T = "a" | "(" E ")";"#;
	assert_eq!(elr0_accepts(source, "a").unwrap_err(), ParseErrorKind::ShiftReduceConflict);
	assert!(elr1_accepts(source, "a").is_ok());
	assert!(elr1_accepts(source, "(a)").is_ok());
	assert!(elr1_accepts(source, "a a").is_ok());
	assert_eq!(elr1_accepts(source, "(").unwrap_err(), ParseErrorKind::UnexpectedToken);
}

#[test]
fn elr0_valid_source_agrees_across_families() {
	let source = r#"axiom S; S = "a" "b";"#;
	assert!(elr0_accepts(source, "ab").is_ok());
	assert!(elr1_accepts(source, "ab").is_ok());
	assert!(elr0_accepts(source, "a").is_err());
	assert!(elr1_accepts(source, "a").is_err());
}

#[test]
fn source_genuine_elr1_shift_reduce_conflict_is_reported() {
	// S = A "b"; A = "b"? : A0 is nullable-final and also shifts 'b' with 'b' in
	// its lookahead, a genuine source-level ELR(1) shift/reduce conflict.
	let source = r#"axiom S; S = A "b"; A = "b"?;"#;
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("normalized net");
	assert!(
		build.conflicts_of(Elr1ConflictKind::ShiftReduce).next().is_some(),
		"expected a source-level ELR(1) shift/reduce conflict"
	);
}

fn pilot_candidate_facts(
	build: &Elr1Build,
) -> std::collections::BTreeSet<(crate::graph::grammar::GrammarNodeKey, LookaheadAtom)> {
	let pilot: &Elr1Pilot = match build {
		Elr1Build::Ready(p) => p.inner(),
		Elr1Build::Conflict(r) => &r.pilot,
	};
	let mut facts = std::collections::BTreeSet::new();
	for state in &pilot.states {
		for (node, pi) in &state.candidates {
			for atom in pi.iter() {
				facts.insert((*node, atom.clone()));
			}
		}
	}
	facts
}

#[test]
fn source_lookahead_origins_explain_direct_facts_without_touching_equality() {
	let source = r#"axiom S; S = "a" "b";"#;
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("normalized net");
	assert!(!build.has_conflicts(), "S = ab is canonical ELR(1)");

	let origins = source_lookahead_origins(&lowered, &build);
	assert!(!origins.is_empty(), "every real lookahead fact has a source origin");

	// The sidecar records only genuine pilot lookahead atoms (Ini, EOF, closure).
	for fact in origins.keys() {
		assert!(
			pilot_candidate_facts(&build).contains(fact),
			"sidecar must only explain real ELR(1) control facts"
		);
	}

	// Provenance is a companion: rebuilding yields the identical canonical pilot
	// and the identical sidecar, so provenance never entered state equality.
	let build2 = build_source_elr_1(&lowered).expect("normalized net");
	assert!(source_provenance_is_control_orthogonal(&lowered));
	assert_eq!(pilot_candidate_facts(&build), pilot_candidate_facts(&build2));
	assert_eq!(
		source_lookahead_origins(&lowered, &build),
		source_lookahead_origins(&lowered, &build2),
		"provenance construction is deterministic and control-orthogonal"
	);
}

#[test]
fn source_eof_lookahead_fact_has_an_explained_origin() {
	// EOF is parser control, not an authored terminal: the source sidecar must
	// explain EOF facts for reducible nodes while EOF never appears as a graph
	// symbol. The reduced final node admits EndOfInput and that fact carries a
	// source origin.
	let source = r#"axiom S; S = "a" "b";"#;
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("normalized net");

	let origins = source_lookahead_origins(&lowered, &build);
	let has_eof = origins.keys().any(|(_, atom)| matches!(atom, LookaheadAtom::EndOfInput));
	assert!(has_eof, "a genuine EOF lookahead fact is recorded and explained");
}

#[test]
fn source_shift_reduce_conflict_is_participant_qualified() {
	// S = A "b" ; A = "b"? carries a genuine source-level S/R conflict. Its
	// source evidence is participant-qualified: the single reducing participant
	// (A's final entry) has a canonical source origin, and the conflict keeps
	// its classify-only role (no shift/reduce distinction is flattened).
	let source = r#"axiom S; S = A "b"; A = "b"?;"#;
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("normalized net");

	let conflicts = source_conflict_origins(&lowered, &build);
	let sr: Vec<_> =
		conflicts.iter().filter(|(kind, _)| *kind == Elr1ConflictKind::ShiftReduce).collect();
	assert!(!sr.is_empty(), "a source S/R conflict is explained");
	// Every S/R conflict has exactly one reducing participant with a source origin.
	for (_, origins) in &sr {
		assert_eq!(origins.len(), 1, "the reducing participant is the source-qualified side");
	}
}
