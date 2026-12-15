//! Execution of a validated immutable ELR plan with fresh per-input state.
//!
//! # Scientific attribution
//!
//! The stack-candidate mechanism this executor runs is Breveglieri's canonical ELR(1)
//! vector-stack parser: Luca Breveglieri, *Parsing Methods Streamlined*, 2013,
//! arXiv:1309.7584 — specifically that the per-origin lookahead `rho` is a subset of the
//! grouped-pilot lookahead `pi` (§2.5, pp. 23–26), and that each candidate records the
//! vector-stack frame where its current handle began (Algorithm 3.11's origin index, the
//! paper's `elemid`). Correspondence class: **faithful implementation** of that ELR(1)
//! candidate/origin mechanism. Each runtime `Candidate` is the triple *(node, `rho`,
//! origin)*; `rho ⊆ pi` is enforced by whole-subset admission (admitting each atom of
//! `rho` against `pi` one at a time does *not* admit the set — all of it must be in `pi`,
//! see `pi_contains`), so a reduction restores the caller at `origin` with arity
//! `stack_top − origin`. Distinct origins converging on one grouped node therefore stay
//! disjoint, and variable-length handles restore exactly. Plan-local node/terminal ids
//! never collapse `(node, rho, origin)` into a node-level set, and the exact `rho` is
//! never replaced by a static `pi`.
//!
//! Two mechanisms are the executor's own and are **not** attributed to the paper: the
//! exact-configuration nullable-cycle guard below (the published algorithm takes closure
//! finiteness from the origin index; the hash-bucketed, exact-equality guard is a
//! defensive invariant that rejects a crafted self-recursive configuration independently
//! of that bookkeeping), and the deferred capture / replay-and-batch probe entry points.
//!
//! # The nullable-cycle guard
//!
//! The executor's only progress guarantee is structural: a step either consumes
//! a terminal (a shift) or must change the stack. A nullable reduction that
//! restores the stack to a configuration the executor has already acted on is
//! therefore indistinguishable from progress by local inspection, so the
//! executor records the configuration it is about to act on and rejects a repeat
//! as [`ParseErrorKind::NullableReductionCycle`] instead of looping.
//!
//! A configuration is the pair *(lookahead atom, complete frame stack)*. The
//! stack is hashed into a chain digest so bucketing is O(1) instead of
//! O(stack depth) per comparison, but a bucket hit is confirmed with exact frame
//! equality: a digest can accelerate the cycle check and can never decide
//! semantic equality by itself. Two different stacks that happen to share length
//! and digest are therefore not conflated.
//!
//! # The two snapshot policies and why they are equivalent
//!
//! `SNAPSHOT_ON_SHIFT` selects when a configuration is recorded.
//!
//! * `false` — production. A snapshot is recorded only before a step that cannot
//!   consume input.
//! * `true` — the benchmark-only reference path
//!   ([`parse_with_full_snapshot_guard`] and its profiled variant), i.e. the
//!   pre-specialization behavior that recorded a snapshot before every step.
//!
//! Equivalence argument: a successful shift clears the guard table
//! (`seen.clear()`) before the loop reads the next token, and the fresh-lookahead
//! branch clears it again. So a snapshot taken *on* a shift step is discarded by
//! the end of that same step and can never be consulted by a later `insert`.
//! Removing it therefore changes the table contents only during the shift step
//! itself, and the table is empty at the start of the next step under both
//! policies. Every later snapshot, every `insert` result, and hence every control
//! decision, returned error and emitted event is identical; the difference is
//! confined to the counters that count the snapshots themselves.
//!
//! Boundaries of that argument, which is why the gate exists:
//!
//! * It relies on the shift *completing* its clearing step. A shift-range code
//!   can still fail after the guard point (no candidate flow for the shifted
//!   symbol, no token to commit); under the reference policy that failing step
//!   was already recorded. The outcome is still identical because the table is
//!   dropped with the parse, but it is identical for the return-immediately
//!   reason, not the cleared-window reason.
//! * Only a real shift may skip a snapshot. `successful_shift` therefore tests
//!   the atom as well as the action-code range: an EOF or unknown-terminal column
//!   can carry a shift-range code that the executor does not take as a shift, and
//!   skipping there would drop evidence the cycle check does need.
//! * The argument does not extend to reductions, accept attempts or failures.
//!   Those keep snapshots unconditionally: the cycle that the guard exists to
//!   catch is built from them, including a cycle entered *after* a consuming
//!   shift — the window is fresh at that point and the following non-consuming
//!   steps re-populate it, which is exactly the case the differential gate has to
//!   keep detecting under the production policy.
//!
//! # Diagnostic counters
//!
//! `PROFILE` is a second, independent const generic: `profile_add!`/`profile_max!`
//! compile the updates away entirely when it is false, so the production entry
//! point keeps the shape it had before counting existed. The counters are
//! physical-operation counts, never timings, and must not be reported as
//! measurements. `no_progress_snapshot_*` deliberately differ between the two
//! snapshot policies — that difference is the observable signature of the
//! specialization, not a discrepancy — while
//! `no_progress_snapshot_digest_final`/`_state_final` name the last configuration
//! the guard actually compared. Under the production policy that is the deepest
//! non-consuming step, not the final step of the parse.
use crate::recognizer::{
	ExecutionPlan, ExecutionPlanInput, FailureCandidate, FailureContext, FailureOutcome,
	NoTokenCause, ObservedAtom, ParseError, ParseErrorKind, RuntimeEvent, RuntimeLookahead,
	RuntimeObserver, RuntimePlan, RuntimeSymbol, RuntimeTokenSource,
};
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

macro_rules! profile_add {
	($profile:ident, $field:ident, $amount:expr) => {
		if PROFILE {
			$profile.$field += $amount;
		}
	};
}

