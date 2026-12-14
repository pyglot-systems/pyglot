//! Design-derived discriminators for the component compiler.
//!
//! These tests pin the two canonical counterexamples that separate a
//! source-faithful component compiler from plausible collapsed constructions:
//!
//! 1. `Digit+ ("." Digit+)?` — two equal-valued authored positions must remain
//!    distinct instances with distinct continuations. A compiler that collapses
//!    positions by label spelling merges the two `Digit` positions and accepts
//!    `1.2.3`, which is not an accepted endpoint of the authored rule.
//! 2. `A = "a" B "b" | "c" B "d"` — two call positions of the same callee must
//!    not share exits. A component that merges the two `B` positions (or gives
//!    them a shared continuation) accepts the crossed strings `a x d` and
//!    `c x b`.
//!
//! Both discriminators are asserted at two levels: the candidate topology
//! (positions, labels, causes, finals) where the component compiler lives, and
//! end-to-end canonical ELR(1) recognition where the over-acceptance would
//! actually become observable.
//!
//! These are the grammar-side instances. The lexical-side counterpart — a
//! fragment reference instantiates its definition per call site under local
//! regular-expression semantics — is pinned by
//! `crate::lexer::tests::fragment_occurrences_are_instantiated_per_call_site`.
//! The two mechanisms are deliberately different and must not be conflated:
//! an authored lexical expression is a regular expression whose fragment
//! references are per-occurrence instantiations (regular substitution, no
//! call/return), while a grammar rule reference is an atomic recursive call
//! whose language nullability belongs to parser analysis, never to the
//! caller's authored position algebra. See the module contract in
//! `super::super::candidate` and the grammar-source architecture section in
//! the repository `ARCHITECTURE.md`.

use super::super::candidate::{PositionSymbol, StateReason};
use super::super::parse_and_resolve;
use super::super::positions::RelationCause;
use super::super::publish::lower;
use super::super::resolve::ValidatedGrammarSource;
use super::super::source_pilot::{build_source_elr_1, recognize_source_elr1};
use super::super::span::SourceRuleId;
use crate::graph::symbol::SimpleSymbol;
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

/// Full vertical slice: parse/resolve, lower, canonical ELR(1) build, recognize.
/// The build must be conflict-free; a fixture with parser conflicts would not
/// witness the component-compiler property this module exists to pin.
fn elr1_accepts(source: &str, input: &str) -> Result<(), ParseErrorKind> {
	let src = parse_and_resolve(source).expect("source must validate");
	let lowered = lower(&src).expect("source must lower");
	let build = build_source_elr_1(&lowered).expect("source-lowered net must be normalized");
	assert!(!build.has_conflicts(), "fixture must be canonical ELR(1): {source:?}");
	let mut tokens = Scanned(lex(input), 0);
	recognize_source_elr1(&lowered, &mut tokens).map(|_| ()).map_err(|e| e.kind)
}

fn candidate_of(
	source: &ValidatedGrammarSource,
	rule_name: &str,
) -> super::super::candidate::ComponentCandidate {
	let index = source
		.rules
		.iter()
		.position(|rule| rule.name == rule_name)
		.map(SourceRuleId)
		.expect("rule present");
	super::super::candidate::ComponentCandidate::construct_for(
		index,
		&source.rules[index.0],
		&source.references,
	)
	.expect("candidate construction")
}

/// Finds the single state whose semantic symbol matches the predicate.
fn state_with(
	candidate: &super::super::candidate::ComponentCandidate,
	mut predicate: impl FnMut(&PositionSymbol) -> bool,
) -> usize {
	let matches: Vec<usize> = candidate
		.states
		.iter()
		.enumerate()
		.filter(|(_, state)| state.symbol.as_ref().is_some_and(|symbol| predicate(symbol)))
		.map(|(index, _)| index)
		.collect();
	assert_eq!(matches.len(), 1, "exactly one state matches the semantic symbol");
	matches[0]
}

