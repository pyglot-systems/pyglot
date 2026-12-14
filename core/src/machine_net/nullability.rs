//! Whole recursive-machine-net nullability.
//!
//! For a canonical machine-net state (Grammar Graph node) `q`, nullability means
//!
//! ```text
//! nullable(q)  iff  epsilon is in L(q)
//! ```
//!
//! where `L(q)` is the recursive-machine-net terminal language derived starting
//! from machine state `q` (Breveglieri et al., "Parsing methods streamlined",
//! Def. 2.1 / §2). This is a *language* fact computed after lowering to the
//! canonical machine net, not:
//!
//! - source regular-expression-position nullability
//!   (`syntax::grammar::positions` treats an authored nonterminal reference as an
//!   atomic position even when the callee derives epsilon);
//! - mere graph reachability to a final node without regard to call semantics;
//! - runtime nullable-cycle detection.
//!
//! It deliberately precedes `Ini` and every lookahead/candidate construction in
//! the ELR(1) workstream and keeps its facts keyed by canonical
//! [`GrammarNodeKey`] only.

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::Symbol;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

/// Facts for whole recursive-machine-net nullability.
///
/// `is_nullable(key)` reports whether epsilon belongs to the recursive machine
/// language at the canonical node `key`. The fact domain is the whole Grammar
/// Graph, including nodes in components not reachable from the axiom.
#[derive(Clone, Debug, Default)]
pub struct MachineNetNullability {
	nullable: BTreeSet<GrammarNodeKey>,
}

impl MachineNetNullability {
	/// Derives whole-net nullability as a monotone least fixed point.
	///
	/// For each canonical node `q`:
	///
	/// ```text
	/// nullable(q) =
	///     final(q)
	///     OR
	///     exists nonterminal call edge q --B--> r:
	///         nullable(entry(B)) && nullable(r)
	/// ```
	///
	/// Terminal-labelled edges never contribute epsilon. Facts only move
	/// `false -> true` over the finite canonical node set, so the scan reaches a
	/// fixed point without recursion-depth limits, directly and mutually
	/// recursive nullable chains included, and cycles without an epsilon/final
	/// anchor remain non-nullable.
	///
	/// The fixed point covers the whole net and is independent of the grammar
	/// axiom, so unreachable components are covered as well.
	pub fn derive(grammar: &BasicGrammar) -> Self {
		let nodes: BTreeSet<GrammarNodeKey> = grammar.node_keys().collect();

		let mut nullable: BTreeSet<GrammarNodeKey> = nodes
			.iter()
			.copied()
			.filter(|&q| grammar.node(q).expect("canonical node must resolve").payload().is_reducible())
			.collect();

		loop {
			let mut changed = false;

			for &q in &nodes {
				if nullable.contains(&q) {
					continue;
				}

				let node = grammar.node(q).expect("canonical node must resolve");

				let derives_epsilon = node.out_edges().iter().any(|edge| {
					if edge.symbol().is_terminal() {
						return false;
					}

					// A validated graph guarantees every nonterminal call edge names a
					// registered rule. An unresolved call is an impossible state; it must
					// fail loudly rather than silently under-approximate nullability.
					// This matches the ELR(0) builder's call-resolution convention.
					let callee_entry = grammar
						.start_node_key_of(edge.symbol())
						.expect("nonterminal edge must name a registered grammar rule");

					nullable.contains(&callee_entry) && nullable.contains(&edge.target())
				});

				if derives_epsilon {
					changed |= nullable.insert(q);
				}
			}

			if !changed {
				break;
			}
		}

		Self { nullable }
	}

	/// Reports whether `epsilon` belongs to the recursive machine language at
	/// the canonical node `key`.
	pub fn is_nullable(&self, key: GrammarNodeKey) -> bool { self.nullable.contains(&key) }

