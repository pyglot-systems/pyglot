//! # ELR(0) Nonterminal Closure Test
//!
//! Ensures closure expands over **nonterminal edges**: if a rule has a
//! nonterminal transition to another rule’s start, ELR(0) still reaches
//! downstream terminals during construction (without lookaheads).
//!
//! Grammar Graph (EBNF):
//!   S → A
//!   A → "a"
//!
//! Machine-net (regular-right form):
//!   (S0) --A--> (S1)
//!   (A0) --"a"--> (A1)
//!
//! Accepted strings: {"a"}.

#![allow(non_snake_case)]

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::prelude::Symbol;

#[test]
fn elr0_closes_over_nonterminals_and_reaches_terminals() {
	let S = SimpleSymbol::non_terminal("S");
	let A = SimpleSymbol::non_terminal("A");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	// Rule A: A → "a"
	let mut a0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(A.clone(), 0, false));
	let a1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(A.clone(), 1, true));

	// Rule S: S → A     (nonterminal transition)
	let mut s0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let s1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, true));

	let mut g = BasicGrammar::new(exit);
	// A’s terminal edge:
	g.add_edge(&mut a0, a.clone(), &a1);
	// S’s nonterminal “edge” to A’s entry (modeled as a graph edge labeled by nonterminal A):
	g.add_edge(&mut s0, A.clone(), &s1);

	// Add rules (order shouldn’t matter).
	g.add_rule(&A, BasicGrammarRule::new("A", a0)).unwrap();
	g.add_rule(&S, BasicGrammarRule::new("S", s0)).unwrap();

	let pilot = build_elr_0(&g);

	// The constructed Macro-State Graph must include a transition on "a"
	// even though S itself had no direct terminal edge; closure over A enables it.
	assert!(!pilot.states.is_empty());
	assert!(pilot.edges.iter().any(|e| e.payload.symbol.name() == "a"));
}