fn nonterminal_named(name: &str) -> impl Fn(&PositionSymbol) -> bool + '_ {
	move |symbol| matches!(symbol, PositionSymbol::Nonterminal { name: n, .. } if n == name)
}

fn terminal_symbol(name: &str) -> impl Fn(&PositionSymbol) -> bool + '_ {
	move |symbol| matches!(symbol, PositionSymbol::Terminal(t) if t == name)
}

#[test]
fn repeated_call_positions_remain_distinct_instances() {
	// The worked discriminator: `Digit+ ("." Digit+)?` authors two `Digit`
	// occurrences with the same callee identity but different continuations.
	// The first may loop and may be followed by the optional fraction; the
	// second may only loop and ends the rule. Collapsing the two by label
	// spelling would additionally admit `1.2.3`.
	const GRAMMAR: &str = "axiom A; A = Digit+ (\".\" Digit+)?; Digit = \"0\" | \"1\" | \"2\";";
	let source = parse_and_resolve(GRAMMAR).unwrap();
	let candidate = candidate_of(&source, "A");

	// Both authored occurrences keep a state. Occurrence and span are the
	// source identity that distinguishes two equal-valued positions.
	let digit_states: Vec<usize> = candidate
		.states
		.iter()
		.enumerate()
		.filter(|(_, state)| state.symbol.as_ref().is_some_and(|s| nonterminal_named("Digit")(s)))
		.map(|(index, _)| index)
		.collect();
	assert_eq!(digit_states.len(), 2, "both authored Digit occurrences keep a position state");
	let first = digit_states[0];
	let second = digit_states[1];
	assert_ne!(candidate.states[first].occurrence, candidate.states[second].occurrence);
	assert_ne!(candidate.states[first].span, candidate.states[second].span);

	let dot = state_with(&candidate, terminal_symbol("."));

	// The continuations differ structurally: the first Digit position is the
	// repetition head (loop plus the boundary into the optional fraction),
	// the second is the repetition tail (loop only, no exit into the rule's
	// continuation). A merged position would have both continuations at once.
	let outgoing = |from: usize| -> Vec<_> {
		candidate
			.transitions
			.iter()
			.filter(|edge| edge.from == from)
			.map(|edge| (edge.to, edge.symbol.clone(), edge.causes.clone()))
			.collect()
	};
	let first_out = outgoing(first);
	let second_out = outgoing(second);
	assert_eq!(first_out.len(), 2, "the repetition head loops and enters the fraction");
	assert_eq!(second_out.len(), 1, "the repetition tail has no exit into the fraction");
	assert!(
		first_out.iter().any(|(to, symbol, causes)| *to == dot
			&& matches!(symbol, PositionSymbol::Terminal(t) if t == ".")
			&& causes.iter().any(|cause| matches!(cause, RelationCause::SequenceBoundary { .. }))),
		"the head-to-dot boundary must carry its SequenceBoundary cause"
	);
	assert!(
		first_out.iter().any(|(to, _, causes)| *to == first
			&& causes.iter().any(|cause| matches!(cause, RelationCause::OneOrMoreLoop { .. }))),
		"the head loop must carry its OneOrMoreLoop cause"
	);
	assert!(second_out.iter().all(|(to, ..)| *to == second));

	// The fraction's dot leads into the second digit position and has no
	// other continuation; the exact position-edge set of the worked example
	// is {(first,first), (first,dot), (dot,second), (second,second)}, plus
	// the single entry edge from FIRST.
	assert_eq!(
		candidate
			.transitions
			.iter()
			.filter(|edge| edge.from == dot)
			.map(|edge| edge.to)
			.collect::<Vec<_>>(),
		vec![second]
	);
	assert_eq!(candidate.transitions.len(), 5, "the worked example's exact edge set");

	// Acceptance is witnessed by the final set: LAST = {first, second}, and
	// the RHS is not structurally nullable, so the dedicated entry is not final.
	assert_eq!(candidate.finals.len(), 2);
	assert!(candidate.finals.contains(&first) && candidate.finals.contains(&second));
	assert!(!candidate.finals.contains(&candidate.entry));
	// FIRST = {first}: exactly one entry edge.
	assert_eq!(candidate.transitions.iter().filter(|edge| edge.from == candidate.entry).count(), 1);

	// End-to-end witnesses. `1.2.3` is the exact over-acceptance a
	// label-collapsing component produces; the fraction is a single optional
	// group, so a second dot after it is not an accepted endpoint.
	for accepted in ["0", "12", "1.2", "0.12", "222.000"] {
		assert!(elr1_accepts(GRAMMAR, accepted).is_ok(), "{accepted} must parse");
	}
	for rejected in [".", "1.", "1.2.3", "12.34.5", "0..1"] {
		assert!(elr1_accepts(GRAMMAR, rejected).is_err(), "{rejected} must not parse");
	}
}

