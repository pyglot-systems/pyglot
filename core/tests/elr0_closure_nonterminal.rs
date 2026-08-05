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
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::types::NodeId;
use pyglot::prelude::Symbol;

#[test]
fn elr0_closes_over_nonterminals_and_reaches_terminals() {
	let S = SimpleSymbol::non_terminal("S");
	let A = SimpleSymbol::non_terminal("A");
	let a = SimpleSymbol::terminal("a");
	let exit = SimpleSymbol::terminal("⊣");

	// Rule A: A → "a"
	let a0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(A.clone(), 0, false));
	let a1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(A.clone(), 1, true));

	// Rule S: S → A     (nonterminal transition)
	let s0 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 0, false));
	let s1 = BasicGrammarNode::new(BasicGrammarNodePayload::new(S.clone(), 1, true));

	let mut g = BasicGrammar::new(exit);
	let mut a_rule = BasicGrammarRule::new("A", a0).unwrap();
	a_rule.add_node(a1).unwrap();
	let mut s_rule = BasicGrammarRule::new("S", s0).unwrap();
	s_rule.add_node(s1).unwrap();

	// Insert A before S to prove that the explicit axiom, not insertion order,
	// selects S. Both entry nodes intentionally use local NodeId(0).
	let a_id = g.add_rule(&A, a_rule).unwrap();
	let s_id = g.add_rule(&S, s_rule).unwrap();
	g.set_axiom(&S).unwrap();
	g.add_edge(GrammarNodeKey::new(a_id, NodeId(0)), a.clone(), GrammarNodeKey::new(a_id, NodeId(1)))
		.unwrap();
	g.add_edge(GrammarNodeKey::new(s_id, NodeId(0)), A.clone(), GrammarNodeKey::new(s_id, NodeId(1)))
		.unwrap();

	let pilot = build_elr_0(&g);

	// The constructed Macro-State Graph must include a transition on "a"
	// even though S itself had no direct terminal edge; closure over A enables it.
	assert!(!pilot.states.is_empty());
	assert!(pilot.edges.iter().any(|e| e.payload.symbol.name() == "a"));
	assert!(
		pilot.states[0]
			.closure_items
			.items
			.iter()
			.any(|item| item.key.rule == s_id && item.key.node == NodeId(0))
	);
	assert!(
		pilot.states[0]
			.closure_items
			.items
			.iter()
			.any(|item| item.key.rule == a_id && item.key.node == NodeId(0))
	);
}
