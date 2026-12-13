//! Canonical-executor discriminators transferred from the retired direct ELR(1)
//! engine's white-box unit tests, re-expressed as end-to-end regressions of the one
//! canonical production executor (`crate::runtime::driver`), driven through its public
//! plan-local API: compile a validated artifact, decode it with `ValidatedPlan`, run
//! `parse_runtime_plan` and observe `RuntimeEvent`s.
//!
//! The retired direct driver had pinned the exact ELR(1) stack-candidate mechanisms as
//! unit tests over its private helpers (`shift` preserving exact `rho`,
//! `eligible_reduction_origins`, `restore_reduction_origins`, `initial_candidates`,
//! the productive-left-recursion fixed point). Those mechanisms — per-origin `rho`
//! ⊆ grouped pilot `pi`, the handle origin `elemid`, restoring only the eligible caller
//! with the exact arity, the reduction event naming the exact final node — are here
//! pinned against the executor's observable output instead, so the executor's own
//! regressions no longer live inside the retired engine.
//!
//! No expected value is computed by a production helper. Every compiled plan is built
//! from an authored grammar with the public generator facade, and every expected trace
//! below is derived from that grammar's derivation semantics — a reduction's `arity` is
//! the number of machine-net stack frames its handle occupies (`stack_top - origin`, not
//! the authored RHS length), and each `final_node` is the plan-local node that is the
//! net's final position for that production. They were checked once against the executor
//! through the same public API (an external harness that calls no crate-internal helper)
//! and are pinned here so any change to restoration, exact arity, per-origin eligibility
//! or the final-node event breaks a witness rather than passing silently.
//!
//! Gated on the `generator` feature only to *obtain* valid compiled ELR(1) plans; the
//! plan is then executed by the generator-free `runtime` executor. The generator-free
//! executor regressions that need no compiled plan (the crafted nullable-cycle guard)
//! live in `nullable_cycle_guard.rs` and run in the minimal build as well.

use pyglot::parser::ParserPlan;
use pyglot::runtime::{
	NoTokenCause, ParseErrorKind, RuntimeEvent, RuntimeObserver, RuntimeTokenSource, ValidatedPlan,
	parse_runtime_plan,
};

/// The running example from the ELR(1) literature, authored through the public facade:
/// `E = T*` with `T = A | L E R`. It is the canonical shape that is *not* ELR(0) but is
/// canonical ELR(1) — the `E = T*` repetition node and the recursive `T` share grouped
/// states whose per-origin `rho` differs — and its repetition handles give the
/// variable-length exact arity this suite pins.
const RUNNING_EXAMPLE: &str = "axiom E; terminal A; terminal L; terminal R; E = T*; T = A | L E R;";

/// Productive left recursion: `E = T | E PLUS T` with `T = N`. The left-recursive
/// reduction re-enters through the current stack origin rather than recursing closure
/// forever, so a long chain must reach a finite fixed point and accept.
const LEFT_RECURSION: &str = "axiom E; terminal N; terminal PLUS; E = T | E PLUS T; T = N;";

/// Compiles an authored grammar to a validated runtime artifact through the public
/// generator facade, then decodes it with the generator-free execution module. A build
/// error here means the fixture grammar is not canonical ELR(1) — a fixture bug, never
/// an executor verdict.
fn compiled(grammar: &str) -> ValidatedPlan {
	let artifact = ParserPlan::build(grammar)
		.expect("fixture grammar must build")
		.runtime_artifact_bytes()
		.expect("fixture grammar must encode a runtime artifact");
	ValidatedPlan::from_bytes(&artifact).expect("fixture artifact must decode and validate")
}

struct Source<'a> {
	tokens: &'a [&'a str],
	index: usize,
}

impl RuntimeTokenSource for Source<'_> {
	fn peek(&mut self) -> Option<&str> { self.tokens.get(self.index).copied() }
	fn bump(&mut self) { self.index += 1; }
	fn no_token_cause(&self) -> NoTokenCause { NoTokenCause::EndOfInput }
}

/// Records the ordered reduction events plus the terminal outcome, so a single assertion
/// fixes the production sequence (final node + arity) and the accept/reject decision.
#[derive(Default)]
struct Trace {
	productions: Vec<(u32, usize)>,
	accepted: bool,
	failed: Option<ParseErrorKind>,
}