	#[cfg(feature = "backend-bench")]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.nullable.len() * std::mem::size_of::<GrammarNodeKey>()
	}

	pub(crate) fn hash_content<H: Hasher>(&self, hasher: &mut H) {
		self.nullable.len().hash(hasher);
		for key in &self.nullable {
			key.hash(hasher);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::MachineNetNullability;
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;

	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}

	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }

	/// Adds an edge `from --symbol--> to` inside one rule, unwrapping errors.
	fn edge(grammar: &mut BasicGrammar, rule: RuleId, from: u32, symbol: &SimpleSymbol, to: u32) {
		grammar
			.add_edge(key(rule, from), symbol.clone(), key(rule, to))
			.expect("fixture edge endpoints must exist");
	}

	#[test]
	fn final_state_is_nullable() {
		let mut grammar = BasicGrammar::new();
		let a = SimpleSymbol::non_terminal("A");
		let a_rule =
			grammar.add_rule(BasicGrammarRule::new(a.clone(), node(0, true)).unwrap()).unwrap();

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(a_rule, 0)));
	}

	#[test]
	fn final_state_with_outgoing_terminal_is_still_nullable() {
		// q final and q --"a"--> r: finality is an accepting zero-symbol path and
		// is not revoked by an outgoing terminal alternative.
		let mut grammar = BasicGrammar::new();
		let a = SimpleSymbol::non_terminal("A");
		let a_terminal = SimpleSymbol::terminal("a");
		let mut a_rule = BasicGrammarRule::new(a.clone(), node(0, true)).unwrap();
		a_rule.add_node(node(1, false)).unwrap();
		let a_rule = grammar.add_rule(a_rule).unwrap();
		edge(&mut grammar, a_rule, 0, &a_terminal, 1);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(a_rule, 0)), "final q is nullable");
		assert!(!analysis.is_nullable(key(a_rule, 1)), "r via a terminal edge only is not nullable");
	}

	#[test]
	fn terminal_continuation_does_not_make_source_nullable() {
		// q --"a"--> r with r final/nullable: the terminal edge consumes a terminal,
		// so q is NOT nullable through it.
		let mut grammar = BasicGrammar::new();
		let a = SimpleSymbol::non_terminal("A");
		let a_terminal = SimpleSymbol::terminal("a");
		let mut a_rule = BasicGrammarRule::new(a.clone(), node(0, false)).unwrap();
		a_rule.add_node(node(1, true)).unwrap();
		let a_rule = grammar.add_rule(a_rule).unwrap();
		edge(&mut grammar, a_rule, 0, &a_terminal, 1);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(!analysis.is_nullable(key(a_rule, 0)), "q must not become nullable via a terminal");
		assert!(analysis.is_nullable(key(a_rule, 1)), "final r is nullable");
	}

	#[test]
	fn nullable_callee_and_nullable_continuation_make_call_site_nullable() {
		// q --B--> r, with entry(B) nullable and r nullable => q nullable.
		let mut grammar = BasicGrammar::new();
		let s = SimpleSymbol::non_terminal("S");
		let b = SimpleSymbol::non_terminal("B");
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, true)).unwrap();
		let s_rule = grammar.add_rule(s_rule).unwrap();
		let b_rule =
			grammar.add_rule(BasicGrammarRule::new(b.clone(), node(0, true)).unwrap()).unwrap();
		edge(&mut grammar, s_rule, 0, &b, 1);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(s_rule, 0)), "call with nullable callee+continuation");
		assert!(analysis.is_nullable(key(s_rule, 1)));
		assert!(analysis.is_nullable(key(b_rule, 0)));
	}

	#[test]
	fn nullable_callee_with_non_nullable_continuation_is_not_nullable() {
		let mut grammar = BasicGrammar::new();
		let s = SimpleSymbol::non_terminal("S");
		let b = SimpleSymbol::non_terminal("B");
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, false)).unwrap();
		let s_rule = grammar.add_rule(s_rule).unwrap();
		let b_rule =
			grammar.add_rule(BasicGrammarRule::new(b.clone(), node(0, true)).unwrap()).unwrap();
		edge(&mut grammar, s_rule, 0, &b, 1);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(b_rule, 0)));
		assert!(!analysis.is_nullable(key(s_rule, 1)), "continuation is not nullable");
		assert!(!analysis.is_nullable(key(s_rule, 0)), "callee alone is insufficient");
	}

	#[test]
	fn non_nullable_callee_with_nullable_continuation_is_not_nullable() {
		let mut grammar = BasicGrammar::new();
		let s = SimpleSymbol::non_terminal("S");
		let b = SimpleSymbol::non_terminal("B");
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, true)).unwrap();
		let s_rule = grammar.add_rule(s_rule).unwrap();
		let b_rule =
			grammar.add_rule(BasicGrammarRule::new(b.clone(), node(0, false)).unwrap()).unwrap();
		edge(&mut grammar, s_rule, 0, &b, 1);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(s_rule, 1)), "continuation final is nullable");
		assert!(!analysis.is_nullable(key(b_rule, 0)));
		assert!(!analysis.is_nullable(key(s_rule, 0)), "non-nullable callee is insufficient");
	}

	#[test]
	fn multi_call_chain_propagates_to_the_head() {
		// q --A--> r --B--> s(final), with A and B nullable: propagation reaches q.
		let mut grammar = BasicGrammar::new();
		let s_nt = SimpleSymbol::non_terminal("S");
		let a_nt = SimpleSymbol::non_terminal("A");
		let b_nt = SimpleSymbol::non_terminal("B");
		let mut s_rule = BasicGrammarRule::new(s_nt.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, false)).unwrap();
		s_rule.add_node(node(2, true)).unwrap();
		let s_rule = grammar.add_rule(s_rule).unwrap();
		let a_rule =
			grammar.add_rule(BasicGrammarRule::new(a_nt.clone(), node(0, true)).unwrap()).unwrap();
		let b_rule =
			grammar.add_rule(BasicGrammarRule::new(b_nt.clone(), node(0, true)).unwrap()).unwrap();
		edge(&mut grammar, s_rule, 0, &a_nt, 1);
		edge(&mut grammar, s_rule, 1, &b_nt, 2);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(s_rule, 2)));
		assert!(analysis.is_nullable(key(s_rule, 1)));
		assert!(analysis.is_nullable(key(s_rule, 0)), "propagation reaches the head");
		assert!(analysis.is_nullable(key(a_rule, 0)));
		assert!(analysis.is_nullable(key(b_rule, 0)));
	}

	#[test]
	fn repeated_calls_to_the_same_component_terminate() {
		// q --B--> r --B--> s(final), B nullable: repeated calls, no depth cap.
		let mut grammar = BasicGrammar::new();
		let s_nt = SimpleSymbol::non_terminal("S");
		let b_nt = SimpleSymbol::non_terminal("B");
		let mut s_rule = BasicGrammarRule::new(s_nt.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, false)).unwrap();
		s_rule.add_node(node(2, true)).unwrap();
		let s_rule = grammar.add_rule(s_rule).unwrap();
		let b_rule =
			grammar.add_rule(BasicGrammarRule::new(b_nt.clone(), node(0, true)).unwrap()).unwrap();
		edge(&mut grammar, s_rule, 0, &b_nt, 1);
		edge(&mut grammar, s_rule, 1, &b_nt, 2);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(s_rule, 0)));
		assert!(analysis.is_nullable(key(s_rule, 1)));
		assert!(analysis.is_nullable(key(s_rule, 2)));
		assert!(analysis.is_nullable(key(b_rule, 0)));
	}

	#[test]
	fn anchored_recursive_cycle_reaches_fixed_point() {
		// A0 --A(call self)--> A1(final) is a pure self-cycle; a separate call
		// A0 --B--> A1(final) with B nullable seeds the anchor. Nullability reaches
		// A0 through the anchor and terminates.
		let mut grammar = BasicGrammar::new();
		let a_nt = SimpleSymbol::non_terminal("A");
		let b_nt = SimpleSymbol::non_terminal("B");
		let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		a_rule.add_node(node(1, true)).unwrap();
		let a_rule = grammar.add_rule(a_rule).unwrap();
		let b_rule =
			grammar.add_rule(BasicGrammarRule::new(b_nt.clone(), node(0, true)).unwrap()).unwrap();
		edge(&mut grammar, a_rule, 0, &a_nt, 1);
		edge(&mut grammar, a_rule, 0, &b_nt, 1);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(a_rule, 1)), "final continuation");
		assert!(analysis.is_nullable(key(b_rule, 0)), "nullable anchor");
		assert!(analysis.is_nullable(key(a_rule, 0)), "anchored recursive cycle propagates");
	}

	#[test]
	fn pure_recursive_cycle_without_anchor_remains_non_nullable() {
		// A0 --A(call self)--> A1(final): A1 is final, but A0 is NOT seeded by any
		// nullable call (it depends on itself), so A0 stays non-nullable.
		let mut grammar = BasicGrammar::new();
		let a_nt = SimpleSymbol::non_terminal("A");
		let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		a_rule.add_node(node(1, true)).unwrap();
		let a_rule = grammar.add_rule(a_rule).unwrap();
		edge(&mut grammar, a_rule, 0, &a_nt, 1);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(a_rule, 1)));
		assert!(!analysis.is_nullable(key(a_rule, 0)), "un-anchored cycle must not create epsilon");
	}

	#[test]
	fn mutual_recursive_cycle_without_anchor_stays_non_nullable() {
		// A0 --B--> A1(final); B0 --A--> B1(final): the only calls form an
		// un-anchored cycle; no entry/final anchors A0 or B0.
		let mut grammar = BasicGrammar::new();
		let a_nt = SimpleSymbol::non_terminal("A");
		let b_nt = SimpleSymbol::non_terminal("B");
		let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		a_rule.add_node(node(1, true)).unwrap();
		let a_rule = grammar.add_rule(a_rule).unwrap();
		let mut b_rule = BasicGrammarRule::new(b_nt.clone(), node(0, false)).unwrap();
		b_rule.add_node(node(1, true)).unwrap();
		let b_rule = grammar.add_rule(b_rule).unwrap();
		edge(&mut grammar, a_rule, 0, &b_nt, 1);
		edge(&mut grammar, b_rule, 0, &a_nt, 1);

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(a_rule, 1)));
		assert!(analysis.is_nullable(key(b_rule, 1)));
		assert!(!analysis.is_nullable(key(a_rule, 0)));
		assert!(!analysis.is_nullable(key(b_rule, 0)));
	}

	#[test]
	fn multiple_final_states_are_each_nullable() {
		let mut grammar = BasicGrammar::new();
		let a = SimpleSymbol::non_terminal("A");
		let mut a_rule = BasicGrammarRule::new(a.clone(), node(0, true)).unwrap();
		a_rule.add_node(node(1, true)).unwrap();
		a_rule.add_node(node(2, true)).unwrap();
		let a_rule = grammar.add_rule(a_rule).unwrap();

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(a_rule, 0)));
		assert!(analysis.is_nullable(key(a_rule, 1)));
		assert!(analysis.is_nullable(key(a_rule, 2)));
	}

	#[test]
	fn breveglieri_running_shape_e_repeat_t() {
		// E = T*;  T = "a" | "(" E ")".
		// E entry (and its repeat continuation) are final => E nullable.
		// T entry needs a consumed terminal first => T NOT nullable.
		//
		// E machine: 0E --T--> 1E, 1E --T--> 1E; 0E and 1E final.
		// T machine: 0T --a--> 3T, 0T --(--> 1T --E--> 2T --> 3T; 3T final.
		let mut grammar = BasicGrammar::new();
		let e_nt = SimpleSymbol::non_terminal("E");
		let t_nt = SimpleSymbol::non_terminal("T");
		let a = SimpleSymbol::terminal("a");
		let lparen = SimpleSymbol::terminal("(");
		let rparen = SimpleSymbol::terminal(")");

		let mut e_rule = BasicGrammarRule::new(e_nt.clone(), node(0, true)).unwrap();
		e_rule.add_node(node(1, true)).unwrap();
		let e_rule = grammar.add_rule(e_rule).unwrap();
		edge(&mut grammar, e_rule, 0, &t_nt, 1);
		edge(&mut grammar, e_rule, 1, &t_nt, 1);

		let mut t_rule = BasicGrammarRule::new(t_nt.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			t_rule.add_node(node(id, id == 3)).unwrap();
		}
		let t_rule = grammar.add_rule(t_rule).unwrap();
		edge(&mut grammar, t_rule, 0, &a, 3);
		edge(&mut grammar, t_rule, 0, &lparen, 1);
		edge(&mut grammar, t_rule, 1, &e_nt, 2);
		edge(&mut grammar, t_rule, 2, &rparen, 3);

		let analysis = MachineNetNullability::derive(&grammar);

		// E nullable via finality of its entry / repeat continuation.
		assert!(analysis.is_nullable(key(e_rule, 0)));
		assert!(analysis.is_nullable(key(e_rule, 1)));
		// T entry is not nullable (both alternatives consume a terminal first).
		assert!(!analysis.is_nullable(key(t_rule, 0)));
		// T final state is nullable.
		assert!(analysis.is_nullable(key(t_rule, 3)));
		// The nonterminal-call continuation inside `"(" T ... ")"` is not nullable.
		assert!(!analysis.is_nullable(key(t_rule, 2)));
	}

	#[test]
	fn unreachable_nullable_component_is_covered() {
		// A "Dead" component with a final entry is nullable even though no axiom
		// reaches it: whole-net analysis must not be axiom-reachable-only.
		let mut grammar = BasicGrammar::new();
		let s = SimpleSymbol::non_terminal("S");
		let dead = SimpleSymbol::non_terminal("Dead");
		grammar.add_rule(BasicGrammarRule::new(s, node(0, false)).unwrap()).unwrap();
		let dead_rule = grammar.add_rule(BasicGrammarRule::new(dead, node(0, true)).unwrap()).unwrap();

		let analysis = MachineNetNullability::derive(&grammar);

		assert!(analysis.is_nullable(key(dead_rule, 0)));
	}
}
