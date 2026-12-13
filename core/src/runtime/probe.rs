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
//!    [`ParseError::expected_atoms`](crate::runtime::ParseError::expected_atoms) and
//!    [`FailureContext::static_row`](crate::runtime::FailureContext::static_row) report;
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
//!   detail run [`parse_with_failure_context`](crate::runtime::parse_with_failure_context)
//!   directly; the probe trades that detail for the exact consumability fact.

use std::fmt;

use crate::runtime::driver::{ReplayControl, ReplayRun};
use crate::runtime::{
	ExecutionPlan, ExecutionPlanInput, ParseErrorKind, PlanValidationError, RuntimeLookahead,
	RuntimeTokenSource, ValidatedPlan,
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
/// consumability fact. See the [module-level contract](crate::runtime::probe) for which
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
pub(in crate::runtime) fn probe_consumability_with_budget<P: ExecutionPlan + ?Sized>(
	plan: &P,
	consumed_prefix: &[&str],
	candidate: RuntimeLookahead,
	budget: usize,
) -> Result<ProbeOutcome, ProbeError> {
	probe_consumability_replay(plan, consumed_prefix, candidate, budget).map(|(outcome, _)| outcome)
}

/// The reference replay itself, also reporting the work it charged.
///
/// `probe_consumability_with_budget` is this function with the charge discarded, so
/// there is one implementation of the reference path; the charge is exposed because
/// the batch's per-atom branch charge is only falsifiable against it.
fn probe_consumability_replay<P: ExecutionPlan + ?Sized>(
	plan: &P,
	consumed_prefix: &[&str],
	candidate: RuntimeLookahead,
	budget: usize,
) -> Result<(ProbeOutcome, usize), ProbeError> {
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
	let result = crate::runtime::driver::run_replay(runtime_plan, &mut source, &mut control);
	let charged = control.charged();
	Ok((classify(consumed_prefix.len(), &source, result), charged))
}

/// Reference-path probe that also reports the work its replay charged, in the
/// batch's own charge units.
#[cfg(feature = "backend-bench")]
pub fn probe_consumability_measured<P: ExecutionPlan + ?Sized>(
	plan: &P,
	consumed_prefix: &[&str],
	candidate: RuntimeLookahead,
) -> (ProbeOutcome, usize) {
	probe_consumability_replay(plan, consumed_prefix, candidate, DEFAULT_REPLAY_BUDGET)
		.map(|(outcome, charged)| (outcome, charged))
		.expect("fixture plan validated")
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
		// A single-atom replay never arms the batch stop: `run_replay` runs the
		// executor with `BATCH = false`, so a boundary is never prepared on this
		// path. The batch driver classifies its own boundary outcome in
		// `classify_branch`.
		ReplayRun::PreparedBoundary(_) => {
			unreachable!("a single-atom replay never arms the closed-prefix stop")
		}
		ReplayRun::Rejected(error) => {
			// Fewer commits than prefix tokens means the replay rejected a prefix
			// token before facing the candidate: the probed boundary was never
			// reached, so no consumability fact was established.
			if !prefix_intact(source.cursor, prefix_len) {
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

/// The prefix-integrity rule both classifiers share: a replay that committed
/// fewer tokens than the prefix carries rejected a prefix token, so the probed
/// boundary was never reached and no consumability fact was established.
fn prefix_intact(commits: usize, prefix_len: usize) -> bool { commits >= prefix_len }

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

/// One candidate atom's answer inside a [`ProbeBatch`].
///
/// A pair rather than a map on purpose: the atom set is the plan's own vocabulary,
/// the order is fixed, and a batch is read linearly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeCandidate {
	/// The probed atom: a terminal of the plan's vocabulary, or the end-of-input
	/// control atom.
	pub atom: RuntimeLookahead,
	/// What the executor did with that atom at the probed boundary.
	pub outcome: ProbeOutcome,
	/// Work this atom's branch charged above everything the call had already charged,
	/// in replay charge units. When the call's budget admitted the branch and the
	/// branch reached its conclusion, this is exactly what the single-atom probe charges
	/// beyond its own prefix replay for the same atom — the prefix is replayed once per
	/// single probe and once per batch, which is the whole difference between the two
	/// routes. A branch that exhausted the call's budget part-way reports the work it
	/// actually did, and a fork the running total could not afford reports `0` because it
	/// was never built.
	pub charged: usize,
}

/// Deterministic work a batch probe charged, in the replay's own charge unit: one
/// unit per recognition step plus one per closure activation (see the budget's own
/// documentation on [`probe_consumability`]). These are control-action counts, not timings: they
/// are reproducible across runs and across machines, which is what makes them
/// usable as a measured comparison against repeated single probes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeWork {
	/// Work the shared prefix replay charged, including its seed closure
	/// activation. A batch that forked nothing at all — an unreached prefix, or a
	/// budget that cannot afford even the first fork — reports exactly this and
	/// nothing more.
	pub prefix_charged: usize,
	/// Work every candidate branch charged above the boundary, summed, and so the
	/// running total the next fork was priced against. Where the call's budget admitted
	/// every fork, each branch's share equals what the single-atom probe charges beyond
	/// its own prefix replay for the same atom, which makes `prefix_charged +
	/// branch_charged` the batch's whole charged work and the saving against `n` single
	/// probes exactly `(n - 1) * prefix_charged` — an identity the corpus test checks
	/// against the reference's own counter rather than from this side.
	pub branch_charged: usize,
}

/// Consumability of every candidate atom at one consumed prefix, answered from a
/// single prepared boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeBatch {
	/// The probed atoms in the plan's own order: the terminal vocabulary as the
	/// dispatch stores it, then the end-of-input control atom last. Deterministic,
	/// and the order a caller can render directly.
	pub candidates: Vec<ProbeCandidate>,
	/// Charged work: the evidence behind a budget refusal, and the counter a batch
	/// is compared against repeated single probes with.
	pub work: ProbeWork,
}

impl ProbeBatch {
	/// The answer for one atom, or `None` when the atom is outside the plan's
	/// vocabulary and was therefore never probed.
	pub fn get(&self, atom: &RuntimeLookahead) -> Option<&ProbeOutcome> {
		self
			.candidates
			.iter()
			.find(|candidate| &candidate.atom == atom)
			.map(|candidate| &candidate.outcome)
	}
}

/// Probes consumability for **every** atom of the plan's vocabulary at one
/// consumed prefix: an authored terminal of the plan's vocabulary, and the
/// dedicated end-of-input control atom.
///
/// This is [`probe_consumability`] for the whole candidate domain at once, and it
/// answers the same questions with the same typed outcomes — but it prepares the
/// consumed prefix *once*. The single-atom probe replays the prefix from the start
/// for each candidate, so probing `n` atoms at one boundary re-executes the
/// identical prefix `n` times; the batch replays it once, hands the closed prefix
/// boundary back, and forks the exact executor state (frame stack, digest chain and
/// the candidate sets they share) from it per atom. Only candidate-specific work —
/// the reductions the atom triggers and the shift or shift closure it produces —
/// runs per atom, because those consume the atom and the atom differs per branch.
///
/// `plan` is a [`ValidatedPlan`] rather than any [`ExecutionPlan`] on purpose: the
/// batch's whole saving is that the closed-prefix replay happens once, and the
/// validation that carries forward is part of that same preparation. A raw plan
/// would be revalidated per atom, which is the cost this entry exists to avoid.
///
/// Budget: the batch runs the same default replay budget as the single probe, as
/// **one total for the whole call**, enforced cumulatively: the shared prefix replay is
/// charged once, branch 1 starts from that charge, branch `k` starts from it plus
/// everything branches `1..k` spent, and the call stops paying for forks the moment the
/// running total plus the next fork's fixed cost would exceed the budget. A fork the
/// budget cannot admit reports [`ProbeUnknown::BudgetExhausted`] for its atom with
/// `charged` 0, every later atom inherits the refusal (the running total never
/// shrinks), and the atoms already answered keep both their answers and their charges.
/// The fit is decided from the boundary's charge and stack depth plus the running sum —
/// never by building the snapshot it is pricing — so a refusal pays no fork cost at all
/// and publishes no partially forked state.
///
/// Two consequences a caller must hold. A total is both the saving and the limit: the
/// batch's total is `(atoms - 1) * prefix_charged` *smaller* than the `n` single probes
/// it replaces, because the prefix is charged once instead of once per atom, yet a
/// budget big enough for each atom separately can still run out part-way — and then
/// which atoms get answers depends on their **position** in the vocabulary order, which
/// is not how the single probe behaves at that same budget (one single probe covers the
/// prefix plus its own continuation and answers). That is the intended semantics: the
/// budget bounds the work of one call, not of one atom, and it is pinned as such.
/// Whenever the budget does admit the whole total, batch and single probe agree
/// atom-for-atom by exact outcome variant — pinned at the default budget over the whole
/// corpus and, at a budget computed from the observed charges, in the unit tests.
pub fn probe_batch_consumability(
	plan: &ValidatedPlan,
	consumed_prefix: &[&str],
) -> Result<ProbeBatch, ProbeError> {
	probe_batch_consumability_with_budget(plan, consumed_prefix, DEFAULT_REPLAY_BUDGET)
}

/// Batch probe with an explicit work budget — the internal seam the deterministic
/// budget tests pin, mirroring [`probe_consumability_with_budget`]. The public
/// entry always runs the default budget.
pub(in crate::runtime) fn probe_batch_consumability_with_budget(
	plan: &ValidatedPlan,
	consumed_prefix: &[&str],
	budget: usize,
) -> Result<ProbeBatch, ProbeError> {
	let runtime_plan = plan.as_plan();
	// The candidate domain is the plan's own atom vocabulary, in the order the
	// dispatch stores it, with the end-of-input control atom last. Unknown
	// spellings are not candidates: a name-replay probe answers what the executor
	// does with a spelling the plan knows, and every vocabulary atom is probed.
	let vocabulary: Vec<RuntimeLookahead> = runtime_plan
		.dispatch
		.terminals
		.iter()
		.map(|name| RuntimeLookahead::Terminal(name.clone()))
		.chain(std::iter::once(RuntimeLookahead::EndOfInput))
		.collect();

	// Phase 1 — prepare the closed prefix boundary exactly once: replay the
	// consumed prefix alone, with the closed-prefix stop armed and no candidate
	// behind it. The source supplies the prefix spellings and then genuine
	// end-of-input, which the executor never reaches: the stop fires at the last
	// prefix token's completed shift, after that shift's closure, canonicalization
	// and digest push succeeded.
	let mut prefix_source = ReplaySource::new(consumed_prefix, None);
	let mut prefix_control = ReplayControl::for_batch(consumed_prefix.len(), budget);
	let boundary = match crate::runtime::driver::run_replay_prefix(
		runtime_plan,
		&mut prefix_source,
		&mut prefix_control,
	) {
		ReplayRun::PreparedBoundary(boundary) => boundary,
		// The prefix replay ran out of allowed work. Every atom inherits the same
		// refusal, and no branch was forked or charged.
		ReplayRun::Refused => {
			return Ok(refused_batch(
				&vocabulary,
				ProbeUnknown::BudgetExhausted,
				prefix_control.charged(),
			));
		}
		ReplayRun::Rejected(error) => {
			// The prefix itself was rejected, so the probed boundary was never
			// reached — the same typed outcome the single-atom reference reports at
			// such a prefix, for every atom alike. A fully replayed prefix cannot
			// end in a rejection: it stops at its own boundary.
			debug_assert!(
				!prefix_intact(prefix_source.cursor, consumed_prefix.len()),
				"a fully replayed prefix stops at its closed-prefix boundary, not in a rejection: {error:?}"
			);
			return Ok(refused_batch(
				&vocabulary,
				ProbeUnknown::PrefixRejected,
				prefix_control.charged(),
			));
		}
		ReplayRun::Accepted | ReplayRun::PausedConsumed => {
			// Unreachable: a prefix-only replay has no commit stop armed, so
			// `PausedConsumed` has no producer, and every replayed prefix stops at its
			// own closed boundary — the empty prefix before the first step, any other
			// prefix at its last completed shift — so the loop never runs on to
			// acceptance. The arm keeps the match total and pins the reasoning.
			unreachable!("a prefix replay stops at its closed-prefix boundary, never on to acceptance")
		}
	};

	// Phase 2 — fork one exact branch per candidate atom, charging the call's *one*
	// budget cumulatively. Each branch's control starts from the prefix charge plus
	// everything the earlier branches spent, and each branch's own fork is validated
	// against that running total *before* its snapshot is built: the check reads the
	// boundary's charge and depth and the running sum, so a refusal clones nothing and
	// charges nothing for the atom it refuses.
	let prefix_charged = boundary.prefix_charged();
	let mut candidates = Vec::with_capacity(vocabulary.len());
	let mut branch_charged = 0usize;
	// Once a fork no longer fits, no later fork can: the running total only grows, so
	// every remaining atom inherits the refusal — which is also why a constrained total
	// makes the *answers* position-dependent, the atom's position deciding whether its
	// fork was still affordable. The sticky flag below re-asserts that monotonicity
	// instead of re-testing it per atom: it is a fast path that skips the fit check for
	// atoms the running total has already priced out, and no behaviour depends on it.
	let mut out_of_budget = false;
	for atom in &vocabulary {
		if out_of_budget || !boundary.fork_fits(branch_charged, budget) {
			out_of_budget = true;
			candidates.push(ProbeCandidate {
				atom: atom.clone(),
				outcome: ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted),
				charged: 0,
			});
			continue;
		}
		// A terminal candidate has a token to commit, so the branch stops at that
		// commit; end-of-input has none, so its branch runs to acceptance or
		// rejection — acceptance being its consumption fact, exactly as in the
		// single probe.
		let terminal_id = match atom {
			RuntimeLookahead::Terminal(name) => Some(resolve_terminal(runtime_plan, name)),
			RuntimeLookahead::EndOfInput => None,
		};
		let stop_after_bumps = terminal_id.map(|_| boundary.prefix_commits() + 1);
		let mut source = BatchProbeSource::new(terminal_id);
		let branch = crate::runtime::driver::run_batch_branch(
			&boundary,
			&mut source,
			budget,
			branch_charged,
			stop_after_bumps,
		);
		let branch_charged_atom = branch.charged_above_boundary;
		branch_charged += branch_charged_atom;
		let outcome = classify_branch(boundary.prefix_commits(), terminal_id.is_none(), branch);
		candidates.push(ProbeCandidate { atom: atom.clone(), outcome, charged: branch_charged_atom });
	}
	Ok(ProbeBatch { candidates, work: ProbeWork { prefix_charged, branch_charged } })
}

