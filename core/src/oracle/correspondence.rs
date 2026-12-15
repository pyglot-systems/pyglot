//! Differential harness and correspondence witness tests.
//!
//! Drives three structurally distinct recognition engines over the same
//! machine-net input and compares their verdicts:
//!
//! - **parser class**: production `Elr1Build::Ready` ⟺ oracle LR(1)
//!   conflict-free (and, for selected fixtures, SR-vs-RR kind);
//! - **language**: the deployed production executor — a `CompiledElr1Artifact`
//!   driven through the `crate::recognizer` executor, the same executor
//!   `ParserPlan` uses — the independent canonical LR(1) oracle, and the
//!   optimized direct ELR(1) reference engine all accept, and (for bounded
//!   cases) the bounded exhaustive machine-net language oracle agrees.
//!
//! The corpus driver prepares every grammar-dependent engine once, outside the
//! corpus loop: one canonical ELR(1) pilot, one reusable compiled production
//! artifact projected from that same pilot — which the direct reference borrows
//! — plus the LR(1) oracle and the bounded exhaustive language. Each stream then
//! constructs only its input-specific token sources and execution state;
//! preparation is shared, execution is not.
//!
//! Each engine is observed only through its accept/reject verdict. The three
//! observation contracts stay deliberately distinct: language agreement does
//! **not** imply agreement of candidate provenance, restoration origins,
//! reduction traces, `rho`/origin internals, convergence classifications,
//! reduction-event counts/timing, or error classes, all of which are outside
//! this reference's adequacy profile (see [`super`](crate::oracle)). The only
//! shared input in every comparison is the `BasicGrammar` machine net.
//!
//! A recognition engine's `UnexpectedToken`/`EarlyEof` outcome is a genuine
//! rejection of the stream. Every other error kind — conflict classes,
//! ambiguity, a lexical failure from these sources that only ever report
//! exhaustion, or an explicit internal defect — is an internal execution
//! failure: the harness panics on it instead of counting a `false` verdict as
//! negative-language evidence, so an executor defect can never dress itself up
//! as a successful witness against the language.

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::grammar::BasicGrammar;
use crate::pilot::elr1::pilot::{
	CompiledElr1Artifact, ConflictFreeElr1Pilot, Elr1Build, Elr1ConflictKind, build_elr_1,
};
use crate::pilot::token::TerminalSymbol;
use crate::pilot::vec_token_source::VecTokenSource;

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
/// token interface (`crate::recognizer::RuntimeTokenSource`). It borrows the same
/// terminal-name slice the direct reference consumes through [`VecTokenSource`],
/// so both observation boundaries see one token stream with the same end-of-input
/// (source exhaustion). Only `peek`/`bump` are supplied; spans, EOF location and
/// the no-token cause stay at the trait defaults, which a recognition-only
/// differential does not consult.
struct NameTokenSource<'a> {
	names: &'a [&'a str],
	idx: usize,
}

impl crate::recognizer::RuntimeTokenSource for NameTokenSource<'_> {
	fn peek(&mut self) -> Option<&str> { self.names.get(self.idx).copied() }
	fn bump(&mut self) {
		if self.idx < self.names.len() {
			self.idx += 1;
		}
	}
}

/// Projects a Ready machine net into its reusable compiled production
/// artifact: the canonical ELR(1) pilot is validated, fingerprinted and
/// projected exactly once.
///
/// The exhaustive corpus driver prepares this once and reuses it for every
/// stream; [`production_accepts`] is the per-stream convenience wrapper.
fn production_artifact(g: &BasicGrammar) -> CompiledElr1Artifact {
	let Elr1Build::Ready(pilot) = production_build(g) else {
		panic!("production must be Ready to project a runtime artifact");
	};
	CompiledElr1Artifact::new(g.clone(), pilot)
		.expect("a Ready pilot must project to a runtime artifact")
}

