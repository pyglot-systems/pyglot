#![cfg(feature = "legacy-elr1-reference")]

//! **Ready** conflict-free convergence vertical.
//!
//! Closes the highest-priority runtime gap: a *conflict-free* ELR(1) grammar
//! whose normal canonical pilot (built purely through `build_elr_1`) contains a
//! real convergent transition, and whose runtime (`recognize_elr1`) executes it
//! through the full `pi -> rho -> reduction -> restoration -> goto -> accept`
//! chain. `21bd58c5` proved the builder generates convergence but its Example 3.5
//! net is globally conflicted and cannot be executed; this fixture runs one.
//!
//! The grammar is Breveglieri et al. Example 3.10 / Figure 7 (a conflict-free
//! ELR(1) net whose pilot state I3 is reached by a non-conflictual convergent
//! transition). The critical, previously-missing construction detail is the
//! direct terminal edge `0A --e--> 2A` in the `A` component:
//!
//! ```text
//! MS:  0S --a--> 1S ; 1S --A--> 2S ; 2S --d--> 4S(final)
//!      1S --b--> 3S ; 3S --A--> 4S(final)
//! MA:  0A --b--> 1A ; 1A --e--> 2A(final) ; 0A --e--> 2A(final)
//! ```
//!
//! The `e` transition converges: source candidates `1A rho={d}` and
//! `0A rho={EOF}` both shift `e` to the shared final `2A`. Their source
//! lookaheads are disjoint (`{d}` vs `{EOF}`), so the transition is legal ELR(1);
//! the grouped destination pilot lookahead is the union `pi(2A) = {d, EOF}`,
//! while the two runtime origins keep the strict subsets `{d}` and `{EOF}`.
//!
//! The pilot reproduces Figure 7:
//!
//! ```text
//! I0: 0S {EOF}
//!   --a-->  I1: 1S {EOF}, 0A {d}
//!   --b-->  I2: 3S {EOF}, 1A {d}, 0A {EOF}
//!   --e-->  I3: 2A {d, EOF}      (convergent, non-conflictual)
//! ```
//!
//! Two valid continuations exercise the two disjoint origin lookaheads:
//! - `a b e d` = `a (b e) d`: the `e` is consumed by the `A = b e` origin
//!   (`rho={d}`), so on lookahead `d`, `A` reduces over arity 2; this is the
//!   paper's Figure 9 trace (`b e ❀ A`, then `a A d ❀ S`).
//! - `a b e`   = `a b (e)`: the `e` is consumed by the direct `A = e` origin
//!   (`rho={EOF}`), so on lookahead EOF, `A` reduces over arity 1; `S` then
//!   reduces over `a b A` and accepts.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};
use pyglot::pilot::elr1::lookahead::CanonicalLookaheadSet;
use pyglot::pilot::elr1::pilot::{Elr1Build, Elr1Pilot, build_elr_1};
use pyglot::pilot::types::{ParseErrorKind, ParseEvent, ParseObserver, TokenSource};

fn node(id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
}
fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }
fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
	g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
}
fn t(n: &str) -> SimpleSymbol { SimpleSymbol::terminal(n) }
fn nt(n: &str) -> SimpleSymbol { SimpleSymbol::non_terminal(n) }

fn figure7() -> BasicGrammar {
	let s = nt("S");
	let a_nt = nt("A");
	let (a, b, d, e) = (t("a"), t("b"), t("d"), t("e"));
	let mut g = BasicGrammar::new();
	let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
	for id in 1..=4 {
		sr.add_node(node(id, id == 4)).unwrap();
	}
	let sr = g.add_rule(sr).unwrap();
	g.set_axiom(&s).unwrap();
	edge(&mut g, sr, 0, &a, 1);
	edge(&mut g, sr, 1, &a_nt, 2);
	edge(&mut g, sr, 2, &d, 4);
	edge(&mut g, sr, 1, &b, 3);
	edge(&mut g, sr, 3, &a_nt, 4);

	let mut ar = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
	ar.add_node(node(1, false)).unwrap();
	ar.add_node(node(2, true)).unwrap();
	let ar = g.add_rule(ar).unwrap();
	edge(&mut g, ar, 0, &b, 1);
	edge(&mut g, ar, 1, &e, 2);
	edge(&mut g, ar, 0, &e, 2);
	g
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

fn lex(input: &str) -> Vec<SimpleSymbol> {
	input.chars().filter(|c| !c.is_whitespace()).map(|c| t(&c.to_string())).collect()
}

/// Records (node, arity) reductions and acceptance in order.
#[derive(Default)]
struct Trace {
	reductions: Vec<(GrammarNodeKey, usize)>,
	accepted: bool,
}

impl ParseObserver for Trace {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::ProductionReduced { node, arity } => self.reductions.push((node, arity)),
			ParseEvent::Accepted => self.accepted = true,
			_ => {}
		}
	}
}

fn run(grammar: &BasicGrammar, input: &str) -> (Result<(), ParseErrorKind>, Trace) {
	let build = build_elr_1(grammar).expect("valid normalized net");
	let pilot = match &build {
		Elr1Build::Ready(p) => p,
		Elr1Build::Conflict(_) => panic!("fixture must be conflict-free ELR(1)"),
	};
	let mut trace = Trace::default();
	let mut src = Scanned(lex(input), 0);
	let result = pyglot::pilot::elr1::driver::recognize_elr1_reference(
		pilot,
		grammar,
		&mut src,
		Some(&mut trace),
	)
	.map(|_| ())
	.map_err(|e| e.kind);
	(result, trace)
}

/// One convergent edge: a pilot state where two distinct source nodes shift
/// `symbol` to the shared `target`.
struct ConvergentEdge {
	from: usize,
	symbol: SimpleSymbol,
	target: GrammarNodeKey,
	sources: Vec<(GrammarNodeKey, CanonicalLookaheadSet)>,
}

