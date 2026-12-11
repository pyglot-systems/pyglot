#![cfg(feature = "legacy-elr1-reference")]

//! Differential validation across ELR(0) and ELR(1) parser families.
//!
//! For ELR(0)-valid grammars both families agree on recognition. For a grammar
//! that is ELR(1) but not ELR(0) (the Breveglieri running shape `E = T*`), the
//! ELR(0) parser reports the parser-class conflict while the canonical ELR(1)
//! parser resolves it with one-symbol lookahead and executes correctly.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::driver::recognize_elr0;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::elr1::{driver::recognize_elr1_reference, pilot::build_elr_1};
use pyglot::pilot::types::{ParseErrorKind, TokenSource};

fn node(id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
}

fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }

fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
	g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
}

/// E = T* ; T = "a" | "(" E ")". ELR(1)-only with a one-symbol-lookahead decision.
fn running_example() -> BasicGrammar {
	let e = SimpleSymbol::non_terminal("E");
	let t = SimpleSymbol::non_terminal("T");
	let a = SimpleSymbol::terminal("a");
	let lp = SimpleSymbol::terminal("(");
	let rp = SimpleSymbol::terminal(")");
	let mut g = BasicGrammar::new();
	let mut er = BasicGrammarRule::new(e.clone(), node(0, true)).unwrap();
	er.add_node(node(1, true)).unwrap();
	let er = g.add_rule(er).unwrap();
	g.set_axiom(&e).unwrap();
	edge(&mut g, er, 0, &t, 1);
	edge(&mut g, er, 1, &t, 1);
	let mut tr = BasicGrammarRule::new(t.clone(), node(0, false)).unwrap();
	for i in 1..=3 {
		tr.add_node(node(i, i == 3)).unwrap();
	}
	let tr = g.add_rule(tr).unwrap();
	edge(&mut g, tr, 0, &a, 3);
	edge(&mut g, tr, 0, &lp, 1);
	edge(&mut g, tr, 1, &e, 2);
	edge(&mut g, tr, 2, &rp, 3);
	g
}

/// S = "a" "b": a small ELR(0)-valid grammar.
fn simple_ab() -> BasicGrammar {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, false)).unwrap();
	sr.add_node(node(2, true)).unwrap();
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &a, 1);
	edge(&mut g, sr, 1, &b, 2);
	g
}

/// S = "a" | "b": one component with two distinct final machine states.
fn distinct_finals() -> (BasicGrammar, RuleId) {
	let s = SimpleSymbol::non_terminal("S");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	sr.add_node(node(1, true)).unwrap();
	sr.add_node(node(2, true)).unwrap();
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &SimpleSymbol::terminal("a"), 1);
	edge(&mut g, sr, 0, &SimpleSymbol::terminal("b"), 2);
	(g, sr)
}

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

fn tokens(input: &str) -> Vec<SimpleSymbol> {
	input
		.chars()
		.filter(|c| !c.is_whitespace())
		.map(|c| SimpleSymbol::terminal(c.to_string()))
		.collect()
}

fn elr0_outcome(g: &BasicGrammar, input: &str) -> Result<(), ParseErrorKind> {
	let pilot = build_elr_0(g);
	let mut src = Scanned(tokens(input), 0);
	recognize_elr0(&pilot, &mut src, None).map(|_| ()).map_err(|e| e.kind)
}

fn elr1_outcome(g: &BasicGrammar, input: &str) -> Result<(), ParseErrorKind> {
	let build = build_elr_1(g).expect("fixture must be a valid normalized net");
	assert!(!build.has_conflicts(), "fixture must be canonical ELR(1)");
	let pilot = build.ready().expect("conflict-free pilot available");
	let mut src = Scanned(tokens(input), 0);
	recognize_elr1_reference(pilot, g, &mut src, None).map(|_| ()).map_err(|e| e.kind)
}