#[test]
fn shared_call_positions_do_not_share_exits() {
	// The grammar-side instance of the fragment-linking counterexample: two
	// branches each call `B` at a distinct authored position with a distinct
	// continuation. Correct language: a x b, c x d. A component that merges
	// the two call positions, or gives them unconditional shared exits, also
	// admits the crossed strings a x d and c x b.
	const GRAMMAR: &str = "axiom A; A = \"a\" B \"b\" | \"c\" B \"d\"; B = \"x\";";
	let source = parse_and_resolve(GRAMMAR).unwrap();
	let candidate = candidate_of(&source, "A");

	let b_states: Vec<usize> = candidate
		.states
		.iter()
		.enumerate()
		.filter(|(_, state)| state.symbol.as_ref().is_some_and(|s| nonterminal_named("B")(s)))
		.map(|(index, _)| index)
		.collect();
	assert_eq!(b_states.len(), 2, "both authored B call positions keep a state");
	let first = b_states[0];
	let second = b_states[1];
	assert_ne!(candidate.states[first].occurrence, candidate.states[second].occurrence);
	assert_ne!(candidate.states[first].span, candidate.states[second].span);
	assert!(
		candidate.states[first].reason == StateReason::AuthoredReferencePosition
			&& candidate.states[second].reason == StateReason::AuthoredReferencePosition,
		"both call positions must carry the authored-reference generation reason"
	);

	// Each call position has exactly one outgoing edge, labelled by its own
	// branch continuation. A shared-exit component would present both
	// continuations at the (merged) position.
	let first_out: Vec<_> = candidate
		.transitions
		.iter()
		.filter(|edge| edge.from == first)
		.map(|edge| edge.symbol.clone())
		.collect();
	let second_out: Vec<_> = candidate
		.transitions
		.iter()
		.filter(|edge| edge.from == second)
		.map(|edge| edge.symbol.clone())
		.collect();
	assert_eq!(first_out, vec![PositionSymbol::Terminal("b".into())]);
	assert_eq!(second_out, vec![PositionSymbol::Terminal("d".into())]);

	// Acceptance: LAST = {b, d}; the RHS is not structurally nullable.
	let b_state = state_with(&candidate, terminal_symbol("b"));
	let d_state = state_with(&candidate, terminal_symbol("d"));
	assert_eq!(candidate.finals.len(), 2);
	assert!(candidate.finals.contains(&b_state) && candidate.finals.contains(&d_state));

	for accepted in ["a x b", "c x d"] {
		assert!(elr1_accepts(GRAMMAR, accepted).is_ok(), "{accepted} must parse");
	}
	for rejected in ["a x d", "c x b"] {
		assert!(
			elr1_accepts(GRAMMAR, rejected).is_err(),
			"{rejected} must not parse: shared exits across call positions would over-accept"
		);
	}
}
