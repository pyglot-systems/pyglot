//! Whole recursive-machine-net initial-terminal analysis (`Ini`).
//!
//! For a canonical machine-net state `q`, `Ini(q)` is the set of terminals that
//! can begin a string of `L(q)` (Breveglieri et al., Def. 2.3). It is the least
//! fixed point of:
//!
//! ```text
//! 1. terminal edge q --a--> r                 => a in Ini(q)
//! 2. call edge   q --B--> r                   => Ini(entry(B)) subset Ini(q)
//! 3. call edge   q --B--> r, nullable(entry(B)) => Ini(r) subset Ini(q)
//! ```
//!
//! Terminal-labelled edges contribute exactly their label; nonterminal-labelled
//! edges are recursive machine calls.
//!
//! This is a pilot/parser-analysis fact: it is expressed over the parser
//! boundary terminal projection ([`TerminalSymbol`]), the same seam used by the
//! lookahead domain. It builds on the durable, terminal-free whole-net
//! nullability fact in [`crate::machine_net::nullability`].

use crate::graph::grammar::{BasicGrammar, GrammarNodeKey};
use crate::graph::symbol::Symbol;
use crate::machine_net::nullability::MachineNetNullability;
use crate::pilot::token::TerminalSymbol;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

/// Whole-net initial-terminal facts, keyed by canonical `GrammarNodeKey`.
#[derive(Clone, Debug)]
pub struct InitialTerminalSets {
	initial: BTreeMap<GrammarNodeKey, BTreeSet<TerminalSymbol>>,
	nullable: MachineNetNullability,
}

impl InitialTerminalSets {
	pub(crate) fn runtime_projection(
		&self,
		node_id: impl Fn(GrammarNodeKey) -> u32,
	) -> Vec<crate::recognizer::RuntimeInitialSet> {
		self
			.initial
			.iter()
			.map(|(node, terminals)| crate::recognizer::RuntimeInitialSet {
				node: node_id(*node),
				terminals: terminals.iter().map(|terminal| terminal.name().to_owned()).collect(),
				nullable: self.nullable(*node),
			})
			.collect()
	}

	/// Derives `Ini(q)` for every canonical Grammar Graph node as a monotone
	/// least fixed point, using whole-net nullability for the nullable-callee
	/// continuation clause.
	pub fn derive(grammar: &BasicGrammar) -> Self {
		let nullable = MachineNetNullability::derive(grammar);
		let nodes: Vec<GrammarNodeKey> = grammar.node_keys().collect();

		let mut initial: BTreeMap<GrammarNodeKey, BTreeSet<TerminalSymbol>> =
			nodes.iter().copied().map(|q| (q, BTreeSet::new())).collect();

		loop {
			let mut changed = false;

			for &q in &nodes {
				let node = grammar.node(q).expect("canonical node must resolve");
				let mut additions = BTreeSet::new();

				for edge in node.out_edges() {
					if edge.symbol().is_terminal() {
						let terminal = TerminalSymbol::from_terminal(edge.symbol().clone())
							.expect("terminal edge label must project to a terminal");
						additions.insert(terminal);
					} else {
						let callee_entry = grammar
							.start_node_key_of(edge.symbol())
							.expect("nonterminal edge must name a registered grammar rule");
						// Clause 2: every initial of the callee entry.
						additions.extend(
							initial.get(&callee_entry).expect("Ini known for every node").iter().cloned(),
						);
						// Clause 3: if the callee is nullable, the continuation's
						// initials also contribute.
						if nullable.is_nullable(callee_entry) {
							additions.extend(
								initial.get(&edge.target()).expect("Ini known for every node").iter().cloned(),
							);
						}
					}
				}

				if !additions.is_empty() {
					let set = initial.get_mut(&q).expect("Ini known for every node");
					for terminal in additions {
						changed |= set.insert(terminal);
					}
				}
			}

			if !changed {
				break;
			}
		}

		Self { initial, nullable }
	}

