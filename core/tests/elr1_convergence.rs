//! Generated canonical convergence evidence.
//!
//! Settles the question of whether ordinary normalized deterministic
//! `BasicGrammar` construction can synthesize canonical ELR(1) convergence
//! through the normal `build_elr_1` path (not a private `shift()` helper).
//!
//! Breveglieri et al. Example 3.5 is the primary-source witness: after state
//! reduction, machine `MS` contains two distinct source states — `2S` (the tail
//! of the `a b (c|d)` alternative) and `4S` (the tail of the `b c` alternative)
//! — that both shift the same terminal `c` to the same target state `3S`. The
//! pilot therefore contains two convergent transitions:
//!
//! - a conflict-free one (the two sources carry *disjoint* lookahead `{EOF}`
//!   and `{e}`), and
//! - a conflictful one (in the recursive `A -> a S` context both sources carry
//!   overlapping lookahead `{e}`), which violates the ELR(1) condition.
//!
//! The example is built entirely through `build_elr_1` on a directly-encoded
//! normalized deterministic machine net, confirming that a direct `BasicGrammar`
//! fixture *can* generate real convergent pilot transitions (the previous delta
//! handoff's inference that deterministic unmerged nets do not synthesize
//! convergence is therefore falsified). Because the one grammar necessarily
//! carries the overlap conflict as well, it cannot be executed: the conflicted
//! build exposes no [`ConflictFreeElr1Pilot`].

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr1::lookahead::CanonicalLookaheadSet;
use pyglot::pilot::elr1::pilot::{Elr1Build, Elr1ConflictKind, Elr1Pilot, build_elr_1};

fn node(symbol: &SimpleSymbol, id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), id, reducible))
}
fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }
fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
	g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
}

/// The reduced machine net of Breveglieri et al. Example 3.5:
///
/// ```text
/// S = "a" "b" ("c" | "d") | "b" "c" | A "e"
/// A = "a" S
/// ```
///
/// with `2S -c-> 3S`, `2S -d-> 3S`, and `4S -c-> 3S` sharing target `3S`.
fn example35() -> BasicGrammar {
	let s = SimpleSymbol::non_terminal("S");
	let a_nt = SimpleSymbol::non_terminal("A");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let c = SimpleSymbol::terminal("c");
	let d = SimpleSymbol::terminal("d");
	let e = SimpleSymbol::terminal("e");
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	for id in 1..=5 {
		// 0S, 1S, 2S, 3S(final), 4S, 5S
		sr.add_node(node(&s, id, id == 3)).unwrap();
	}
	let sr = g.add_rule(&s, sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &a, 1);
	edge(&mut g, sr, 0, &b, 4);
	edge(&mut g, sr, 0, &a_nt, 5);
	edge(&mut g, sr, 1, &b, 2);
	edge(&mut g, sr, 2, &c, 3);
	edge(&mut g, sr, 2, &d, 3);
	edge(&mut g, sr, 4, &c, 3);
	edge(&mut g, sr, 5, &e, 3);
	let mut ar = BasicGrammarRule::new("A", node(&a_nt, 0, false)).unwrap();
	ar.add_node(node(&a_nt, 1, false)).unwrap();
	ar.add_node(node(&a_nt, 2, true)).unwrap();
	let ar = g.add_rule(&a_nt, ar).unwrap();
	edge(&mut g, ar, 0, &a, 1);
	edge(&mut g, ar, 1, &s, 2);
	g
}

fn s_node(id: u32) -> GrammarNodeKey { GrammarNodeKey::new(RuleId(0), NodeId(id)) }

/// A convergent configuration in a pilot state: two or more distinct source
/// nodes shift `symbol` to the same `target` machine node.
struct Convergent {
	state: usize,
	symbol: SimpleSymbol,
	target: GrammarNodeKey,
	sources: Vec<(GrammarNodeKey, CanonicalLookaheadSet)>,
}

impl Convergent {
	fn overlapping(&self) -> bool {
		for i in 0..self.sources.len() {
			for j in (i + 1)..self.sources.len() {
				if self.sources[i].1.overlaps(&self.sources[j].1) {
					return true;
				}
			}
		}
		false
	}
}

/// Scans a built pilot for all convergent configurations (distinct sources to a
/// shared target on the same symbol), without depending on state numbering.
fn convergent_configurations(grammar: &BasicGrammar, pilot: &Elr1Pilot) -> Vec<Convergent> {
	let mut out = Vec::new();
	for (si, state) in pilot.states.iter().enumerate() {
		let mut by_symbol_target: std::collections::BTreeMap<
			(SimpleSymbol, GrammarNodeKey),
			Vec<(GrammarNodeKey, CanonicalLookaheadSet)>,
		> = std::collections::BTreeMap::new();
		for (source, la) in &state.candidates {
			let node = grammar.node(*source).expect("candidate node must resolve");
			for e in node.out_edges() {
				by_symbol_target
					.entry((e.symbol().clone(), e.target()))
					.or_default()
					.push((*source, la.clone()));
			}
		}
		for ((symbol, target), sources) in by_symbol_target {
			let mut distinct: std::collections::BTreeMap<GrammarNodeKey, CanonicalLookaheadSet> =
				std::collections::BTreeMap::new();
			for (source, la) in sources {
				distinct.entry(source).or_default().absorb(&la);
			}
			if distinct.len() >= 2 {
				out.push(Convergent { state: si, symbol, target, sources: distinct.into_iter().collect() });
			}
		}
	}
	out
}