macro_rules! profile_max {
	($profile:ident, $field:ident, $amount:expr) => {
		if PROFILE {
			$profile.$field = $profile.$field.max($amount);
		}
	};
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum ControlAtom {
	Terminal(u32),
	EndOfInput,
	UnknownTerminal,
}

/// Exact dynamic identity is `(physical node, rho, origin)`: static `pi` is only
/// the state-level envelope, while `rho` controls reduction eligibility and the
/// origin names the caller stack frame that a reduction must restore.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Candidate {
	node: u32,
	rho: BTreeSet<ControlAtom>,
	origin: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Frame {
	state: u32,
	candidates: Arc<[Candidate]>,
	candidate_hash: u64,
}

impl Frame {
	fn new(state: u32, candidates: Vec<Candidate>) -> Self {
		let mut hasher = std::collections::hash_map::DefaultHasher::new();
		candidates.hash(&mut hasher);
		Self { state, candidates: candidates.into(), candidate_hash: hasher.finish() }
	}
}

impl Hash for Frame {
	fn hash<H: Hasher>(&self, hasher: &mut H) {
		self.state.hash(hasher);
		self.candidate_hash.hash(hasher);
	}
}

/// Progress snapshots hash the persistent stack prefix in O(1), then use exact
/// frame equality inside a collision bucket. A digest can accelerate cycle
/// checks but can never decide semantic equality by itself.
#[derive(Default)]
struct NoProgressConfigurations {
	buckets: HashMap<u64, Vec<ConfirmedConfiguration>>,
}

/// One confirmed no-progress configuration. The `Arc` shares a complete immutable
/// snapshot if that snapshot is cloned, but insertion below constructs it from
/// `stack.to_vec()`: each new snapshot copies the entire active frame vector, so
/// extending stacks do re-copy their common prefixes.
type ConfirmedConfiguration = (ControlAtom, Arc<[Frame]>);
impl NoProgressConfigurations {
	fn clear(&mut self) { self.buckets.clear(); }

	fn insert(&mut self, atom: &ControlAtom, stack: &[Frame], stack_digest: u64) -> bool {
		let mut hasher = std::collections::hash_map::DefaultHasher::new();
		atom.hash(&mut hasher);
		stack.len().hash(&mut hasher);
		stack_digest.hash(&mut hasher);
		let bucket = self.buckets.entry(hasher.finish()).or_default();
		if bucket
			.iter()
			.any(|(prior_atom, prior_stack)| prior_atom == atom && prior_stack.as_ref() == stack)
		{
			return false;
		}
		bucket.push((*atom, Arc::from(stack.to_vec())));
		true
	}
}

fn next_stack_digest(prefix: u64, frame: &Frame) -> u64 {
	let mut hasher = std::collections::hash_map::DefaultHasher::new();
	prefix.hash(&mut hasher);
	frame.hash(&mut hasher);
	hasher.finish()
}

// Test-only evidence for the deferral contract: counts owned public failure
// evidence materializations (CaptureTrail::materialize) on this thread. The
// recognition loop never touches this counter; the count distinguishes the two
// phases of capture — observation during the run is unowned in-flight state,
// and only the rejection-time build is an owned FailureContext construction.
//
// Thread-local because the tests pinning the count share a thread pool with the
// rest of the suite: a global counter would make per-run deltas nondeterministic
// under parallel test execution, while parsing is synchronous and always
// materializes on the calling thread. (A line comment, not a doc comment: this
// documents a `thread_local!` macro invocation, which rustdoc will not render.)
#[cfg(test)]
thread_local! {
	static MATERIALIZED_FAILURE_CONTEXTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// This thread's owned-evidence materialization count. Test-only.
#[cfg(test)]
pub(in crate::recognizer) fn materialized_failure_contexts() -> usize {
	MATERIALIZED_FAILURE_CONTEXTS.with(|counters| counters.get())
}

/// One typed internal capture site, recorded during recognition and materialized
/// once at rejection.
///
/// The two variants replace the implicit assumption that every parse error names
/// the same frame as the last recorded decision. A decision failure names the
/// frame the executor acted from, with the atom it could not act on; an
/// acquisition failure names the frame the executor holds when lookahead
/// acquisition failed, before any atom existed. The eager slot this replaced
/// could not express the second case without emitting the stale prior-token
/// context of the last decision — a context that would name an atom the
/// executor never observed at the failing boundary.
enum CaptureRecord {
	/// A control decision: `state` acted on `atom`, with the frame's dynamic
	/// candidates shared by handle. The `Arc` clone is a pointer copy, never a
	/// per-candidate or per-rho copy of the evidence.
	Decision { state: u32, candidates: Arc<[Candidate]>, atom: ControlAtom },
	/// Lookahead acquisition failed before any decision: no atom was observed,
	/// so the record carries no atom. The coordinates are the frame the executor
	/// actually holds at the failing acquisition.
	Acquisition { state: u32, candidates: Arc<[Candidate]> },
}

/// The in-flight capture state of the deferred-materialization policy.
///
/// Capture has two phases with different costs. **Observation** (during the
/// run): each decision appends its plan-bound state coordinate to `boundaries`
/// and replaces `record` with the decision's shared frame handle and observed
/// atom — amortized O(1) work per decision (one push, one `Arc` clone, one
/// overwrite), with no owned public evidence built. **Materialization** (once,
/// at rejection): [`CaptureTrail::materialize`] builds the owned
/// [`FailureContext`] exactly once — name expansion, boundary chain and
/// candidate mapping all happen there and nowhere else. A successful
/// capture-enabled parse never materializes, so it pays zero owned
/// failure-evidence construction; the old eager slot instead rebuilt the whole
/// owned context on every step, cloning the cumulative boundary chain and
/// mapping every candidate on each of them.
struct CaptureTrail {
	/// Payload identity stamped at construction from the one authority
	/// (`selected_payload_digest`), carried to materialization unchanged: it
	/// records which plan this executor was started on, and a later failing
	/// re-entry must not dilute or re-derive it.
	bound: crate::recognizer::ArtifactDigest,
	/// Decisions visited since the last committed shift, in order. Exactly the
	/// public `boundary_states` at materialization. One owned vector for the
	/// whole run; materialization takes it out once (`mem::take`) instead of
	/// cloning it per step.
	boundaries: Vec<u32>,
	/// The most recent capture-site record, or `None` when no site has fired
	/// yet (no decision taken, no acquisition failure).
	record: Option<CaptureRecord>,
}

impl CaptureTrail {
	fn record(&mut self, record: CaptureRecord) { self.record = Some(record); }

	/// Builds the owned public failure evidence exactly once, from the
	/// in-flight observation. Returns `None` when no capture site fired: no
	/// executed failure can reach that state (every error returned by `run`
	/// follows a capture site in the same iteration), so `None` here means the
	/// run never started — a plan rejected before execution — and no evidence
	/// exists to build.
	///
	/// The unknown-terminal spelling is read here, only when the evidence is
	/// actually built, instead of at every decision step. That is safe because
	/// the failing token was never consumed: a decision on an unknown terminal
	/// is always the last step of the run, and no mutating source operation
	/// happens between that decision and materialization — error construction
	/// only reads spans and locations — so the same unconsumed token is still
	/// at the head of the source when this peek reads it.
	fn materialize(
		mut self,
		plan: &RuntimePlan,
		tokens: &mut dyn RuntimeTokenSource,
	) -> Option<FailureContext> {
		let record = self.record.take()?;
		#[cfg(test)]
		MATERIALIZED_FAILURE_CONTEXTS.with(|counters| counters.set(counters.get() + 1));
		let (state_id, observed, candidates) = match record {
			CaptureRecord::Decision { state, candidates, atom } => {
				let spelling = matches!(atom, ControlAtom::UnknownTerminal)
					.then(|| tokens.peek().map(str::to_owned))
					.flatten();
				(state, observed_atom(plan, atom, spelling), candidates)
			}
			CaptureRecord::Acquisition { state, candidates } => {
				(state, ObservedAtom::NoToken, candidates)
			}
		};
		Some(FailureContext {
			state_id,
			observed,
			// The one owned vector of the whole run, taken out exactly once.
			boundary_states: std::mem::take(&mut self.boundaries),
			candidates: candidates
				.iter()
				.map(|candidate| FailureCandidate {
					node: candidate.node,
					// An unknown terminal can never enter a rho set: rho is seeded from
					// authored terminal names and end-of-input only, so this mapping is
					// total for every atom the executor can actually carry.
					rho: candidate
						.rho
						.iter()
						.filter_map(|atom| match atom {
							ControlAtom::Terminal(id) => plan
								.dispatch
								.terminals
								.get(*id as usize)
								.map(|name| RuntimeLookahead::Terminal(name.clone())),
							ControlAtom::EndOfInput => Some(RuntimeLookahead::EndOfInput),
							// The unknown atom has no named expectation to report.
							ControlAtom::UnknownTerminal => None,
						})
						.collect(),
				})
				.collect(),
			bound: self.bound,
		})
	}
}

/// Executes a runtime input adapter with fresh per-parse state.
///
/// Untrusted plans are revalidated because their public fields may have changed
/// since decoding. A [`crate::recognizer::ValidatedPlan`] carries validation forward for immutable
/// repeated-use plans; built and decoded plans share this same engine.
pub fn parse<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	// Production execution always selects the non-consuming snapshot policy.
	// A benchmarking feature must not change the behavior of the ordinary
	// entry point; the reference policy is reachable only through the
	// explicitly named `parse_with_full_snapshot_guard` entries below.
	//
	// One selector call per logical execution. Every entry point captures
	// `plan.execution_input()` once at its own boundary and threads the captured
	// [`ExecutionPlanInput`] into the helpers; `ExecutionPlan` is publicly
	// implementable with `&self` and interior mutability, so a second call could
	// return a different plan than the first and bind one plan's identity to
	// another plan's execution.
	let selected = plan.execution_input();
	parse_impl::<false, false, false>(selected, tokens, observer, None).0
}

/// Executes a plan and, if it fails, returns the failing configuration.
///
/// The parse result is identical to [`parse`], including observer events and guard
/// behavior; the only difference is that this entry point compiles the
/// failure-capture trail. Capture is deferred: during recognition the run keeps
/// cheap in-flight observation — plan-bound decision coordinates, a shared
/// handle to each failing frame's dynamic candidates, and one mutable boundary
/// vector — and materializes the owned public [`FailureContext`] exactly once,
/// at rejection. A successful capture-enabled parse performs zero owned
/// failure-evidence materializations; a single ordinary rejection performs at
/// most one. That is bounded observation work the recognition entry point never
/// pays, and it replaces the eager per-step owned-evidence construction this
/// entry used to carry.
///
/// `failure` is present when the executor ran and failed. It is absent
/// on success and also when the plan was rejected before any configuration existed;
/// that case is a plan defect, reported by `result`. Plan defects here are structural
/// invalidity *and* undeployable size: because every returned failure carries a payload
/// identity, this entry point refuses the plans whose identity cannot exist (see the
/// construction guard in `ValidatedPlan::new`) instead of executing them unstamped.
pub fn parse_with_failure_context<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> FailureOutcome {
	// The capture entry point promises a failure bound to a payload identity, so it
	// admits exactly the plans whose identity it can derive: a hand-built plan that
	// is structurally valid yet exceeds the artifact deployment limits (the dense
	// dispatch tables grow as states x symbols) has no payload identity —
	// `ValidatedPlan::new` refuses the same plans at construction — and is refused
	// here before execution rather than run into an unstappable stamp. Recognition
	// entry points, which need no identity, still execute such plans after
	// structural validation; validated handles and decoded artifacts can never
	// reach this refusal.
	// One selection for the whole logical execution, captured before any phase can
	// observe a different answer than the phases around it. This entry point has
	// three consumers of the selection — the payload identity bound into the
	// context, the recognition run, and the plan whose tables name-expand the
	// captured coordinates — and each of them must see the *same* input. Reading
	// the selector three times would not be one authority even though it is one
	// method: `ExecutionPlan::execution_input` takes `&self` and is publicly
	// implementable, so an implementation holding a `Cell` (an ordinary stateful
	// adapter that drifts, not an adversary) can answer A, B, A — stamping A's
	// payload digest, recognizing B's tables and expanding A's names, which
	// attributes B's rejection to A whenever the two plans share a coordinate
	// shape. Threading one captured value is what makes "the plan recorded is the
	// plan that ran" a property of the code path rather than of the caller.
	let selected = plan.execution_input();
	let bound = match selected_payload_digest(selected) {
		Ok(bound) => bound,
		Err(_) => {
			return FailureOutcome {
				result: Err(error(
					// The raw view names the exact bound and section; a validated
					// handle cannot reach this arm at all (construction proved the
					// payload encodable), so its wording stays generic.
					ParseErrorKind::Internal(format!(
						"invalid runtime plan: {}",
						match selected {
							crate::recognizer::ExecutionPlanInput::Unvalidated(raw) =>
								raw.deployability_diagnostic(),
							crate::recognizer::ExecutionPlanInput::Validated(_) =>
								"validated handles cannot carry an undeployable payload".to_owned(),
						}
					)),
					None,
					0,
					vec![],
				)),
				failure: None,
			};
		}
	};
	// The trail is the in-flight observation only: the identity stamp is read off
	// the exact execution input this run selects — never from a second,
	// independently supplied source that could name a different plan than the one
	// that executes — and it is carried unchanged to materialization.
	let mut trail = CaptureTrail { bound, boundaries: Vec::new(), record: None };
	let (result, _profile) =
		parse_impl::<false, false, true>(selected, tokens, observer, Some(&mut trail));
	// Materialize the owned public evidence exactly once, and only on rejection.
	// On success no owned FailureContext is ever constructed — the run paid only
	// the cheap in-flight observation. The plan used for name expansion is the
	// input captured above, i.e. the one `parse_impl` ran, so the trail's
	// coordinates are expanded by the tables that produced them; for an
	// unvalidated plan it is only ever *used* when a capture site fired, which
	// implies the run executed, which implies validation succeeded.
	let executed = match selected {
		ExecutionPlanInput::Validated(validated) => validated.as_plan(),
		ExecutionPlanInput::Unvalidated(raw) => raw,
	};
	let failure = match &result {
		Ok(()) => None,
		Err(_) => trail.materialize(executed, tokens),
	};
	FailureOutcome { result, failure }
}

/// The payload identity of an already-captured execution input.
///
/// Taking the input as an argument, rather than the [`ExecutionPlan`] to select
/// from, is the point: provenance still derives from the selection itself — the
/// caller has no way to name a plan here that it did not also hand to
/// recognition — while the selector is consulted exactly once per execution.
/// `ValidatedPlan` answers from its cached digest (O(1)); the unvalidated view
/// re-derives it with one serialization and hash pass, acceptable because only
/// the failure-capturing entry point asks, never the recognition loop.
fn selected_payload_digest(
	selected: ExecutionPlanInput<'_>,
) -> Result<crate::recognizer::ArtifactDigest, crate::recognizer::ArtifactError> {
	match selected {
		// The validated handle's cached digest exists because construction proved the
		// payload encodable; the raw view re-derives it and can therefore report the
		// one refusal this entry point must surface before executing.
		crate::recognizer::ExecutionPlanInput::Validated(validated) => Ok(validated.payload_digest()),
		crate::recognizer::ExecutionPlanInput::Unvalidated(raw) => raw.payload_digest(),
	}
}

// Each benchmark entry below is a separate logical execution and therefore
// performs exactly one selection, like the production entries: the selection is
// handed to `parse_impl` at the boundary instead of being re-consulted inside it,
// so a differential run between policies compares the same plan under both.
#[cfg(feature = "backend-bench")]
pub fn parse_profiled<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> (Result<(), ParseError>, crate::recognizer::RuntimeProfile) {
	// Same production policy as `parse`; profiling changes observation, not
	// execution semantics.
	parse_impl::<true, false, false>(plan.execution_input(), tokens, observer, None)
}

/// Benchmark-only entry point naming the production policy explicitly, so a
/// differential probe can compare both policies in one process. `parse`
/// always uses this policy; the explicit name exists for symmetry with the
/// reference-policy entries, not because the default is configurable.
#[cfg(feature = "backend-bench")]
pub fn parse_with_non_consuming_snapshot_guard<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	parse_impl::<false, false, false>(plan.execution_input(), tokens, observer, None).0
}

#[cfg(feature = "backend-bench")]
pub fn parse_profiled_with_non_consuming_snapshot_guard<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> (Result<(), ParseError>, crate::recognizer::RuntimeProfile) {
	parse_impl::<true, false, false>(plan.execution_input(), tokens, observer, None)
}

/// Benchmark-only reference path that records a guard snapshot after every
/// operation, including consuming shifts. Compare it with the production policy
/// only when validating the shift-snapshot specialization; production parsing
/// always uses the non-consuming guard.
#[cfg(feature = "backend-bench")]
pub fn parse_with_full_snapshot_guard<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	parse_impl::<false, true, false>(plan.execution_input(), tokens, observer, None).0
}

#[cfg(feature = "backend-bench")]
pub fn parse_profiled_with_full_snapshot_guard<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> (Result<(), ParseError>, crate::recognizer::RuntimeProfile) {
	parse_impl::<true, true, false>(plan.execution_input(), tokens, observer, None)
}

/// Speculative replay of one already-validated plan under a replay control.
///
/// Probe support only: [`crate::recognizer::probe`] validates the plan first so an invalid
/// plan becomes a typed refusal there rather than an executor-internal parse
/// error, and this entry then executes the same deployed executor over the
/// borrowed replay source. The replay halts at the candidate's commit and
/// refuses on budget exhaustion instead of fabricating an end-of-input after
/// it, and it never touches an observer: a speculative path fires no semantic
/// action. The public entries keep their own validation contract; this is
/// deliberately not one of them.
/// Prefix replay of a batch probe: the same executor run with the closed-prefix
/// stop armed (`BATCH = true`) and no commit stop. It answers one thing: whether the
/// whole prefix replays successfully, and if so what configuration it reached.
///
/// Returns [`ReplayRun::PreparedBoundary`] when every prefix token committed and the
/// last one's shift completed, or the same `Refused`/`Rejected` outcomes a
/// single-atom replay produces — for a batch, those are facts about the prefix, which
/// every candidate atom inherits.
/// Executes one parse while capturing closed-boundary checkpoints.
///
/// **Contract.** A successful call leaves one checkpoint per closed boundary of the run
/// in `capture`, in committed-prefix order starting at the seed, and has consumed the
/// whole token source. A rejected call reports a typed [`CheckpointRunError`] — a parse
/// rejection of the tokens, a work-budget exhaustion, or a capture built for a different
/// plan than the one being run — and a run that recognized anything leaves every boundary
/// captured before its refusal in place. The three refusals say different things and
/// never overlap: the first is about the tokens, the second about the budget, the third
/// about the pair of inputs, taken before a token is looked at.
/// Nothing is materialized unless `capture` asks for it, so the cost of the route is
/// bounded by the capture policy, not by how many boundaries the run passes.
///
/// **Evidence for the boundary invariant** (executed): every checkpoint this returns is
/// a complete continuation configuration — resuming at it with the token source
/// positioned at `committed_tokens` reproduces a fresh full parse of the same tokens, in
/// verdict and in event tail, and at the seed reproduces its whole event sequence. That
/// differential runs against a real compiled artifact in `crate::oracle::correspondence`
/// and against this module's own plan fixtures in its tests.
///
/// **Limitations.** Restart, not sublinear recovery: a resumed run replays the whole
/// remaining suffix, and no bound on that work is claimed or measured here. Positional
/// alignment of `tokens` with `committed_tokens` is the caller's obligation and is not
/// checkable from inside the executor. There is no public entry point, no artifact
/// format and no edit wiring for this route, so it is exercised only as in-crate
/// machinery.
///
/// Internal mechanism, not an entry point any consumer reaches: there is no public
/// facade, no artifact format and no incremental-edit wiring for this yet, and the
/// phase it implements is *restart from a checkpoint* — a resume may replay the whole
/// remaining suffix, so no sublinear claim is made or verified here.
///
/// The run is the replay-shaped one (`REPLAY = true`) because a closed boundary is
/// *named* by the number of tokens committed to reach it, and that counter lives in
/// [`ReplayControl`]; `BATCH = false`, so no closed-prefix stop is armed and nothing
/// halts early, while `budget` keeps the run resource-bounded. `stop_after_bumps` is
/// cleared for the same reason: a checkpoint run parses to the end. The recognition
/// decisions are the same loop's — the armed counters observe the run, they do not
/// steer it — and that equivalence is tested against an ordinary
/// [`parse`] over the same tokens rather than assumed.
///
/// The plan must already be validated, as in [`run_replay`]: a checkpoint is a
/// statement about a plan's states, so an invalid plan is a caller error here, not a
/// [`ParseError`] this entry invents.
pub(crate) fn run_checkpoints(
	plan: &RuntimePlan,
	tokens: &mut dyn RuntimeTokenSource,
	capture: &mut CheckpointCapture,
	budget: usize,
) -> Result<(), CheckpointRunError> {
	// A checkpoint's stamp is taken from the capture, so the run that fills the capture
	// must be the run the capture was built for: otherwise the boundaries published would
	// name one plan's states under another plan's identity, and a later resume would
	// refuse a boundary its own run produced. One payload digest per call, taken before
	// any recognition work, is what makes that ordering hold; the refusal is a caller
	// error about two mismatched inputs, not a parse result and not a resource fact.
	let plan_digest = match plan.payload_digest() {
		Ok(digest) => digest,
		Err(_) => return Err(CheckpointRunError::CapturePlanMismatch),
	};
	if plan_digest != capture.plan_digest {
		return Err(CheckpointRunError::CapturePlanMismatch);
	}
	let mut profile = crate::recognizer::RuntimeProfile::default();
	let mut observer: Option<&mut dyn RuntimeObserver> = None;
	let mut control =
		ReplayControl { stop_after_bumps: None, batch_boundary: None, budget, charged: 0, commits: 0 };
	match run::<false, false, false, false, true, true>(
		plan,
		tokens,
		&mut observer,
		&mut profile,
		None,
		Some(&mut control),
		Some(capture),
	) {
		ReplayRun::Accepted => Ok(()),
		ReplayRun::Rejected(error) => Err(CheckpointRunError::Parse(error)),
		ReplayRun::Refused => Err(CheckpointRunError::ResourceExhausted),
		ReplayRun::PreparedBoundary(_) | ReplayRun::PausedConsumed => {
			unreachable!("a checkpoint run arms neither the batch stop nor a commit stop")
		}
	}
}

