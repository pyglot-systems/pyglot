//! Differential harness and correspondence witness tests.
//!
//! Drives three structurally distinct recognition engines over the same
//! machine-net input and compares their verdicts:
//!
//! - **parser class**: production `Elr1Build::Ready` ⟺ oracle LR(1)
//!   conflict-free (and, for selected fixtures, SR-vs-RR kind);
//! - **language**: the deployed production executor — a `CompiledElr1Artifact`
//!   driven through the standalone `pyglot-runtime` engine, the same executor
//!   `ParserPlan` uses — the independent canonical LR(1) oracle, and the
//!   optimized direct ELR(1) reference engine all accept, and (for bounded
//!   cases) the bounded exhaustive machine-net language oracle agrees.
//!
//! Each engine is observed only through its accept/reject verdict. The three
//! observation contracts stay deliberately distinct: language agreement does
//! **not** imply agreement of candidate provenance, restoration origins,
//! reduction traces, `rho`/origin internals, convergence classifications,
//! reduction-event counts/timing, or error classes, all of which are outside
//! this reference's adequacy profile (see [`super`](crate::oracle)). The only
//! shared input in every comparison is the `BasicGrammar` machine net.

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::grammar::BasicGrammar;
use crate::lexer::vec_token_source::VecTokenSource;
use crate::pilot::elr1::pilot::{
	CompiledElr1Artifact, Elr1Build, Elr1ConflictKind, build_elr_1,
};
use crate::pilot::token::TerminalSymbol;

use super::dense::DenseLr1;
use super::exhaustive;
use super::lr1::{self, Lr1};
use super::right_linear::right_linearize;

/// Prebuilt reference oracle over a machine net.
pub struct Oracle {
	pub lr: Lr1,
	pub dense: DenseLr1,
	term_id: BTreeMap<String, u32>,
}

/// Production ELR(1) construction result for a machine net.
pub fn production_build(g: &BasicGrammar) -> Elr1Build {
	build_elr_1(g).expect("oracle fixtures must be valid normalized machine nets")
}

pub fn production_ready(g: &BasicGrammar) -> bool { !production_build(g).has_conflicts() }

pub fn production_has(g: &BasicGrammar, kind: Elr1ConflictKind) -> bool {
	match production_build(g) {
		Elr1Build::Conflict(r) => r.conflicts.iter().any(|c| c.kind == kind),
		Elr1Build::Ready(_) => false,
	}
}

/// Minimal terminal-name source for the deployed production executor's native
/// token interface (`pyglot_runtime::RuntimeTokenSource`). It borrows the same
/// terminal-name slice the direct reference consumes through [`VecTokenSource`],
/// so both observation boundaries see one token stream with the same end-of-input
/// (source exhaustion). Only `peek`/`bump` are supplied; spans, EOF location and
/// the no-token cause stay at the trait defaults, which a recognition-only
/// differential does not consult.
struct NameTokenSource<'a> {
	names: &'a [&'a str],
	idx: usize,
}

impl pyglot_runtime::RuntimeTokenSource for NameTokenSource<'_> {
	fn peek(&mut self) -> Option<&str> { self.names.get(self.idx).copied() }
	fn bump(&mut self) {
		if self.idx < self.names.len() {
			self.idx += 1;
		}
	}
}

/// Whether the deployed production executor accepts the terminal-name stream.
///
/// This is the real production path: a `Ready` pilot is projected into a
/// [`CompiledElr1Artifact`] and executed by the standalone `pyglot-runtime`
/// engine (`parse_runtime_plan`), the same executor `ParserPlan::parse` drives.
/// It is deliberately *not* the direct ELR reference engine, which is a separate
/// observation in [`direct_reference_accepts`]. Only the accept/reject verdict is
/// observed, per this module's distinct-observation-contract boundary.
pub fn production_accepts(g: &BasicGrammar, stream: &[&str]) -> bool {
	let build = production_build(g);
	let Elr1Build::Ready(pilot) = build else { return false };
	let artifact = CompiledElr1Artifact::new(g.clone(), pilot)
		.expect("a Ready pilot must project to a runtime artifact");
	let mut src = NameTokenSource { names: stream, idx: 0 };
	pyglot_runtime::parse_runtime_plan(&artifact, &mut src, None).is_ok()
}