	/// The initial-terminal set of canonical node `q`.
	pub fn ini<'a>(&'a self, key: &GrammarNodeKey) -> &'a BTreeSet<TerminalSymbol> {
		self.initial.get(key).expect("Ini is known for every canonical node")
	}

	/// Whole-net nullability companion (used by candidate closure and runtime).
	pub fn nullable(&self, key: GrammarNodeKey) -> bool { self.nullable.is_nullable(key) }

	#[cfg(feature = "backend-bench")]
	pub(crate) fn retained_bytes(&self) -> usize {
		self.initial.len() * std::mem::size_of::<(GrammarNodeKey, BTreeSet<TerminalSymbol>)>()
			+ self
				.initial
				.values()
				.map(|set| set.len() * std::mem::size_of::<TerminalSymbol>())
				.sum::<usize>()
			+ self.nullable.retained_bytes()
	}

	/// `Ini` and nullability are runtime inputs, not construction-only evidence:
	/// closure activation derives caller-local `rho` from these immutable facts.
	pub(crate) fn hash_content<H: Hasher>(&self, hasher: &mut H) {
		self.initial.len().hash(hasher);
		for (node, terminals) in &self.initial {
			node.hash(hasher);
			terminals.len().hash(hasher);
			for terminal in terminals {
				terminal.hash(hasher);
			}
		}
		self.nullable.hash_content(hasher);
	}
}