/// Resumes recognition from a closed-boundary checkpoint, consuming the rest of
/// `tokens` and running to acceptance or rejection.
///
/// `tokens` must be positioned at the boundary, i.e. have committed exactly
/// `checkpoint.committed_tokens()` tokens; the executor cannot check that, because
/// aligning a token sequence is acquisition, not state restoration. Resuming from a
/// source at a different position is not detected here — it is a caller error that
/// produces a parse result over a different token sequence, which is precisely why the
/// checkpoint publishes its token index instead of the caller guessing one.
///
/// What the resume restores is the frame stack and its digest chain; the lookahead
/// slot starts empty and the cycle guard starts empty, which is the loop's own state at
/// a closed boundary and therefore exact rather than approximated. No seed prologue
/// runs — the boundary's stack already holds the seed frame with its closure already
/// activated — so the resumed work is the suffix work alone.
///
/// Refusal is total and typed (see [`CheckpointRefusal`]): the plan's payload identity
/// is compared first, because every node index below the top frame is a plan
/// coordinate; a checkpoint whose digest chain does not pair one digest per frame is
/// refused rather than repaired. Nothing about a refusal says anything about the
/// input's syntax, which is why it is not a [`ParseError`].
///
/// **Contract.** Either the restored configuration runs to acceptance or rejection and
/// reports it in [`ResumeRun`], or the call refuses with a typed [`CheckpointRefusal`]
/// before a token is looked at. A refusal never fabricates a result and never reports a
/// syntax verdict; a rejection emits the same closing [`RuntimeEvent::Failed`] a full
/// parse emits, so a consumer driving a resumed run sees one observation alphabet rather
/// than two.
///
/// **What is restored, exactly** (source-observation): the frame stack and its digest
/// chain, both taken by value from the boundary; an empty lookahead slot; and a fresh
/// per-run cycle guard. That is the loop's own configuration at a closed boundary, which
/// is why nothing has to be recomputed and why no seed prologue runs — the boundary's
/// bottom frame already holds the activated closure.
///
/// **Limitations.** The boundary check is a shape check, not a recomputation: a digest
/// chain that pairs one digest per frame is accepted without re-deriving the digests
/// from the frames, so a tampered chain of matching length is not detected here — pinned
/// by a test rather than prevented. This entry validates neither `plan` nor the position
/// of `tokens` — see [`run_checkpoints`]. Both of its current callers hand in a plan that
/// was already validated on the way in, and a caller holding an unvalidated plan must
/// validate it before resuming: the driver's indexing is bounds-checked, so resuming into
/// an unvalidated plan yields a wrong verdict or an `Internal` error, not memory
/// unsafety. The entry also arms no work budget, so bounding a resumed run is the
/// caller's acquisition decision. Like
/// [`run_checkpoints`], it is internal machinery with no public surface, and the
/// comparison that makes it trustworthy is the in-crate differential against a fresh full
/// parse of the same tokens.
pub(crate) fn resume_from_checkpoint(
	plan: &RuntimePlan,
	checkpoint: &ClosedCheckpoint,
	tokens: &mut dyn RuntimeTokenSource,
	mut observer: Option<&mut dyn RuntimeObserver>,
) -> ResumeRun {
	let plan_digest = match plan.payload_digest() {
		Ok(digest) => digest,
		// A plan that cannot report its own identity cannot be shown to be the plan the
		// checkpoint belongs to; refusing is the only sound answer.
		Err(_) => {
			return ResumeRun::Refused(CheckpointRefusal::InvalidBoundary {
				reason: "plan has no payload identity",
			});
		}
	};
	if plan_digest != checkpoint.plan {
		return ResumeRun::Refused(CheckpointRefusal::PlanMismatch {
			checkpoint: checkpoint.plan,
			plan: plan_digest,
		});
	}
	if checkpoint.stack.len() != checkpoint.stack_digests.len() {
		return ResumeRun::Refused(CheckpointRefusal::InvalidBoundary {
			reason: "stack digest chain does not carry one digest per frame",
		});
	}
	if checkpoint.stack.is_empty() {
		return ResumeRun::Refused(CheckpointRefusal::InvalidBoundary {
			reason: "frame stack is empty",
		});
	}
	let nonterminal_columns: HashMap<_, _> =
		plan.dispatch.nonterminals.iter().enumerate().map(|(column, rule)| (*rule, column)).collect();
	// The fork discipline of a batch branch, with the checkpoint in place of the
	// borrowed boundary: the two vectors are taken by value, the lookahead and the
	// per-run cycle guard start fresh, and the checkpoint itself stays intact so one
	// boundary can be resumed more than once (which is what makes the differential
	// against a fresh parse repeatable).
	let state = LoopState {
		stack: checkpoint.stack.clone(),
		stack_digests: checkpoint.stack_digests.clone(),
		lookahead: None,
		seen: NoProgressConfigurations::default(),
	};
	let mut profile = crate::recognizer::RuntimeProfile::default();
	// All capability flags off, no replay control: the resumed run is the ordinary
	// executor over the remaining tokens, not a probe, so it charges nothing and can
	// neither pause nor refuse for budget.
	match recognize::<false, false, false, false, false, false>(
		plan,
		tokens,
		&mut observer,
		&mut profile,
		None,
		None,
		&nonterminal_columns,
		state,
		None,
	) {
		ReplayRun::Accepted => ResumeRun::Accepted,
		ReplayRun::Rejected(error) => {
			// The closing event of a rejected run belongs to the entry, not to the
			// loop: `parse_impl` reports `Failed` for every rejection it hands back, and
			// a resumed run is an entry of its own. Emitting it here is what makes the
			// observation alphabet of a resumed run identical to that of a full parse of
			// the same tokens — a consumer driving an incremental edit must not lose the
			// failure event merely because recognition started mid-sequence.
			if let Some(observer) = observer.as_mut() {
				observer.on_event(RuntimeEvent::Failed { kind: error.kind.clone() });
			}
			ResumeRun::Rejected(error)
		}
		ReplayRun::PreparedBoundary(_) | ReplayRun::PausedConsumed | ReplayRun::Refused => {
			unreachable!("a resumed run arms no batch stop, no commit stop and no work budget")
		}
	}
}

/// Why a checkpointing run did not produce a completed parse.
#[derive(Debug)]
pub(crate) enum CheckpointRunError {
	/// The parse itself rejected; the checkpoints kept up to that point are still
	/// valid boundaries of the run that produced them.
	Parse(ParseError),
	/// The run exhausted its work budget before the end of input. This is a resource
	/// fact about that run, never a syntax statement: the caller's fallback is an
	/// ordinary unbudgeted parse, and checkpoints already captured are unaffected.
	ResourceExhausted,
	/// The capture was built for a different plan than the one the run executed, so it
	/// was filled with nothing at all. A checkpoint names states of one plan, and a
	/// boundary recorded under a second plan's identity would be refused by the very
	/// check that keeps a resume honest; refusing the mismatched pair up front keeps the
	/// stamp a fact of the run instead of an accident of the call.
	CapturePlanMismatch,
}

pub(in crate::recognizer) fn run_replay_prefix<'plan>(
	plan: &'plan RuntimePlan,
	tokens: &mut dyn RuntimeTokenSource,
	control: &mut ReplayControl,
) -> ReplayRun<'plan> {
	let mut profile = crate::recognizer::RuntimeProfile::default();
	let mut observer: Option<&mut dyn RuntimeObserver> = None;
	run::<false, false, false, true, true, false>(
		plan,
		tokens,
		&mut observer,
		&mut profile,
		None,
		Some(control),
		None,
	)
}

pub(in crate::recognizer) fn run_replay<'plan>(
	plan: &'plan RuntimePlan,
	tokens: &mut dyn RuntimeTokenSource,
	control: &mut ReplayControl,
) -> ReplayRun<'plan> {
	let mut profile = crate::recognizer::RuntimeProfile::default();
	let mut observer: Option<&mut dyn RuntimeObserver> = None;
	// `BATCH = false`: a single-atom replay has no batch boundary, so the
	// `PreparedBoundary` variant is structurally unreachable on this path and the
	// probe's reference behaviour is exactly what it was before batch probing.
	run::<false, false, false, false, true, false>(
		plan,
		tokens,
		&mut observer,
		&mut profile,
		None,
		Some(control),
		None,
	)
}

/// Speculative branch of a batch probe: one candidate atom explored from a
/// prepared closed-prefix boundary.
///
/// The branch runs the *same* `recognize` loop body the single-atom replay runs,
/// entered with the exact executor state the boundary carries, and never re-reads the
/// prefix. Two exits are structurally absent here: the seed prologue is skipped (the
/// boundary's stack already holds the seed frame, and its closure activation is
/// already in the boundary's charge), and the batch stop cannot fire on a branch — a
/// branch stops at the candidate's commit, exactly as the reference's single replay
/// over `prefix ++ candidate` does, and the branch's control arms no batch boundary.
///
/// Accounting matches the reference *and* enforces the batch's total: the branch's
/// control starts from the boundary's prefix charge plus `running_charged`, the
/// continuation work every earlier branch of the same call already spent. The prefix
/// work is never re-charged, while the steps and closure activations this branch
/// executes are charged against the call's one budget — so branch `k` runs out where
/// prefix, earlier branches and its own work together exceed it, which is what makes a
/// batch budget bound one *call* rather than one atom.
///
/// `running_charged` is the sum of what earlier branches reported, and it can only
/// raise this branch's starting charge, never lower it. Callers check the fork's own
/// fit first ([`BatchBoundary::fork_fits`]), so a branch whose fixed fork cost no
/// longer fits the running total is refused before this function is reached and before
/// its snapshot is built.
///
/// Probe support only, with the same validation precondition as [`run_replay`]: the
/// boundary names the plan it was prepared against and the branch requires that plan,
/// so no plan swap can run a foreign stack.
pub(in crate::recognizer) fn run_batch_branch<'plan>(
	boundary: &BatchBoundary<'plan>,
	tokens: &mut dyn RuntimeTokenSource,
	budget: usize,
	running_charged: usize,
	stop_after_bumps: Option<usize>,
) -> BranchOutcome<'plan> {
	// The cumulative start: what the whole call has already paid before this branch.
	let start_charged = boundary.prefix_charged.saturating_add(running_charged);
	let mut control = ReplayControl {
		stop_after_bumps,
		batch_boundary: None,
		budget,
		charged: start_charged,
		commits: boundary.prefix_commits,
	};
	let plan = boundary.plan();
	let mut profile = crate::recognizer::RuntimeProfile::default();
	let mut observer: Option<&mut dyn RuntimeObserver> = None;
	let nonterminal_columns: HashMap<_, _> =
		plan.dispatch.nonterminals.iter().enumerate().map(|(column, rule)| (*rule, column)).collect();
	// The branch's own starting state: the boundary's stack and digest chain forked
	// by value, with a fresh lookahead slot and a fresh cycle guard — nothing
	// per-atom enters the shared boundary. The frame clone shares each frame's
	// candidate set by `Arc` handle, and that is exact, not an optimization: the
	// loop never mutates a frame's candidate set in place, it builds a new vector
	// for every new frame, so a shared set can never be written through by one
	// branch and observed by another or by the boundary. A change that started
	// mutating a frame's candidates in place would have to make this fork copy
	// them.
	let state = LoopState {
		stack: boundary.stack().clone(),
		stack_digests: boundary.stack_digests().clone(),
		lookahead: None,
		seen: NoProgressConfigurations::default(),
	};
	// `BATCH = false`: a branch never arms the closed-prefix stop, so it can only
	// end as the reference's continuation can — acceptance, a commit stop, a typed
	// rejection or a budget refusal.
	// `CHECKPOINT = false`: a branch captures nothing. A branch is a speculative
	// exploration whose state is discarded at the candidate's commit, so a boundary
	// reached inside one would name a configuration nothing continues from.
	let run = recognize::<false, false, false, false, true, false>(
		plan,
		tokens,
		&mut observer,
		&mut profile,
		None,
		Some(&mut control),
		&nonterminal_columns,
		state,
		None,
	);
	BranchOutcome {
		run,
		// The branch control starts at the cumulative charge the call had already
		// reached, so the difference is exactly this candidate's own continuation work.
		charged_above_boundary: control.charged() - start_charged,
		commits: control.commits,
	}
}