/// Every atom refused for the same reason, with only the prefix's work charged:
/// the shape of a batch that never forked a branch.
fn refused_batch(
	vocabulary: &[RuntimeLookahead],
	reason: ProbeUnknown,
	prefix_charged: usize,
) -> ProbeBatch {
	ProbeBatch {
		candidates: vocabulary
			.iter()
			.map(|atom| ProbeCandidate {
				atom: atom.clone(),
				outcome: ProbeOutcome::Unknown(reason.clone()),
				charged: 0,
			})
			.collect(),
		work: ProbeWork { prefix_charged, branch_charged: 0 },
	}
}

/// Resolves a candidate spelling to a plan-local terminal id the way the token
/// source trait's default does — a binary search of the plan's sorted vocabulary —
/// or to the dedicated end-of-input column past the last terminal. Candidate
/// spellings come from that same vocabulary, so the search succeeds; a spelling
/// that somehow is not in it maps to the end-of-input column, which the executor
/// reads as the EOF action rather than as a shift.
fn resolve_terminal(plan: &crate::runtime::RuntimePlan, name: &str) -> u32 {
	plan
		.dispatch
		.terminals
		.binary_search_by(|candidate| candidate.as_str().cmp(name))
		.map(|index| index as u32)
		.unwrap_or(plan.dispatch.terminals.len() as u32)
}