#[test]
fn elr0_valid_grammar_agrees_across_families() {
	let g = simple_ab();
	// Both parser classes agree on recognition for an ELR(0)-valid grammar.
	assert!(elr0_outcome(&g, "ab").is_ok());
	assert!(elr1_outcome(&g, "ab").is_ok());
	// The shared target-input contract also agrees on premature EOF versus a
	// present unexpected token.
	assert_eq!(elr0_outcome(&g, "a"), Err(ParseErrorKind::EarlyEof));
	assert_eq!(elr1_outcome(&g, "a"), Err(ParseErrorKind::EarlyEof));
	assert_eq!(elr0_outcome(&g, "a a"), Err(ParseErrorKind::UnexpectedToken));
	assert_eq!(elr1_outcome(&g, "a a"), Err(ParseErrorKind::UnexpectedToken));
}

#[test]
fn running_shape_is_not_elr0_but_is_canonical_elr1() {
	// E = T*: the repeat-vs-exit decision is a genuine ELR(0) parser-class
	// conflict, resolved deterministically by one-symbol lookahead in ELR(1).
	let g = running_example();

	// ELR(0): reports the parser-class conflict and never accepts.
	assert_eq!(elr0_outcome(&g, "a").unwrap_err(), ParseErrorKind::ShiftReduceConflict);

	// ELR(1): parses the same sentence deterministically.
	assert!(elr1_outcome(&g, "a").is_ok());
	assert!(elr1_outcome(&g, "a a").is_ok());
	assert!(elr1_outcome(&g, "(a)").is_ok());
	assert!(elr1_outcome(&g, "((a))").is_ok());
}

/// Records derivation-level parse events to compare semantic observers across
/// parser families (the N4 obligation: compare events, not only membership).
#[derive(Default)]
struct EventRecorder {
	reductions: Vec<(GrammarNodeKey, usize)>,
	accepted: bool,
}

impl pyglot::pilot::types::ParseObserver for EventRecorder {
	fn on_event(&mut self, event: pyglot::pilot::types::ParseEvent<'_>) {
		match event {
			pyglot::pilot::types::ParseEvent::ProductionReduced { node, arity } => {
				self.reductions.push((node, arity));
			}
			pyglot::pilot::types::ParseEvent::Accepted => self.accepted = true,
			_ => {}
		}
	}
}

#[test]
fn elr0_and_elr1_emit_comparable_semantic_events() {
	// For an ELR(0)-valid grammar both families agree not just on membership but
	// on the comparable derivation/reduction event sequence (normalized to
	// (node, arity) + acceptance).
	let g = simple_ab();

	let mut rec0 = EventRecorder::default();
	let pilot0 = build_elr_0(&g);
	let mut src0 = Scanned(tokens("ab"), 0);
	assert!(recognize_elr0(&pilot0, &mut src0, Some(&mut rec0)).is_ok());

	let mut rec1 = EventRecorder::default();
	let build1 = build_elr_1(&g).expect("valid normalized net");
	let pilot1 = build1.ready().expect("S = ab is conflict-free ELR(1)");
	let mut src1 = Scanned(tokens("ab"), 0);
	assert!(recognize_elr1_reference(pilot1, &g, &mut src1, Some(&mut rec1)).is_ok());

	assert_eq!(rec0.reductions, rec1.reductions, "reduction events agree");
	assert_eq!(rec0.accepted, rec1.accepted, "acceptance event agrees");
	assert_eq!(rec0.reductions, vec![(key(RuleId(0), 2), 2)], "ab reduces S once over two symbols");
}

#[test]
fn completion_events_preserve_distinct_final_node_identity() {
	let (g, rule) = distinct_finals();
	for (input, final_node) in [("a", 1), ("b", 2)] {
		let expected = vec![(key(rule, final_node), 1)];

		let mut rec0 = EventRecorder::default();
		let pilot0 = build_elr_0(&g);
		let mut src0 = Scanned(tokens(input), 0);
		assert!(recognize_elr0(&pilot0, &mut src0, Some(&mut rec0)).is_ok());
		assert_eq!(rec0.reductions, expected, "ELR(0) must report the selected final node");

		let mut rec1 = EventRecorder::default();
		let build1 = build_elr_1(&g).expect("valid normalized net");
		let pilot1 = build1.ready().expect("distinct terminal alternatives are conflict-free");
		let mut src1 = Scanned(tokens(input), 0);
		assert!(recognize_elr1_reference(pilot1, &g, &mut src1, Some(&mut rec1)).is_ok());
		assert_eq!(rec1.reductions, expected, "ELR(1) must report the selected final node");
	}
}