/// One batch branch's result: the executor's own outcome for that candidate, the
/// work its continuation charged above everything the call had already charged, and the
/// commits it observed.
///
/// The commit counter is what classifies the branch: a candidate is consumed only
/// when the branch reached commit `prefix_commits + 1`, which is the same position
/// the reference's single replay over `prefix ++ candidate` names.
pub(in crate::recognizer) struct BranchOutcome<'plan> {
	pub(in crate::recognizer) run: ReplayRun<'plan>,
	pub(in crate::recognizer) charged_above_boundary: usize,
	pub(in crate::recognizer) commits: usize,
}

/// The outcome of one speculative replay, in the executor's own result domain.
///
/// A replay is not a parse: it runs over a borrowed replay source under a work
/// budget and a stop condition, and it answers the probe's question — was the
/// candidate consumed at the probed boundary — without fabricating anything the
/// source did not supply. The two replay-only variants exist precisely because
/// no parse outcome can express them: a consumption observed at a commit is not
/// an acceptance, and a budget refusal is not a failure.
pub(in crate::recognizer) enum ReplayRun<'plan> {
	/// The closed-prefix boundary a batch probe prepares: the executor state
	/// reached after the whole consumed prefix replayed successfully, ready to
	/// fork one branch per candidate atom. Reachable only under a batch
	/// boundary control ([`ReplayControl::for_batch`]).
	PreparedBoundary(BatchBoundary<'plan>),
	/// The replay ran to acceptance. Reachable only for the end-of-input
	/// candidate: a terminal candidate halts the replay at its commit instead.
	Accepted,
	/// The executor committed a shift that consumed the replayed token, and the
	/// replay halted at that commit — the consumption fact observed at the
	/// commit itself, not inferred from a later outcome.
	///
	/// The name is read against the token source, not as a resumable suspension:
	/// this variant has exactly one producer, the stop check that runs after
	/// `tokens.bump()` at the shift, so the source position has always advanced
	/// past the candidate by the time it is returned and the run is over rather
	/// than interruptible. There is deliberately no unconsumed-pause counterpart:
	/// a replay's only stop condition is a token commit, so the executor never
	/// halts in the middle of an action, and a probe never has to ask whether the
	/// pause consumed the candidate — `PausedConsumed` always answers yes, which
	/// is why [`crate::recognizer::probe::classify`] maps it straight to consumable.
	PausedConsumed,
	/// The replay ended in an ordinary typed parse error.
	Rejected(ParseError),
	/// The replay's work budget was exhausted before a consumption fact or a
	/// rejection: a resource refusal, never evidence about consumability.
	Refused,
}

impl<'plan> From<ParseError> for ReplayRun<'plan> {
	fn from(error: ParseError) -> Self { ReplayRun::Rejected(error) }
}

/// The closed-prefix boundary a batch probe prepares: the exact executor state
/// after a prefix replayed successfully, from which one branch per candidate atom
/// resumes the same loop.
///
/// The two vectors *are* the executor's mutable state at this point. The rest of
/// the loop's state is either per-branch by construction or immutable input. Per-branch
/// by construction: the lookahead slot is always `None` here because the shift that
/// produced this boundary cleared it right after that shift's commit, and the
/// cycle-guard table is always empty here because the loop clears it twice on the path
/// through a token — once when it acquires a fresh lookahead, once after the shift
/// commits — and at the empty-prefix boundary the table is not merely cleared but
/// never populated, since the boundary is taken before the loop's first step. Immutable
/// input: the plan, the per-run nonterminal column map and the axiom entry, which a
/// branch rebuilds rather than forks. That is what makes the fork exact: the replay has
/// no second stack representation whose contents would have to be reconstructed.
///
/// Each frame shares its dynamic candidate set (node, rho, origin) through the same
/// `Arc` the boundary holds, and that sharing is exact rather than an optimization:
/// the loop never mutates a frame's candidate set in place — it builds a new vector
/// for every new frame — so no branch can write through a shared set into the
/// boundary or into another branch. A change that started mutating a frame's
/// candidates in place would have to make the fork copy them.
///
/// The boundary is *not* a resumable public state, and deliberately carries no
/// budget: a fork re-derives its branch control from [`Self::prefix_charged`] and the
/// caller's current total budget, so an earlier prepared boundary can never be
/// replayed against a smaller budget to charge past that budget's refusal. The
/// boundary borrows the plan it was prepared against, and the branch entry requires
/// that same plan, so no probe can run the boundary on a different plan.
pub(in crate::recognizer) struct BatchBoundary<'plan> {
	/// The closed boundary itself: the plan it was prepared against plus the two
	/// vectors that *are* the executor's state there. Extracted from this type so
	/// the batch probe and the closed-boundary checkpoint share one statement of what
	/// a closed boundary holds; the probe's accounting below stays separate, because
	/// a charge total and a commit total are facts of one speculative *call*, not of
	/// a resumable configuration.
	closed: ClosedBoundary<'plan>,
	/// Work the prefix replay charged, including its seed closure activation. Each
	/// branch starts from this charge *plus everything the branches before it spent*,
	/// so the work the prefix re-validates in a branch is re-executed but never
	/// re-charged — the fork starts from the boundary charge and the call's running
	/// total, never from zero — while a branch's own reported charge stays its own
	/// continuation work. That is what makes a branch's charge equal the reference's
	/// charge above its own prefix replay whenever the budget admits the whole total.
	prefix_charged: usize,
	/// Commits the prefix replay observed. A branch inherits it so its commit
	/// counter names the candidate's commit as commit `prefix_commits + 1`, exactly
	/// as in the reference's single replay over `prefix ++ candidate`.
	prefix_commits: usize,
}

impl<'plan> BatchBoundary<'plan> {
	/// Whether one more candidate branch fits in the caller's total `budget`, given
	/// that the earlier branches of the same call already spent `running_charged`.
	///
	/// This is the cumulative rule made checkable: a branch is admissible only while
	/// prefix charge + earlier branches' charge + this fork's fixed cost still fit the
	/// one budget of the call. The answer is computed *before* any fork work — it
	/// reads this boundary's prefix charge and stack depth and the running sum, and
	/// costs the fork's fixed overhead, the charge unit alone does not count,
	/// separately: one frame clone and one digest entry per stack frame (the candidate
	/// sets are shared by `Arc` handle), plus the branch's own first charge units.
	/// Validating a fork therefore never pays for the snapshot, and a `false` answer
	/// lets the batch driver refuse that atom, and every later atom, without cloning
	/// anything, without mutating the boundary or the budget, and with nothing charged
	/// beyond the branches that actually ran: no partially forked state is reachable
	/// from a refusal.
	///
	/// The estimate is a *floor*, taken as an upper bound on the cheapest possible
	/// branch: one loop-top step unit plus the one closure unit that step charges when
	/// it reaches a shift or reduction target. The admitted inaccuracy is one unit and
	/// one direction: a branch whose first step is the shift that commits its candidate
	/// halts at that commit *before* the closure charge site, so it actually spends 1
	/// unit, and the model demands 2 — so a call whose remaining budget is exactly that
	/// one unit plus the snapshot refuses a branch that could have answered. Refusing
	/// more than strictly necessary is the safe direction, and the model is never
	/// optimistic: it does not predict a branch's continuation, so a branch this check
	/// admits can still run past the budget and report the exhaustion itself.
	///
	/// One cost is deliberately outside the model, on every replay route and not just
	/// here: a branch rebuilds the plan's per-run nonterminal column table, which is
	/// per-run setup and is never charged as recognition work — exactly as the clone's
	/// heap cost is counted only in wall time. A fork is therefore slightly more work
	/// than this check prices, uniformly, and never less.
	pub(in crate::recognizer) fn fork_fits(&self, running_charged: usize, budget: usize) -> bool {
		// A branch control starts from the cumulative charge, so what has to fit is the
		// running total plus this fork's fixed overhead.
		let branch_charge = 2;
		let snapshot_cost = 2 * self.closed.stack.len();
		self.prefix_charged.saturating_add(running_charged + branch_charge + snapshot_cost) <= budget
	}

	/// Builds a prepared boundary from the closed boundary a replay stopped at,
	/// deriving both probe-accounting fields from the control that stopped it: the
	/// charge and commit totals are read off that run, never reconstructed.
	fn prepared(closed: ClosedBoundary<'plan>, control: &ReplayControl) -> Self {
		Self { closed, prefix_charged: control.charged, prefix_commits: control.commits }
	}

	/// The frame stack the boundary reached, oldest frame first. A branch (and a
	/// resumed run) forks it by value; frames share their candidate sets by `Arc`.
	fn stack(&self) -> &Vec<Frame> { &self.closed.stack }

	/// The chained stack digests, one per frame, forked alongside the stack.
	fn stack_digests(&self) -> &Vec<u64> { &self.closed.stack_digests }

	/// The plan this boundary was prepared against; a branch must run on that plan.
	fn plan(&self) -> &'plan RuntimePlan { self.closed.plan }

	/// Work the shared prefix replay charged; a branch control starts from it, and
	/// the batch report publishes it as the batch's prefix work.
	pub(in crate::recognizer) fn prefix_charged(&self) -> usize { self.prefix_charged }

	/// Commits the prefix replay observed; a branch's candidate is consumed at
	/// commit `prefix_commits + 1`, the same position the reference's replay of
	/// `prefix ++ candidate` names.
	pub(in crate::recognizer) fn prefix_commits(&self) -> usize { self.prefix_commits }
}

/// The executor's mutable state at a **closed boundary**: the instant just after a
/// frame became part of the stack — closure, canonicalization and the digest push all
/// succeeded — and before the next token is acquired. The seed, before the loop
/// acquires anything, is the other such point, which is why the boundary index of the
/// seed is `0`.
///
/// The two vectors *are* the mutable state there; see [`LoopState`] for the pairing
/// invariant and for why the lookahead slot is `None` and the cycle-guard table empty
/// at a closed boundary, which is what lets a continuation start both fresh and
/// exactly. A frame shares its dynamic candidate set (node, rho, origin) by `Arc`, and
/// that sharing is exact rather than an optimization: the loop builds a new candidate
/// vector for every new frame and never mutates one in place, so a forked stack can
/// never be written through by one continuation and observed by another.
///
/// This is a *probe-time* view: it borrows the plan it was taken from, and both
/// consumers that keep one past the end of the run convert it into the owned
/// [`ClosedCheckpoint`]. Nothing here outlives a borrow it does not name.
struct ClosedBoundary<'plan> {
	/// The plan the boundary was reached under. A stack of frames from one plan has
	/// no meaning in another, so every consumer names the plan it belongs to.
	plan: &'plan RuntimePlan,
	/// Frame stack, oldest frame first.
	stack: Vec<Frame>,
	/// Chained stack digests, exactly one per frame.
	stack_digests: Vec<u64>,
	/// Tokens already committed at this boundary — the index of the token the next
	/// acquisition will read, and therefore the position in the token sequence a
	/// continuation must be aligned to.
	committed_tokens: usize,
}

/// Builds the boundary at a closed point, handing it to the run's checkpoint capture
/// if that run has one.
///
/// One helper for both sites because a boundary is one concept: what differs between
/// them is only how many tokens were committed to reach it. The vectors move in and
/// back out, so a run with no capture — or a capture that does not select this
/// boundary — pays no copying; the only copy is the one `CheckpointCapture::keep`
/// makes for a boundary it keeps.
fn closed_boundary_at<'plan>(
	plan: &'plan RuntimePlan,
	committed_tokens: usize,
	stack: Vec<Frame>,
	stack_digests: Vec<u64>,
	capture: Option<&mut CheckpointCapture>,
) -> ClosedBoundary<'plan> {
	let boundary = ClosedBoundary { plan, stack, stack_digests, committed_tokens };
	if let Some(capture) = capture {
		capture.keep(&boundary);
	}
	boundary
}

/// A closed boundary as an owned value: the frame stack and its digest chain, stamped
/// with the identity of the plan that produced them.
///
/// The stamp is the refusal mechanism, not decoration. A checkpoint names *states of
/// that plan*: node indices, the axiom entry, `plan.states.len()`-relative reduction
/// offsets and the terminal id mapping are all plan coordinates, so the only honest
/// thing a plan-free resume can do is refuse. Restoring a checkpoint into a different
/// plan and continuing would misinterpret every node index below the top frame as if
/// it named the new plan's states — a wrong accept or a wrong reject, which is the
/// worst failure this mechanism could have. Refusal is therefore total: no partial
/// restore, no "best effort" reuse of the prefix.
///
/// What a checkpoint deliberately does **not** carry:
///
/// * the lookahead atom and the cycle-guard table — both are empty/cleared at a closed
///   boundary by the loop's own clearing discipline, so a continuation starts them
///   fresh (see [`LoopState`]);
/// * the observer transcript — a checkpoint is a control configuration, not a record of
///   what was reported. A consumer that resumed and re-emitted its prefix would emit
///   twice, so prefix events stay entirely with the consumer;
/// * any work charge or commit total — those are facts of one speculative call (see
///   [`BatchBoundary`]), not of a configuration.
///
/// This is an internal mechanism, not a public resume API: it has no public entry
/// point, no artifact format and no incremental-edit wiring, and it makes no sublinear
/// claim. The first phase of this design is *restart from a checkpoint*, which may
/// replay the whole remaining suffix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClosedCheckpoint {
	/// Payload identity of the plan this boundary was reached under — taken from the
	/// plan the capturing run executed, never supplied by a caller, so a checkpoint
	/// cannot silently cross plan builds.
	plan: crate::recognizer::ArtifactDigest,
	/// Index in the token sequence of the next acquisition at this boundary.
	committed_tokens: usize,
	/// The frame stack, forked by value. Frames share their candidate sets by `Arc`.
	stack: Vec<Frame>,
	/// Chained stack digests, one per frame.
	stack_digests: Vec<u64>,
}

