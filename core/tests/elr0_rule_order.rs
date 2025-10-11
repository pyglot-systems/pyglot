//! # ELR(0) Rule Order Invariance Test
//!
//! Building equivalent Grammar Graphs with different insertion orders for
//! reachable non-start rules must yield the same Macro-State Graph.
//!
//! Grammar Graph:
//!
//! ```text
//! S → A | B
//! A → "a"
//! B → "b"
//! ```
//!
//! `S` remains the first rule because `BasicGrammar` currently defines the
//! first rule as the grammar start. Rules `A` and `B` are inserted in opposite
//! orders between the two grammar instances.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr0::builder::build_elr_0;

fn make_grammar(reverse_auxiliary_rules: bool) -> BasicGrammar {
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let b_nt = SimpleSymbol::non_terminal("B");

	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let exit = SimpleSymbol::terminal("⊣");

	let mut s0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 0, false));
	let s1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 1, true));
	let s2 = BasicGrammarNode::new(BasicGrammarNodePayload::new(s.clone(), 2, true));

	let mut a0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(a_nt.clone(), 10, false));
	let a1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(a_nt.clone(), 11, true));

	let mut b0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(b_nt.clone(), 20, false));
	let b1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(b_nt.clone(), 21, true));

	let mut grammar = BasicGrammar::new(exit);

	grammar.add_edge(&mut s0, a_nt.clone(), &s1);
	grammar.add_edge(&mut s0, b_nt.clone(), &s2);
	grammar.add_edge(&mut a0, a, &a1);
	grammar.add_edge(&mut b0, b, &b1);

	// Keep the start rule first.
	grammar.add_rule(&s, BasicGrammarRule::new("S", s0)).unwrap();

	if reverse_auxiliary_rules {
		grammar.add_rule(&b_nt, BasicGrammarRule::new("B", b0)).unwrap();
		grammar.add_rule(&a_nt, BasicGrammarRule::new("A", a0)).unwrap();
	} else {
		grammar.add_rule(&a_nt, BasicGrammarRule::new("A", a0)).unwrap();
		grammar.add_rule(&b_nt, BasicGrammarRule::new("B", b0)).unwrap();
	}

	grammar
}

fn pilot_signature(grammar: &BasicGrammar) -> (usize, Vec<(usize, usize, String)>) {
	let pilot = build_elr_0(grammar);

	let mut edges: Vec<_> = pilot
		.edges
		.iter()
		.map(|edge| (edge.from, edge.to, edge.payload.symbol.name().to_string()))
		.collect();

	edges.sort();

	(pilot.states.len(), edges)
}

#[test]
fn elr0_is_invariant_to_rule_insertion_order() {
	let grammar_ab = make_grammar(false);
	let grammar_ba = make_grammar(true);

	assert_eq!(
		pilot_signature(&grammar_ab),
		pilot_signature(&grammar_ba),
		"changing insertion order of reachable non-start rules must not change the pilot",
	);
}