/// Whether the optimized direct ELR(1) reference engine accepts the stream.
///
/// This is the differential *reference* target (`recognize_elr1_reference`), not
/// the production executor: it runs the legacy direct engine over the pilot and
/// the machine net. It is reachable only because this module is test-gated and
/// the reference driver itself is test/feature-gated. Like the production
/// executor it is observed only through its accept/reject verdict; agreement of
/// the two verdicts is language evidence, not provenance/trace equality.
pub fn direct_reference_accepts(g: &BasicGrammar, stream: &[&str]) -> bool {
	let build = production_build(g);
	let Elr1Build::Ready(pilot) = build else { return false };
	let tokens: Vec<TerminalSymbol> = stream.iter().map(|n| TerminalSymbol::terminal(*n)).collect();
	let mut src = VecTokenSource::new(tokens);
	crate::pilot::elr1::driver::recognize_elr1_reference(&pilot, g, &mut src, None).is_ok()
}

/// Builds the independent canonical LR(1) oracle over the machine net.
/// This correspondence reference compares language and selected conflict
/// classes; it does not assert equality of direct-ELR `rho`, origins,
/// convergence, or restoration behavior.
pub fn oracle_build(g: &BasicGrammar) -> Oracle {
	let rl = right_linearize(g);
	let lr = lr1::build(&rl.cfg);
	let dense = DenseLr1::build(&lr);
	Oracle { lr, dense, term_id: rl.term_id }
}

pub fn oracle_ready(o: &Oracle) -> bool { lr1::is_ready(&o.lr) }

pub fn oracle_has_kind(o: &Oracle, kind: lr1::ConflictKind) -> bool {
	o.lr.conflicts.iter().any(|c| c.kind == kind)
}

pub fn oracle_accepts(o: &Oracle, stream: &[&str]) -> bool {
	let Some(ids) = stream.iter().map(|n| o.term_id.get(*n).copied()).collect::<Option<Vec<_>>>()
	else {
		return false;
	};
	let map_result = super::runtime::recognizes(&o.lr, &ids);
	let dense_result = o.dense.recognizes(&ids);
	assert_eq!(map_result, dense_result, "dense LR runtime disagrees with map runtime");
	map_result
}

/// The bounded exhaustive language of the machine net's axiom.
pub fn exhaustive_language(g: &BasicGrammar, max_len: usize) -> BTreeSet<Vec<String>> {
	let lang = exhaustive::bounded_language(g, max_len);
	let start = g.start_node_key().expect("machine net must have an axiom");
	lang[&start].clone()
}

/// Enumerates every terminal-name string of length `0..=max_len`.
pub fn all_strings(alphabet: &[&str], max_len: usize) -> Vec<Vec<String>> {
	let mut out: Vec<Vec<String>> = vec![Vec::new()];
	let mut frontier: Vec<Vec<String>> = vec![Vec::new()];
	for _ in 0..max_len {
		let mut next = Vec::new();
		for prefix in &frontier {
			for a in alphabet {
				let mut s = prefix.clone();
				s.push(a.to_string());
				next.push(s);
			}
		}
		out.extend(next.iter().cloned());
		frontier = next;
	}
	out
}