/// Classifies one batch branch against the fork's own facts.
///
/// The outcome rule is `classify`'s, applied to a branch instead of a full replay:
/// prefix integrity is decided by the branch's commit counter against the boundary
/// (the branch's source carries no prefix — the boundary already established it), and
/// the branch's stop at the candidate's commit is the consumption fact in exactly the
/// position the reference's replay of `prefix ++ candidate` names. Keeping the two
/// classifiers parallel is what makes atom-for-atom agreement a structural property
/// rather than an empirical one; the corpus test pins it either way.
fn classify_branch(
	prefix_commits: usize,
	candidate_is_end_of_input: bool,
	branch: crate::runtime::driver::BranchOutcome<'_>,
) -> ProbeOutcome {
	let crate::runtime::driver::BranchOutcome { run, commits, .. } = branch;
	match run {
		// The branch consumed the candidate and stopped at its commit.
		ReplayRun::PausedConsumed => ProbeOutcome::Consumable,
		ReplayRun::Accepted => {
			// Acceptance ends a branch only for the end-of-input candidate: a
			// terminal candidate stops the branch at its commit, and an unconsumed
			// terminal means the executor never faced the dedicated end-of-input
			// column. The same reasoning `classify` pins for the reference.
			debug_assert!(candidate_is_end_of_input, "acceptance without consuming the branch candidate");
			ProbeOutcome::Consumable
		}
		// A closed prefix boundary reached *inside* a branch is impossible: a branch
		// entry never arms the closed-prefix stop.
		ReplayRun::PreparedBoundary(_) => {
			unreachable!("a batch branch never arms the closed-prefix stop")
		}
		ReplayRun::Refused => ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted),
		ReplayRun::Rejected(error) => {
			// Fewer commits than the boundary plus the candidate require: the branch
			// never consumed the candidate, so check whether it even reached the
			// boundary. Reaching it is guaranteed by construction — the fork started
			// from it — so the only reachable case is the candidate's own rejection.
			if !prefix_intact(commits, prefix_commits) {
				return ProbeOutcome::Unknown(ProbeUnknown::PrefixRejected);
			}
			match error.kind {
				ParseErrorKind::UnexpectedToken | ParseErrorKind::EarlyEof => ProbeOutcome::NotConsumable,
				ParseErrorKind::NullableReductionCycle => {
					ProbeOutcome::Unknown(ProbeUnknown::ProgressRefused)
				}
				other => ProbeOutcome::Unknown(ProbeUnknown::NonOrdinaryFailure(other)),
			}
		}
	}
}

