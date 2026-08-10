//! Canonical ELR(1) pilot construction and conflict classification.
//!
//! Builds the deterministic pilot over the recursive machine net with one-symbol
//! lookahead. A macro-state is interned by the *complete normalized assignment*
//! of canonical machine states to non-empty lookahead sets (`CandidateContext`),
//! never by the bare machine-state kernel, so kernel-equivalent states with
//! different lookahead remain distinct.
//!
//! During construction the three canonical conflict classes are classified
//! separately:
//! - shift/reduce (a final candidate admits a terminal that is also shifted);
//! - reduce/reduce (two distinct final candidates admit a common terminal);
//! - convergence (two distinct source candidates shift the same symbol to the
//!   same target machine state with overlapping source lookahead).
//!
//! The [`Elr1Pilot`] keeps, per state, the full candidate context plus the
//! shifted-in (`base`) node set, so the runtime can distinguish preserved
//! origin-specific lookahead (`rho`) from closure-seeded lookahead.

use crate::graph::grammar::{
	BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload, NodeId, RuleId,
};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use std::collections::{BTreeMap, BTreeSet};

use super::analysis::InitialTerminalSets;
use super::lookahead::{CanonicalLookaheadSet, LookaheadAtom};

/// A canonical ELR(1) macro-state: the complete normalized assignment of
/// canonical machine states to non-empty lookahead sets.
pub type CandidateContext = BTreeMap<GrammarNodeKey, CanonicalLookaheadSet>;

/// One canonical ELR(1) macro-state.
#[derive(Clone, Debug)]
pub struct Elr1State {
	/// Stable local state index.
	pub id: usize,
	/// Complete grouped candidate context (base union closure); the canonical
	/// control identity of the state.
	pub candidates: CandidateContext,
	/// The nodes that entered this state by a shift (the paper's `base`). The
	/// remaining candidates are the closure (initial-state) candidates.
	pub base_nodes: BTreeSet<GrammarNodeKey>,
}

/// A pilot transition labeled by a grammar symbol (terminal or nonterminal).
/// EOF is never a transition label.
#[derive(Clone, Debug)]
pub struct Elr1Transition {
	/// Source state index.
	pub from: usize,
	/// Target state index.
	pub to: usize,
	/// The shifted grammar symbol.
	pub symbol: SimpleSymbol,
}

/// Canonical ELR(1) pilot graph.
#[derive(Clone, Debug)]
pub struct Elr1Pilot {
	pub states: Vec<Elr1State>,
	pub transitions: Vec<Elr1Transition>,
	pub axiom_rule: Option<RuleId>,
	pub rule_symbols: BTreeMap<RuleId, SimpleSymbol>,
	pub rule_start_nodes: BTreeMap<RuleId, NodeId>,
	pub start_state: usize,
}

impl Elr1Pilot {
	/// The single transition on `symbol` from state `from`, if any.
	pub fn transition(&self, from: usize, symbol: &SimpleSymbol) -> Option<&Elr1Transition> {
		self.transitions.iter().find(|t| t.from == from && &t.symbol == symbol)
	}

	/// Terminal-labelled transitions leaving `from`.
	pub fn terminal_edges<'a>(
		&'a self,
		from: usize,
	) -> impl Iterator<Item = &'a Elr1Transition> + 'a {
		self.transitions.iter().filter(move |t| t.from == from && t.symbol.is_terminal())
	}

	/// Nonterminal-labelled transitions leaving `from` (goto/closure calls).
	pub fn nonterminal_edges<'a>(
		&'a self,
		from: usize,
	) -> impl Iterator<Item = &'a Elr1Transition> + 'a {
		self.transitions.iter().filter(move |t| t.from == from && !t.symbol.is_terminal())
	}
}

/// The three canonical ELR(1) conflict classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elr1ConflictKind {
	/// A final candidate admits a terminal that is also shifted.
	ShiftReduce,
	/// Two distinct final candidates admit a common lookahead.
	ReduceReduce,
	/// Two distinct source candidates converge to one machine state with
	/// overlapping source lookahead.
	Convergence,
}

/// One detected canonical ELR(1) conflict, with participants and overlap.
#[derive(Clone, Debug)]
pub struct Elr1Conflict {
	pub kind: Elr1ConflictKind,
	pub state: usize,
	/// One lookahead atom involved in the conflict.
	pub lookahead: LookaheadAtom,
	/// S/R: the final candidate node; R/R and convergence: participant nodes.
	pub participants: Vec<GrammarNodeKey>,
	/// The shift symbol (present for convergence conflicts).
	pub symbol: Option<SimpleSymbol>,
	/// The overlapping lookahead set.
	pub overlap: CanonicalLookaheadSet,
}