/// Asserts the deployed production executor, the independent canonical LR(1)
/// oracle, and the optimized direct ELR(1) reference engine all agree on
/// acceptance for every string of length `0..=max_len` over `alphabet`, and that
/// the bounded exhaustive machine-net language oracle agrees on the same corpus.
///
/// This is a language-level correspondence across structurally distinct engines,
/// not a claim that their internal observations coincide (see the module docs).
/// The production executor and the direct reference are each driven through their
/// own native token source over the one shared terminal-name stream.
pub fn assert_corpus_agreement(g: &BasicGrammar, alphabet: &[&str], max_len: usize) {
	assert!(production_ready(g), "production must be Ready for exhaustive comparison");
	let oracle = oracle_build(g);
	assert!(oracle_ready(&oracle), "reference LR(1) must be conflict-free too");
	let language = exhaustive_language(g, max_len);
	for stream in all_strings(alphabet, max_len) {
		let names: Vec<&str> = stream.iter().map(String::as_str).collect();
		let prod = production_accepts(g, &names);
		let ore = oracle_accepts(&oracle, &names);
		let direct = direct_reference_accepts(g, &names);
		assert_eq!(prod, ore, "production executor vs LR(1) oracle disagree on {stream:?}");
		assert_eq!(prod, direct, "production executor vs direct ELR reference disagree on {stream:?}");
		let ex = language.contains(&stream);
		assert_eq!(prod, ex, "production executor vs exhaustive oracle disagree on {stream:?}");
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;
	use crate::oracle::lr1::ConflictKind;

	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}
	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }
	fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
		g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
	}
	fn t(n: &str) -> SimpleSymbol { SimpleSymbol::terminal(n) }
	fn nt(n: &str) -> SimpleSymbol { SimpleSymbol::non_terminal(n) }

	/// S = "a" "b".
	fn simple_ab() -> BasicGrammar {
		let s = nt("S");
		let mut g = BasicGrammar::new();
		let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		sr.add_node(node(1, false)).unwrap();
		sr.add_node(node(2, true)).unwrap();
		let sr = g.add_rule(sr).unwrap();
		g.set_axiom(&s).unwrap();
		edge(&mut g, sr, 0, &t("a"), 1);
		edge(&mut g, sr, 1, &t("b"), 2);
		g
	}

	/// E = T* ; T = "a" | "(" E ")"  (the ELR(1)-over-ELR(0) running shape).
	fn running_shape() -> BasicGrammar {
		let e = nt("E");
		let t_nt = nt("T");
		let mut g = BasicGrammar::new();
		let mut er = BasicGrammarRule::new(e.clone(), node(0, true)).unwrap();
		er.add_node(node(1, true)).unwrap();
		let er = g.add_rule(er).unwrap();
		g.set_axiom(&e).unwrap();
		edge(&mut g, er, 0, &t_nt, 1);
		edge(&mut g, er, 1, &t_nt, 1);
		let mut tr = BasicGrammarRule::new(t_nt.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			tr.add_node(node(id, id == 3)).unwrap();
		}
		let tr = g.add_rule(tr).unwrap();
		edge(&mut g, tr, 0, &t("a"), 3);
		edge(&mut g, tr, 0, &t("("), 1);
		edge(&mut g, tr, 1, &e, 2);
		edge(&mut g, tr, 2, &t(")"), 3);
		g
	}

	/// S = S "a" | "b"  (productive left recursion).
	fn left_recursion() -> BasicGrammar {
		let s = nt("S");
		let mut g = BasicGrammar::new();
		let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		sr.add_node(node(1, false)).unwrap();
		sr.add_node(node(2, true)).unwrap();
		let sr = g.add_rule(sr).unwrap();
		g.set_axiom(&s).unwrap();
		edge(&mut g, sr, 0, &s, 1);
		edge(&mut g, sr, 1, &t("a"), 2);
		edge(&mut g, sr, 0, &t("b"), 2);
		g
	}

	/// S = A "b" ; A = "b"?  (a genuine shift/reduce conflict at canonical ELR(1)).
	fn sr_conflict() -> BasicGrammar {
		let s = nt("S");
		let a_nt = nt("A");
		let mut g = BasicGrammar::new();
		let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		sr.add_node(node(1, false)).unwrap();
		sr.add_node(node(2, true)).unwrap();
		let sr = g.add_rule(sr).unwrap();
		g.set_axiom(&s).unwrap();
		edge(&mut g, sr, 0, &a_nt, 1);
		edge(&mut g, sr, 1, &t("b"), 2);
		let mut ar = BasicGrammarRule::new(a_nt.clone(), node(0, true)).unwrap();
		ar.add_node(node(1, true)).unwrap();
		let ar = g.add_rule(ar).unwrap();
		edge(&mut g, ar, 0, &t("b"), 1);
		g
	}

	/// S = A | B ; A = "x" ; B = "x"  (a genuine reduce/reduce conflict).
	fn rr_conflict() -> BasicGrammar {
		let s = nt("S");
		let a_nt = nt("A");
		let b_nt = nt("B");
		let mut g = BasicGrammar::new();
		let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		sr.add_node(node(1, true)).unwrap();
		sr.add_node(node(2, true)).unwrap();
		let sr = g.add_rule(sr).unwrap();
		g.set_axiom(&s).unwrap();
		edge(&mut g, sr, 0, &a_nt, 1);
		edge(&mut g, sr, 0, &b_nt, 2);
		let mut ar = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		ar.add_node(node(1, true)).unwrap();
		let ar = g.add_rule(ar).unwrap();
		edge(&mut g, ar, 0, &t("x"), 1);
		let mut br = BasicGrammarRule::new(b_nt.clone(), node(0, false)).unwrap();
		br.add_node(node(1, true)).unwrap();
		let br = g.add_rule(br).unwrap();
		edge(&mut g, br, 0, &t("x"), 1);
		g
	}

	/// S = A "b" ; A = eps  (a nullable callee).
	fn nullable() -> BasicGrammar {
		let s = nt("S");
		let a_nt = nt("A");
		let mut g = BasicGrammar::new();
		let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		sr.add_node(node(1, false)).unwrap();
		sr.add_node(node(2, true)).unwrap();
		let sr = g.add_rule(sr).unwrap();
		g.set_axiom(&s).unwrap();
		edge(&mut g, sr, 0, &a_nt, 1);
		edge(&mut g, sr, 1, &t("b"), 2);
		let _ = g.add_rule(BasicGrammarRule::new(a_nt.clone(), node(0, true)).unwrap());
		g
	}

	/// S = "a" A "d" ; A = "b" S | "c"  (mutual recursion).
	fn mutual() -> BasicGrammar {
		let s = nt("S");
		let a_nt = nt("A");
		let mut g = BasicGrammar::new();
		let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			sr.add_node(node(id, id == 3)).unwrap();
		}
		let sr = g.add_rule(sr).unwrap();
		g.set_axiom(&s).unwrap();
		edge(&mut g, sr, 0, &t("a"), 1);
		edge(&mut g, sr, 1, &a_nt, 2);
		edge(&mut g, sr, 2, &t("d"), 3);
		let mut ar = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			ar.add_node(node(id, id == 2 || id == 3)).unwrap();
		}
		let ar = g.add_rule(ar).unwrap();
		edge(&mut g, ar, 0, &t("b"), 1);
		edge(&mut g, ar, 1, &s, 2);
		edge(&mut g, ar, 0, &t("c"), 3);
		g
	}

	/// Breveglieri Figure 7: legal (conflict-free) convergent ELR(1) net.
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

	#[test]
	fn simple_ab_class_and_language_agree() {
		let g = simple_ab();
		assert!(production_ready(&g) && oracle_ready(&oracle_build(&g)));
		assert_corpus_agreement(&g, &["a", "b"], 3);
	}

	#[test]
	fn running_shape_is_elr1_only_and_ready_in_both() {
		let g = running_shape();
		assert!(production_ready(&g), "E = T* must be Ready ELR(1)");
		let oracle = oracle_build(&g);
		assert!(oracle_ready(&oracle), "right-linearized LR(1) must also be Ready");
		for stream in [&["a"][..], &["(", "a", ")"], &["a", "a"], &["(", "(", "a", ")", ")"]] {
			assert!(production_accepts(&g, stream));
			assert!(oracle_accepts(&oracle, stream));
		}
		for stream in [&["("][..], &[")", "a"], &["a", "("]] {
			assert!(!production_accepts(&g, stream));
			assert!(!oracle_accepts(&oracle, stream));
		}
	}

	#[test]
	fn productive_left_recursion_agrees() {
		let g = left_recursion();
		assert!(production_ready(&g) && oracle_ready(&oracle_build(&g)));
		assert_corpus_agreement(&g, &["a", "b"], 4);
	}

	#[test]
	fn shift_reduce_conflict_class_and_kind_agree() {
		let g = sr_conflict();
		assert!(!production_ready(&g));
		assert!(!oracle_ready(&oracle_build(&g)));
		assert!(production_has(&g, Elr1ConflictKind::ShiftReduce));
		assert!(oracle_has_kind(&oracle_build(&g), ConflictKind::ShiftReduce));
	}

	#[test]
	fn reduce_reduce_conflict_class_and_kind_agree() {
		let g = rr_conflict();
		assert!(!production_ready(&g));
		assert!(!oracle_ready(&oracle_build(&g)));
		assert!(production_has(&g, Elr1ConflictKind::ReduceReduce));
		assert!(oracle_has_kind(&oracle_build(&g), ConflictKind::ReduceReduce));
	}

	#[test]
	fn nullable_callee_agrees() {
		let g = nullable();
		assert!(production_ready(&g) && oracle_ready(&oracle_build(&g)));
		assert_corpus_agreement(&g, &["b"], 3);
	}

	#[test]
	fn unknown_terminal_is_rejected_by_both_lr_runtimes() {
		let oracle = oracle_build(&simple_ab());
		assert!(!oracle_accepts(&oracle, &["unknown"]));
	}

	#[test]
	fn mutual_recursion_agrees() {
		let g = mutual();
		assert!(production_ready(&g) && oracle_ready(&oracle_build(&g)));
		assert_corpus_agreement(&g, &["a", "b", "c", "d"], 4);
	}

	#[test]
	fn figure7_legal_convergence_agrees() {
		let g = figure7();
		assert!(production_ready(&g), "legal convergence must be Ready ELR(1)");
		let oracle = oracle_build(&g);
		assert!(oracle_ready(&oracle), "its right-linearized net must be Ready LR(1)");
		for stream in [&["a", "b", "e", "d"][..], &["a", "b", "e"]] {
			assert!(production_accepts(&g, stream));
			assert!(oracle_accepts(&oracle, stream));
		}
		for stream in [&["a"][..], &["a", "b"], &["b", "e", "d"], &["a", "b", "e", "e"]] {
			assert!(!production_accepts(&g, stream));
			assert!(!oracle_accepts(&oracle, stream));
		}
		assert_corpus_agreement(&g, &["a", "b", "d", "e"], 4);
	}

	/// One callee C reached from two distinct callers with different follow
	/// lookahead: `S = "a" ( A "d" | "b" C "e" ); A = "b" C; C = "c"`. The
	/// caller-local lookahead of C's completion differs (`d` vs `e`), which must
	/// not change the accepted language.
	fn shared_callee() -> BasicGrammar {
		let s = nt("S");
		let a_nt = nt("A");
		let c_nt = nt("C");
		let mut g = BasicGrammar::new();
		let mut sr = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		for id in [1, 2, 3, 4, 6] {
			sr.add_node(node(id, id == 6)).unwrap();
		}
		let sr = g.add_rule(sr).unwrap();
		g.set_axiom(&s).unwrap();
		edge(&mut g, sr, 0, &t("a"), 1);
		edge(&mut g, sr, 1, &a_nt, 2);
		edge(&mut g, sr, 2, &t("d"), 6);
		edge(&mut g, sr, 1, &t("b"), 3);
		edge(&mut g, sr, 3, &c_nt, 4);
		edge(&mut g, sr, 4, &t("e"), 6);
		let mut ar = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		ar.add_node(node(1, false)).unwrap();
		ar.add_node(node(2, true)).unwrap();
		let ar = g.add_rule(ar).unwrap();
		edge(&mut g, ar, 0, &t("b"), 1);
		edge(&mut g, ar, 1, &c_nt, 2);
		let mut cr = BasicGrammarRule::new(c_nt.clone(), node(0, false)).unwrap();
		cr.add_node(node(1, true)).unwrap();
		let cr = g.add_rule(cr).unwrap();
		edge(&mut g, cr, 0, &t("c"), 1);
		g
	}

	#[test]
	fn shared_callee_caller_local_lookahead_agrees() {
		let g = shared_callee();
		assert!(production_ready(&g) && oracle_ready(&oracle_build(&g)));
		assert_corpus_agreement(&g, &["a", "b", "c", "d", "e"], 4);
	}

	/// The real JSON machine net (from the authored source grammar) must be Ready
	/// in both the production ELR(1) builder and the independent LR(1) oracle, and
	/// they must agree on acceptance for representative streams and (bounded) for
	/// every string up to length 2 over the JSON terminals.
	#[test]
	fn json_machine_net_class_and_language_agree() {
		const GRAMMAR: &str = include_str!("../../tests/fixtures/json/json.pyglot");
		let source = crate::grammar_source::parse_and_resolve(GRAMMAR).expect("JSON grammar resolves");
		let lowered = crate::grammar_source::lower(&source).expect("JSON grammar lowers");
		let g = &lowered.grammar;

		assert!(production_ready(g), "JSON machine net must be Ready ELR(1)");
		let oracle = oracle_build(g);
		assert!(oracle_ready(&oracle), "its right-linearized net must be Ready LR(1)");

		// The real ELR(1)-over-ELR(0) repeat/exit witness and container shapes.
		let accept_streams: &[&[&str]] = &[
			&["true"],
			&["false"],
			&["null"],
			&["NUMBER"],
			&["STRING"],
			&["{", "}"],
			&["[", "]"],
			&["[", "NUMBER", ",", "NUMBER", "]"],
			&["{", "STRING", ":", "NUMBER", "}"],
			&["{", "STRING", ":", "[", "NUMBER", "]", "}"],
			&["[", "true", ",", "false", ",", "null", "]"],
		];
		for stream in accept_streams {
			assert!(production_accepts(g, stream), "production rejects {stream:?}");
			assert!(oracle_accepts(&oracle, stream), "oracle rejects {stream:?}");
		}
		let reject_streams: &[&[&str]] = &[
			&["[", "NUMBER", ",", "]"],
			&["{", "STRING", "NUMBER", "}"],
			&["null", "true"],
			&["["],
			&["{", "STRING", ":"],
			&["NUMBER", "NUMBER"],
		];
		for stream in reject_streams {
			assert!(!production_accepts(g, stream), "production accepts {stream:?}");
			assert!(!oracle_accepts(&oracle, stream), "oracle accepts {stream:?}");
		}

		let alphabet = ["{", "[", "}", "]", ",", ":", "STRING", "NUMBER", "true", "false", "null"];
		assert_corpus_agreement(g, &alphabet, 2);
	}
}