/// Scans the built pilot for a convergent edge: two distinct source nodes
/// shifting `symbol` to the same shared target.
fn find_convergent(grammar: &BasicGrammar, pilot: &Elr1Pilot) -> Option<ConvergentEdge> {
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
				return Some(ConvergentEdge {
					from: si,
					symbol,
					target,
					sources: distinct.into_iter().collect(),
				});
			}
		}
	}
	None
}

#[test]
fn figure7_is_ready_with_a_real_convergent_edge() {
	let grammar = figure7();
	let build = build_elr_1(&grammar).expect("valid normalized deterministic net");
	assert!(!build.has_conflicts(), "Figure 7 is conflict-free ELR(1)");
	let pilot = build.ready().expect("ready pilot").inner();

	// The 'e' transition from the state containing 1A and 0A is convergent:
	// both distinct sources shift e to the shared final 2A.
	let edge = find_convergent(&grammar, pilot)
		.expect("the canonical pilot must contain a real convergent edge");
	let symbol = &edge.symbol;
	let target = &edge.target;
	let sources = &edge.sources;
	assert!(symbol.is_terminal() && symbol.name() == "e");
	assert_eq!(target, &key(RuleId(1), 2), "shared target is A's final 2A");
	assert_eq!(sources.len(), 2, "two distinct source nodes converge");
	assert_eq!(sources[0].0, key(RuleId(1), 0), "source 0A (rho = EOF)");
	assert_eq!(sources[1].0, key(RuleId(1), 1), "source 1A (rho = d)");
	let la_0a = &sources[0].1;
	let la_1a = &sources[1].1;
	assert!(!la_0a.overlaps(la_1a), "convergent edge is conflict-free (disjoint sources)");
	assert!(
		la_0a.iter().any(|a| matches!(a, pyglot::pilot::elr1::lookahead::LookaheadAtom::EndOfInput))
	);
	assert!(la_1a.iter().any(|a| {
		matches!(a, pyglot::pilot::elr1::lookahead::LookaheadAtom::Terminal(t) if t.as_simple().name() == "d")
	}));

	// Grouped destination pi at 2A is the union {d, EOF}; each runtime origin
	// carries a strict subset. Both are strict: {d} ⊂ {d,EOF} and {EOF} ⊂ {d,EOF}.
	let _ = assert_union_pi(&grammar, pilot, symbol, target);
}

/// Resolves the destination state of the convergent `e` edge and checks the
/// grouped pi is the union, and that each source lookahead is a strict subset.
fn assert_union_pi(
	grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
	symbol: &SimpleSymbol,
	target: &GrammarNodeKey,
) -> CanonicalLookaheadSet {
	let edge = find_convergent(grammar, pilot).expect("convergent edge");
	let dest = pilot.transition(edge.from, symbol).expect("convergent transition exists").to;
	let pi = &pilot.states[dest].candidates[target];
	let sources = &edge.sources;
	let mut union = CanonicalLookaheadSet::new();
	for (_, la) in sources {
		assert!(la.iter().all(|a| pi.contains(a)), "source refines grouped pi");
		union.absorb(la);
	}
	assert_eq!(&union, pi, "grouped pilot pi is the union of the disjoint sources");
	for (_, la) in sources {
		assert_ne!(la, pi, "each runtime origin is a strict subset of the union pi");
	}
	union
}

#[test]
fn convergent_destination_pi_is_the_union_and_origins_are_strict_subsets() {
	let grammar = figure7();
	let build = build_elr_1(&grammar).expect("valid");
	let ready = build.ready().expect("ready");
	let edge = find_convergent(&grammar, ready.inner()).expect("convergent edge");
	let _ = assert_union_pi(&grammar, ready.inner(), &edge.symbol, &edge.target);
}

#[test]
fn full_convergent_pi_rho_reduce_restore_goto_accept() {
	// a b e d = a (b e) d: on lookahead 'd' after the convergent e shift, only
	// the rho={d} origin (A = b e) is eligible. A reduces over arity 2, restores
	// the 1S caller, goto 1S--A-->2S, shift d, reduce S (arity 3), accept. This
	// is exactly the paper Figure 9 trace.
	let grammar = figure7();
	let (result, trace) = run(&grammar, "abed");
	assert!(result.is_ok(), "a b e d must parse");
	assert!(trace.accepted);
	assert_eq!(
		trace.reductions,
		vec![(key(RuleId(1), 2), 2), (key(RuleId(0), 4), 3)],
		"A reduces b e (arity 2) then S reduces a A d (arity 3)"
	);
}

#[test]
fn convergent_eof_origin_is_selected_on_end_of_input() {
	// a b e = a b (e): the e is consumed by the direct A = e origin (rho={EOF}).
	// On EOF only that origin is eligible; A reduces over arity 1 (the direct
	// 0A--e-->2A edge), restores the 3S caller, goto 3S--A-->4S, then S reduces
	// over a b A (arity 3) and accepts. This exercises the other disjoint origin.
	let grammar = figure7();
	let (result, trace) = run(&grammar, "abe");
	assert!(result.is_ok(), "a b e must parse");
	assert!(trace.accepted);
	assert_eq!(
		trace.reductions,
		vec![(key(RuleId(1), 2), 1), (key(RuleId(0), 4), 3)],
		"A reduces e (arity 1) then S reduces a b A (arity 3)"
	);
}

#[test]
fn convergent_fixture_rejects_invalid_siblings() {
	let grammar = figure7();
	for input in ["a", "ab", "bed", "a b e z", "a b d", "abee"] {
		let (result, _) = run(&grammar, input);
		assert!(result.is_err(), "{input} must be rejected");
	}
}