/// Result of a canonical ELR(1) construction: the pilot plus any conflicts.
#[derive(Clone, Debug)]
pub struct Elr1BuildResult {
	pub pilot: Elr1Pilot,
	pub conflicts: Vec<Elr1Conflict>,
}

impl Elr1BuildResult {
	pub fn has_conflicts(&self) -> bool { !self.conflicts.is_empty() }

	pub fn conflicts_of(&self, kind: Elr1ConflictKind) -> impl Iterator<Item = &Elr1Conflict> {
		self.conflicts.iter().filter(move |c| c.kind == kind)
	}
}

/// Computes the grouped closure of `seed` over the recursive machine net.
///
/// For each candidate `q -> LAq` and each call `q --B--> r`:
///
/// ```text
/// LA(entry(B)) += Ini(r)
/// if nullable(r): LA(entry(B)) += LAq
/// ```
///
/// iterated to a fixed point. This is equivalent to the paper's atomic closure
/// `b in Ini(L(r) · a)`. Candidates with an empty accumulated lookahead are not
/// activated.
fn closure(
	grammar: &BasicGrammar,
	ini: &InitialTerminalSets,
	seed: &CandidateContext,
) -> CandidateContext {
	let mut ctx = seed.clone();
	loop {
		let mut changed = false;
		let snapshot: Vec<(GrammarNodeKey, CanonicalLookaheadSet)> =
			ctx.iter().map(|(k, v)| (*k, v.clone())).collect();

		for (q, laq) in &snapshot {
			let node = grammar.node(*q).expect("candidate node must resolve");
			for edge in node.out_edges() {
				if edge.symbol().is_terminal() {
					continue;
				}
				let callee_entry = grammar
					.start_node_key_of(edge.symbol())
					.expect("nonterminal edge must name a registered grammar rule");
				let ret = edge.target();

				let mut target_la = ini
					.ini(&ret)
					.iter()
					.map(|t| LookaheadAtom::Terminal(t.clone()))
					.collect::<CanonicalLookaheadSet>();
				if ini.nullable(ret) {
					target_la.absorb(laq);
				}

				if !target_la.is_empty() {
					let entry = ctx.entry(callee_entry).or_default();
					changed |= entry.absorb(&target_la);
				}
			}
		}

		if !changed {
			break;
		}
	}
	ctx
}

/// Shifts every candidate of `state` across `symbol`, preserving each source
/// candidate's lookahead. Returns the shifted (base) context and any
/// convergence conflicts detected before targets are merged.
fn shift(
	grammar: &BasicGrammar,
	state: &CandidateContext,
	symbol: &SimpleSymbol,
	state_id: usize,
) -> (CandidateContext, Vec<Elr1Conflict>) {
	let mut base: CandidateContext = BTreeMap::new();
	// Per target, the distinct (source node, source lookahead) contributions.
	let mut by_target: BTreeMap<GrammarNodeKey, Vec<(GrammarNodeKey, CanonicalLookaheadSet)>> =
		BTreeMap::new();

	for (q, laq) in state.iter() {
		let node = grammar.node(*q).expect("candidate node must resolve");
		for edge in node.out_edges() {
			if edge.symbol() != symbol {
				continue;
			}
			base.entry(edge.target()).or_default().absorb(laq);
			by_target.entry(edge.target()).or_default().push((*q, laq.clone()));
		}
	}

	let mut conflicts = Vec::new();
	for (target, sources) in by_target {
		// Distinct source node -> its lookahead (deduplicate repeated edges).
		let mut distinct: BTreeMap<GrammarNodeKey, CanonicalLookaheadSet> = BTreeMap::new();
		for (source, la) in sources {
			distinct.entry(source).or_default().absorb(&la);
		}
		let keys: Vec<GrammarNodeKey> = distinct.keys().copied().collect();
		for i in 0..keys.len() {
			for j in (i + 1)..keys.len() {
				let la_i = &distinct[&keys[i]];
				let la_j = &distinct[&keys[j]];
				let overlap: CanonicalLookaheadSet = la_i.intersection(la_j).cloned().collect();
				if !overlap.is_empty() {
					let lookahead = overlap.iter().next().expect("non-empty overlap").clone();
					conflicts.push(Elr1Conflict {
						kind: Elr1ConflictKind::Convergence,
						state: state_id,
						lookahead,
						participants: vec![keys[i], keys[j]],
						symbol: Some(symbol.clone()),
						overlap,
					});
				}
			}
		}
		let _ = target;
	}
	(base, conflicts)
}