/// Runs the deployed production executor over one stream and reports its
/// accept/reject verdict.
///
/// This is the real production path: the artifact is the `CompiledElr1Artifact`
/// that `ParserPlan::parse` drives, executed by the generator-independent
/// `crate::recognizer` executor (`parse_runtime_plan`). It is deliberately *not* the direct ELR
/// reference engine, which is a separate observation in [`direct_executes`].
///
/// Only the accept/reject verdict is observed, per this module's
/// distinct-observation-contract boundary. A genuine recognition rejection is
/// the engine's deterministic no-acceptance outcome — `UnexpectedToken` or
/// `EarlyEof`. Every other error kind is an internal execution failure: a
/// conflict class or ambiguity cannot arise on a Ready pilot, the harness's
/// token sources only ever report exhaustion (never a lexical failure), and
/// `Internal` is a defect by name. Returning `false` for those would silently
/// count an executor defect as negative-language evidence, so the harness
/// panics with the offending stream instead.
fn production_executes(artifact: &CompiledElr1Artifact, stream: &[&str]) -> bool {
	let mut src = NameTokenSource { names: stream, idx: 0 };
	match crate::recognizer::parse_runtime_plan(artifact, &mut src, None) {
		Ok(_) => true,
		Err(err) => match err.kind {
			crate::recognizer::ParseErrorKind::UnexpectedToken
			| crate::recognizer::ParseErrorKind::EarlyEof => false,
			kind => panic!(
				"production executor internal failure on {stream:?}: {kind:?} \
				(an internal failure is never negative-language evidence)"
			),
		},
	}
}

/// Whether the deployed production executor accepts the terminal-name stream.
///
/// Per-stream convenience wrapper for spot checks: it prepares the production
/// artifact for this one stream. The exhaustive corpus driver
/// ([`assert_corpus_agreement`]) prepares the engine once instead.
pub fn production_accepts(g: &BasicGrammar, stream: &[&str]) -> bool {
	production_executes(&production_artifact(g), stream)
}

/// Runs the optimized direct ELR(1) reference engine over one stream and
/// reports its accept/reject verdict.
///
/// This is the differential *reference* target (`recognize_elr1_reference`), not
/// the production executor: it runs the legacy direct engine over the pilot and
/// the machine net. It is reachable only because this module is test-gated and
/// the reference driver itself is test/feature-gated. The corpus driver passes
/// the very pilot the production artifact was compiled from, so one canonical
/// construction feeds both recognition algorithms without regenerating a plan.
/// Verdict classification follows [`production_executes`]: only
/// `UnexpectedToken`/`EarlyEof` are genuine rejections; every other error kind
/// is an internal failure that panics rather than counting as negative evidence.
fn direct_executes(pilot: &ConflictFreeElr1Pilot, g: &BasicGrammar, stream: &[&str]) -> bool {
	let tokens: Vec<TerminalSymbol> = stream.iter().map(|n| TerminalSymbol::terminal(*n)).collect();
	let mut src = VecTokenSource::new(tokens);
	match crate::pilot::elr1::driver::recognize_elr1_reference(pilot, g, &mut src, None) {
		Ok(()) => true,
		Err(err) => match err.kind {
			crate::pilot::types::ParseErrorKind::UnexpectedToken
			| crate::pilot::types::ParseErrorKind::EarlyEof => false,
			kind => panic!(
				"direct ELR reference internal failure on {stream:?}: {kind:?} \
				(an internal failure is never negative-language evidence)"
			),
		},
	}
}