/// A token source that supplies exactly one pre-resolved candidate atom.
///
/// The branch's prefix is already committed in the forked state, so this source has
/// one token and then genuine end-of-input. It answers the plan-local id domain
/// directly (a batch candidate always comes from the plan's vocabulary, so no
/// spelling ever needs `peek`'s name-based fallback); `peek` reports no token, which
/// is why the executor's unknown-spelling diagnostic path can never be reached from
/// a branch. `cursor` is a `Cell` because `peek_terminal_id` takes `&self` by trait
/// contract while `bump` advances it, and the executor acquires lookahead only in
/// `&mut` positions, so the count is exact.
struct BatchProbeSource {
	/// The candidate's plan-local terminal id, or `None` for end-of-input.
	candidate: Option<u32>,
	/// Commits this source has supplied: zero while the candidate is still
	/// unconsumed, one after it.
	cursor: std::cell::Cell<usize>,
	/// The plan's terminal count, so the end-of-input column can be recognized.
	terminal_count: u32,
}

impl BatchProbeSource {
	fn new(candidate: Option<u32>) -> Self {
		Self { candidate, cursor: std::cell::Cell::new(0), terminal_count: 0 }
	}
}

impl RuntimeTokenSource for BatchProbeSource {
	fn peek(&mut self) -> Option<&str> {
		// A branch candidate has no spelling to hand out: see the type doc.
		None
	}