#[cfg(test)]
mod tests {
	use super::InitialTerminalSets;
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;
	use crate::pilot::token::TerminalSymbol;
	use std::hash::Hasher;

	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}

	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }

	fn edge(grammar: &mut BasicGrammar, rule: RuleId, from: u32, symbol: &SimpleSymbol, to: u32) {
		grammar
			.add_edge(key(rule, from), symbol.clone(), key(rule, to))
			.expect("fixture edge endpoints must exist");
	}

	fn terms(names: &[&str]) -> std::collections::BTreeSet<TerminalSymbol> {
		names.iter().map(|name| TerminalSymbol::terminal(*name)).collect()
	}

	#[test]
	fn terminal_edge_contributes_its_label() {
		// q --"a"--> r : Ini(q) = {a}.
		let a = SimpleSymbol::non_terminal("A");
		let ta = SimpleSymbol::terminal("a");
		let mut grammar = BasicGrammar::new();
		let mut a_rule = BasicGrammarRule::new(a.clone(), node(0, false)).unwrap();
		a_rule.add_node(node(1, true)).unwrap();
		let a_rule = grammar.add_rule(a_rule).unwrap();
		edge(&mut grammar, a_rule, 0, &ta, 1);

		let ini = InitialTerminalSets::derive(&grammar);
		assert_eq!(ini.ini(&key(a_rule, 0)), &terms(&["a"]));
		assert!(ini.ini(&key(a_rule, 1)).is_empty(), "final r has no outgoing initial");
	}

	#[test]
	fn initial_terminal_identity_changes_when_runtime_facts_change() {
		let a = SimpleSymbol::non_terminal("A");
		let ta = SimpleSymbol::terminal("a");
		let mut grammar = BasicGrammar::new();
		let mut rule = BasicGrammarRule::new(a, node(0, false)).unwrap();
		rule.add_node(node(1, true)).unwrap();
		let rule = grammar.add_rule(rule).unwrap();
		edge(&mut grammar, rule, 0, &ta, 1);
		let ini = InitialTerminalSets::derive(&grammar);
		let mut changed = ini.clone();
		changed.initial.get_mut(&key(rule, 0)).unwrap().insert(TerminalSymbol::terminal("b"));
		let hash = |facts: &InitialTerminalSets| {
			let mut hasher = std::collections::hash_map::DefaultHasher::new();
			facts.hash_content(&mut hasher);
			hasher.finish()
		};
		assert_ne!(hash(&ini), hash(&changed));
	}

	#[test]
	fn call_edge_propagates_callee_initials() {
		// S0 --B--> S1(final); B0 --"b"--> (final). Ini(S0) ⊇ Ini(entry B) = {b}.
		let s = SimpleSymbol::non_terminal("S");
		let b_nt = SimpleSymbol::non_terminal("B");
		let tb = SimpleSymbol::terminal("b");
		let mut grammar = BasicGrammar::new();
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, true)).unwrap();
		let s_rule = grammar.add_rule(s_rule).unwrap();
		let mut b_rule = BasicGrammarRule::new(b_nt.clone(), node(0, false)).unwrap();
		b_rule.add_node(node(1, true)).unwrap();
		let b_rule = grammar.add_rule(b_rule).unwrap();
		edge(&mut grammar, s_rule, 0, &b_nt, 1);
		edge(&mut grammar, b_rule, 0, &tb, 1);

		let ini = InitialTerminalSets::derive(&grammar);
		assert_eq!(ini.ini(&key(b_rule, 0)), &terms(&["b"]));
		assert_eq!(ini.ini(&key(s_rule, 0)), &terms(&["b"]), "callee initial propagates");
	}

	#[test]
	fn nullable_callee_continuation_adds_return_initials() {
		// B nullable; S0 --B--> S1 --"x"--> final. Since entry(B) is nullable,
		// Ini(S0) also includes Ini(S1) = {x} in addition to Ini(entry B).
		let s = SimpleSymbol::non_terminal("S");
		let b_nt = SimpleSymbol::non_terminal("B");
		let tx = SimpleSymbol::terminal("x");
		let mut grammar = BasicGrammar::new();
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, false)).unwrap();
		s_rule.add_node(node(2, true)).unwrap();
		let s_rule = grammar.add_rule(s_rule).unwrap();
		let b_rule =
			grammar.add_rule(BasicGrammarRule::new(b_nt.clone(), node(0, true)).unwrap()).unwrap();
		_ = b_rule; // B entry is nullable by finality; only S facts are asserted here.
		edge(&mut grammar, s_rule, 0, &b_nt, 1);
		edge(&mut grammar, s_rule, 1, &tx, 2);

		let ini = InitialTerminalSets::derive(&grammar);
		// entry(B) is nullable (final), so Ini(S0) = Ini(entry B) ∪ Ini(S1) = ∅ ∪ {x} = {x}.
		assert_eq!(ini.ini(&key(s_rule, 0)), &terms(&["x"]));
	}

	#[test]
	fn non_nullable_callee_blocks_continuation_initials() {
		// B NOT nullable; S0 --B--> S1 --"x"--> final. entry(B) not nullable,
		// so Ini(S0) = Ini(entry B) = {b} only (not {x}).
		let s = SimpleSymbol::non_terminal("S");
		let b_nt = SimpleSymbol::non_terminal("B");
		let tb = SimpleSymbol::terminal("b");
		let tx = SimpleSymbol::terminal("x");
		let mut grammar = BasicGrammar::new();
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, false)).unwrap();
		s_rule.add_node(node(2, true)).unwrap();
		let s_rule = grammar.add_rule(s_rule).unwrap();
		let mut b_rule = BasicGrammarRule::new(b_nt.clone(), node(0, false)).unwrap();
		b_rule.add_node(node(1, true)).unwrap();
		let b_rule = grammar.add_rule(b_rule).unwrap();
		edge(&mut grammar, s_rule, 0, &b_nt, 1);
		edge(&mut grammar, s_rule, 1, &tx, 2);
		edge(&mut grammar, b_rule, 0, &tb, 1);

		let ini = InitialTerminalSets::derive(&grammar);
		assert_eq!(ini.ini(&key(b_rule, 0)), &terms(&["b"]), "B is not nullable");
		assert_eq!(ini.ini(&key(s_rule, 0)), &terms(&["b"]), "continuation {{x}} blocked");
	}

	#[test]
	fn breveglieri_running_example_initial_sets() {
		// E = T* ; T = "a" | "(" E ")". Paper: Ini(0E) = Ini(0T) = { a, ( }.
		let e_nt = SimpleSymbol::non_terminal("E");
		let t_nt = SimpleSymbol::non_terminal("T");
		let a = SimpleSymbol::terminal("a");
		let lparen = SimpleSymbol::terminal("(");
		let rparen = SimpleSymbol::terminal(")");
		let mut grammar = BasicGrammar::new();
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

		let ini = InitialTerminalSets::derive(&grammar);
		assert_eq!(ini.ini(&key(e_rule, 0)), &terms(&["a", "("]), "Ini(0E)");
		assert_eq!(ini.ini(&key(t_rule, 0)), &terms(&["a", "("]), "Ini(0T)");
	}

	#[test]
	fn ini_terminates_on_mutual_recursion() {
		// A -> B ; B -> A | "z". Mutual recursion with a terminal anchor.
		let a_nt = SimpleSymbol::non_terminal("A");
		let b_nt = SimpleSymbol::non_terminal("B");
		let tz = SimpleSymbol::terminal("z");
		let mut grammar = BasicGrammar::new();
		let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		a_rule.add_node(node(1, true)).unwrap();
		let a_rule = grammar.add_rule(a_rule).unwrap();
		let mut b_rule = BasicGrammarRule::new(b_nt.clone(), node(0, false)).unwrap();
		b_rule.add_node(node(1, false)).unwrap();
		b_rule.add_node(node(2, true)).unwrap();
		let b_rule = grammar.add_rule(b_rule).unwrap();
		edge(&mut grammar, a_rule, 0, &b_nt, 1);
		edge(&mut grammar, b_rule, 0, &a_nt, 1);
		edge(&mut grammar, b_rule, 0, &tz, 2);

		let ini = InitialTerminalSets::derive(&grammar);
		assert_eq!(ini.ini(&key(b_rule, 0)), &terms(&["z"]));
		assert_eq!(ini.ini(&key(a_rule, 0)), &terms(&["z"]), "propagates across mutual recursion");
	}
}
