//! Consumability probes over the deployed executor — no second parser.
//!
//! A probe answers one question about one boundary: from the control
//! configuration the same executor actually reached after consuming
//! `consumed_prefix`, will it consume `candidate` — possibly after finitely many
//! lookahead-conditional reductions — or will it reject `candidate` without
//! consuming it? The answer comes from replaying the deployed executor itself
//! over `consumed_prefix` plus the candidate through a borrowed name-replay
//! source; the executor halts at the candidate's commit instead of inventing a
//! continuation after it. This module adds no parsing logic: it is the
//! token-replay reference oracle for the exact next-atom fact the diagnostic
//! sidecar attaches evidence to.
//!
//! # Which observation a probe answers
//!
//! The runtime distinguishes five observations that are easily conflated. A
//! probe result is a claim about exactly one of them:
//!
//! 1. the static action row admits atom `a` at state `s` — what
//!    [`ParseError::expected_atoms`](crate::ParseError::expected_atoms) and
//!    [`FailureContext::static_row`](crate::FailureContext::static_row) report;
//! 2. the actual configuration permits the next control action on `a` — for
//!    example a reduction with an eligible candidate, not merely a row cell;
//! 3. from the pre-acquisition configuration, the same executor consumes `a`
//!    after finitely many reductions, or accepts at genuine end-of-input —
//!    **this probe**;
//! 4. some fully accepted continuation starting with `a` exists — strictly
//!    stronger than (3): a consumed candidate can still be rejected at
//!    end-of-input, and the probe stops at consumption instead of deciding this;
//! 5. the active scanner can supply `a` under its declared input/context
//!    semantics — a scanner-side fact a name-replay oracle cannot reach.
//!
//! Observation (3) does not imply (4) without an additional acceptance run to
//! genuine end-of-input. The end-of-input candidate is the exception: there
//! `Consumable` is exactly acceptance of `consumed_prefix` plus end-of-input,
//! which is (4) for the empty continuation. A `NotConsumable` result refutes
//! (4) for the probed atom: the recognition authority rejected it at the probed
//! boundary, so no accepted continuation starting with it exists under this
//! plan.
//!
//! # Replay validity
//!
//! Replay reconstructs the original control configuration exactly when the
//! original parse consumed precisely `consumed_prefix` and then faced
//! `candidate` under the same plan, and the token source supplied the same
//! spellings. A prefix the executor rejects before the candidate is reported as
//! [`ProbeUnknown::PrefixRejected`] instead of being silently folded into a
//! consumability answer: the probed boundary was never reached.
//!
//! # Limits
//!
//! - The replay is name-based: it answers what the executor does with a supplied
//!   spelling, never whether a scanner can produce it (observation (5)).
//! - A replay carries a deterministic work budget: one unit per recognition
//!   step plus one unit per closure activation, charged to a single shared
//!   pool. Exhausting it is a typed refusal ([`ProbeUnknown::BudgetExhausted`])
//!   — a resource fact about the replay, never evidence that the candidate is
//!   consumable or not. The budget is a resource policy with wide headroom over
//!   the replayed corpus, not a consumability judgment. The executor's
//!   no-progress guard stays a separate mechanism, reporting a repeated
//!   non-consuming configuration as [`ProbeUnknown::ProgressRefused`] rather
//!   than looping. A reusable post-shift checkpoint is a separate design; this
//!   oracle decides consumability exactly for the replayed prefix and is the
//!   reference such a checkpoint is checked against.
//! - Speculative replay never touches a committed observer: the probe runs
//!   without an observer, so no semantic action fires on a probe path.
//! - Probe results carry no spans. Consumers that need span-level failure
//!   detail run [`parse_with_failure_context`](crate::parse_with_failure_context)
//!   directly; the probe trades that detail for the exact consumability fact.

use std::fmt;

use crate::driver::{ReplayControl, ReplayRun};
use crate::{
	ExecutionPlan, ExecutionPlanInput, ParseErrorKind, PlanValidationError, RuntimeLookahead,
	RuntimeTokenSource,
};

