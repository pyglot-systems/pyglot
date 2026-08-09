//! Structured fatal generated-parser diagnostics: span-aware error reports.
//!
//! These tests drive the runtime with a token source that supplies real
//! target-input spans, and assert that a fatal `ParseError` carries the
//! offending token's byte range (or the EOF position) without consuming
//! lookahead.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::driver::recognize_elr0;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::elr0::pilot_graph::PilotGraph;
use pyglot::pilot::token::TargetSpan;
use pyglot::pilot::types::{NodeId, ParseErrorKind, TokenSource};

/// A token source whose tokens carry explicit, byte-accurate spans.
struct SpannedTokens {
	toks: Vec<(SimpleSymbol, TargetSpan)>,
	eof_location: TargetSpan,
	at: usize,
	bumps: usize,
}

impl SpannedTokens {
	fn new(toks: Vec<(SimpleSymbol, TargetSpan)>, eof_location: TargetSpan) -> Self {
		Self { toks, eof_location, at: 0, bumps: 0 }
	}
}

impl TokenSource for SpannedTokens {
	fn peek(&self) -> Option<pyglot::pilot::TerminalSymbol> {
		let symbol: Option<SimpleSymbol> = self.toks.get(self.at).map(|(s, _)| s.clone());
		symbol.map(|symbol| {
			pyglot::pilot::TerminalSymbol::from_terminal(symbol)
				.expect("TokenSource fixture contains only authored terminals")
		})
	}
	fn bump(&mut self) {
		if self.at < self.toks.len() {
			self.at += 1;
			self.bumps += 1;
		}
	}
	fn token_span(&self) -> Option<TargetSpan> { self.toks.get(self.at).map(|(_, sp)| *sp) }
	fn eof_location(&self) -> Option<TargetSpan> { Some(self.eof_location) }
}

fn node(symbol: &SimpleSymbol, id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), id, reducible))
}

/// S -> A "b" ; A -> "a". Accepts exactly `a b`.
fn nested_pilot() -> PilotGraph {
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	s_rule.add_node(node(&s, 1, false)).unwrap();
	s_rule.add_node(node(&s, 2, true)).unwrap();
	let mut a_rule = BasicGrammarRule::new("A", node(&a_nt, 0, false)).unwrap();
	a_rule.add_node(node(&a_nt, 1, true)).unwrap();
	let mut g = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let s_id = g.add_rule(&s, s_rule).unwrap();
	let a_id = g.add_rule(&a_nt, a_rule).unwrap();
	g.set_axiom(&s).unwrap();
	g.add_edge(
		GrammarNodeKey::new(s_id, NodeId(0)),
		a_nt.clone(),
		GrammarNodeKey::new(s_id, NodeId(1)),
	)
	.unwrap();
	g.add_edge(GrammarNodeKey::new(s_id, NodeId(1)), b.clone(), GrammarNodeKey::new(s_id, NodeId(2)))
		.unwrap();
	g.add_edge(GrammarNodeKey::new(a_id, NodeId(0)), a.clone(), GrammarNodeKey::new(a_id, NodeId(1)))
		.unwrap();
	build_elr_0(&g)
}

/// S accepts both "a" and "a" "b"; after "a" a shift/reduce conflict arises.
fn shift_reduce_pilot() -> PilotGraph {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	rule.add_node(node(&s, 1, true)).unwrap();
	rule.add_node(node(&s, 2, true)).unwrap();
	let mut g = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let id = g.add_rule(&s, rule).unwrap();
	g.set_axiom(&s).unwrap();
	g.add_edge(GrammarNodeKey::new(id, NodeId(0)), a.clone(), GrammarNodeKey::new(id, NodeId(1)))
		.unwrap();
	g.add_edge(GrammarNodeKey::new(id, NodeId(1)), b.clone(), GrammarNodeKey::new(id, NodeId(2)))
		.unwrap();
	build_elr_0(&g)
}

#[test]
fn unexpected_token_error_reports_offending_span_without_consuming_it() {
	let pilot = nested_pilot();
	// "a" is consumed; "x" at byte [2,3) is the offending lookahead, NOT consumed.
	let mut toks = SpannedTokens::new(
		vec![
			(SimpleSymbol::terminal("a"), TargetSpan::new(0, 1)),
			(SimpleSymbol::terminal("x"), TargetSpan::new(2, 3)),
		],
		TargetSpan::point(3),
	);
	let err = recognize_elr0(&pilot, &mut toks, None).unwrap_err();
	assert_eq!(err.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(err.span, Some(TargetSpan::new(2, 3)), "offending token range");
	assert_eq!(toks.bumps, 1, "lookahead must not be consumed on error");
}

#[test]
fn early_eof_error_reports_eof_location() {
	let pilot = nested_pilot();
	// "a" consumed; EOF at the end of the buffer.
	let mut toks = SpannedTokens::new(
		vec![(SimpleSymbol::terminal("a"), TargetSpan::new(0, 1))],
		TargetSpan::point(9),
	);
	let err = recognize_elr0(&pilot, &mut toks, None).unwrap_err();
	assert_eq!(err.kind, ParseErrorKind::EarlyEof);
	assert_eq!(err.span, Some(TargetSpan::point(9)), "zero-width EOF location");
	assert_eq!(toks.bumps, 1);
}

#[test]
fn shift_reduce_conflict_keeps_lookahead_span() {
	let pilot = shift_reduce_pilot();
	let mut toks = SpannedTokens::new(
		vec![
			(SimpleSymbol::terminal("a"), TargetSpan::new(0, 1)),
			(SimpleSymbol::terminal("b"), TargetSpan::new(2, 3)),
		],
		TargetSpan::point(3),
	);
	let err = recognize_elr0(&pilot, &mut toks, None).unwrap_err();
	assert_eq!(err.kind, ParseErrorKind::ShiftReduceConflict);
	assert_eq!(err.span, Some(TargetSpan::new(2, 3)), "the competing lookahead span");
	assert_eq!(toks.bumps, 1, "conflict must not consume the lookahead");
	assert_eq!(err.expected, vec!["b".to_string()]);
}

#[test]
fn accept_consumes_all_tokens_without_error() {
	let pilot = nested_pilot();
	let mut toks = SpannedTokens::new(
		vec![
			(SimpleSymbol::terminal("a"), TargetSpan::new(0, 1)),
			(SimpleSymbol::terminal("b"), TargetSpan::new(2, 3)),
		],
		TargetSpan::point(3),
	);
	assert!(recognize_elr0(&pilot, &mut toks, None).is_ok());
	assert_eq!(toks.bumps, 2);
}