	fn peek_terminal_id(&mut self, vocabulary: &[String]) -> Option<Option<u32>> {
		if self.terminal_count != vocabulary.len() as u32 {
			self.terminal_count = vocabulary.len() as u32;
		}
		if self.cursor.get() > 0 {
			// The candidate was committed: beyond it there is only end-of-input.
			return None;
		}
		match self.candidate {
			Some(id) if id < vocabulary.len() as u32 => Some(Some(id)),
			// The dedicated end-of-input column: reported as absence, exactly as the
			// trait's contract for no token, and read by the executor as the EOF
			// atom because `no_token_cause` is `EndOfInput`.
			_ => None,
		}
	}

	fn precomputed_terminal_ids(&self) -> bool { true }

	fn bump(&mut self) { self.cursor.set(self.cursor.get() + 1); }
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::runtime::{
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

	/// The refusal fixture's reduction cycle, preceded by a cheap shift column, so
	/// one vocabulary position can *overrun* the call's remaining budget mid-branch.
	/// `A` shifts and commits immediately (one charge unit); `X` still walks the
	/// initial-then-non-initial reduction cycle, so its continuation is unbounded and
	/// always refuses — by the no-progress guard at a generous budget, by the budget
	/// when the running total leaves it less room than it needs; end-of-input stays a
	/// one-unit acceptance. `X` sits after `A` in the
	/// dispatch vocabulary — an order validation keeps strictly sorted, and the batch
	/// publishes atoms in it — on purpose: the call must first pay for a cheap branch
	/// before the unbounded one faces a budget that is already partly spent.
	fn cheap_then_cycle_plan() -> RuntimePlan {
		let mut plan = progress_refusal_plan();
		plan.grammar.edges.push(RuntimeEdge {
			from: 0,
			symbol: RuntimeSymbol::Terminal("A".into()),
			to: 0,
		});
		// A shift column is backed the same way the discriminating fixture backs its
		// own: the seed candidate lists the terminal in its rho, and the compiled shift
		// names a candidate flow — a shift without one is an executor-internal failure.
		plan.states[0].candidates[0].lookahead.push(RuntimeLookahead::Terminal("A".into()));
		plan.initial_terminals[0].terminals.push("A".into());
		// Inserted first: candidate-flow rows are validated in strictly sorted order,
		// which puts a terminal row before the fixture's nonterminal goto row.
		plan.candidate_flows.insert(
			0,
			RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Terminal("A".into()),
				source_node: 0,
				target_node: 0,
			},
		);
		// Two states, so reduction ids stay the same: `1` is a shift, a code of
		// `states.len() + 1 + id` is a reduction.
		plan.dispatch.terminals = vec!["A".into(), "X".into()];
		plan.dispatch.action_codes = vec![
			1, // state 0, `A`: shift, and the shift commits without an eligibility check
			4, // state 0, `X`: the cycle's initial reduction (id 1)
			3, // state 0, end-of-input: the axiom seed (id 0)
			5, // state 1, `A`: never faced on the replayed input, only a table filler
			5, // state 1, `X`: the cycle's non-initial reduction (id 2)
			5, // state 1, end-of-input: likewise never faced
		];
		// One shift target per state and terminal: `A` from state 0 lands back on
		// state 0 (stored one-based), and every other slot is a table filler.
		plan.dispatch.terminal_targets = vec![1, 0, 0, 0];
		plan
	}