/// What the probe established about the candidate atom at the probed boundary.
///
/// The candidate vocabulary is the plan's own atom vocabulary
/// ([`RuntimeLookahead`]): an authored terminal spelling, or the dedicated
/// end-of-input control atom. End-of-input is never an authored terminal
/// spelling that happens to read `EOF`; a replay supplies a terminal named
/// `EOF` as that terminal, exactly as the original parse would.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
	/// The executor consumed the candidate from the probed configuration,
	/// possibly after finitely many lookahead-conditional reductions. For the
	/// end-of-input candidate this is acceptance of `consumed_prefix` plus
	/// end-of-input.
	///
	/// For a terminal candidate this is not a claim that some fully accepted
	/// continuation starting with the candidate exists: the replay stops at
	/// consumption, and the remainder can still be rejected.
	Consumable,
	/// The executor faced the candidate at the probed boundary and reached an
	/// ordinary action failure (unexpected token or early end-of-input) without
	/// consuming it. No fully accepted continuation starting with the candidate
	/// exists under this plan.
	NotConsumable,
	/// Consumability was not established by this replay, for a specific
	/// non-ordinary reason carried by the payload. Callers must not read this
	/// as either consumable or rejected.
	Unknown(ProbeUnknown),
}

/// The non-ordinary reasons a probe replay cannot answer consumability.
///
/// Each variant separates a distinct failure of the probe's own premises or of
/// the executor's ordinary action path, so a caller can tell "not established"
/// causes apart instead of merging them into one unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeUnknown {
	/// The replay rejected a prefix token before facing the candidate: the
	/// supplied prefix is not a consumed prefix of this plan under this
	/// executor, so the probed boundary was never reached.
	PrefixRejected,
	/// The executor's no-progress guard refused a repeated non-consuming
	/// configuration (a nullable-reduction cycle). This is a resource refusal,
	/// not an ordinary rejection: the candidate is neither established
	/// consumable nor established rejected.
	ProgressRefused,
	/// The replay exhausted its work budget before a consumption fact or a
	/// rejection: a resource refusal, not an ordinary rejection. The candidate
	/// is neither established consumable nor established rejected — the replay
	/// simply ran out of allowed work.
	BudgetExhausted,
	/// The replay stopped on a failure class that is not an ordinary action
	/// rejection: an ambiguous reduction, a conflict class surfaced at
	/// execution, an unsupported mapping, a lexical failure, or an internal
	/// executor defect. The carried kind names the class.
	NonOrdinaryFailure(ParseErrorKind),
}

/// Typed refusals that occur before, or instead of, a consumability answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeError {
	/// The plan failed structural validation before any replay work. An invalid
	/// plan is a typed refusal, never a consumability answer: no configuration
	/// was ever established.
	InvalidPlan(PlanValidationError),
}

impl fmt::Display for ProbeError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::InvalidPlan(error) => write!(f, "invalid runtime plan: {error}"),
		}
	}
}

impl std::error::Error for ProbeError {}

/// Default work budget for one consumability replay, in the replay's own charge
/// unit: one unit per recognition step (charged at the executor loop top) plus
/// one unit per closure activation (charged at the seed, shift and reduction
/// sites), all from a single shared pool.
///
/// The unit counts control actions, not elapsed work: one closure activation
/// walks the deployed plan's own closure recipe, so the cost behind one charged
/// unit grows with the plan. What the budget bounds is the number of those
/// actions a replay may take, never an absolute time.
///
/// The constant is sized against the corpus this probe is checked against — five
/// generated pilot grammars, every token sequence up to length three executed
/// and every atom of the plan's vocabulary probed at each failing boundary (265
/// inputs, 258 failing boundaries) — where a replay consumes a handful of units
/// and the refusal never fires. `core/tests/probe_consumability.rs` is the
/// executable owner of that claim: it folds a budget refusal into its
/// `unknown_outcomes` assertion, so a corpus replay that ever needed more than
/// this budget fails there rather than silently shrinking the corpus.
///
/// That corpus is a sizing input, not a guarantee about callers. The public
/// entry point accepts any plan and any consumed prefix and always runs this
/// default budget — there is no caller-selectable budget in the public API — so a
/// legitimate probe of a larger deployed plan, or behind a longer consumed
/// prefix, can exhaust it. Such a refusal is reported as
/// [`ProbeUnknown::BudgetExhausted`]: a resource fact about the replay, never
/// silently truncated into a consumability answer.
const DEFAULT_REPLAY_BUDGET: usize = 65_536;