impl RuntimeObserver for Trace {
	fn on_event(&mut self, event: RuntimeEvent) {
		match event {
			RuntimeEvent::ProductionReduced { final_node, arity } => {
				self.productions.push((final_node, arity));
			}
			RuntimeEvent::Accepted => self.accepted = true,
			RuntimeEvent::Failed { kind } => self.failed = Some(kind),
			// The token-read events are not pinned: the scanner boundary is a different
			// contract from the reduction/restoration invariants these witnesses guard.
			RuntimeEvent::TerminalRead { .. } => {}
		}
	}
}

fn run(grammar: &str, tokens: &[&str]) -> (Result<(), ParseErrorKind>, Trace) {
	let plan = compiled(grammar);
	let mut trace = Trace::default();
	let mut source = Source { tokens, index: 0 };
	let result = parse_runtime_plan(&plan, &mut source, Some(&mut trace))
		.map_err(|error| error.kind)
		.map(|()| ());
	if let Some(kind) = &trace.failed {
		assert!(result.is_err(), "an emitted Failed event must accompany a rejected parse");
		assert_eq!(result.as_ref().unwrap_err(), kind, "observed failure must match the reported kind");
	}
	(result, trace)
}

/// Pins the exact reduction sequence and final-node identity for the nested `E = T*`,
/// `T = A | L E R` on three representative inputs. Every `arity` is the machine-net
/// handle length: `T → A` and the base `E → T` collapse are arity 1, the parenthesised
/// `T → L E R` handle spans three frames (arity 3), and the `final_node` names the exact
/// plan-local net node for each production. If the executor lost per-origin restoration
/// or reported a BNF-length arity instead of the stack-frame arity, these traces move.
#[test]
fn running_example_pins_exact_reduction_arities_and_final_nodes() {
	let (result, trace) = run(RUNNING_EXAMPLE, &["A"]);
	assert!(result.is_ok(), "`A` is a sentence of E = T*");
	assert_eq!(
		trace.productions,
		// T → A (final node 3, arity 1), then the axiom E → T (final node 1, arity 1).
		vec![(3, 1), (1, 1)],
		"single-repetition reduction chain"
	);

	let (result, trace) = run(RUNNING_EXAMPLE, &["L", "A", "R"]);
	assert!(result.is_ok(), "`( A )` is a sentence of E = T*");
	assert_eq!(
		trace.productions,
		// T → A (3,1); inner E → T (1,1); T → L E R (6,3) spanning the three frames
		// L, E, R; outer E → T (1,1).
		vec![(3, 1), (1, 1), (6, 3), (1, 1)],
		"parenthesised handle arity is three, naming the T → L E R final node"
	);
}

/// The exact-arity discriminator: the `E → T*` reduction reports the *number of `T`
/// frames on the handle*, not the authored RHS length (which is a single `T`-repetition
/// symbol either way). One repetition reduces with arity 1; two repetitions reduce the
/// very same final node with arity 2. A representation that collapsed the repetition
/// frames, or that reported a static production length, would report the same arity for
/// both and this witness would fail.
#[test]
fn repetition_handle_arity_counts_stack_frames_not_production_length() {
	let (_, one) = run(RUNNING_EXAMPLE, &["A"]);
	let (_, two) = run(RUNNING_EXAMPLE, &["A", "A"]);

	let one_axiom = one.productions.last().expect("axiom reduction");
	let two_axiom = two.productions.last().expect("axiom reduction");
	assert_eq!(*one_axiom, (1, 1), "one `T` on the E → T* handle gives arity 1");
	assert_eq!(*two_axiom, (1, 2), "two `T` frames on the same final node give arity 2");
	assert_eq!(
		one_axiom.0, two_axiom.0,
		"both reductions share the exact final node — only the restored arity differs"
	);
}

/// Two distinct physical origins reach the *same* final node `1` (the `E → T`/`E → T*`
/// axiom final) at different stack depths and must stay disjoint through the enclosing
/// shift. On `L A R A` the inner `E → T` restores with arity 1 while the outer
/// `E → T*`, spanning two `T` frames, restores the same final node with arity 2. A
/// collapse of same-node origins would emit a single ambiguous reduction (or reject),
/// never this pair — this is the executor's regression of the old
/// `figure7_distinct_stack_origins_are_disjointly_eligible` /
/// `same_machine_state_at_different_handle_depths` witnesses, reproduced end to end.
#[test]
fn same_node_reduced_from_distinct_origins_is_not_collapsed() {
	let (result, trace) = run(RUNNING_EXAMPLE, &["L", "A", "R", "A"]);
	assert!(result.is_ok(), "`( A ) A` is a sentence of E = T*");

	let final_node = 1;
	let arities: Vec<usize> = trace
		.productions
		.iter()
		.filter(|(node, _)| *node == final_node)
		.map(|(_, arity)| *arity)
		.collect();
	assert_eq!(arities, vec![1, 2], "final node {final_node} reduced twice from distinct origins");
	assert_eq!(trace.productions.len(), 5, "four nested reductions before acceptance");
	assert!(trace.accepted, "the parse accepts: disjoint origins never forced an ambiguity");
}