impl ClosedCheckpoint {
	/// The plan identity this checkpoint refuses everything else on.
	pub(crate) fn plan_digest(&self) -> crate::recognizer::ArtifactDigest { self.plan }

	/// The token index this boundary sits at: how many tokens a caller must have
	/// committed to its own token source before resuming here.
	pub(crate) fn committed_tokens(&self) -> usize { self.committed_tokens }

	/// Test-only: how many frames and how many digests this checkpoint carries, so an
	/// evidence test can state what a resume restored (depth and the digest pairing)
	/// instead of inferring it from an outcome, without making the driver's frame
	/// representation reachable outside the module that owns it.
	#[cfg(test)]
	pub(crate) fn configuration_shape(&self) -> (usize, usize) {
		(self.stack.len(), self.stack_digests.len())
	}

	/// Test-only: the same checkpoint with a different digest chain, to show the
	/// pairing refusal is reachable. A closed boundary always pairs one digest per
	/// frame, so no run produces this value — which is exactly why the resume refuses
	/// it instead of recomputing digests and certifying a state that never happened.
	#[cfg(test)]
	pub(crate) fn with_stack_digests(&self, stack_digests: Vec<u64>) -> Self {
		Self { stack_digests, ..self.clone() }
	}
}

/// Why a checkpoint cannot resume under a given plan.
///
/// A typed refusal, deliberately not a [`ParseError`]: nothing here is a statement
/// about the input's syntax, and reporting one as a syntax error would put a resource
/// or configuration fact in the domain the diagnostics own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CheckpointRefusal {
	/// The checkpoint was captured under a different plan payload than the plan being
	/// resumed on. Both digests are reported so a caller can tell *which* side moved.
	PlanMismatch {
		/// The identity stamped into the checkpoint.
		checkpoint: crate::recognizer::ArtifactDigest,
		/// The identity of the plan the resume was attempted on.
		plan: crate::recognizer::ArtifactDigest,
	},
	/// The checkpoint's digest chain does not have exactly one entry per frame. That
	/// pairing is the loop's invariant (see [`LoopState`]), so a violation means the
	/// checkpoint was not produced by a closed boundary; the resume refuses rather
	/// than reconstruct digests, because a recomputed chain would certify a state the
	/// run never had.
	InvalidBoundary {
		/// Which pairing failed, in words a maintainer can act on.
		reason: &'static str,
	},
}

impl core::fmt::Display for CheckpointRefusal {
	fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		match self {
			Self::PlanMismatch { checkpoint, plan } => write!(
				formatter,
				"checkpoint was captured under plan {checkpoint} and cannot resume on plan {plan}"
			),
			Self::InvalidBoundary { reason } => {
				write!(formatter, "checkpoint is not a closed boundary: {reason}")
			}
		}
	}
}

/// The outcome of a resume, in the executor's own result domain: the resumed parse's
/// result, or a refusal to start it at all.
///
/// `PartialEq` is what lets the differential state its claim directly: a resumed run is
/// correct exactly when its outcome equals the fresh run's, refusals included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ResumeRun {
	/// The resumed run consumed the rest of the input and accepted.
	Accepted,
	/// The resumed run rejected, with the same [`ParseError`] a fresh run of the same
	/// tokens produces — the refusal kinds above are not this variant.
	Rejected(ParseError),
	/// The resume never started.
	Refused(CheckpointRefusal),
}

/// Which closed boundaries one execution keeps, and the checkpoints it kept.
///
/// The policy is deliberately coarse: keep the boundary at every `every`-th committed
/// token (`every >= 1`; the seed boundary at index 0 is always a candidate), and stop
/// materializing once `limit` checkpoints are kept. The limit is what keeps the
/// mechanism honest about its own cost — the naive alternative, snapshotting every
/// stack at every shift, is Θ(sum of stack depths) for one run and makes right
/// recursion quadratic, which is a regression dressed up as a feature. Once the limit
/// is reached the run simply stops keeping boundaries: a later resume starts from the
/// **latest kept boundary at or before** the point it needs and replays the rest — the
/// kept set is bounded by `every` and `limit`, so it does not contain a boundary for
/// every prefix. Starting from an earlier boundary and replaying forward is the fallback
/// this phase is designed around, not a failure.
///
/// Selection is a modulo test against the commit counter already maintained for the
/// run; the only materialization cost is the one at a *kept* boundary, where both
/// vectors are cloned (frames sharing their candidate sets by `Arc`, one `u64` per
/// frame).
pub(crate) struct CheckpointCapture {
	/// Payload identity of the plan the capturing run executes, taken once here.
	plan_digest: crate::recognizer::ArtifactDigest,
	every: usize,
	limit: usize,
	materialized: Vec<ClosedCheckpoint>,
}

impl CheckpointCapture {
	/// Prepares a capture for one execution of `plan`.
	///
	/// The payload digest is taken from `plan` here, once, so every checkpoint is
	/// stamped with the identity of the plan the run actually executed rather than an
	/// identity a caller asserted; a plan whose payload cannot be encoded cannot be
	/// checkpointed, which is the same honest refusal the deploy routes make.
	/// `every` is clamped to at least 1 so a zero interval cannot silently mean
	/// "snapshot everything".
	pub(crate) fn new(
		plan: &RuntimePlan,
		every: usize,
		limit: usize,
	) -> Result<Self, crate::recognizer::ArtifactError> {
		Ok(Self {
			plan_digest: plan.payload_digest()?,
			every: every.max(1),
			limit,
			materialized: Vec::new(),
		})
	}

	/// The checkpoints this run kept, in the order their boundaries were reached.
	pub(crate) fn checkpoints(&self) -> &[ClosedCheckpoint] { &self.materialized }

	/// The single place a checkpoint is materialized, called at every closed boundary
	/// of a capture run. Selection happens before any copying, so an unselected
	/// boundary costs one divisibility test and one comparison. `every` is clamped to at
	/// least 1 by [`CheckpointCapture::new`], so the test is never a division by zero.
	fn keep(&mut self, boundary: &ClosedBoundary<'_>) {
		if !boundary.committed_tokens.is_multiple_of(self.every)
			|| self.materialized.len() >= self.limit
		{
			return;
		}
		self.materialized.push(ClosedCheckpoint {
			// The stamp came from the plan the capture was built for, and
			// `ClosedBoundary` cannot name a different plan, so a checkpoint's identity
			// is a fact of the run that produced it.
			plan: self.plan_digest,
			committed_tokens: boundary.committed_tokens,
			stack: boundary.stack.clone(),
			stack_digests: boundary.stack_digests.clone(),
		});
		#[cfg(test)]
		MATERIALIZED_CHECKPOINTS.with(|counter| counter.set(counter.get() + 1));
	}
}

// This thread's closed-boundary checkpoint materialization count: the gate counter
// the C5-style evidence reads. The ordinary parse route constructs no capture and so
// never reaches `CheckpointCapture::keep`, which is why its count stays zero by
// construction rather than by measurement. Thread-local for the same reason as the
// failure-context counter above — the tests that pin it share a thread pool, so a
// global counter would make per-run deltas nondeterministic while recognition itself
// is synchronous and always materializes on the calling thread. (A line comment, not a
// doc comment: rustdoc does not render documentation for macro invocations.)
#[cfg(test)]
thread_local! {
	static MATERIALIZED_CHECKPOINTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// This thread's checkpoint materialization count. Test-only.
#[cfg(test)]
pub(crate) fn materialized_checkpoints() -> usize {
	MATERIALIZED_CHECKPOINTS.with(|counter| counter.get())
}

/// Resource control for one speculative replay.
///
/// Work is charged to a single shared pool at two granularities — one unit per
/// recognition step (the loop top) and one unit per closure activation (the
/// seed, shift and reduction sites, where a single step can be expensive) —
/// and the replay refuses with [`ReplayRun::Refused`] the moment a charge
/// exceeds the budget. A budget refusal says nothing about consumability: it
/// says the replay ran out of allowed work.
pub(in crate::recognizer) struct ReplayControl {
	/// Commit index at which the replay halts: the position of the candidate
	/// token within the replayed sequence. `None` runs the replay to acceptance
	/// or rejection — the end-of-input candidate has no commit to halt at, and
	/// acceptance is its consumption fact.
	stop_after_bumps: Option<usize>,
	/// Commit count at which a batch replay stops and hands the executor state
	/// back as a [`ReplayRun::PreparedBoundary`]: the number of tokens in the
	/// replayed prefix. `None` for the single-atom replay, which has no batch
	/// boundary and whose only stop is `stop_after_bumps`. The two are never
	/// armed together: the batch stop is the *end of a successfully replayed
	/// prefix* — a completed shift whose target frame exists — not a token
	/// commit, so a batch prefix replay never pauses at a commit.
	batch_boundary: Option<usize>,
	/// Total work this replay may charge: recognition steps plus closure
	/// activations, from one shared pool.
	budget: usize,
	/// Work charged so far.
	charged: usize,
	/// Token commits observed so far (each `bump` the executor performs).
	commits: usize,
}

impl ReplayControl {
	pub(in crate::recognizer) fn new(stop_after_bumps: Option<usize>, budget: usize) -> Self {
		Self { stop_after_bumps, batch_boundary: None, budget, charged: 0, commits: 0 }
	}

	/// Control for the prefix replay of a batch probe: no commit-stop, and the
	/// batch boundary arms after `prefix_len` committed tokens.
	pub(in crate::recognizer) fn for_batch(prefix_len: usize, budget: usize) -> Self {
		Self {
			stop_after_bumps: None,
			batch_boundary: Some(prefix_len),
			budget,
			charged: 0,
			commits: 0,
		}
	}

	/// Charges `amount` units of work and reports whether the budget is now
	/// exhausted. The caller refuses *before* performing the charged work, so
	/// the budget bounds the work the replay can do.
	fn charge(&mut self, amount: usize) -> bool {
		self.charged += amount;
		self.charged > self.budget
	}

	/// Work charged so far, read by the batch driver's work facts.
	pub(in crate::recognizer) fn charged(&self) -> usize { self.charged }

	/// Records one committed token bump and reports whether the replay's stop
	/// condition is now met. The bump was already charged to the step that
	/// performed it; halting is not additional work.
	fn commit(&mut self) -> bool {
		self.commits += 1;
		self.stop_after_bumps == Some(self.commits)
	}
}

/// Runs one execution over the execution input its caller already selected.
///
/// The input arrives captured rather than being selected here: an entry point
/// that stamps, runs and reports must do all three against one plan, and
/// re-consulting `ExecutionPlan::execution_input` at each phase would let a
/// stateful adapter hand the phases different plans (see the capture entry
/// point for the concrete mechanism). Untrusted inputs are validated here, once,
/// before any executor indexing; a [`crate::recognizer::ValidatedPlan`] carries its
/// validation forward.
fn parse_impl<const PROFILE: bool, const SNAPSHOT_ON_SHIFT: bool, const CAPTURE: bool>(
	selected: ExecutionPlanInput<'_>,
	tokens: &mut dyn RuntimeTokenSource,
	mut observer: Option<&mut dyn RuntimeObserver>,
	capture: Option<&mut CaptureTrail>,
) -> (Result<(), ParseError>, crate::recognizer::RuntimeProfile) {
	let mut profile = crate::recognizer::RuntimeProfile::default();
	let replayed = match selected {
		ExecutionPlanInput::Validated(validated) => {
			run::<PROFILE, SNAPSHOT_ON_SHIFT, CAPTURE, false, false, false>(
				validated.as_plan(),
				tokens,
				&mut observer,
				&mut profile,
				capture,
				None,
				None,
			)
		}
		ExecutionPlanInput::Unvalidated(runtime_plan) => match runtime_plan.validate() {
			Ok(()) => run::<PROFILE, SNAPSHOT_ON_SHIFT, CAPTURE, false, false, false>(
				runtime_plan,
				tokens,
				&mut observer,
				&mut profile,
				capture,
				None,
				None,
			),
			Err(invalid) => ReplayRun::Rejected(error(
				ParseErrorKind::Internal(format!("invalid runtime plan: {invalid}")),
				None,
				0,
				vec![],
			)),
		},
	};
	// The production entries never supply a replay control, so the two
	// replay-only variants are unreachable here: the const gate at every
	// production charge site makes their absence structural. The mapping keeps
	// the public result domain the executor has always presented.
	let result = match replayed {
		ReplayRun::Accepted => Ok(()),
		ReplayRun::Rejected(error) => Err(error),
		ReplayRun::PreparedBoundary(_) | ReplayRun::PausedConsumed | ReplayRun::Refused => {
			unreachable!(
				"a production run without replay control cannot prepare a batch boundary, pause at a commit or refuse a budget"
			)
		}
	};
	if let (Err(error), Some(observer)) = (&result, observer) {
		if PROFILE {
			profile.observer_events += 1;
		}
		observer.on_event(RuntimeEvent::Failed { kind: error.kind.clone() });
	}
	(result, profile)
}

/// Runs the deployed recognition executor over one plan, from the seed frame.
///
/// The executor's result domain is [`ReplayRun`]. The production entries never
/// supply a replay control (`REPLAY = false`, `replay = None`), so the three
/// replay-only variants are structurally unreachable there and the entries map
/// `Accepted`/`Rejected` to the public `Result<(), ParseError>`. Under a replay
/// control the same executor halts at the candidate's commit and refuses on
/// budget exhaustion — the probe's two resource facts, in the executor's own
/// terms. `BATCH = true` additionally arms the closed-prefix stop, which hands
/// the boundary state back instead of continuing into a candidate; a batch prefix
/// replay arms no commit stop, so the two stops never race on one run.
fn run<
	'plan,
	const PROFILE: bool,
	const SNAPSHOT_ON_SHIFT: bool,
	const CAPTURE: bool,
	const BATCH: bool,
	const REPLAY: bool,
	const CHECKPOINT: bool,
>(
	plan: &'plan RuntimePlan,
	tokens: &mut dyn RuntimeTokenSource,
	observer: &mut Option<&mut dyn RuntimeObserver>,
	profile: &mut crate::recognizer::RuntimeProfile,
	capture: Option<&mut CaptureTrail>,
	mut replay: Option<&mut ReplayControl>,
	mut checkpoint_capture: Option<&mut CheckpointCapture>,
) -> ReplayRun<'plan> {
	// The boundary chain lives in the capture trail: the states the executor acts
	// on since the last consuming shift, as one owned vector for the whole run.
	// When `CAPTURE` is false every capture block in the loop compiles away, so the
	// recognition-only entry point keeps the instruction stream it had before
	// capture existed.
	let nonterminal_columns: HashMap<_, _> =
		plan.dispatch.nonterminals.iter().enumerate().map(|(column, rule)| (*rule, column)).collect();
	profile_add!(profile, nonterminal_map_builds, 1);
	profile_add!(profile, nonterminal_map_entries, nonterminal_columns.len() as u64);
	let axiom_entry = plan.grammar.rules[plan.grammar.axiom_rule as usize].entry_node;
	let mut seed = vec![Candidate {
		node: axiom_entry,
		rho: [ControlAtom::EndOfInput].into_iter().collect(),
		origin: 0,
	}];
	if REPLAY {
		if let Some(control) = replay.as_deref_mut() {
			if control.charge(1) {
				return ReplayRun::Refused;
			}
		}
	}
	closure::<PROFILE>(plan, plan.start_state as usize, 0, &mut seed, profile);
	profile_add!(profile, frame_hashes, 1);
	// Both vectors are `mut` because a closed-boundary consumer can take them out of
	// the loop's state and hand them back: the seed boundary is reached before the loop
	// starts, so a batch stop or a capture there moves them, and a capture-only run
	// puts them back. A stop that hands them away returns instead.
	let mut stack = vec![Frame::new(plan.start_state, seed)];
	profile_add!(profile, stack_digest_updates, 1);
	let mut stack_digests = vec![next_stack_digest(0, &stack[0])];
	profile_max!(profile, maximum_stack_depth, stack.len() as u64);
	// The empty consumed prefix is already a closed boundary: the seed frame's
	// closure, canonicalization and digest push just succeeded, so the batch stop
	// fires before a single recognition step, with no lookahead acquired. The same
	// point is a checkpoint candidate, which is why one site builds the boundary for
	// either consumer and hands it back only for the batch stop; a capture-only run
	// takes its copy and keeps going. Both consumers need the commit count, so this
	// site is armed by the replay control's presence — `CHECKPOINT` never runs without
	// one, because a boundary is named by the number of tokens committed to reach it.
	if REPLAY && (BATCH || CHECKPOINT) {
		if let Some(control) = replay.as_deref_mut() {
			let stop = BATCH && control.batch_boundary == Some(0);
			if stop || CHECKPOINT {
				let boundary = closed_boundary_at(
					plan,
					control.commits,
					stack,
					stack_digests,
					if CHECKPOINT { checkpoint_capture.as_deref_mut() } else { None },
				);
				if stop {
					return ReplayRun::PreparedBoundary(BatchBoundary::prepared(boundary, control));
				}
				stack = boundary.stack;
				stack_digests = boundary.stack_digests;
			}
		}
	}
	// The loop's mutable state, assembled from the seed frame the prologue just
	// built. A batch branch enters the same loop through `recognize` with this
	// state forked from a prepared boundary instead.
	let state =
		LoopState { stack, stack_digests, lookahead: None, seen: NoProgressConfigurations::default() };
	recognize::<PROFILE, SNAPSHOT_ON_SHIFT, CAPTURE, BATCH, REPLAY, CHECKPOINT>(
		plan,
		tokens,
		observer,
		profile,
		capture,
		replay,
		&nonterminal_columns,
		state,
		checkpoint_capture,
	)
}