/// Probes whether the deployed executor consumes `candidate` from the boundary
/// reached after consuming `consumed_prefix`.
///
/// The plan is validated before any replay work, so an invalid plan is a typed
/// [`ProbeError::InvalidPlan`] refusal rather than an executor-internal failure.
/// The replay carries a deterministic work budget; exhausting it is reported as
/// [`ProbeUnknown::BudgetExhausted`], a resource refusal that is never a
/// consumability fact. See the [module-level contract](crate::probe) for which
/// observation this answers, the replay-validity precondition and the limits.
pub fn probe_consumability<P: ExecutionPlan + ?Sized>(
	plan: &P,
	consumed_prefix: &[&str],
	candidate: RuntimeLookahead,
) -> Result<ProbeOutcome, ProbeError> {
	probe_consumability_with_budget(plan, consumed_prefix, candidate, DEFAULT_REPLAY_BUDGET)
}

/// Consumability probe with an explicit work budget — the internal seam the
/// deterministic budget tests pin. The public entry point always runs the
/// default budget; this seam exists so a test can force the typed refusal
/// without depending on fixture size, and it is deliberately not public API.
pub(crate) fn probe_consumability_with_budget<P: ExecutionPlan + ?Sized>(
	plan: &P,
	consumed_prefix: &[&str],
	candidate: RuntimeLookahead,
	budget: usize,
) -> Result<ProbeOutcome, ProbeError> {
	// Validate before replaying so an invalid plan is a typed refusal here, not
	// an Internal parse error masquerading as an answer. A validated plan carries
	// its validation forward and is not revalidated.
	let runtime_plan = match plan.execution_input() {
		ExecutionPlanInput::Validated(validated) => validated.as_plan(),
		ExecutionPlanInput::Unvalidated(raw) => {
			raw.validate().map_err(ProbeError::InvalidPlan)?;
			raw
		}
	};
	// The borrowed source supplies the prefix and then the candidate, at most
	// once; the replay halts at the candidate's commit, so no end-of-input is
	// fabricated after it. The end-of-input candidate has no commit to halt at:
	// its consumption fact is the replay running to acceptance.
	let candidate_spelling = match &candidate {
		RuntimeLookahead::Terminal(name) => Some(name.as_str()),
		RuntimeLookahead::EndOfInput => None,
	};
	let stop_after_bumps = candidate_spelling.map(|_| consumed_prefix.len() + 1);
	let mut source = ReplaySource::new(consumed_prefix, candidate_spelling);
	let mut control = ReplayControl::new(stop_after_bumps, budget);
	let result = crate::driver::run_replay(runtime_plan, &mut source, &mut control);
	Ok(classify(consumed_prefix.len(), &source, result))
}

/// Classifies one replay result against the source's own facts.
///
/// The classification order matters: the executor's own halt at the candidate's
/// commit is the consumption fact (observed at the commit, not inferred from a
/// later outcome); an acceptance is the end-of-input candidate's consumption
/// fact; then prefix integrity (a rejected prefix invalidates the probed
/// boundary); then the failure class at the candidate itself. A budget refusal
/// outranks all of them: it says the replay ran out of allowed work, whatever
/// the source had supplied by then.
fn classify(prefix_len: usize, source: &ReplaySource, result: ReplayRun) -> ProbeOutcome {
	match result {
		// The executor consumed the candidate and halted at the commit: the
		// consumption fact, observed at the commit itself.
		ReplayRun::PausedConsumed => ProbeOutcome::Consumable,
		ReplayRun::Accepted => {
			// Acceptance of the full replay is reachable only for the
			// end-of-input candidate: a terminal candidate halts the replay at
			// its commit, so an acceptance with a terminal candidate would mean
			// the executor accepted without consuming the final replayed token —
			// impossible, because an unconsumed final token means the executor
			// never faced end-of-input. The assert pins that reasoning instead
			// of relying on it silently.
			debug_assert!(
				source.candidate.is_none(),
				"acceptance without consuming the final replayed token"
			);
			ProbeOutcome::Consumable
		}
		// The replay ran out of allowed work: a resource refusal, never a
		// consumability fact.
		ReplayRun::Refused => ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted),
		ReplayRun::Rejected(error) => {
			// Fewer commits than prefix tokens means the replay rejected a prefix
			// token before facing the candidate: the probed boundary was never
			// reached, so no consumability fact was established.
			if source.cursor < prefix_len {
				return ProbeOutcome::Unknown(ProbeUnknown::PrefixRejected);
			}
			match error.kind {
				// Ordinary action failures at the candidate itself: the executor
				// faced the candidate and rejected it without consuming it.
				ParseErrorKind::UnexpectedToken | ParseErrorKind::EarlyEof => ProbeOutcome::NotConsumable,
				// The no-progress guard refused a repeated non-consuming
				// configuration: a resource refusal, not an ordinary rejection.
				ParseErrorKind::NullableReductionCycle => {
					ProbeOutcome::Unknown(ProbeUnknown::ProgressRefused)
				}
				// Ambiguity, conflict classes, unsupported mappings, lexical
				// failures and internal defects are not ordinary rejections;
				// consumability is not established.
				other => ProbeOutcome::Unknown(ProbeUnknown::NonOrdinaryFailure(other)),
			}
		}
	}
}