/// Whether the optimized direct ELR(1) reference engine accepts the stream.
///
/// Per-stream convenience wrapper for spot checks, mirroring
/// [`production_accepts`]. Like the production executor it is observed only
/// through its accept/reject verdict; agreement of the two verdicts is
/// language evidence, not provenance/trace equality.
pub fn direct_reference_accepts(g: &BasicGrammar, stream: &[&str]) -> bool {
	let Elr1Build::Ready(pilot) = production_build(g) else {
		panic!("production must be Ready to run the direct reference");
	};
	direct_executes(&pilot, g, stream)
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
	let map_result = super::pushdown::recognizes(&o.lr, &ids);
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
/// Every grammar-dependent engine is prepared once, outside the corpus loop:
/// one canonical ELR(1) pilot, one reusable compiled production artifact
/// projected from that same pilot, the LR(1) oracle and the bounded exhaustive
/// language. Each stream then constructs only its input-specific token sources
/// and execution state. The direct reference borrows the artifact's own pilot
/// through [`CompiledElr1Artifact::pilot`], so no recognition algorithm
/// regenerates its plan per input while the algorithms themselves stay
/// structurally independent — sharing preparation is not sharing execution.
///
/// This is a language-level correspondence across structurally distinct
/// engines, not a claim that their internal observations coincide (see the
/// module docs). An internal execution failure in either ELR engine panics here
/// instead of being counted as a rejection (see [`production_executes`]).
pub fn assert_corpus_agreement(g: &BasicGrammar, alphabet: &[&str], max_len: usize) {
	let artifact = production_artifact(g);
	let oracle = oracle_build(g);
	assert!(oracle_ready(&oracle), "reference LR(1) must be conflict-free too");
	let language = exhaustive_language(g, max_len);
	for stream in all_strings(alphabet, max_len) {
		let names: Vec<&str> = stream.iter().map(String::as_str).collect();
		let prod = production_executes(&artifact, &names);
		let direct = direct_executes(artifact.pilot(), g, &names);
		let ore = oracle_accepts(&oracle, &names);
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
		let source = crate::syntax::grammar::parse_and_resolve(GRAMMAR).expect("JSON grammar resolves");
		let lowered = crate::syntax::grammar::lower(&source).expect("JSON grammar lowers");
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

	// Closed-boundary checkpointing is the executor's internal restart mechanism. It is
	// verified here, in the generator-side harness, because this is where a *real*
	// compiled artifact exists: a fixture plan can show the loop's bookkeeping, only a
	// production plan can show that a captured frame stack is a complete continuation
	// configuration for a grammar that was built by the pilot and projected to the wire
	// format. The comparison target is always the fresh full parse of the same tokens —
	// the executor itself, unassisted — never the oracle, so this stays a differential
	// about the resume route and not a second opinion about the language.

	/// Collects the executor's mechanism events so a resumed run can be compared with a
	/// fresh one as a sequence and not only as a verdict.
	#[derive(Default)]
	struct RuntimeEvents(Vec<crate::recognizer::RuntimeEvent>);

	impl crate::recognizer::RuntimeObserver for RuntimeEvents {
		fn on_event(&mut self, event: crate::recognizer::RuntimeEvent) { self.0.push(event); }
	}

	/// Every closed boundary a capture run leaves behind is an exact restart
	/// configuration: resuming from it, with the token source positioned at the
	/// boundary's own committed-prefix count, reproduces the fresh full parse's verdict
	/// and the tail of its event sequence — and, at the seed boundary, its entire event
	/// sequence. This is the executable form of the boundary invariant: a boundary is
	/// taken after the post-shift push and before the next acquisition, so the recorded
	/// frames plus the token index are the whole configuration needed to continue, with
	/// no lookahead slot and no cycle-guard state to restore.
	#[test]
	fn every_closed_boundary_of_a_compiled_run_resumes_to_the_fresh_parse() {
		use crate::recognizer::{
			CheckpointCapture, ResumeRun, materialized_checkpoints, resume_from_checkpoint,
			run_checkpoints,
		};

		let grammar = running_shape();
		let artifact = production_artifact(&grammar);
		let plan = artifact.runtime_plan();

		for stream in [vec!["a", "a"], vec!["(", "a", ")", "a"], vec!["(", "(", "a", ")", ")", "a"]] {
			let mut fresh = RuntimeEvents::default();
			let fresh_verdict = crate::recognizer::parse_runtime_plan(
				&artifact,
				&mut NameTokenSource { names: &stream, idx: 0 },
				Some(&mut fresh),
			);
			assert!(
				fresh_verdict.is_ok(),
				"the fixture stream {stream:?} must be accepted: {fresh_verdict:?}"
			);

			let mut capture =
				CheckpointCapture::new(plan, 1, 64).expect("a compiled plan carries a payload identity");
			let materialized_before = materialized_checkpoints();
			let mut source = NameTokenSource { names: &stream, idx: 0 };
			run_checkpoints(plan, &mut source, &mut capture, usize::MAX)
				.expect("the capture run accepts the stream the fresh run accepted");
			assert_eq!(source.idx, stream.len(), "capturing changes nothing about acquisition");

			let checkpoints = capture.checkpoints();
			let indexes: Vec<usize> = checkpoints.iter().map(|c| c.committed_tokens()).collect();
			assert_eq!(
				indexes,
				(0..=stream.len()).collect::<Vec<_>>(),
				"the seed plus one boundary per committed prefix"
			);
			assert_eq!(
				materialized_checkpoints() - materialized_before,
				checkpoints.len(),
				"a reported boundary is exactly one materialized frame stack, no more"
			);
			assert!(
				checkpoints.iter().all(|c| {
					let (frames, digests) = c.configuration_shape();
					frames == digests && frames >= 1
				}),
				"a boundary carries one stack digest per frame"
			);

			for checkpoint in checkpoints {
				let at = checkpoint.committed_tokens();
				let mut resumed = RuntimeEvents::default();
				let verdict = resume_from_checkpoint(
					plan,
					checkpoint,
					&mut NameTokenSource { names: &stream, idx: at },
					Some(&mut resumed),
				);
				assert_eq!(verdict, ResumeRun::Accepted, "resume at committed prefix {at} of {stream:?}");
				assert!(
					fresh.0.ends_with(&resumed.0),
					"the resumed events are the fresh run's suffix from token {at} of {stream:?}: {:?} vs {:?}",
					resumed.0,
					fresh.0
				);
				if at == 0 {
					assert_eq!(resumed.0, fresh.0, "a seed resume reproduces the whole event sequence");
				} else {
					assert!(
						resumed.0.len() < fresh.0.len(),
						"a resume past the seed observes strictly less than the fresh run: {at} of {stream:?}"
					);
				}
			}
		}
	}

	/// Two refusals that are not syntax verdicts, on a production plan. A work-budget
	/// refusal is a resource fact about one run: the very same plan and stream the
	/// budgeted capture run refused is accepted by the ordinary route, and the boundary
	/// captured before the refusal still resumes. A checkpoint whose plan identity
	/// differs is refused before a token is looked at, so a boundary can never be
	/// replayed into a different grammar — the refusal is typed, and it consumes nothing.
	#[test]
	fn a_budget_refusal_and_a_foreign_plan_refuse_without_touching_the_verdict() {
		use crate::recognizer::{
			CheckpointCapture, CheckpointRefusal, CheckpointRunError, ResumeRun, resume_from_checkpoint,
			run_checkpoints,
		};

		let grammar = running_shape();
		let artifact = production_artifact(&grammar);
		let plan = artifact.runtime_plan();
		let stream = vec!["(", "(", "a", ")", ")", "a"];
		assert!(
			production_accepts(&grammar, &stream),
			"the stream is in the language before any budget enters"
		);

		let mut capture =
			CheckpointCapture::new(plan, 1, 64).expect("a compiled plan carries a payload identity");
		let mut source = NameTokenSource { names: &stream, idx: 0 };
		let refused = run_checkpoints(plan, &mut source, &mut capture, 1);
		assert!(
			matches!(refused, Err(CheckpointRunError::ResourceExhausted)),
			"a two-step budget of one must refuse: {refused:?}"
		);
		assert!(source.idx < stream.len(), "a refusal stops short of the end of input");
		let checkpoints = capture.checkpoints();
		assert!(!checkpoints.is_empty(), "the boundaries captured before the refusal are kept");
		let mut resumed = RuntimeEvents::default();
		assert_eq!(
			resume_from_checkpoint(
				plan,
				&checkpoints[0],
				&mut NameTokenSource { names: &stream, idx: checkpoints[0].committed_tokens() },
				Some(&mut resumed)
			),
			ResumeRun::Accepted,
			"a refusal mid-run leaves the earlier boundary exact"
		);
		assert!(
			production_accepts(&grammar, &stream),
			"the budget refusal says nothing about the language"
		);

		// A different grammar — `S = "a" "b"`, a different plan of a different shape —
		// cannot execute this boundary, and says so without consulting the source.
		let foreign = production_artifact(&simple_ab());
		let mut source = NameTokenSource { names: &stream, idx: 0 };
		let verdict =
			resume_from_checkpoint(foreign.runtime_plan(), &checkpoints[0], &mut source, None);
		assert_eq!(source.idx, 0, "a refusal consumes no token");
		let ResumeRun::Refused(refusal) = verdict else {
			panic!("a checkpoint of another plan must be refused, not executed: {verdict:?}");
		};
		let CheckpointRefusal::PlanMismatch { checkpoint, plan: foreign_plan } = refusal else {
			panic!("the refusal is a plan identity fact, not a boundary defect: {refusal:?}");
		};
		assert_ne!(checkpoint, foreign_plan, "the two plans report different payload identities");
	}
}
