//! Right-linearizes a canonical recursive machine net into the reference CFG.
//!
//! The recursive machine net (a `BasicGrammar`) is a set of components; each
//! component is a state machine over grammar symbols (terminals and nonterminal
//! calls). Right-linearization maps:
//!
//! ```text
//! component C, machine state q, reducible(q)               =>  C@q -> ε
//! component C, machine state q --t--> q' (t a terminal)    =>  C@q -> t C@q'
//! component C, machine state q --B--> q' (B a callee)      =>  C@q -> B@start(B) C@q'
//! augmented start                                          =>  start' -> axiom@start(axiom)
//! ```
//!
//! Each machine state becomes one nonterminal; nonterminal calls expand through
//! the callee's start state followed by the caller's continuation state. This is
//! the mapping underlying the paper's ELR(1) <-> LR(1) correspondence and is the
//! only machine-net-to-reference derivation used by the oracle.

use std::collections::BTreeMap;

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::Symbol;

use super::grammar::{Cfg, Sym};

/// A right-linearized machine net.
pub struct RightLinear {
	pub cfg: Cfg,
	/// machine state -> reference nonterminal id
	pub state_nt: BTreeMap<GrammarNodeKey, u32>,
	/// grammar terminal name -> reference terminal id
	pub term_id: BTreeMap<String, u32>,
}

/// Right-linearizes `grammar` (a validated recursive machine net) into a CFG.
pub fn right_linearize(grammar: &BasicGrammar) -> RightLinear {
	let nodes: Vec<GrammarNodeKey> = grammar.node_keys().collect();

	// Terminals, deterministically ordered by name.
	let mut term_names: Vec<String> = Vec::new();
	let mut term_id: BTreeMap<String, u32> = BTreeMap::new();
	{
		let mut names: Vec<String> = Vec::new();
		for &key in &nodes {
			for edge in grammar.node(key).expect("machine node").out_edges() {
				if edge.symbol().is_terminal() && !names.iter().any(|n| n == edge.symbol().name()) {
					names.push(edge.symbol().name().to_string());
				}
			}
		}
		names.sort();
		for name in names {
			let id = term_id.len() as u32;
			term_id.insert(name.clone(), id);
			term_names.push(name);
		}
	}

	// One nonterminal per machine state.
	let mut nt_names: Vec<String> = Vec::new();
	let mut state_nt: BTreeMap<GrammarNodeKey, u32> = BTreeMap::new();
	for &key in &nodes {
		let component = grammar.symbol_of_rule(key.rule).expect("component symbol").name().to_string();
		let id = nt_names.len() as u32;
		nt_names.push(format!("{component}@{}", key.node.0));
		state_nt.insert(key, id);
	}

	// Augmented start nonterminal.
	let start_nt = nt_names.len() as u32;
	nt_names.push("start'".to_string());

	let mut cfg = Cfg::new(term_names, nt_names, start_nt);

	for &key in &nodes {
		let lhs = state_nt[&key];
		let node = grammar.node(key).expect("machine node");
		if node.payload().is_reducible() {
			cfg.add_prod(lhs, Vec::new());
		}
		for edge in node.out_edges() {
			let target = state_nt[&edge.target()];
			if edge.symbol().is_terminal() {
				let t = term_id[edge.symbol().name()];
				cfg.add_prod(lhs, vec![Sym::Term(t), Sym::Nont(target)]);
			} else {
				let callee = grammar.rule_id_of_symbol(edge.symbol()).expect("callee rule");
				let callee_start = grammar.start_node_key_of_rule(callee).expect("callee start node");
				let call = state_nt[&callee_start];
				cfg.add_prod(lhs, vec![Sym::Nont(call), Sym::Nont(target)]);
			}
		}
	}

	let axiom = grammar.start_node_key().expect("machine net must have an axiom");
	cfg.add_prod(start_nt, vec![Sym::Nont(state_nt[&axiom])]);

	RightLinear { cfg, state_nt, term_id }
}