/// Detects shift/reduce and reduce/reduce conflicts in a completed state.
fn detect_state_conflicts(
	grammar: &BasicGrammar,
	state_id: usize,
	context: &CandidateContext,
	terminal_shifts: &[SimpleSymbol],
) -> Vec<Elr1Conflict> {
	let mut conflicts = Vec::new();

	// Reduce/reduce: distinct final candidates with overlapping lookahead.
	let finals: Vec<(GrammarNodeKey, CanonicalLookaheadSet)> = context
		.iter()
		.filter(|(q, _)| {
			grammar.node(**q).expect("candidate node must resolve").payload().is_reducible()
		})
		.map(|(k, v)| (*k, v.clone()))
		.collect();
	let n = finals.len();
	for i in 0..n {
		for j in (i + 1)..n {
			let (a, la_a) = &finals[i];
			let (b, la_b) = &finals[j];
			let overlap: CanonicalLookaheadSet = la_a.intersection(la_b).cloned().collect();
			if !overlap.is_empty() {
				let lookahead = overlap.iter().next().expect("non-empty overlap").clone();
				conflicts.push(Elr1Conflict {
					kind: Elr1ConflictKind::ReduceReduce,
					state: state_id,
					lookahead,
					participants: vec![*a, *b],
					symbol: None,
					overlap,
				});
			}
		}
	}

	// Shift/reduce: a final candidate admits a terminal that is also shifted.
	for (q, la) in &finals {
		for shift_symbol in terminal_shifts {
			let atom = LookaheadAtom::Terminal(
				crate::pilot::token::TerminalSymbol::from_terminal(shift_symbol.clone())
					.expect("terminal shift symbol must project to a terminal"),
			);
			if la.contains(&atom) {
				let lookahead = atom.clone();
				conflicts.push(Elr1Conflict {
					kind: Elr1ConflictKind::ShiftReduce,
					state: state_id,
					lookahead,
					participants: vec![*q],
					symbol: Some(shift_symbol.clone()),
					overlap: CanonicalLookaheadSet::single(atom),
				});
			}
		}
	}

	conflicts
}

/// Builds the canonical ELR(1) pilot for `grammar`.
///
/// The grammar must declare an explicit axiom. Conflicts are returned alongside
/// the (partial but always well-formed) pilot.
pub fn build_elr_1(grammar: &BasicGrammar) -> Elr1BuildResult {
	let axiom_entry =
		grammar.start_node_key().expect("ELR(1) generation requires an explicit grammar axiom");
	let ini = InitialTerminalSets::derive(grammar);

	let start_context: CandidateContext =
		BTreeMap::from([(axiom_entry, CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput))]);
	let start_closure = closure(grammar, &ini, &start_context);

	let mut states: Vec<Elr1State> = Vec::new();
	let mut intern: BTreeMap<CandidateContext, usize> = BTreeMap::new();
	let mut transitions: Vec<Elr1Transition> = Vec::new();
	let mut conflicts: Vec<Elr1Conflict> = Vec::new();

	let root_id = 0;
	intern.insert(start_closure.clone(), root_id);
	states.push(Elr1State { id: root_id, candidates: start_closure, base_nodes: BTreeSet::new() });

	let mut work: Vec<usize> = vec![root_id];
	while let Some(state_id) = work.pop() {
		let context = states[state_id].candidates.clone();

		// Deterministically collect all shiftable symbols.
		let mut symbols: BTreeSet<SimpleSymbol> = BTreeSet::new();
		for q in context.keys() {
			let node = grammar.node(*q).expect("candidate node must resolve");
			for edge in node.out_edges() {
				symbols.insert(edge.symbol().clone());
			}
		}
		let symbols: Vec<SimpleSymbol> = symbols.into_iter().collect();
		let terminal_shifts: Vec<SimpleSymbol> =
			symbols.iter().filter(|s| s.is_terminal()).cloned().collect();

		// State-local conflicts (S/R and R/R) before transitions.
		conflicts.extend(detect_state_conflicts(grammar, state_id, &context, &terminal_shifts));

		for symbol in symbols {
			let (base, mut shift_conflicts) = shift(grammar, &context, &symbol, state_id);
			conflicts.append(&mut shift_conflicts);
			if base.is_empty() {
				continue;
			}
			let target_context = closure(grammar, &ini, &base);
			let to_id = match intern.get(&target_context) {
				Some(id) => *id,
				None => {
					let id = states.len();
					intern.insert(target_context.clone(), id);
					states.push(Elr1State {
						id,
						candidates: target_context,
						base_nodes: base.keys().copied().collect(),
					});
					work.push(id);
					id
				}
			};
			transitions.push(Elr1Transition { from: state_id, to: to_id, symbol });
		}
	}

	let rules: BTreeSet<RuleId> =
		states.iter().flat_map(|s| s.candidates.keys().map(|k| k.rule)).collect();
	let rule_symbols = rules
		.iter()
		.copied()
		.map(|rule| {
			let symbol = grammar
				.symbol_of_rule(rule)
				.expect("reachable ELR item rule must resolve to a nonterminal")
				.clone();
			(rule, symbol)
		})
		.collect();
	let rule_start_nodes = rules
		.into_iter()
		.map(|rule| {
			let start = grammar
				.start_node_key_of_rule(rule)
				.expect("reachable ELR item rule must resolve to an entry node");
			(rule, start.node)
		})
		.collect();

	let pilot = Elr1Pilot {
		states,
		transitions,
		axiom_rule: grammar.start_node_key().map(|key| key.rule),
		rule_symbols,
		rule_start_nodes,
		start_state: root_id,
	};

	Elr1BuildResult { pilot, conflicts }
}