/// A borrowing token source replaying `prefix ++ candidate` by name.
///
/// The source is deliberately dumb: it supplies the replayed spellings and
/// nothing else. Spellings outside the plan's vocabulary stay representable —
/// the executor maps them to `UnknownTerminal` exactly as in the original parse
/// — and absence after the replayed tokens is genuine end-of-input, never a
/// lexical failure. It borrows the spellings instead of owning them: the replay
/// never outlives the probe call, and the executor halts at the candidate's
/// commit, so the source has nothing to record beyond its cursor.
struct ReplaySource<'a> {
	/// The prefix spellings the replay supplies before the candidate.
	prefix: &'a [&'a str],
	/// The candidate spelling, or `None` when the candidate is end-of-input
	/// (there is no token to supply or consume for it).
	candidate: Option<&'a str>,
	/// Index of the next entry to supply: below `prefix.len()` a prefix token,
	/// exactly `prefix.len()` the candidate, beyond it genuine end-of-input.
	cursor: usize,
}

impl<'a> ReplaySource<'a> {
	fn new(prefix: &'a [&'a str], candidate: Option<&'a str>) -> Self {
		Self { prefix, candidate, cursor: 0 }
	}
}

impl RuntimeTokenSource for ReplaySource<'_> {
	fn peek(&mut self) -> Option<&str> {
		if self.cursor < self.prefix.len() {
			self.prefix.get(self.cursor).copied()
		} else if self.cursor == self.prefix.len() {
			self.candidate
		} else {
			None
		}
	}

	fn bump(&mut self) { self.cursor += 1; }
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		RuntimeCandidate, RuntimeCandidateFlow, RuntimeClosureRecipe, RuntimeClosureStep,
		RuntimeDispatch, RuntimeEdge, RuntimeGrammar, RuntimeInitialSet, RuntimeNode, RuntimePlan,
		RuntimeReduction, RuntimeRule, RuntimeState, RuntimeSymbol, ValidatedPlan,
		parse_with_failure_context,
	};

	/// Minimal name-based source for differential checks against the executor's
	/// own capture path.
	struct Names(Vec<String>);
	impl RuntimeTokenSource for Names {
		fn peek(&mut self) -> Option<&str> { self.0.first().map(String::as_str) }
		fn bump(&mut self) { self.0.remove(0); }
	}

	/// Acceptance fixture: the axiom reduces at end-of-input with an empty seed
	/// rho, so the empty input is accepted and any spelling is an unknown
	/// terminal. Mirrors the `minimal()` fixture in the crate's test module but
	/// stays local so probe tests do not depend on sibling-test visibility.
	fn acceptance_plan() -> RuntimePlan {
		RuntimePlan {
			grammar: RuntimeGrammar {
				rules: vec![RuntimeRule { name: "S".into(), entry_node: 0 }],
				nodes: vec![RuntimeNode { rule: 0, reducible: true }],
				edges: vec![],
				axiom_rule: 0,
			},
			start_state: 0,
			states: vec![RuntimeState {
				id: 0,
				candidates: vec![RuntimeCandidate {
					node: 0,
					lookahead: vec![RuntimeLookahead::EndOfInput],
				}],
				base_nodes: vec![],
			}],
			transitions: vec![],
			dispatch: RuntimeDispatch {
				terminals: vec![],
				nonterminals: vec![],
				action_codes: vec![2],
				terminal_targets: vec![],
				nonterminal_targets: vec![],
				reductions: vec![RuntimeReduction {
					node: 0,
					initial: true,
					lhs_rule: 0,
					dispatch_id: None,
					flow_id: None,
				}],
			},
			initial_terminals: vec![RuntimeInitialSet { node: 0, terminals: vec![], nullable: true }],
			candidate_flows: vec![],
			closure_recipes: vec![],
		}
	}

	/// Discriminating fixture: state 0's action row admits `A` (shift), `B` and
	/// end-of-input (both reduce the axiom seed), but the seed candidate's
	/// dynamic rho holds only end-of-input. `B` is therefore row-admitted yet
	/// dynamically rejected before consumption — the exact gap between static
	/// row admission and a consumability probe. Mirrors the crate's
	/// `capture_plan(true)` fixture.
	fn discriminating_plan() -> RuntimePlan {
		let mut plan = acceptance_plan();
		plan.grammar.edges =
			vec![RuntimeEdge { from: 0, symbol: RuntimeSymbol::Terminal("A".into()), to: 0 }];
		plan.states[0].candidates[0].lookahead =
			vec![RuntimeLookahead::Terminal("A".into()), RuntimeLookahead::EndOfInput];
		plan.dispatch.terminals = vec!["A".into(), "B".into()];
		plan.dispatch.action_codes = vec![1, 2, 2];
		plan.dispatch.terminal_targets = vec![1, 0];
		plan.initial_terminals[0].terminals = vec!["A".into()];
		plan.candidate_flows = vec![RuntimeCandidateFlow {
			state: 0,
			symbol: RuntimeSymbol::Terminal("A".into()),
			source_node: 0,
			target_node: 0,
		}];
		plan.closure_recipes = vec![];
		plan
	}

	/// Resource-refusal fixture: a reduction goto cycle that re-enters the same
	/// non-consuming configuration, so the no-progress guard reports a
	/// nullable-reduction cycle instead of looping. No generated pilot carries
	/// this shape; it exists to pin that the probe separates a guard refusal
	/// from an ordinary rejection.
	///
	/// The cycle needs two states because the reduction's `initial` flag is
	/// fixed per column and validation ties it to the lhs rule's entry node: at
	/// depth 1 the first action on `X` must be an initial reduction of rule `G`'s
	/// entry item (origin equals the only stack index), while the repeating cycle
	/// at depth 2 must be a non-initial reduction of that item (arity one, origin
	/// below the current index). State 0's `X` column reduces the `G` entry item
	/// initially and its goto returns to state 1; state 1's `X` column reduces
	/// the same item non-initially and its goto — computed at the restored
	/// origin in state 0 — returns to the identical state-1 frame, which the
	/// guard then refuses on the next visit.
	fn progress_refusal_plan() -> RuntimePlan {
		RuntimePlan {
			grammar: RuntimeGrammar {
				// Two rules: the axiom `S` (entry node 0) and `G` (entry node 1).
				// Validation ties a reduction's `initial` flag to the lhs rule's
				// entry node, so the cycle's first (initial) reduction must name
				// `G`'s entry — the `X` item — as its lhs, while the repeating
				// (non-initial) reduction must name a non-entry node: the goto
				// flow targets node 2, and the cycle reduces node 2.
				rules: vec![
					RuntimeRule { name: "S".into(), entry_node: 0 },
					RuntimeRule { name: "G".into(), entry_node: 1 },
				],
				nodes: vec![
					RuntimeNode { rule: 0, reducible: true },
					RuntimeNode { rule: 1, reducible: true },
					RuntimeNode { rule: 1, reducible: true },
				],
				// The edges declare the fixture's grammar topology: `X` as a
				// grammar terminal (validation requires candidate lookaheads to
				// appear in both the grammar and the dispatch vocabulary) and the
				// nonterminal call the reduction's goto flow names (validation
				// requires every candidate flow to have a grammar topology source).
				// The executor never follows grammar edges; it follows the compiled
				// candidate-flow tables.
				edges: vec![
					RuntimeEdge { from: 1, symbol: RuntimeSymbol::Terminal("X".into()), to: 1 },
					RuntimeEdge { from: 1, symbol: RuntimeSymbol::Nonterminal(1), to: 2 },
				],
				axiom_rule: 0,
			},
			start_state: 0,
			states: vec![
				RuntimeState {
					id: 0,
					candidates: vec![
						RuntimeCandidate { node: 0, lookahead: vec![RuntimeLookahead::EndOfInput] },
						RuntimeCandidate {
							node: 1,
							lookahead: vec![RuntimeLookahead::Terminal("X".into()), RuntimeLookahead::EndOfInput],
						},
					],
					base_nodes: vec![],
				},
				RuntimeState {
					id: 1,
					candidates: vec![RuntimeCandidate {
						node: 2,
						lookahead: vec![RuntimeLookahead::Terminal("X".into()), RuntimeLookahead::EndOfInput],
					}],
					base_nodes: vec![],
				},
			],
			transitions: vec![],
			dispatch: RuntimeDispatch {
				terminals: vec!["X".into()],
				nonterminals: vec![0, 1],
				// State 0: `X` → initial reduction of the `G` entry item (id 1),
				// EOF → acceptance of the axiom seed (id 0). State 1: `X` → the
				// non-initial reduction that forms the cycle (id 2); its EOF
				// column is never faced on the replayed input and only has to
				// exist for the dense-table dimension. Reduction codes are
				// states.len() + 1 + id.
				action_codes: vec![4, 3, 5, 5],
				terminal_targets: vec![0, 0],
				// Every goto slot targets state 1 (stored one-based); only the
				// state-0, rule-`G` slot is consulted by the cycle.
				nonterminal_targets: vec![2, 2, 2, 2],
				reductions: vec![
					RuntimeReduction {
						node: 0,
						initial: true,
						lhs_rule: 0,
						dispatch_id: None,
						flow_id: None,
					},
					RuntimeReduction {
						node: 1,
						initial: true,
						lhs_rule: 1,
						dispatch_id: None,
						flow_id: None,
					},
					RuntimeReduction {
						node: 2,
						initial: false,
						lhs_rule: 1,
						dispatch_id: None,
						flow_id: None,
					},
				],
			},
			initial_terminals: vec![
				RuntimeInitialSet { node: 0, terminals: vec![], nullable: true },
				RuntimeInitialSet { node: 1, terminals: vec!["X".into()], nullable: false },
				RuntimeInitialSet { node: 2, terminals: vec!["X".into()], nullable: false },
			],
			candidate_flows: vec![RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Nonterminal(1),
				source_node: 1,
				target_node: 2,
			}],
			closure_recipes: vec![RuntimeClosureRecipe {
				state: 0,
				source_node: 0,
				steps: vec![RuntimeClosureStep {
					callee_entry: 1,
					nullable: false,
					initial_terminals: vec!["X".into()],
				}],
			}],
		}
	}

	#[test]
	fn acceptance_and_rejection_at_the_empty_boundary() {
		let plan = acceptance_plan();
		// The empty input is accepted, so the end-of-input candidate is
		// consumable: acceptance is the end-of-input consumption fact.
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::EndOfInput).unwrap(),
			ProbeOutcome::Consumable
		);
		// Any spelling is outside the empty vocabulary: an unknown terminal, an
		// ordinary unexpected-token rejection, never end-of-input.
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::Terminal("anything".into())).unwrap(),
			ProbeOutcome::NotConsumable
		);
	}

	#[test]
	fn a_rejected_prefix_is_reported_instead_of_a_boundary_answer() {
		let plan = acceptance_plan();
		// The prefix token is unknown to the plan, so the executor rejects it
		// before facing the candidate: the probed boundary was never reached.
		assert_eq!(
			probe_consumability(&plan, &["anything"], RuntimeLookahead::EndOfInput).unwrap(),
			ProbeOutcome::Unknown(ProbeUnknown::PrefixRejected)
		);
	}

	#[test]
	fn row_admitted_but_dynamically_rejected_is_not_consumable() {
		let plan = discriminating_plan();
		// `A` is row-admitted through a shift column: a shift consumes without
		// an eligibility check, so it is consumable.
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::Terminal("A".into())).unwrap(),
			ProbeOutcome::Consumable
		);
		// `B` is row-admitted through a reduce column, but the live candidate's
		// dynamic rho does not contain `B`, so no candidate is eligible and the
		// executor rejects `B` before consuming it. Row admission alone does not
		// establish consumability — the gap this probe exists to decide.
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::Terminal("B".into())).unwrap(),
			ProbeOutcome::NotConsumable
		);
		// End-of-input is row-admitted and the seed rho contains it: the axiom
		// seed reduces and the empty input is accepted.
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::EndOfInput).unwrap(),
			ProbeOutcome::Consumable
		);
		// The static row at the failing boundary lists `B` even though the probe
		// refuses it: the two surfaces answer different observations, and the
		// executor's own error keeps `B` in its expected set.
		let context = parse_with_failure_context(&plan, &mut Names(vec!["B".to_string()]), None)
			.failure
			.expect("B fails with a captured context");
		let row = context.static_row(&plan);
		assert!(row.contains(&RuntimeLookahead::Terminal("B".into())));
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::Terminal("B".into())).unwrap(),
			ProbeOutcome::NotConsumable
		);
	}

	#[test]
	fn a_progress_guard_refusal_is_not_an_ordinary_rejection() {
		let plan = progress_refusal_plan();
		// The fixture accepts the empty input (the seed reduces at end-of-input)
		// but `X` drives the goto cycle until the no-progress guard refuses.
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::EndOfInput).unwrap(),
			ProbeOutcome::Consumable
		);
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::Terminal("X".into())).unwrap(),
			ProbeOutcome::Unknown(ProbeUnknown::ProgressRefused)
		);
	}

	#[test]
	fn an_invalid_plan_is_a_typed_refusal_before_any_replay() {
		let mut plan = acceptance_plan();
		plan.grammar.rules[0].entry_node = 99;
		let error =
			probe_consumability(&plan, &[], RuntimeLookahead::EndOfInput).expect_err("invalid plan");
		assert!(matches!(error, ProbeError::InvalidPlan(_)), "got {error:?}");
	}

	#[test]
	fn a_validated_plan_is_probed_without_revalidation() {
		let plan = ValidatedPlan::new(acceptance_plan()).unwrap();
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::EndOfInput).unwrap(),
			ProbeOutcome::Consumable
		);
	}

	/// A grammar that authors a terminal *spelled* `EOF`: the probe must keep the
	/// two coordinates distinct exactly as the executor's typed expectation does —
	/// the named token is consumed by a shift, genuine end-of-input at the start
	/// is an ordinary rejection, and accepting the input requires the named token
	/// before end-of-input.
	#[test]
	fn a_terminal_named_eof_is_distinct_from_genuine_end_of_input() {
		let plan = RuntimePlan {
			grammar: RuntimeGrammar {
				rules: vec![RuntimeRule { name: "S".into(), entry_node: 0 }],
				nodes: vec![
					RuntimeNode { rule: 0, reducible: true },
					RuntimeNode { rule: 0, reducible: true },
				],
				edges: vec![RuntimeEdge { from: 0, symbol: RuntimeSymbol::Terminal("EOF".into()), to: 1 }],
				axiom_rule: 0,
			},
			start_state: 0,
			states: vec![
				RuntimeState {
					id: 0,
					candidates: vec![RuntimeCandidate {
						node: 0,
						lookahead: vec![RuntimeLookahead::Terminal("EOF".into())],
					}],
					base_nodes: vec![],
				},
				RuntimeState {
					id: 1,
					candidates: vec![RuntimeCandidate {
						node: 1,
						lookahead: vec![RuntimeLookahead::EndOfInput],
					}],
					base_nodes: vec![],
				},
			],
			transitions: vec![],
			dispatch: RuntimeDispatch {
				// The sorted vocabulary contains the authored spelling `EOF`; the
				// trailing column of each row is the dedicated EOF control column.
				terminals: vec!["EOF".into()],
				nonterminals: vec![0],
				// State 0: shift the named token (code 2 = target state 1 + 1),
				// EOF column error. State 1: named-token column error, EOF column
				// the acceptance reduction (id 0 → code states.len() + 1 + 0 = 3).
				action_codes: vec![2, 0, 0, 3],
				terminal_targets: vec![0, 0],
				nonterminal_targets: vec![0, 0],
				reductions: vec![RuntimeReduction {
					node: 1,
					initial: false,
					lhs_rule: 0,
					dispatch_id: None,
					flow_id: None,
				}],
			},
			initial_terminals: vec![
				RuntimeInitialSet { node: 0, terminals: vec!["EOF".into()], nullable: false },
				RuntimeInitialSet { node: 1, terminals: vec![], nullable: true },
			],
			candidate_flows: vec![RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Terminal("EOF".into()),
				source_node: 0,
				target_node: 1,
			}],
			closure_recipes: vec![],
		};

		// The named token is consumable: the executor shifts it.
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::Terminal("EOF".into())).unwrap(),
			ProbeOutcome::Consumable
		);
		// Genuine end-of-input at the start is an ordinary rejection: the grammar
		// requires the named token first.
		assert_eq!(
			probe_consumability(&plan, &[], RuntimeLookahead::EndOfInput).unwrap(),
			ProbeOutcome::NotConsumable
		);
		// After the named token, end-of-input is consumable: it accepts.
		assert_eq!(
			probe_consumability(&plan, &["EOF"], RuntimeLookahead::EndOfInput).unwrap(),
			ProbeOutcome::Consumable
		);
		// The executor's own acceptance of the named token pins the replay shape.
		assert!(
			crate::parse_with_failure_context(&plan, &mut Names(vec!["EOF".to_string()]), None)
				.result
				.is_ok()
		);
	}

	/// The work budget is a deterministic resource policy: exhausting it is a typed
	/// refusal, distinct from every consumability answer, and it outranks the prefix
	/// and failure-class classification.
	#[test]
	fn a_budget_refusal_is_a_typed_resource_fact_not_a_consumability_answer() {
		let plan = acceptance_plan();
		// A zero budget refuses before any work: the seed closure activation already
		// exhausts it. The refusal is a resource fact — the candidate is neither
		// established consumable nor established rejected — and it holds for the
		// end-of-input candidate and a terminal candidate alike.
		for candidate in [RuntimeLookahead::EndOfInput, RuntimeLookahead::Terminal("anything".into())] {
			assert_eq!(
				probe_consumability_with_budget(&plan, &[], candidate, 0).unwrap(),
				ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted)
			);
		}
		// One budget unit funds the seed closure only: the first recognition step
		// refuses before it runs.
		assert_eq!(
			probe_consumability_with_budget(&plan, &[], RuntimeLookahead::EndOfInput, 1).unwrap(),
			ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted)
		);
		// Two units fund the seed closure and the first step: the replay runs to
		// acceptance, matching the default-budget verdict.
		assert_eq!(
			probe_consumability_with_budget(&plan, &[], RuntimeLookahead::EndOfInput, 2).unwrap(),
			ProbeOutcome::Consumable
		);
		// The default budget reproduces the public entry's verdict exactly.
		assert_eq!(
			probe_consumability_with_budget(
				&plan,
				&[],
				RuntimeLookahead::EndOfInput,
				DEFAULT_REPLAY_BUDGET
			)
			.unwrap(),
			probe_consumability(&plan, &[], RuntimeLookahead::EndOfInput).unwrap()
		);
	}

	/// The early stop is the consumption fact: the replay halts at the candidate's
	/// commit instead of continuing into a fabricated end-of-input. A budget that
	/// funds exactly the work up to the commit still answers Consumable; an
	/// implementation that kept running past the commit would charge further work
	/// and refuse instead, so the tight-budget assertion pins the stop itself.
	#[test]
	fn the_replay_halts_at_the_commit_instead_of_continuing_past_it() {
		let plan = discriminating_plan();
		// `A` shifts and consumes. Two units fund the seed closure and the one
		// recognition step that commits the shift, so the replay halts at the commit
		// and answers Consumable.
		assert_eq!(
			probe_consumability_with_budget(&plan, &[], RuntimeLookahead::Terminal("A".into()), 2)
				.unwrap(),
			ProbeOutcome::Consumable
		);
		// One unit short: the step that would commit the shift refuses before it
		// runs, so the consumption fact is never reached.
		assert_eq!(
			probe_consumability_with_budget(&plan, &[], RuntimeLookahead::Terminal("A".into()), 1)
				.unwrap(),
			ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted)
		);
	}

	/// Every verdict is a pure function of the replay: no clock, no randomness, no
	/// observer and no source state survives a call, so repeated probes over the
	/// same plan, prefix and candidate agree exactly.
	#[test]
	fn probe_verdicts_are_deterministic_across_repeated_replays() {
		let plans = [acceptance_plan(), discriminating_plan(), progress_refusal_plan()];
		let candidates = [
			RuntimeLookahead::EndOfInput,
			RuntimeLookahead::Terminal("A".into()),
			RuntimeLookahead::Terminal("B".into()),
			RuntimeLookahead::Terminal("X".into()),
			RuntimeLookahead::Terminal("anything".into()),
		];
		for plan in &plans {
			for candidate in &candidates {
				let first = probe_consumability(plan, &[], candidate.clone()).unwrap();
				for _ in 0..8 {
					assert_eq!(probe_consumability(plan, &[], candidate.clone()).unwrap(), first);
				}
			}
		}
		// The budget-sealed verdicts are deterministic too: the same budget over the
		// same replay refuses or answers identically every time.
		let plan = discriminating_plan();
		for budget in [0, 1, 2, 3, DEFAULT_REPLAY_BUDGET] {
			let first =
				probe_consumability_with_budget(&plan, &[], RuntimeLookahead::Terminal("A".into()), budget)
					.unwrap();
			for _ in 0..8 {
				assert_eq!(
					probe_consumability_with_budget(
						&plan,
						&[],
						RuntimeLookahead::Terminal("A".into()),
						budget
					)
					.unwrap(),
					first
				);
			}
		}
	}
}