	/// The cumulative start inside a branch must be observable, not just asserted.
	/// The cheap-then-cycle fixture's first branch charges one unit, so at a budget
	/// that admits the *unbounded* second fork but leaves it strictly less room than it
	/// needs, the correct code runs that branch part-way and reports the ran-part-way
	/// shape — a charge above zero *and* an exhaustion — while a start that ignored the
	/// running total would hand the same branch the whole budget, let it reach the
	/// cycle's own guard, and answer [`ProbeUnknown::ProgressRefused`] instead. That asymmetry is the
	/// point of this test: it is the only shape in which the cumulative start inside a
	/// branch changes an outcome, because a branch's *reported* charge is its own work
	/// either way.
	#[test]
	fn an_admitted_fork_that_overruns_the_remaining_total_refuses_part_way_with_a_charge() {
		let plan = ValidatedPlan::new(cheap_then_cycle_plan()).expect("fixture validates");
		let open = probe_batch_consumability_with_budget(&plan, &[], usize::MAX).expect("valid plan");
		let prefix = open.work.prefix_charged;
		let cheap = open.candidates[0].charged;
		assert_eq!(prefix, 1, "the empty prefix charges only its seed closure activation");
		assert_eq!(cheap, 1, "a branch whose first step commits its shift costs one unit");
		assert_eq!(
			open.candidates[0].outcome,
			ProbeOutcome::Consumable,
			"the cheap atom is answered, not refused"
		);
		assert_eq!(
			open.candidates[1].outcome,
			ProbeOutcome::Unknown(ProbeUnknown::ProgressRefused),
			"the second atom's continuation is the unbounded cycle"
		);

		// The fork is priced at two charge units plus one frame clone and one digest
		// entry per stack frame (one frame at the empty prefix), so this budget admits
		// the second fork and leaves it four units of cumulative room — more than none,
		// less than an unbounded continuation needs.
		let budget = prefix + cheap + 4;
		let tight = probe_batch_consumability_with_budget(&plan, &[], budget).expect("valid plan");
		assert_eq!(
			tight.candidates[0].outcome, open.candidates[0].outcome,
			"the cheap fork still fits"
		);
		assert_eq!(
			tight.candidates[1].outcome,
			ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted),
			"the admitted fork must run out of cumulative room before its own guard"
		);
		let part_way = tight.candidates[1].charged;
		assert!(part_way > 0, "a fork that ran is not a fork that was never paid for: {tight:?}");
		// A refusal counts the step it could not pay for, as every replay on this route
		// does, so the branch charges the room the total left it plus at most that one
		// unit — which is also what tells the ran-part-way refusal apart from a fork
		// that was never paid for at all.
		let room = budget - prefix - cheap;
		let overshoot = part_way.saturating_sub(room);
		assert!(
			overshoot <= 1,
			"charged the room it was left, plus one unpaid step at most: {tight:?}"
		);
		// The divergence this test exists to pin: the same branch at an open budget
		// reaches the cycle's own guard instead. Only the cumulative start decides which
		// of the two refusals the atom reports.
		assert_ne!(
			tight.candidates[1].outcome, open.candidates[1].outcome,
			"an open budget must not produce the same answer as the constrained one"
		);
		assert_eq!(
			tight.work,
			ProbeWork { prefix_charged: prefix, branch_charged: cheap + part_way },
			"the total is the prefix plus what the branches actually did"
		);
		// The third atom inherits the refusal without being forked at all: the running
		// total has only grown, so no later fork can fit.
		assert_eq!(tight.candidates[2].outcome, ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted));
		assert_eq!(tight.candidates[2].charged, 0);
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
			crate::runtime::parse_with_failure_context(&plan, &mut Names(vec!["EOF".to_string()]), None)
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
	/// The plan's whole candidate vocabulary, in the order a batch publishes it.
	fn vocabulary(plan: &ValidatedPlan) -> Vec<RuntimeLookahead> {
		plan
			.as_plan()
			.dispatch
			.terminals
			.iter()
			.map(|name| RuntimeLookahead::Terminal(name.clone()))
			.chain(std::iter::once(RuntimeLookahead::EndOfInput))
			.collect()
	}

	/// The batch probe must answer, at one preparation, exactly what one probe per
	/// atom answers — here on the hand-built discriminating fixture, whose empty
	/// prefix is the boundary where the seed candidate must reduce before `A` can
	/// shift, so the vocabulary splits across the outcome classes.
	#[test]
	fn batch_answers_the_whole_vocabulary_as_the_single_probe_does() {
		let plan = ValidatedPlan::new(discriminating_plan()).expect("fixture validates");
		for prefix in [&[] as &[&str], &["A"][..]] {
			let batch = probe_batch_consumability(&plan, prefix).expect("valid plan");
			assert_eq!(
				batch.candidates.iter().map(|entry| entry.atom.clone()).collect::<Vec<_>>(),
				vocabulary(&plan),
				"the batch probes the plan's vocabulary, in dispatch order with end-of-input last"
			);
			for entry in &batch.candidates {
				assert_eq!(
					probe_consumability(&plan, prefix, entry.atom.clone()).expect("valid plan"),
					entry.outcome,
					"batch and single probe disagree for {entry:?} at prefix {prefix:?}"
				);
			}
		}
	}

	#[test]
	fn batch_reports_prefix_rejected_for_every_atom_when_the_prefix_is_not_consumable() {
		let plan = ValidatedPlan::new(discriminating_plan()).expect("fixture validates");
		let batch = probe_batch_consumability(&plan, &["Z"]).expect("valid plan");
		assert!(
			batch
				.candidates
				.iter()
				.all(|entry| entry.outcome == ProbeOutcome::Unknown(ProbeUnknown::PrefixRejected))
		);
		// Nothing beyond the prefix replay was charged: an unreached boundary forks
		// no branch.
		assert_eq!(batch.work.branch_charged, 0);
		assert!(batch.candidates.iter().all(|entry| entry.charged == 0));
	}

	/// A budget that admits the prefix replay but not even one continuation must
	/// refuse every atom and charge nothing but the prefix replay. The validation must
	/// not pay for the fork: the boundary's stack is one frame deep, so a fork needs
	/// the two units it must charge (loop-top step, plus the closure activation that
	/// step performs) plus the two-entry snapshot (one frame clone and one digest
	/// entry). The empty-prefix boundary charges one unit for its seed closure
	/// activation, so `1 + 2 + 2 = 5` is the first budget that forks at all — and,
	/// because the budget totals across branches, the first budget that forks *one*
	/// atom; the cumulative rule is pinned by
	/// [`batch_budget_totals_across_branches_and_refuses_the_unaffordable_fork`].
	#[test]
	fn batch_refuses_before_forking_when_the_continuations_do_not_fit_the_budget() {
		let plan = ValidatedPlan::new(discriminating_plan()).expect("fixture validates");
		let refused = probe_batch_consumability_with_budget(&plan, &[], 4).expect("valid plan");
		assert_eq!(refused.work, ProbeWork { prefix_charged: 1, branch_charged: 0 });
		assert_eq!(refused.candidates.len(), 3);
		assert!(refused.candidates.iter().all(|entry| {
			entry.outcome == ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted) && entry.charged == 0
		}));
		let fitting = probe_batch_consumability_with_budget(&plan, &[], 5).expect("valid plan");
		assert_eq!(fitting.work.prefix_charged, 1);
		assert!(fitting.work.branch_charged > 0, "the budget that fits forks: {fitting:?}");
	}

	/// The call's budget is one total, enforced per branch *before* that branch's
	/// snapshot is built. At the fixture's empty-prefix boundary the prefix charges 1
	/// (its seed closure activation) and the stack is one frame deep, so a fork's fixed
	/// cost is `2 + 2 = 4`; `first` is what the first atom's continuation actually
	/// charges, read from an unconstrained call rather than assumed — on this fixture
	/// every branch is the cheap shape, a first step that is the committing shift, so
	/// each continuation charges 1 and the model's floor of 2 over-prices it by the one
	/// unit its contract admits. A budget of `prefix + first + 3` then admits the first
	/// fork and is exactly one unit short of admitting the second — the tightest
	/// possible demonstration that the refusal happens *before* the fork is paid for,
	/// not part-way inside it.
	#[test]
	fn batch_budget_totals_across_branches_and_refuses_the_unaffordable_fork() {
		let plan = ValidatedPlan::new(discriminating_plan()).expect("fixture validates");
		let open = probe_batch_consumability_with_budget(&plan, &[], usize::MAX).expect("valid plan");
		let prefix = open.work.prefix_charged;
		let first = open.candidates[0].charged;
		assert_eq!(prefix, 1, "the empty prefix charges only its seed closure activation");
		assert!(first >= 1, "an answered branch charges at least its loop-top step: {open:?}");
		let fixed_fork_cost = 2 + 2; // two charge units + one frame clone + one digest entry
		let budget = prefix + first + fixed_fork_cost - 1;

		let tight = probe_batch_consumability_with_budget(&plan, &[], budget).expect("valid plan");
		assert_eq!(tight.candidates[0].outcome, open.candidates[0].outcome, "the first fork fits");
		assert_eq!(tight.candidates[0].charged, first);
		for entry in &tight.candidates[1..] {
			assert_eq!(
				entry.outcome,
				ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted),
				"the running total leaves no room for this fork: {entry:?}"
			);
			assert_eq!(entry.charged, 0, "a refused fork must not be paid for: {entry:?}");
		}
		// Only the first branch's work was charged at all: the second fork's cost is
		// absent from the total, not discounted inside it.
		assert_eq!(tight.work, ProbeWork { prefix_charged: prefix, branch_charged: first });

		// One unit more admits the second fork, and it then pays for itself: if its own
		// continuation outgrows the remaining room the atom still refuses, but *with* a
		// charge, keeping the two refusal shapes distinguishable.
		let admitting_fork =
			probe_batch_consumability_with_budget(&plan, &[], budget + 1).expect("valid plan");
		assert!(
			admitting_fork.candidates[1].charged > 0,
			"one unit more pays for the second fork: {admitting_fork:?}"
		);

		// And a total that admits every fork answers every atom exactly as the
		// unconstrained call does: position only matters under a constrained total.
		let admitting_total = prefix + open.work.branch_charged + fixed_fork_cost;
		let full =
			probe_batch_consumability_with_budget(&plan, &[], admitting_total).expect("valid plan");
		assert_eq!(full, open, "a budget admitting the whole total answers every atom");
	}

	/// Position dependence is the designed consequence of a total budget, and it is a
	/// real difference from the single probe at that same budget: the batch refuses a
	/// later atom because earlier atoms already spent the room, while the reference
	/// covers the prefix plus *its own* continuation and answers.
	#[test]
	fn a_constrained_total_makes_batch_answers_position_dependent() {
		let plan = ValidatedPlan::new(discriminating_plan()).expect("fixture validates");
		let open = probe_batch_consumability_with_budget(&plan, &[], usize::MAX).expect("valid plan");
		let prefix = open.work.prefix_charged;
		let (first, second) = (open.candidates[0].charged, open.candidates[1].charged);
		// The budgets below are arithmetic on these three counters, so the fixture's
		// shape is asserted here rather than assumed: were it to drift, this test must
		// fail loudly instead of letting the divergence below go vacuous.
		assert_eq!(prefix, 1, "the empty prefix charges only its seed closure activation");
		assert!(first >= 1, "an answered branch charges at least its loop-top step: {open:?}");
		assert!(second >= 1, "the second atom's own continuation must cost work: {open:?}");
		let budget = prefix + first + (2 + 2) - 1;

		let batch = probe_batch_consumability_with_budget(&plan, &[], budget).expect("valid plan");
		let second_atom = batch.candidates[1].atom.clone();
		assert_eq!(batch.candidates[1].outcome, ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted));

		let reference =
			probe_consumability_with_budget(&plan, &[], second_atom.clone(), budget).expect("valid plan");
		// The reference's rule, pinned in both directions: it refuses only when the
		// prefix plus its own single continuation exceeds the same budget.
		assert_eq!(
			matches!(reference, ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted)),
			prefix + second > budget,
			"the single probe's budget covers the prefix and one continuation only"
		);
		if prefix + second <= budget {
			assert!(
				!matches!(reference, ProbeOutcome::Unknown(ProbeUnknown::BudgetExhausted)),
				"the reference answers the atom the batch cannot afford at position 1: {reference:?}"
			);
		}
	}

	/// Fork isolation on one shared plan instance, interleaved with the reference: a
	/// batch run must not disturb what the single probe answers, and repeated batches
	/// must be identical — no boundary state survives a call to leak into the next.
	#[test]
	fn batch_runs_leave_the_single_probe_reference_answers_untouched() {
		let plan = ValidatedPlan::new(discriminating_plan()).expect("fixture validates");
		for prefix in [&[] as &[&str], &["A"][..]] {
			let reference: Vec<_> = vocabulary(&plan)
				.into_iter()
				.map(|atom| probe_consumability(&plan, prefix, atom).expect("valid plan"))
				.collect();
			let first = probe_batch_consumability(&plan, prefix).expect("valid plan");
			for _ in 0..4 {
				assert_eq!(probe_batch_consumability(&plan, prefix).expect("valid plan"), first);
			}
			let after: Vec<_> = vocabulary(&plan)
				.into_iter()
				.map(|atom| probe_consumability(&plan, prefix, atom).expect("valid plan"))
				.collect();
			assert_eq!(reference, after, "a batch run changed what the reference path answers");
			let replayed: Vec<_> = first.candidates.iter().map(|entry| entry.outcome.clone()).collect();
			assert_eq!(replayed, after);
		}
	}

	/// Every branch's charged work must equal what the reference charges beyond its
	/// own prefix replay — the accounting half of the equivalence claim, checked
	/// against the reference's own counter rather than asserted from the batch side.
	#[cfg(feature = "backend-bench")]
	#[test]
	fn batch_branch_charges_equal_the_reference_charge_above_the_prefix() {
		let plan = ValidatedPlan::new(discriminating_plan()).expect("fixture validates");
		for prefix in [&[] as &[&str], &["A"][..]] {
			let batch = probe_batch_consumability(&plan, prefix).expect("valid plan");
			let mut expected_total = 0usize;
			for entry in &batch.candidates {
				let (_outcome, reference_charged) =
					probe_consumability_measured(&plan, prefix, entry.atom.clone());
				assert!(
					reference_charged >= batch.work.prefix_charged,
					"a single probe cannot charge less than the shared prefix replay"
				);
				expected_total += reference_charged - batch.work.prefix_charged;
				assert_eq!(
					entry.charged,
					reference_charged - batch.work.prefix_charged,
					"branch charge disagrees with the reference for {:?} at {prefix:?}",
					entry.atom
				);
			}
			assert_eq!(batch.work.branch_charged, expected_total);
		}
	}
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