#[test]
fn example35_generates_a_real_conflict_free_convergent_edge() {
	let grammar = example35();
	let build = build_elr_1(&grammar).expect("valid normalized deterministic net");
	let pilot = match &build {
		Elr1Build::Conflict(result) => &result.pilot,
		Elr1Build::Ready(_) => panic!("Example 3.5 carries the recursive overlap conflict"),
	};

	let convergents = convergent_configurations(&grammar, pilot);

	// The conflict-free convergent edge: distinct sources 2S and 4S both shift
	// 'c' to the shared target 3S with disjoint source lookahead.
	let conflict_free: Vec<_> = convergents.iter().filter(|c| !c.overlapping()).collect();
	assert!(
		!conflict_free.is_empty(),
		"a deterministic BasicGrammar must generate a conflict-free convergent edge"
	);

	let cf = &conflict_free[0];
	assert!(cf.symbol.is_terminal() && cf.symbol.name() == "c");
	assert_eq!(cf.sources.len(), 2, "exactly two distinct sources converge");
	assert_eq!(cf.sources[0].0, s_node(2), "source is 2S (a b (c|d) tail)");
	assert_eq!(cf.sources[1].0, s_node(4), "source is 4S (b c tail)");
	assert_eq!(cf.target, s_node(3), "both converge to shared target 3S");

	// Disjoint source lookaheads make this edge legal ELR(1): {EOF} vs {e}.
	let la_2s = &cf.sources[0].1;
	let la_4s = &cf.sources[1].1;
	assert!(!la_2s.overlaps(la_4s), "conflict-free edge must have disjoint sources");

	// The grouped pilot candidate at the shared target is the union of the
	// disjoint source lookaheads (pi = {EOF} ∪ {e}), taken from the destination
	// state entered by the convergent transition.
	let dest =
		pilot.transition(cf.state, &cf.symbol).expect("a shift on the convergent symbol exists").to;
	let pi = &pilot.states[dest].candidates[&cf.target];
	let mut expected = CanonicalLookaheadSet::new();
	expected.absorb(la_2s);
	expected.absorb(la_4s);
	assert_eq!(pi, &expected, "grouped pilot pi at the convergent target is the union");
	assert_eq!(pi.len(), 2, "pi contains both EOF and e");
}

#[test]
fn example35_generates_a_convergence_conflict() {
	let grammar = example35();
	let build = build_elr_1(&grammar).expect("valid normalized deterministic net");

	// The recursive A -> a S context gives both 2S and 4S overlapping lookahead
	// {e} on the same 'c' transition, a genuine convergence conflict.
	let conflicts: Vec<_> = build.conflicts().iter().collect();
	assert!(!conflicts.is_empty(), "expected at least one canonical conflict");
	let convergence: Vec<_> =
		conflicts.iter().filter(|c| c.kind == Elr1ConflictKind::Convergence).collect();
	assert!(!convergence.is_empty(), "Example 3.5 must be classified with a convergence conflict");

	let c = convergence[0];
	assert_eq!(c.symbol.as_ref().map(|s| s.name()).as_deref(), Some("c"));
	assert!(c.participants.contains(&s_node(2)), "participant 2S");
	assert!(c.participants.contains(&s_node(4)), "participant 4S");
	assert!(
		c.overlap.iter().any(|a| {
			matches!(a, pyglot::pilot::elr1::lookahead::LookaheadAtom::Terminal(t) if t.as_simple().name() == "e")
		}),
		"offending overlapping lookahead is 'e'"
	);
}

#[test]
fn convergence_conflicted_build_has_no_executable_pilot() {
	// A grammar with a convergence conflict must not enter the normal
	// conflict-free runtime path: `recognize_elr1` accepts only a
	// `ConflictFreeElr1Pilot`, and the conflicted build exposes none.
	let grammar = example35();
	let build = build_elr_1(&grammar).expect("valid normalized deterministic net");
	assert!(build.has_conflicts());
	assert!(build.ready().is_none(), "a conflicted construction must not offer an executable pilot");
}

#[test]
fn conflict_free_and_conflictful_convergence_are_distinct_classes() {
	// The generated pilot contains BOTH classes: the legal conflict-free
	// convergent edge (disjoint sources) and the Convergence conflict (overlap).
	// Convergence per se is not a conflict; only overlapping source lookahead is.
	let grammar = example35();
	let build = build_elr_1(&grammar).expect("valid normalized net");
	let pilot = match &build {
		Elr1Build::Conflict(result) => &result.pilot,
		Elr1Build::Ready(_) => unreachable!(),
	};

	let convergents = convergent_configurations(&grammar, pilot);
	let conflict_free = convergents.iter().any(|c| !c.overlapping());
	assert!(conflict_free, "conflict-free convergence is generated and is legal");

	// The conflict-free convergence is NOT reported as a conflict; only the
	// overlapping one is.
	assert!(build.conflicts_of(Elr1ConflictKind::Convergence).next().is_some());
}