/// The mutable state of the recognition loop.
///
/// Two entries assemble it: [`run`] builds it from the seed frame, and a batch
/// branch builds it by forking a [`BatchBoundary`]. At a prepared boundary the
/// lookahead slot is `None` and the cycle-guard table is empty by the loop's own
/// clearing discipline, which is why the boundary carries only the stack and its
/// digest chain and every branch starts its own guard.
struct LoopState {
	/// Frame stack, oldest frame first.
	stack: Vec<Frame>,
	/// Chained stack digests, one per frame, for the cycle guard's bucketing.
	stack_digests: Vec<u64>,
	/// The lookahead atom, or `None` when it must be acquired from the source.
	lookahead: Option<ControlAtom>,
	/// The per-run no-progress guard. Never shared between branches.
	seen: NoProgressConfigurations,
}

/// The recognition loop of the deployed executor.
///
/// Split from [`run`] only so a batch branch can resume the *same* loop from a
/// prepared boundary instead of rebuilding the seed frame; the loop body is the
/// single executor, entered either from the seed frame or from a forked boundary.
///
/// `BATCH` arms the closed-prefix stop (see [`ReplayControl::for_batch`]); it is
/// structurally unreachable in the production entries, which pass no replay control.
fn recognize<
	'plan,
	const PROFILE: bool,
	const SNAPSHOT_ON_SHIFT: bool,
	const CAPTURE: bool,
	const BATCH: bool,
	const REPLAY: bool,
	const CHECKPOINT: bool,