#[cfg(test)]
mod tests {
	use super::{Elr1ConflictKind, build_elr_1};
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;
	use std::collections::BTreeSet;

	fn node(symbol: &SimpleSymbol, id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), id, reducible))
	}

	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }

	fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
		g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
	}

	fn running_example() -> BasicGrammar {
		let e_nt = SimpleSymbol::non_terminal("E");
		let t_nt = SimpleSymbol::non_terminal("T");
		let a = SimpleSymbol::terminal("a");
		let lp = SimpleSymbol::terminal("(");
		let rp = SimpleSymbol::terminal(")");
		let mut g = BasicGrammar::new();
		let mut e_rule = BasicGrammarRule::new("E", node(&e_nt, 0, true)).unwrap();
		e_rule.add_node(node(&e_nt, 1, true)).unwrap();
		let e_rule = g.add_rule(&e_nt, e_rule).unwrap();
		g.set_axiom(&e_nt).unwrap();
		edge(&mut g, e_rule, 0, &t_nt, 1);
		edge(&mut g, e_rule, 1, &t_nt, 1);
		let mut t_rule = BasicGrammarRule::new("T", node(&t_nt, 0, false)).unwrap();
		for id in 1..=3 {
			t_rule.add_node(node(&t_nt, id, id == 3)).unwrap();
		}
		let t_rule = g.add_rule(&t_nt, t_rule).unwrap();
		edge(&mut g, t_rule, 0, &a, 3);
		edge(&mut g, t_rule, 0, &lp, 1);
		edge(&mut g, t_rule, 1, &e_nt, 2);
		edge(&mut g, t_rule, 2, &rp, 3);
		g
	}

	#[test]
	fn running_example_is_canonical_elr1_no_conflicts() {
		let result = build_elr_1(&running_example());
		assert!(!result.has_conflicts(), "E=T* is deterministic under one-symbol lookahead");
		assert!(!result.pilot.states.is_empty());
	}

	#[test]
	fn kernel_equivalent_states_with_distinct_lookahead_remain_distinct() {
		let result = build_elr_1(&running_example());
		let states = &result.pilot.states;
		let mut saw_context_distinct = false;
		for i in 0..states.len() {
			for j in (i + 1)..states.len() {
				let kernel_i: BTreeSet<GrammarNodeKey> = states[i].candidates.keys().copied().collect();
				let kernel_j: BTreeSet<GrammarNodeKey> = states[j].candidates.keys().copied().collect();
				if kernel_i == kernel_j && states[i].candidates != states[j].candidates {
					saw_context_distinct = true;
				}
			}
		}
		assert!(
			saw_context_distinct,
			"canonical ELR(1) must not merge kernel-equivalent distinct-context states"
		);
	}

	// S = A "b"; A = "b"?  -- A0 is final (epsilon) and also shifts 'b', and its
	// lookahead contains 'b', so the state has a genuine shift/reduce conflict.
	fn shift_reduce_grammar() -> BasicGrammar {
		let s = SimpleSymbol::non_terminal("S");
		let a_nt = SimpleSymbol::non_terminal("A");
		let b = SimpleSymbol::terminal("b");
		let mut g = BasicGrammar::new();
		let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
		s_rule.add_node(node(&s, 1, false)).unwrap();
		s_rule.add_node(node(&s, 2, true)).unwrap();
		let s_rule = g.add_rule(&s, s_rule).unwrap();
		g.set_axiom(&s).unwrap();
		let mut a_rule = BasicGrammarRule::new("A", node(&a_nt, 0, true)).unwrap();
		a_rule.add_node(node(&a_nt, 1, true)).unwrap();
		let a_rule = g.add_rule(&a_nt, a_rule).unwrap();
		edge(&mut g, s_rule, 0, &a_nt, 1);
		edge(&mut g, s_rule, 1, &b, 2);
		edge(&mut g, a_rule, 0, &b, 1);
		g
	}

	#[test]
	fn shift_reduce_conflict_is_classified() {
		let result = build_elr_1(&shift_reduce_grammar());
		assert!(
			result.conflicts_of(Elr1ConflictKind::ShiftReduce).next().is_some(),
			"expected a shift/reduce conflict"
		);
	}

	// S = A | B ; A = eps ; B = eps -- two distinct final candidates share EOF.
	fn reduce_reduce_grammar() -> BasicGrammar {
		let s = SimpleSymbol::non_terminal("S");
		let a_nt = SimpleSymbol::non_terminal("A");
		let b_nt = SimpleSymbol::non_terminal("B");
		let mut g = BasicGrammar::new();
		let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
		s_rule.add_node(node(&s, 1, true)).unwrap();
		let s_rule = g.add_rule(&s, s_rule).unwrap();
		g.set_axiom(&s).unwrap();
		let a_rule =
			g.add_rule(&a_nt, BasicGrammarRule::new("A", node(&a_nt, 0, true)).unwrap()).unwrap();
		let b_rule =
			g.add_rule(&b_nt, BasicGrammarRule::new("B", node(&b_nt, 0, true)).unwrap()).unwrap();
		edge(&mut g, s_rule, 0, &a_nt, 1);
		edge(&mut g, s_rule, 0, &b_nt, 1);
		_ = (a_rule, b_rule);
		g
	}

	#[test]
	fn reduce_reduce_conflict_is_classified() {
		let result = build_elr_1(&reduce_reduce_grammar());
		assert!(
			result.conflicts_of(Elr1ConflictKind::ReduceReduce).next().is_some(),
			"expected a reduce/reduce conflict"
		);
	}

	// S = A "c"; A = "a" (split) then "b" to a single final -- two source
	// candidates converge on 'b' to the same target with overlapping lookahead.
	fn convergence_grammar() -> BasicGrammar {
		let s = SimpleSymbol::non_terminal("S");
		let a_nt = SimpleSymbol::non_terminal("A");
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");
		let c = SimpleSymbol::terminal("c");
		let mut g = BasicGrammar::new();
		let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
		s_rule.add_node(node(&s, 1, false)).unwrap();
		s_rule.add_node(node(&s, 2, true)).unwrap();
		let s_rule = g.add_rule(&s, s_rule).unwrap();
		g.set_axiom(&s).unwrap();
		let mut a_rule = BasicGrammarRule::new("A", node(&a_nt, 0, false)).unwrap();
		for id in 1..=3 {
			a_rule.add_node(node(&a_nt, id, id == 3)).unwrap();
		}
		let a_rule = g.add_rule(&a_nt, a_rule).unwrap();
		edge(&mut g, s_rule, 0, &a_nt, 1);
		edge(&mut g, s_rule, 1, &c, 2);
		edge(&mut g, a_rule, 0, &a, 1);
		edge(&mut g, a_rule, 0, &a, 2);
		edge(&mut g, a_rule, 1, &b, 3);
		edge(&mut g, a_rule, 2, &b, 3);
		g
	}

	#[test]
	fn convergence_conflict_is_classified() {
		let result = build_elr_1(&convergence_grammar());
		assert!(
			result.conflicts_of(Elr1ConflictKind::Convergence).next().is_some(),
			"expected a convergence conflict"
		);
	}
}