/// An initial (nullable) reduction of the axiom emits arity 0 — the handle is empty and
/// restores the caller at the seed frame — and acceptance follows. This pins the
/// non-spurious side of the exact-configuration cycle guard: a lone nullable reduction is
/// legitimate and must not be mistaken for the repeated identical configuration that the
/// guard rejects. (The crafted self-recursion that *does* trip `NullableReductionCycle`
/// is owned by `tests/nullable_cycle_guard.rs`.)
#[test]
fn initial_nullable_reduction_emits_zero_arity_and_accepts() {
	let (result, trace) = run(RUNNING_EXAMPLE, &[]);
	assert!(result.is_ok(), "the empty string is a sentence of E = T*");
	assert_eq!(
		trace.productions,
		vec![(0, 0)],
		"initial nullable axiom reduction: final node 0, arity 0"
	);
	assert!(trace.accepted);
}

/// The three failure classes the executor must keep distinct, on one compiled plan: a
/// premature end-of-input is `EarlyEof` (never a false acceptance, never a token error);
/// an out-of-vocabulary terminal is `UnexpectedToken`; and a known terminal in a position
/// that only admits others is `UnexpectedToken`. The decision requires the executor to
/// never conflate EOF with an ordinary token failure — collapsing them was one of the
/// retirement risks — so this witness asserts they remain separate `ParseErrorKind`s.
#[test]
fn eof_and_token_failures_remain_distinct_classes() {
	let (premature_eof, _) = run(RUNNING_EXAMPLE, &["L", "A"]);
	assert_eq!(premature_eof, Err(ParseErrorKind::EarlyEof), "`( A` runs out of input");

	let (unknown, _) = run(RUNNING_EXAMPLE, &["Z"]);
	assert_eq!(
		unknown,
		Err(ParseErrorKind::UnexpectedToken),
		"an out-of-vocabulary atom is a token error"
	);

	let (known_wrong_place, _) = run(RUNNING_EXAMPLE, &["R"]);
	assert_eq!(
		known_wrong_place,
		Err(ParseErrorKind::UnexpectedToken),
		"a known terminal in an inadmissible position is also a token error"
	);

	assert_ne!(
		ParseErrorKind::EarlyEof,
		ParseErrorKind::UnexpectedToken,
		"EOF failure must stay a distinct class from a token failure"
	);
}

/// Productive left recursion must reach a finite fixed point: the left-recursive
/// reduction reuses the current stack origin instead of re-entering closure forever, so
/// `N (+ N)*` accepts with the left-recursive handle at arity 3 (`E PLUS T`), growing one
/// left-recursion step per `+ N`. An endless recursion would hang or hit the cycle guard
/// instead of accepting. This is the executor-side regression of the old
/// `productive_left_recursive_closure_reaches_a_finite_fixed_point` /
/// `productive_left_recursion_reuses_the_current_stack_origin` witnesses.
#[test]
fn productive_left_recursion_reaches_a_finite_fixed_point() {
	let (result, chain2) = run(LEFT_RECURSION, &["N", "PLUS", "N"]);
	assert!(result.is_ok(), "`N + N` is a sentence of E");
	// T → N (6,1); E → T (1,1); T → N (6,1); E → E PLUS T (4,3) spanning E, PLUS, T.
	assert_eq!(chain2.productions, vec![(6, 1), (1, 1), (6, 1), (4, 3)]);

	let (result, chain3) = run(LEFT_RECURSION, &["N", "PLUS", "N", "PLUS", "N"]);
	assert!(result.is_ok(), "`N + N + N` is a sentence of E");
	let left_recursive = chain3.productions.iter().filter(|(node, _)| *node == 4).count();
	assert_eq!(left_recursive, 2, "each `+ N` adds one left-recursive reduction, no more");
	assert!(chain3.accepted, "a productive left-recursive chain terminates and accepts");

	let (bad, _) = run(LEFT_RECURSION, &["N", "N"]);
	assert_eq!(bad, Err(ParseErrorKind::UnexpectedToken), "`N N` is not a sentence of E");
}