>(
	plan: &'plan RuntimePlan,
	tokens: &mut dyn RuntimeTokenSource,
	observer: &mut Option<&mut dyn RuntimeObserver>,
	profile: &mut crate::recognizer::RuntimeProfile,
	mut capture: Option<&mut CaptureTrail>,
	mut replay: Option<&mut ReplayControl>,
	nonterminal_columns: &HashMap<u32, usize>,
	state: LoopState,
	mut checkpoint_capture: Option<&mut CheckpointCapture>,
) -> ReplayRun<'plan> {
	let LoopState { mut stack, mut stack_digests, mut lookahead, mut seen } = state;
	loop {
		if REPLAY {
			// The work budget is charged at the loop top: one unit per recognition
			// step, from the single shared pool. A refusal here is a resource fact
			// about the replay, never a parse outcome — the step is refused before
			// it runs, so the budget bounds the work the replay can do.
			if let Some(control) = replay.as_deref_mut() {
				if control.charge(1) {
					return ReplayRun::Refused;
				}
			}
		}
		profile_add!(profile, steps, 1);
		let top = stack.last().expect("runtime stack is nonempty");
		let state = top.state as usize;
		if lookahead.is_none() {
			lookahead = Some(match tokens.peek_terminal_id(&plan.dispatch.terminals) {
				Some(mapped) => {
					profile_add!(profile, terminal_id_probes, 1);
					if PROFILE && !tokens.precomputed_terminal_ids() {
						profile.token_name_resolutions += 1;
					}
					match mapped {
						Some(id) if (id as usize) < plan.dispatch.terminals.len() => ControlAtom::Terminal(id),
						_ => ControlAtom::UnknownTerminal,
					}
				}
				None => match tokens.no_token_cause() {
					NoTokenCause::EndOfInput => ControlAtom::EndOfInput,
					NoTokenCause::LexicalFailure(span) => {
						if CAPTURE {
							// Typed acquisition capture site: the failure names the frame
							// the executor actually holds — the same coordinates the error
							// itself names — with no observed atom, because acquisition
							// failed before any atom existed. The boundary chain is exactly
							// what was accumulated since the last committed shift:
							// acquisition only follows a committed shift (which cleared the
							// chain) or opens the run, so the chain is empty at every
							// acquisition. This is the case the eager slot could not record
							// honestly: its stale slot still held the last decision's
							// prior-token context.
							if let Some(trail) = capture.as_deref_mut() {
								trail.record(CaptureRecord::Acquisition {
									state: state as u32,
									candidates: top.candidates.clone(),
								});
							}
						}
						return ReplayRun::Rejected(error(ParseErrorKind::LexicalFailure, span, state, vec![]));
					}
				},
			});
			seen.clear();
		}
		let atom = *lookahead.as_ref().unwrap();
		if CAPTURE {
			// Deferred observation, recorded before any control decision: the last
			// entry is the state the executor is about to act on — the state every
			// decision error below names. Per decision this is amortized O(1) work:
			// one push onto the single owned boundary vector, one `Arc` handle to the
			// frame's *dynamic* candidates (closure and shift have already applied
			// rho, so eliminated alternatives are absent here and can never inflate a
			// later expectation), and one overwrite of the previous record. No owned
			// public evidence is built here: `CaptureTrail::materialize` builds it
			// once, at rejection.
			if let Some(trail) = capture.as_deref_mut() {
				trail.boundaries.push(state as u32);
				trail.record(CaptureRecord::Decision {
					state: state as u32,
					candidates: top.candidates.clone(),
					atom,
				});
			}
		}
		profile_add!(profile, candidate_cardinality_samples, 1);
		profile_add!(profile, candidate_cardinality_total, top.candidates.len() as u64);
		profile_max!(profile, candidate_cardinality_max, top.candidates.len() as u64);
		let column = match atom {
			ControlAtom::Terminal(column) => Some(column as usize),
			ControlAtom::EndOfInput => Some(plan.dispatch.terminals.len()),
			ControlAtom::UnknownTerminal => None,
		};
		let code = column
			.and_then(|c| plan.dispatch.action_codes.get(state * (plan.dispatch.terminals.len() + 1) + c))
			.copied()
			.unwrap_or(u32::MAX);
		profile_add!(profile, action_lookups, 1);
		let successful_shift =
			matches!(atom, ControlAtom::Terminal(_) if code > 0 && code <= plan.states.len() as u32);
		if SNAPSHOT_ON_SHIFT || !successful_shift {
			// In production, a shift consumes the lookahead and the guard table is
			// cleared before the next token is considered. Only non-consuming
			// actions can repeat a configuration, so recording an O(stack-depth)
			// snapshot on a shift is unobservable guard work. The benchmark-only
			// reference mode retains those snapshots for differential checks.
			profile_add!(profile, no_progress_snapshot_count, 1);
			profile_add!(profile, no_progress_snapshot_entries, stack.len() as u64);
			profile_add!(
				profile,
				no_progress_snapshot_bytes,
				(stack.len() * std::mem::size_of::<Frame>()) as u64
			);
			let digest = *stack_digests.last().expect("digest tracks active stack");
			if PROFILE {
				profile.no_progress_snapshot_digest_final = digest;
				profile.no_progress_snapshot_state_final = state as u64;
			}
			if !seen.insert(&atom, &stack, digest) {
				profile_add!(profile, no_progress_cycle_detections, 1);
				return ReplayRun::Rejected(error(
					ParseErrorKind::NullableReductionCycle,
					None,
					state,
					expected_atoms(plan, state),
				));
			}
		}
		if let (ControlAtom::Terminal(terminal_id), Some(col)) = (atom, column) {
			if code > 0 && code <= plan.states.len() as u32 {
				profile_add!(profile, shifts, 1);
				// The shift path borrows the plan-owned terminal name for its flow
				// lookups: materializing `RuntimeSymbol::Terminal(name.clone())` as a
				// probe value was the last per-token allocation on the recognition
				// path, and the measurement that identified it is pinned in
				// BENCHMARKS.md (`terminal_name_clones` per shift before this change).
				let name = plan.dispatch.terminals[terminal_id as usize].as_str();
				let mut shifted = Vec::new();
				for candidate in stack.last().unwrap().candidates.iter() {
					profile_add!(profile, candidate_filter_checks, 1);
					profile_add!(profile, candidate_flow_lookups, 1);
					let flows = flows_for_terminal(plan, state as u32, candidate.node, name);
					profile_add!(profile, candidate_flow_rows, flows.len() as u64);
					for flow in flows {
						profile_add!(profile, candidate_matches, 1);
						profile_add!(profile, rho_clone_ops, 1);
						profile_add!(profile, rho_clone_atoms, candidate.rho.len() as u64);
						shifted.push(Candidate {
							node: flow.target_node,
							rho: candidate.rho.clone(),
							origin: candidate.origin,
						});
					}
				}
				canonicalize::<PROFILE>(&mut shifted, profile);
				if shifted.is_empty() {
					return ReplayRun::Rejected(error(
						ParseErrorKind::Internal("compiled shift has no candidate flow".into()),
						None,
						state,
						vec![],
					));
				}
				if let Some(observer) = observer.as_deref_mut() {
					profile_add!(profile, observer_events, 1);
					profile_add!(profile, terminal_name_clones, 1);
					observer.on_event(RuntimeEvent::TerminalRead {
						terminal: name.to_owned(),
						span: tokens.token_span(),
					});
				}
				tokens.bump();
				if REPLAY {
					// The replay's stop observation: the commit itself is the consumption
					// fact, so the executor halts here instead of continuing into a
					// fabricated end-of-input. The commit is checked before any further
					// work; the bump was already charged to the step that performed it.
					if let Some(control) = replay.as_deref_mut() {
						if control.commit() {
							return ReplayRun::PausedConsumed;
						}
					}
				}
				lookahead = None;
				seen.clear();
				if CAPTURE {
					// A shift is the consuming boundary: everything recorded before it is
					// unreachable as continuation evidence from the shifted frame. The
					// stale decision record stays until the next capture site overwrites
					// it; the only failure reachable between this clear and that site is
					// the acquisition failure, which records its own typed site.
					if let Some(trail) = capture.as_deref_mut() {
						trail.boundaries.clear();
					}
				}
				let target = code - 1;
				if REPLAY {
					if let Some(control) = replay.as_deref_mut() {
						if control.charge(1) {
							return ReplayRun::Refused;
						}
					}
				}
				closure::<PROFILE>(plan, target as usize, stack.len(), &mut shifted, profile);
				canonicalize::<PROFILE>(&mut shifted, profile);
				profile_add!(profile, frame_hashes, 1);
				let next = Frame::new(target, shifted);
				profile_add!(profile, stack_digest_updates, 1);
				let digest = next_stack_digest(*stack_digests.last().unwrap(), &next);
				stack.push(next);
				stack_digests.push(digest);
				profile_max!(profile, maximum_stack_depth, stack.len() as u64);
				if REPLAY && (BATCH || CHECKPOINT) {
					// The closed boundary after this shift: the prefix through this
					// token has committed *and* this shift's target frame exists —
					// closure, canonicalization and the digest push all succeeded — so
					// this is the end of a successfully replayed prefix, not merely a
					// token commit. The lookahead slot has already been cleared and the
					// cycle guard emptied for the next acquisition, which is why a
					// branch (or a resumed run) can start both fresh and the boundary
					// itself holds nothing per-atom. `commit()` already counted this
					// shift's bump, so `control.commits` is the index of the token the
					// next acquisition reads — the same quantity the batch stop compares
					// against, which is what keeps a checkpoint's token index and the
					// probe's boundary index naming one thing.
					if let Some(control) = replay.as_deref_mut() {
						let stop = BATCH && control.batch_boundary == Some(control.commits);
						if stop || CHECKPOINT {
							let boundary = closed_boundary_at(
								plan,
								control.commits,
								stack,
								stack_digests,
								if CHECKPOINT { checkpoint_capture.as_deref_mut() } else { None },
							);
							if stop {
								return ReplayRun::PreparedBoundary(BatchBoundary::prepared(boundary, control));
							}
							stack = boundary.stack;
							stack_digests = boundary.stack_digests;
						}
					}
				}
				continue;
			}
			let _ = col;
		}
		let Some(reduction_id) = (code as usize).checked_sub(plan.states.len() + 1) else {
			let (kind, span) = match atom {
				ControlAtom::Terminal(_) | ControlAtom::UnknownTerminal => {
					(ParseErrorKind::UnexpectedToken, tokens.token_span())
				}
				ControlAtom::EndOfInput => (ParseErrorKind::EarlyEof, tokens.eof_location()),
			};
			return ReplayRun::Rejected(error(kind, span, state, expected_atoms(plan, state)));
		};
		let reduction = match plan.dispatch.reductions.get(reduction_id) {
			Some(value) => value,
			None => {
				let (kind, span) = match atom {
					ControlAtom::Terminal(_) | ControlAtom::UnknownTerminal => {
						(ParseErrorKind::UnexpectedToken, tokens.token_span())
					}
					ControlAtom::EndOfInput => (ParseErrorKind::EarlyEof, tokens.eof_location()),
				};
				return ReplayRun::Rejected(error(kind, span, state, expected_atoms(plan, state)));
			}
		};
		profile_add!(profile, reductions, 1);
		let mut eligible = Vec::new();
		for candidate in stack.last().unwrap().candidates.iter() {
			profile_add!(profile, candidate_filter_checks, 1);
			profile_add!(profile, rho_cardinality_samples, 1);
			profile_add!(profile, rho_cardinality_total, candidate.rho.len() as u64);
			profile_max!(profile, rho_cardinality_max, candidate.rho.len() as u64);
			if candidate.node == reduction.node {
				profile_add!(profile, rho_membership_tests, 1);
				if candidate.rho.contains(&atom) {
					profile_add!(profile, candidate_matches, 1);
					eligible.push(candidate);
				}
			}
		}
		if eligible.is_empty() {
			return ReplayRun::Rejected(error(
				ParseErrorKind::UnexpectedToken,
				tokens.token_span(),
				state,
				expected_atoms(plan, state),
			));
		}
		let eligible_count = eligible.len();
		let mut restore = None;
		let mut arity = None;
		for candidate in eligible {
			let n = if reduction.initial {
				if candidate.origin != state_stack_index(&stack) {
					return ReplayRun::Rejected(error(
						ParseErrorKind::Internal("invalid initial reduction origin".into()),
						None,
						state,
						vec![],
					));
				}
				0
			} else {
				match state_stack_index(&stack).checked_sub(candidate.origin).filter(|n| *n > 0).ok_or_else(
					|| {
						error(ParseErrorKind::Internal("invalid reduction origin".into()), None, state, vec![])
					},
				) {
					Ok(n) => n,
					Err(error) => return ReplayRun::Rejected(error),
				}
			};
			if arity.replace(n).is_some_and(|prior| prior != n)
				|| restore.replace(candidate.origin).is_some_and(|prior| prior != candidate.origin)
			{
				return ReplayRun::Rejected(error(
					ParseErrorKind::AmbiguousReduction,
					None,
					state,
					expected_atoms(plan, state),
				));
			}
		}
		let origin = restore.unwrap();
		let used_arity = arity.unwrap();
		if reduction.lhs_rule == plan.grammar.axiom_rule
			&& atom == ControlAtom::EndOfInput
			&& origin == 0
		{
			profile_add!(profile, accepted, 1);
			if let Some(observer) = observer.as_deref_mut() {
				profile_add!(profile, observer_events, 2);
				observer.on_event(RuntimeEvent::ProductionReduced {
					final_node: reduction.node,
					arity: used_arity,
				});
				observer.on_event(RuntimeEvent::Accepted);
			}
			return ReplayRun::Accepted;
		}
		let restored_state = stack[origin].state as usize;
		let lhs_column = match nonterminal_columns.get(&reduction.lhs_rule).copied().ok_or_else(|| {
			error(
				ParseErrorKind::Internal("missing LHS goto identity".into()),
				None,
				restored_state,
				vec![],
			)
		}) {
			Ok(column) => column,
			Err(error) => return ReplayRun::Rejected(error),
		};
		let goto_slot = restored_state * plan.dispatch.nonterminals.len() + lhs_column;
		let target = plan.dispatch.nonterminal_targets.get(goto_slot).copied().unwrap_or(0);
		if target == 0 {
			return ReplayRun::Rejected(error(
				ParseErrorKind::Internal("missing nonterminal goto".into()),
				None,
				restored_state,
				vec![],
			));
		}
		let mut shifted = Vec::new();
		let lhs = RuntimeSymbol::Nonterminal(reduction.lhs_rule);
		for candidate in stack[origin].candidates.iter() {
			profile_add!(profile, candidate_filter_checks, 1);
			profile_add!(profile, candidate_flow_lookups, 1);
			let flows = flows_for(plan, restored_state as u32, candidate.node, &lhs);
			profile_add!(profile, candidate_flow_rows, flows.len() as u64);
			for flow in flows {
				profile_add!(profile, candidate_matches, 1);
				profile_add!(profile, rho_clone_ops, 1);
				profile_add!(profile, rho_clone_atoms, candidate.rho.len() as u64);
				shifted.push(Candidate {
					node: flow.target_node,
					rho: candidate.rho.clone(),
					origin: candidate.origin,
				});
			}
		}
		if shifted.is_empty() {
			return ReplayRun::Rejected(error(
				ParseErrorKind::Internal("reduction goto has no candidate flow".into()),
				None,
				restored_state,
				vec![],
			));
		}
		profile_add!(profile, origin_restorations, 1);
		profile_add!(profile, origin_candidates_restored, eligible_count as u64);
		profile_add!(
			profile,
			origin_stack_entries_discarded,
			stack.len().saturating_sub(origin + 1) as u64
		);
		if let Some(observer) = observer.as_deref_mut() {
			profile_add!(profile, observer_events, 1);
			observer.on_event(RuntimeEvent::ProductionReduced {
				final_node: reduction.node,
				arity: used_arity,
			});
		}
		stack.truncate(origin + 1);
		stack_digests.truncate(origin + 1);
		if REPLAY {
			if let Some(control) = replay.as_deref_mut() {
				if control.charge(1) {
					return ReplayRun::Refused;
				}
			}
		}
		closure::<PROFILE>(plan, (target - 1) as usize, stack.len(), &mut shifted, profile);
		canonicalize::<PROFILE>(&mut shifted, profile);
		profile_add!(profile, frame_hashes, 1);
		let next = Frame::new(target - 1, shifted);
		profile_add!(profile, stack_digest_updates, 1);
		let digest = next_stack_digest(*stack_digests.last().unwrap(), &next);
		stack.push(next);
		stack_digests.push(digest);
		profile_max!(profile, maximum_stack_depth, stack.len() as u64);
	}
}

fn state_stack_index(stack: &[Frame]) -> usize { stack.len() - 1 }
fn error(
	kind: ParseErrorKind,
	span: Option<crate::recognizer::TargetSpan>,
	state: usize,
	expected_atoms: Vec<RuntimeLookahead>,
) -> ParseError {
	// The name-only view stays derived from the typed set so the two can never
	// disagree about which authored terminals were expected. EOF is a control atom
	// with no spelling and therefore drops out of `expected`.
	let expected = expected_atoms
		.iter()
		.filter_map(|atom| match atom {
			RuntimeLookahead::Terminal(name) => Some(name.clone()),
			RuntimeLookahead::EndOfInput => None,
		})
		.collect();
	ParseError { kind, span, state_id: state as u32, expected, expected_atoms }
}
fn canonicalize<const PROFILE: bool>(
	candidates: &mut Vec<Candidate>,
	profile: &mut crate::recognizer::RuntimeProfile,
) {
	profile_add!(profile, canonicalize_calls, 1);
	profile_add!(profile, canonicalize_elements, candidates.len() as u64);
	candidates.sort();
	candidates.dedup();
}
/// Typed next-atom expectation read from the failing state's action row.
///
/// A column is *actionable* when the dense payload holds anything other than the
/// error sentinel (`0`) or the out-of-range sentinel (`u32::MAX`): both shift and
/// reduce codes mean the row admits that atom — the dispatch can act on it,
/// though whether the action succeeds at execution is decided by the live
/// configuration (see [`FailureContext::static_row`]). The final action
/// column is the artifact's dedicated EOF column, so it is examined as a control
/// atom rather than as a terminal name; an authored terminal spelled `EOF` lives in
/// the sorted vocabulary and is reported separately as `Terminal("EOF")`.
///
/// This row is the executor's own admission at this coordinate — the dispatch
/// reads exactly this action row — so it is the sole expected-set authority,
/// and `FailureContext::static_row` and `Diagnostic::expected` are this function.
/// A rho-and-flow-filtered "dynamic expectation" once stood beside it as a
/// second, independent authority and was removed as unsound, not merely
/// redundant: flow enumeration under-reported the reduce-before-shift boundary
/// `L X S X | NUMBER` of `List = L X (S X)* R` to the empty set where the
/// executor's own typed error reports `[S, R]`, and rho filtering would report
/// `[]` for `S = A T | B`, `T = X` after `A`, where `A X` executes and ACCEPTS
/// (rho there is the reduction-eligibility follows-set `{EOF}`, not a next-atom
/// set). Read the row as the only correct admission answer at a boundary, never
/// as an unfiltered approximation of a narrower truth —
/// `FailureContext::static_row` carries the proposition lattice and the
/// consumability distinction, and executed witnesses for both counterexamples
/// live in the generator's grammar-source projection tests.
fn expected_atoms(plan: &RuntimePlan, state: usize) -> Vec<RuntimeLookahead> {
	let width = plan.dispatch.terminals.len() + 1;
	let row = state * width;
	let actionable = |column: usize| {
		plan.dispatch.action_codes.get(row + column).is_some_and(|&code| code != 0 && code != u32::MAX)
	};
	let mut atoms: Vec<_> = plan
		.dispatch
		.terminals
		.iter()
		.enumerate()
		.filter(|(column, _)| actionable(*column))
		.map(|(_, name)| RuntimeLookahead::Terminal(name.clone()))
		.collect();
	if actionable(plan.dispatch.terminals.len()) {
		atoms.push(RuntimeLookahead::EndOfInput);
	}
	atoms
}
fn observed_atom(
	plan: &RuntimePlan,
	atom: ControlAtom,
	unknown_spelling: Option<String>,
) -> ObservedAtom {
	match atom {
		ControlAtom::Terminal(id) => {
			ObservedAtom::Terminal { id, name: plan.dispatch.terminals[id as usize].clone() }
		}
		ControlAtom::EndOfInput => ObservedAtom::EndOfInput,
		ControlAtom::UnknownTerminal => ObservedAtom::UnknownTerminal { spelling: unknown_spelling },
	}
}

impl FailureContext {
	/// The boundary's row-admitted atoms: exactly the failing state's action row,
	/// computed by the same dispatch the executor itself consults before deciding to
	/// shift, reduce or reject.
	///
	/// An atom is listed here iff the failing state's action row holds an actionable
	/// action code for it — a shift code or a reduce code. That is the whole claim:
	/// row admission at this coordinate, and it coincides — by construction, not by
	/// luck — with the typed `expected_atoms` the plain entry point reports for a
	/// rejection at the same state, so a diagnostic built from this accessor can never
	/// disagree with the executor's own error value.
	///
	/// Row admission is not consumption. The executor consumes a row-admitted atom
	/// only if the action the row dispatches to succeeds: a row-admitted *reduce*
	/// atom can still be rejected before consumption when no eligible candidate
	/// exists in the live configuration (the row is compiled from static lookahead,
	/// while eligibility is decided by dynamic rho), and a row-admitted atom can be
	/// consumed only after finitely many lookahead-conditioned reductions.
	/// [`probe_consumability`](crate::recognizer::probe_consumability) is the surface that
	/// answers whether the executor consumes the atom here, and
	/// [`probe_batch_consumability`](crate::recognizer::probe_batch_consumability) answers it for
	/// the plan's whole atom vocabulary at one consumed prefix from a single prepared
	/// boundary.
	///
	/// Two *other* plan relations are deliberately not consulted here, because they
	/// answer different questions and reading them as row-admission tests under-reports:
	/// * `candidate_flows` enumerates direct transitions of closure items; a surviving
	///   item that must reduce first has no flow row at its own node even though the
	///   executor consumes the atom happily (witness: `List = "[" Item ("," Item)*
	///   "]"` after `[ 1 , 2` — the survivor is `Item → NUMBER •` and `,`/`]` continue
	///   one reduction later, with no flow rows at that node).
	/// * `FailureCandidate::rho` is the reduction-eligibility follows-set — terminals
	///   that may follow the item's left-hand side — not a next-atom set (witness:
	///   `S = A T | B; T = X` after `A`: the candidate `T → •X` carries rho `{EOF}`,
	///   yet `X` is consumable and `A X` accepts).
	///
	/// Static row membership, surviving-candidate membership, flow-row membership,
	/// rho membership and probe consumability are distinct propositions. The action
	/// row answers "is this atom admitted at this coordinate"; the token-replay
	/// probe answers "would the executor consume this lookahead here". Consumability
	/// refines row admission — consumption goes through a row-admitting action
	/// code, so a consumable atom is always row-admitted, by construction — but
	/// whether that refinement is proper is a plan property: hand-built plans can
	/// exhibit row admission without consumability, and the searched generated
	/// corpus did not; the discriminating-case search in `core/tests/
	/// probe_consumability.rs` pins both directions on that corpus.
	pub fn static_row(&self, plan: &RuntimePlan) -> Vec<RuntimeLookahead> {
		expected_atoms(plan, self.state_id as usize)
	}

	/// Whether every coordinate this context names resolves in `plan`.
	///
	/// A captured failure is only interpretable against the plan that produced it: the
	/// failing state id indexes that plan's state table, candidate nodes index its node
	/// table, and rho names come from its terminal vocabulary. A context from a foreign
	/// artifact may be numerically *in range* by coincidence, so this is a domain check
	/// that rejects nonsense input — not a proof of origin and never used as one.
	/// Origin identity travels by construction: every capture stamps the executed
	/// plan's payload digest into the context, and [`LoadedArtifact::explain`](crate::recognizer::LoadedArtifact::explain) refuses
	/// on stamp mismatch before consulting this check. Failure paths only; linear
	/// scans are fine at this frequency.
	pub fn resolvable_in(&self, plan: &RuntimePlan) -> bool {
		(self.state_id as usize) < plan.states.len()
			&& self
				.candidates
				.iter()
				.all(|candidate| (candidate.node as usize) < plan.grammar.nodes.len())
			&& self.candidates.iter().all(|candidate| {
				candidate.rho.iter().all(|atom| match atom {
					// Legitimate rho entries are lookahead atoms of this plan's
					// candidates, whose terminal names are exactly the dispatch
					// vocabulary; a name outside it cannot have been produced here.
					RuntimeLookahead::Terminal(name) => {
						plan.dispatch.terminals.iter().any(|terminal| terminal == name)
					}
					RuntimeLookahead::EndOfInput => true,
				})
			})
	}
}

fn flows_for<'a>(
	plan: &'a RuntimePlan,
	state: u32,
	source: u32,
	symbol: &RuntimeSymbol,
) -> &'a [crate::recognizer::RuntimeCandidateFlow] {
	let rows = &plan.candidate_flows;
	let start =
		rows.partition_point(|row| (row.state, &row.symbol, row.source_node) < (state, symbol, source));
	let end = rows
		.partition_point(|row| (row.state, &row.symbol, row.source_node) <= (state, symbol, source));
	&rows[start..end]
}

/// Terminal-symbol-keyed flow lookup: the same partition order as `flows_for`, but
/// the probe borrows the plan-owned terminal name instead of cloning one.
///
/// `RuntimeSymbol` orders variant-first (`Terminal` before `Nonterminal`), so a
/// `(rank, name)` key — terminal rows rank 0 ordered by name, nonterminal rows
/// rank 1 — reproduces the symbol ordering exactly for every comparison a
/// terminal probe performs, without materializing the probe value. Nonterminal
/// rows share one key value, which stays monotone against terminal probes: any
/// nonterminal row ranks above every `(0, _)` key regardless of relative order.
fn flows_for_terminal<'a>(
	plan: &'a RuntimePlan,
	state: u32,
	source: u32,
	name: &str,
) -> &'a [crate::recognizer::RuntimeCandidateFlow] {
	let rows = &plan.candidate_flows;
	fn rank(symbol: &RuntimeSymbol) -> (u8, &str) {
		match symbol {
			RuntimeSymbol::Terminal(name) => (0u8, name.as_str()),
			RuntimeSymbol::Nonterminal(_) => (1, ""),
		}
	}
	let start = rows.partition_point(|row| {
		(row.state, rank(&row.symbol), row.source_node) < (state, (0, name), source)
	});
	let end = rows.partition_point(|row| {
		(row.state, rank(&row.symbol), row.source_node) <= (state, (0, name), source)
	});
	&rows[start..end]
}

fn pi_contains(plan: &RuntimePlan, pi: &[RuntimeLookahead], atom: ControlAtom) -> bool {
	match atom {
		ControlAtom::Terminal(id) => {
			let name = &plan.dispatch.terminals[id as usize];
			pi.iter()
				.any(|entry| matches!(entry, RuntimeLookahead::Terminal(candidate) if candidate == name))
		}
		ControlAtom::EndOfInput => pi.contains(&RuntimeLookahead::EndOfInput),
		ControlAtom::UnknownTerminal => false,
	}
}

fn closure<const PROFILE: bool>(
	plan: &RuntimePlan,
	state: usize,
	origin: usize,
	candidates: &mut Vec<Candidate>,
	profile: &mut crate::recognizer::RuntimeProfile,
) {
	// Static closure recipes seed dynamic rho from plan-local terminal names; a
	// nullable call additionally inherits the caller rho. The static pi context
	// below filters that seed but never replaces it, so origin-sensitive dynamic
	// candidate identity remains exact through closure and later restoration.
	profile_add!(profile, closure_activations, 1);
	canonicalize::<PROFILE>(candidates, profile);
	let mut queue = candidates.clone();
	while let Some(candidate) = queue.pop() {
		profile_add!(profile, closure_candidate_visits, 1);
		profile_add!(profile, rho_cardinality_samples, 1);
		profile_add!(profile, rho_cardinality_total, candidate.rho.len() as u64);
		profile_max!(profile, rho_cardinality_max, candidate.rho.len() as u64);
		let recipe_rows = &plan.closure_recipes;
		let key = (state as u32, candidate.node);
		profile_add!(profile, closure_recipe_lookups, 1);
		let start = recipe_rows.partition_point(|row| (row.state, row.source_node) < key);
		let end = recipe_rows.partition_point(|row| (row.state, row.source_node) <= key);
		for recipe in &recipe_rows[start..end] {
			for step in &recipe.steps {
				profile_add!(profile, closure_steps, 1);
				profile_add!(profile, rho_set_builds, 1);
				let mut rho: BTreeSet<_> = step
					.initial_terminals
					.iter()
					.filter_map(|name| {
						profile_add!(profile, closure_terminal_name_resolutions, 1);
						plan.dispatch.terminals.binary_search_by(|candidate| candidate.as_str().cmp(name)).ok()
					})
					.map(|id| ControlAtom::Terminal(id as u32))
					.collect();
				if step.nullable {
					profile_add!(profile, rho_union_ops, 1);
					let prior_len = rho.len();
					rho.extend(candidate.rho.iter().cloned());
					profile_add!(profile, rho_union_atoms_added, rho.len().saturating_sub(prior_len) as u64);
				}
				if rho.is_empty() {
					continue;
				}
				let pi = plan.states[state]
					.candidates
					.binary_search_by_key(&step.callee_entry, |entry| entry.node)
					.ok()
					.map(|index| &plan.states[state].candidates[index].lookahead);
				let admitted = pi.is_some_and(|pi| {
					rho.iter().all(|atom| {
						profile_add!(profile, rho_membership_tests, 1);
						pi_contains(plan, pi, *atom)
					})
				});
				if !admitted {
					continue;
				}
				let next = Candidate { node: step.callee_entry, rho, origin };
				profile_add!(profile, candidate_dedup_tests, 1);
				if candidates.binary_search(&next).is_err() {
					profile_add!(profile, candidate_insertions, 1);
					candidates.push(next.clone());
					canonicalize::<PROFILE>(candidates, profile);
					queue.push(next);
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn frame(node: u32) -> Frame {
		Frame::new(
			0,
			vec![Candidate { node, rho: [ControlAtom::EndOfInput].into_iter().collect(), origin: 0 }],
		)
	}

	/// The borrowed terminal probe must select exactly what a materialized
	/// `RuntimeSymbol::Terminal` probe selects, across every boundary of the shared
	/// sort order: duplicate keys, adjacent names, state changes, and the
	/// terminal/nonterminal variant boundary.
	#[test]
	fn terminal_flow_lookup_agrees_with_the_symbol_keyed_partition() {
		use crate::recognizer::{
			RuntimeCandidateFlow, RuntimeDispatch, RuntimeGrammar, RuntimeNode, RuntimeRule, RuntimeState,
		};
		let row = |state: u32, symbol: RuntimeSymbol, source: u32| RuntimeCandidateFlow {
			state,
			symbol,
			source_node: source,
			target_node: state * 10 + source,
		};
		let terminal = |name: &str| RuntimeSymbol::Terminal(name.to_owned());
		let plan = RuntimePlan {
			grammar: RuntimeGrammar {
				rules: vec![RuntimeRule { name: "S".into(), entry_node: 0 }],
				nodes: vec![RuntimeNode { rule: 0, reducible: true }],
				edges: vec![],
				axiom_rule: 0,
			},
			start_state: 0,
			states: vec![RuntimeState { id: 0, candidates: vec![], base_nodes: vec![] }],
			transitions: vec![],
			dispatch: RuntimeDispatch {
				terminals: vec!["a".into(), "b".into()],
				nonterminals: vec![],
				action_codes: vec![],
				nonterminal_targets: vec![],
				reductions: vec![],
			},
			initial_terminals: vec![],
			candidate_flows: vec![
				row(0, terminal("a"), 0),
				row(0, terminal("a"), 2),
				row(0, terminal("b"), 1),
				row(0, RuntimeSymbol::Nonterminal(0), 0),
				row(1, terminal("a"), 0),
			],
			closure_recipes: vec![],
		};
		for state in 0..2u32 {
			for name in ["", "a", "aa", "b", "c"] {
				for source in 0..3u32 {
					assert_eq!(
						flows_for_terminal(&plan, state, source, name),
						flows_for(&plan, state, source, &terminal(name)),
						"probe (state={state}, name={name:?}, source={source})"
					);
				}
			}
		}
	}

	#[test]
	fn no_progress_guard_rejects_repeated_exact_configuration() {
		let atom = ControlAtom::EndOfInput;
		let stack = vec![frame(1)];
		let digest = next_stack_digest(0, &stack[0]);
		let mut seen = NoProgressConfigurations::default();
		assert!(seen.insert(&atom, &stack, digest));
		assert!(!seen.insert(&atom, &stack, digest));
	}

	#[test]
	fn no_progress_guard_checks_exact_stack_inside_digest_collision_bucket() {
		let atom = ControlAtom::EndOfInput;
		let first = vec![frame(1)];
		let second = vec![frame(2)];
		let mut seen = NoProgressConfigurations::default();
		// A fixed digest forces distinct stacks into one bucket; exact frame
		// equality, not the digest, decides whether work is repeated.
		assert!(seen.insert(&atom, &first, 17));
		assert!(seen.insert(&atom, &second, 17));
		assert!(!seen.insert(&atom, &second, 17));
	}
}
