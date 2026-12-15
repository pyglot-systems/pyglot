//! Generator-independent contracts and immutable data for parser execution.
//!
//! This module is the execution half of the `pyglot` package. It consumes a validated
//! serialized artifact and recognizes input from it, and it reaches nothing outside this
//! module tree: no authored grammar frontend, no pilot construction, no automaton extraction.
//! That is what makes the boundary a compile-time fact instead of a convention — the
//! generator capability is the additive `generator` feature of this package, and
//! `pyglot` built with `default-features = false` compiles this module and nothing else,
//! so the minimal dependency graph contains none of the generator-only dependencies and a
//! consumer that only deploys artifacts never links authoring code. A host-side
//! generation step (a build script or a producer tool) is the same package with
//! `generator` enabled; the separation is between those two dependency edges, not between
//! two packages.
//!
//! Deployment is not parser-only: [`scanner`] decodes and walks a validated scanner table with no
//! lexical specification and no automaton builder compiled in, and [`RuntimeLanguage`] pairs that
//! table with a decoded plan so a generator-free host recognizes *text* rather than a token list.
//! The producer route for that table (`scanner::encode_scanner_table`) is the module's only
//! generator-gated item, gated in place to make the split a compilation fact: the lexical extractor
//! in `crate::lexer` describes what its automaton observed, and this route alone canonicalizes,
//! packs and re-deploys those facts through the decoder. Nothing else in this tree carries a
//! `generator` cfg, so the gate is exactly the producer/executor seam.
//!
//! Both envelopes are built on the private `wire` layer — one bounds-checking cursor, one checked
//! writer, one set of allocation bounds — while each format's framing and canonicalization stay with
//! its owner. That split exists so the second format is a sibling of the first rather than a client
//! of it.
//!
//! Sharing one package did not widen what the generator can reach: the representation and
//! dispatch machinery that was crate-private inside the former standalone runtime stays
//! private to this module tree (`pub(in crate::recognizer)`), so generator code still sees
//! only the public execution contract below.
//!
//! Artifact-local IDs are fixed-width identities within one decoded plan; they are not
//! source identities or stable handles across artifacts.
//!
//! Generated `ParserPlan` facades and decoded [`RuntimePlan`] values use one
//! executor through [`ExecutionPlan`]. Reduction observations carry an exact
//! plan-local final-node coordinate; the core's projection-time inverse map turns
//! it into a canonical grammar item key when a semantic fold needs that identity.
//! Source-facing observers remain component-collapsed projections and do not expose
//! authored occurrence/path identity.
//!
//! The facade stores its compiled projection as [`ValidatedPlan`], so repeated
//! parser execution does not revalidate it. A public [`RuntimePlan`] remains
//! mutable and is revalidated before each direct parse; callers wanting to retain
//! validation across parses can construct a `ValidatedPlan`.

use std::collections::HashSet;
use std::fmt;

mod driver;
mod evidence;
mod language;
pub mod probe;
pub mod scanner;
mod wire;
pub use driver::parse as parse_runtime_plan;
pub use driver::parse_with_failure_context;
#[cfg(feature = "backend-bench")]
pub use driver::{
	parse_profiled as parse_runtime_plan_profiled,
	parse_profiled_with_full_snapshot_guard as parse_runtime_plan_profiled_full_snapshot_guard,
	parse_profiled_with_non_consuming_snapshot_guard as parse_runtime_plan_profiled_non_consuming_snapshot_guard,
	parse_with_full_snapshot_guard as parse_runtime_plan_full_snapshot_guard,
	parse_with_non_consuming_snapshot_guard as parse_runtime_plan_non_consuming_snapshot_guard,
};
// The closed-boundary checkpoint route, reachable inside the crate and deliberately
// absent from the public surface: it is an internal execution mechanism whose
// disclosure classification is still open, so none of it reaches rustdoc. The route is
// its own module-private machinery and the recognizer's own tests reach it directly;
// this export exists for exactly one consumer, the generator-side differential, which
// is where a real compiled artifact — and therefore a plan worth resuming into — exists.
#[cfg(all(test, feature = "generator"))]
pub(crate) use driver::{
	CheckpointCapture, CheckpointRefusal, CheckpointRunError, ResumeRun, materialized_checkpoints,
	resume_from_checkpoint, run_checkpoints,
};
pub use evidence::{
	ArtifactDigest, AuthoredPointer, CoordinateFrame, Diagnostic, DiagnosticProjection,
	EvidenceGrade, EvidenceSupport, ExcerptError, ExpectationEvidence, ExplainBlocked, GrammarSpan,
	LoadedArtifact, PROJECTION_FORMAT_VERSION, ProjectionCapability, ProjectionDefect,
	ProjectionEntry, ProjectionMismatch, RelationKind, SidecarError, content_digest, encode_artifact,
	plan_digest,
};
pub use language::{RuntimeLanguage, RuntimeLanguageError};
pub use probe::{
	ProbeBatch, ProbeCandidate, ProbeError, ProbeOutcome, ProbeUnknown, ProbeWork,
	probe_batch_consumability, probe_consumability,
};

// The wire primitives are shared with the scanner-table codec, which reaches them
// through this module (`super::{Reader, Writer, …}`) rather than importing a sibling
// format's owner: both envelopes are clients of one uninterpreted layer.
use wire::{MAX_ARTIFACT_BYTES, MAX_DECODED_ALLOCATION_BYTES, MAX_ITEMS, Reader, Writer};

/// PYGRUN-specific writer operations. They are inherent impls of the shared [`Writer`]
/// written here, at the format owner, because they know the plan framing: the offset at
/// which the PLAN section declares its payload length, and the plan's own symbol
/// encoding. Keeping them out of [`wire`] is what lets that module stay format-neutral.
impl Writer {
	/// Appends the PLAN section's declared payload length at [`PLAN_PAYLOAD_LENGTH_OFFSET`],
	/// the one place the framing defines it. Writing it forward from the already-serialized
	/// payload (rather than back-patching a hard-coded slice) keeps the encoder pinned to
	/// the offset every decoder reads through [`frame_envelope`].
	fn patch_plan_payload_length(&mut self, payload_len: usize) -> Result<(), ArtifactError> {
		debug_assert_eq!(
			self.len(),
			PLAN_PAYLOAD_LENGTH_OFFSET,
			"length must follow the complete fixed header"
		);
		self.u32(u32::try_from(payload_len).map_err(|_| ArtifactError::TooLarge)?);
		Ok(())
	}
	fn symbol(&mut self, s: &RuntimeSymbol) -> Result<(), ArtifactError> {
		match s {
			RuntimeSymbol::Terminal(s) => {
				self.u8(0);
				self.string(s)?;
			}
			RuntimeSymbol::Nonterminal(id) => {
				self.u8(1);
				self.u32(*id);
			}
		}
		Ok(())
	}
}

/// The reading counterpart of the writer operations above: the plan's symbol tag is
/// part of the PYGRUN payload layout, not of the wire.
impl Reader<'_> {
	fn symbol(&mut self) -> Result<RuntimeSymbol, ArtifactError> {
		match self.u8()? {
			0 => Ok(RuntimeSymbol::Terminal(self.string()?)),
			1 => Ok(RuntimeSymbol::Nonterminal(self.u32()?)),
			tag => Err(ArtifactError::InvalidTag(tag)),
		}
	}
}

/// Half-open byte range in the target input (never grammar-source coordinates).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TargetSpan {
	/// Inclusive UTF-8 byte offset into the target input.
	pub start: usize,
	/// Exclusive UTF-8 byte offset into the target input.
	pub end: usize,
}

/// Parser-control terminal spelling. EOF is represented by absence, not a name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Terminal(
	/// Authored terminal name, compared to the plan's terminal vocabulary.
	pub String,
);

impl Terminal {
	/// Creates a parser-control terminal from its authored spelling.
	pub fn new(name: impl Into<String>) -> Self { Self(name.into()) }
	/// Borrows the authored terminal spelling.
	pub fn name(&self) -> &str { &self.0 }
}

/// Streaming input contract shared by generated scanners and custom sources.
pub trait RuntimeTokenSource {
	/// Borrows the next terminal name without consuming it.
	///
	/// A name absent from the plan's terminal vocabulary is an ordinary unexpected
	/// token, not EOF. The borrow lasts until the next mutable operation.
	fn peek(&mut self) -> Option<&str>;
	/// Resolves the current token in this artifact's plan-local terminal domain.
	///
	/// The default exactly preserves name-based behavior by binary-searching the
	/// sorted `vocabulary`: `None` means no token, `Some(None)` means an unknown
	/// spelling, and `Some(Some(id))` is the index in this plan's vocabulary. IDs
	/// are never global or portable across plans/artifacts. An override must be
	/// pure and stable for the same unconsumed token, must not advance the source,
	/// and must return the same result that `peek()`'s spelling would produce.
	fn peek_terminal_id(&mut self, vocabulary: &[String]) -> Option<Option<u32>> {
		self.peek().map(|name| {
			vocabulary.binary_search_by(|candidate| candidate.as_str().cmp(name)).ok().map(|id| id as u32)
		})
	}
	/// Reports whether [`Self::peek_terminal_id`] supplies precomputed plan-local
	/// IDs directly (rather than mapping `peek()`'s name). Return true only when
	/// that is the implementation's actual source boundary; this is diagnostic
	/// only and does not affect execution semantics.
	fn precomputed_terminal_ids(&self) -> bool { false }
	/// Commits exactly one terminal previously observed by [`Self::peek`].
	fn bump(&mut self);
	/// Target-input span for the token currently returned by `peek`, if available.
	fn token_span(&self) -> Option<TargetSpan> { None }
	/// Zero-width target-input location for genuine EOF, if available.
	fn eof_location(&self) -> Option<TargetSpan> { None }
	/// Distinguishes true EOF from an inability to lex the next token.
	fn no_token_cause(&self) -> NoTokenCause { NoTokenCause::EndOfInput }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoTokenCause {
	/// The source is genuinely exhausted.
	EndOfInput,
	/// The next token could not be produced; the span is only a locator.
	LexicalFailure(Option<TargetSpan>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseErrorKind {
	UnexpectedToken,
	EarlyEof,
	ShiftReduceConflict,
	ReduceReduceConflict,
	AmbiguousReduction,
	UnsupportedMapping,
	NullableReductionCycle,
	LexicalFailure,
	Internal(String),
}

/// Runtime parse failure with artifact-local state diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
	/// Backend-level failure class; not a stable cross-backend taxonomy.
	pub kind: ParseErrorKind,
	/// Offending token or EOF position, when supplied by the token source.
	pub span: Option<TargetSpan>,
	/// State id within the loaded artifact only.
	pub state_id: u32,
	/// Expected authored terminal spellings for action failures, in vocabulary order.
	///
	/// This is the name-only view: genuine end-of-input has no spelling, so it never
	/// appears here. Use [`ParseError::expected_atoms`] for the complete typed set.
	pub expected: Vec<String>,
	/// Complete typed next-atom expectation for action failures.
	///
	/// `RuntimeLookahead::EndOfInput` is the artifact's dedicated EOF action column,
	/// a control atom, and is reported only when that column is actionable for the
	/// failing state. A grammar that authors a terminal *spelled* `EOF` gets
	/// `RuntimeLookahead::Terminal("EOF")`: the two coordinates never share a
	/// representation, so a consumer cannot mistake a real end-of-input expectation
	/// for "shift the token called EOF". Terminal entries keep vocabulary order and
	/// `EndOfInput`, when present, is last.
	///
	/// This is the failing coordinate's row-admission view — the same set
	/// [`FailureContext::static_row`] reports — not a consumability claim: a
	/// row-admitted atom can still be rejected before consumption.
	/// [`probe_consumability`] answers whether the executor consumes an atom at a
	/// probed boundary.
	pub expected_atoms: Vec<RuntimeLookahead>,
}

impl fmt::Display for ParseError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"parse failed at plan state {} (a compiled-plan table coordinate, not a source or input position): {:?}",
			self.state_id, self.kind
		)
	}
}
impl std::error::Error for ParseError {}

/// The control atom the executor could not act on at the failing boundary.
///
/// This is the executor's own view of the lookahead, not a rendered token: a
/// terminal is identified by its plan-local vocabulary id and spelling, genuine
/// end-of-input is its own atom, a spelling outside the artifact's vocabulary
/// stays distinguishable from both (it is an unexpected *token*, never EOF), and
/// a failure that happened *before* any atom existed says so instead of naming a
/// token the executor never observed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObservedAtom {
	/// A terminal of this artifact's vocabulary (plan-local id plus spelling).
	Terminal { id: u32, name: String },
	/// Genuine end-of-input as reported by the token source.
	EndOfInput,
	/// A spelling absent from the artifact's vocabulary. The spelling is retained
	/// when the token source could supply one.
	UnknownTerminal { spelling: Option<String> },
	/// No atom existed at the failing boundary: lookahead acquisition failed
	/// (the token source reported a lexical failure) before the executor could
	/// observe anything. This is deliberately distinct from [`ObservedAtom::EndOfInput`]
	/// — the source did not run out of tokens, it failed to produce the next one —
	/// and the failure's span and kind live on the accompanying
	/// [`ParseError`], which is the only honest carrier of the acquisition
	/// failure's own details.
	NoToken,
}

/// One dynamic candidate of the failing frame.
///
/// The restoring stack frame (`origin`) is deliberately not exposed: it is a
/// per-parse stack-depth coordinate with no authored meaning and no stability
/// across inputs, so publishing it would invite consumers to treat it as an
/// identity. `rho` is the *dynamic* eligibility set that governs which reductions
/// this candidate permits, not the state's static `pi` envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureCandidate {
	/// Physical graph-node coordinate in [`RuntimeGrammar::nodes`].
	pub node: u32,
	/// Dynamic lookahead eligibility for this candidate.
	pub rho: Vec<RuntimeLookahead>,
}

/// Machine-verified evidence about one failing configuration, captured only when
/// the caller selects [`parse_with_failure_context`].
///
/// The recognition-only entry point never allocates or clones any of this. The
/// context describes the configuration the executor actually stopped in; it is not
/// a resumable or forkable configuration snapshot and retains no stack beyond the
/// boundary chain below.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureContext {
	/// State coordinate in the artifact's state table.
	pub(in crate::recognizer) state_id: u32,
	/// The lookahead atom the executor could not act on, or
	/// [`ObservedAtom::NoToken`] when the failure happened at lookahead
	/// acquisition, before any atom existed.
	pub(in crate::recognizer) observed: ObservedAtom,
	/// States the executor acted from, in order, between the last consuming
	/// shift and the rejection — a record of decisions *taken*, not a chain of
	/// pre-reduction configurations an expectation could hide in. Reductions the
	/// closure applies eagerly before a decision (the nested single-symbol and
	/// loop reduces of every grammar executed to date) are not separately
	/// entered, so a decision failure's trace is exactly `[state_id]` in every
	/// executed supported failure — pinned by generator-side tests over the real
	/// reduce-boundary and loop grammars, which fail loudly if a future executor
	/// starts recording eager reductions here and the scoping claim must be
	/// re-derived. A decision failure's entry 0 equals the failing state;
	/// `explain` answers at that state because that is where admission happened.
	/// An acquisition failure ([`ObservedAtom::NoToken`]) took no decision and
	/// records an empty chain — consumers must not index entry 0 unconditionally.
	pub(in crate::recognizer) boundary_states: Vec<u32>,
	/// Dynamic candidates surviving in the failing frame, after rho filtering.
	pub(in crate::recognizer) candidates: Vec<FailureCandidate>,
	/// Which plan's execution produced this configuration, by artifact-payload
	/// identity. The executor stamps it at capture from the single execution input
	/// its run selected, so a context cannot claim an origin it did not have.
	///
	/// Executable identity is one axis of provenance; authored-source identity is a
	/// distinct axis carried by the projection header (see
	/// [`LoadedArtifact::authored_excerpt`]) — two authored sources can lower to one
	/// identical plan, and excerpt rendering checks the source axis, not this one.
	///
	/// The whole cluster of provenance fields on this type is opaque after
	/// construction — none of them publicly writable — which is what makes the
	/// guarantee honest at the type boundary: an in-process forger would have to be
	/// inside this module tree itself. The claim is provenance for cooperating
	/// processes, not cryptographic authentication: an `ArtifactDigest` is publicly
	/// constructible, so this refuses accidents and mismatches, not a determined
	/// in-process adversary. And it is *payload* identity only: identical executable
	/// bytes share a stamp even when their authored sources differ.
	bound: ArtifactDigest,
}

impl FailureContext {
	/// The failing state coordinate (see the field documentation).
	pub fn state_id(&self) -> u32 { self.state_id }

	/// The atom the executor could not act on.
	pub fn observed(&self) -> &ObservedAtom { &self.observed }

	/// The decision trace for the failing atom (see the field documentation):
	/// recorded decisions, not pre-reduction configurations; exactly
	/// `[state_id]` in every executed supported failure to date.
	pub fn boundary_states(&self) -> &[u32] { &self.boundary_states }

	/// Surviving dynamic candidates in the failing frame.
	pub fn candidates(&self) -> &[FailureCandidate] { &self.candidates }
}

/// Outcome of [`parse_with_failure_context`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureOutcome {
	/// Exactly the result the ordinary entry point would have returned.
	pub result: Result<(), ParseError>,
	/// The captured failing configuration, present when the executor ran and
	/// failed, and absent on success or when the plan was refused before any
	/// configuration existed (a plan defect, reported by `result`). Every error
	/// returned by an executed run names a capture site that fired, so for an
	/// executed plan `failure` is present exactly when `result` is `Err`; the
	/// owned evidence is materialized once, at that rejection, and never on a
	/// successful capture-enabled parse.
	pub failure: Option<FailureContext>,
}

/// Owned derivation observations produced by the shared runtime executor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeEvent {
	/// A terminal became a leaf in the derivation.
	TerminalRead { terminal: String, span: Option<TargetSpan> },
	/// A production reduced over `arity` immediate symbols.
	///
	/// `final_node` is the plan-local index into `RuntimeGrammar::nodes` of the
	/// exact completed machine node. It is not a source-occurrence/path identity
	/// and is not portable across plans.
	ProductionReduced { final_node: u32, arity: usize },
	/// The axiom reduced at EOF.
	Accepted,
	/// Parsing failed; the return value retains the full typed error.
	Failed { kind: ParseErrorKind },
}

/// Receives owned bottom-up derivation events without changing parse control.
///
/// Nullable-cycle guard snapshots are internal control state, not observer
/// events. They are counted only at non-consuming actions; successful shifts
/// consume their lookahead and reset the guard before the next token is read.
pub trait RuntimeObserver {
	/// Observes one event. The callback may retain it but cannot abort the parse.
	fn on_event(&mut self, _event: RuntimeEvent) {}
}

/// Diagnostic physical-operation counts for benchmark probes, not a timing API.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimeProfile {
	pub steps: u64,
	pub action_lookups: u64,
	pub goto_lookups: u64,
	pub nonterminal_map_builds: u64,
	pub nonterminal_map_entries: u64,
	pub shifts: u64,
	pub reductions: u64,
	pub accepted: u64,
	pub closure_activations: u64,
	pub closure_candidate_visits: u64,
	pub closure_recipe_lookups: u64,
	pub closure_steps: u64,
	pub candidate_insertions: u64,
	pub candidate_filter_checks: u64,
	pub candidate_matches: u64,
	pub candidate_flow_lookups: u64,
	pub candidate_flow_rows: u64,
	pub candidate_dedup_tests: u64,
	pub canonicalize_calls: u64,
	pub canonicalize_elements: u64,
	pub rho_set_builds: u64,
	pub rho_union_ops: u64,
	pub rho_union_atoms_added: u64,
	pub rho_union_input_atoms: u64,
	pub rho_membership_tests: u64,
	pub rho_clone_ops: u64,
	pub rho_clone_atoms: u64,
	pub candidate_cardinality_samples: u64,
	pub candidate_cardinality_total: u64,
	pub candidate_cardinality_max: u64,
	pub rho_cardinality_samples: u64,
	pub rho_cardinality_total: u64,
	pub rho_cardinality_max: u64,
	pub origin_restorations: u64,
	pub origin_candidates_restored: u64,
	pub origin_stack_entries_discarded: u64,
	/// Guard configurations snapshotted; the normal path records non-consuming actions only.
	pub no_progress_snapshot_count: u64,
	/// Total stack frames copied into those snapshots.
	pub no_progress_snapshot_entries: u64,
	/// Estimated frame payload bytes copied, excluding allocation overhead.
	pub no_progress_snapshot_bytes: u64,
	/// Chain digest of the stack as recorded by the final guard snapshot. The guard
	/// is the only consumer of these digests, so this is the last stack identity the
	/// nullable-cycle check actually compared — under the non-consuming policy that
	/// is the deepest non-consuming step, not the final step of the parse.
	pub no_progress_snapshot_digest_final: u64,
	/// Executor state at the final guard snapshot, paired with the digest above so
	/// a digest value is never compared without the stack shape that produced it.
	pub no_progress_snapshot_state_final: u64,
	/// Times the guard found an already-recorded configuration and rejected the
	/// parse as a nullable reduction cycle.
	pub no_progress_cycle_detections: u64,
	pub stack_digest_updates: u64,
	pub frame_hashes: u64,
	pub terminal_id_probes: u64,
	pub token_name_resolutions: u64,
	pub closure_terminal_name_resolutions: u64,
	pub terminal_name_clones: u64,
	pub observer_events: u64,
	pub maximum_stack_depth: u64,
}

/// Plan whose structural invariants have been validated and whose contents are
/// immutable through this handle. Construct one when repeated execution should
/// carry validation forward instead of rechecking the same tables per parse.
#[derive(Clone, Debug)]
pub struct ValidatedPlan {
	plan: RuntimePlan,
	/// Digest of this plan's serialized payload section, computed once at
	/// construction. It is the plan's deployable identity: the same bytes a consumer
	/// verifies a diagnostic projection against, and the stamp failure contexts carry
	/// so [`LoadedArtifact::explain`] can tell a context produced by executing *this*
	/// plan from any other plan's — including one with an identical coordinate domain.
	payload_digest: ArtifactDigest,
}

impl ValidatedPlan {
	/// Validates a hand-built plan and takes ownership of it.
	///
	/// Hand-built means exactly the in-memory deploy route: the plan never passed the
	/// encoder, so it can be structurally valid and still exceed the codec's own
	/// deployment limits — the dense dispatch tables are `states × symbols`, and a
	/// legal shape can push one counted section past the item bound. Such a plan is
	/// refused as [`PlanValidationError::Unencodable`], never panicked: a plan that
	/// could never round-trip through an envelope has no deployable payload identity,
	/// and the refusal the codec performs on bytes is owed as a typed error here too.
	pub fn new(plan: RuntimePlan) -> Result<Self, PlanValidationError> {
		plan.validate()?;
		// Payload serialization fails only with `TooLarge`; any codec refusal at this
		// point means exactly one thing: this plan cannot be deployed. The refusal
		// carries the codec's own diagnostic — bound, section, dimensions — so an
		// author who built this plan is told what to shrink instead of guessing.
		let payload_digest = plan.payload_digest().map_err(|error| match error {
			ArtifactError::TooLarge => PlanValidationError::Unencodable(plan.deployability_diagnostic()),
			other => PlanValidationError::Unencodable(format!("codec refused the payload: {other}")),
		})?;
		Ok(Self { payload_digest, plan })
	}

	/// Decodes and validates an artifact into a mutation-proof execution handle.
	///
	/// The handle is the execution-only entry to a deployed plan: construction is
	/// where every structural check and every codec bound is paid once, and each
	/// later `parse_runtime_plan` execution rechecks nothing. This example
	/// hand-authors the smallest executable plan (one nullable reducible node
	/// whose only lookahead is end-of-input, so a single state's EOF action code
	/// `2` — the `states.len() + 1` reduce base plus this reduction's index —
	/// selects `reductions[0]`) and re-enters through the bytes, because the
	/// bytes, not the in-memory tables, are the deployment unit. The repository
	/// pairs this route with generated artifacts in `examples/runtime-artifact*`;
	/// hand-authoring keeps the example generator-free, which is exactly the mode
	/// this module serves.
	///
	/// # Errors
	///
	/// Returns [`ArtifactError`] when the bytes are not a well-framed artifact of
	/// a supported version, exceed the published size bounds, or decode to a plan
	/// that fails structural validation. A refusal leaves no handle: there is no
	/// partially validated way to reach execution from these bytes.
	///
	/// ```
	/// use pyglot::recognizer::{
	///     RuntimeCandidate, RuntimeDispatch, RuntimeGrammar, RuntimeInitialSet, RuntimeLookahead,
	///     RuntimeNode, RuntimePlan, RuntimeReduction, RuntimeRule, RuntimeState, RuntimeTokenSource,
	///     ValidatedPlan, parse_runtime_plan,
	/// };
	///
	/// let plan = RuntimePlan {
	///     grammar: RuntimeGrammar {
	///         rules: vec![RuntimeRule { name: "Start".into(), entry_node: 0 }],
	///         nodes: vec![RuntimeNode { rule: 0, reducible: true }],
	///         edges: vec![],
	///         axiom_rule: 0,
	///     },
	///     start_state: 0,
	///     states: vec![RuntimeState {
	///         id: 0,
	///         candidates: vec![RuntimeCandidate {
	///             node: 0,
	///             lookahead: vec![RuntimeLookahead::EndOfInput],
	///         }],
	///         base_nodes: vec![],
	///     }],
	///     transitions: vec![],
	///     dispatch: RuntimeDispatch {
	///         terminals: vec![],
	///         nonterminals: vec![],
	///         action_codes: vec![2], // one EOF cell, selecting reductions[0]
	///         nonterminal_targets: vec![],
	///         reductions: vec![RuntimeReduction {
	///             node: 0,
	///             initial: true,
	///             lhs_rule: 0,
	///             dispatch_id: None,
	///             flow_id: None,
	///         }],
	///     },
	///     initial_terminals: vec![RuntimeInitialSet {
	///         node: 0,
	///         terminals: vec![],
	///         nullable: true,
	///     }],
	///     candidate_flows: vec![],
	///     closure_recipes: vec![],
	/// };
	/// let bytes = plan.to_bytes().expect("canonical artifact bytes");
	///
	/// let validated = ValidatedPlan::from_bytes(&bytes).expect("decodes and validates once");
	///
	/// struct Exhausted;
	/// impl RuntimeTokenSource for Exhausted {
	///     fn peek(&mut self) -> Option<&str> {
	///         None
	///     }
	///     fn bump(&mut self) {}
	/// }
	/// parse_runtime_plan(&validated, &mut Exhausted, None).expect("empty input completes the nullable axiom");
	/// ```
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, ArtifactError> {
		RuntimePlan::from_bytes(bytes).and_then(Self::finish)
	}

	/// Wraps a plan whose structural validation already happened this load (the envelope
	/// decoders validate after decode). Private: validation cannot be skipped by any
	/// path that did not just perform it.
	pub(in crate::recognizer) fn from_decoded(plan: RuntimePlan) -> Self {
		// Not a hope but a bound: the decoders capped every counted section at
		// MAX_ITEMS and every allocation at MAX_DECODED_ALLOCATION_BYTES, and framing
		// capped the payload at MAX_ARTIFACT_BYTES. Encoding is canonical — the
		// round-trip property tests pin `encode(decode(bytes)) == bytes` — so
		// re-serializing a decoded plan reproduces the payload slice it came from and
		// cannot cross a limit the decoder did not already enforce.
		Self::finish(plan).expect("decoded plans re-serialize within the limits that bounded them")
	}

	/// Derives the payload identity once per handle. Re-serializing here is deliberate:
	/// the digest must cover the exact bytes the deployed envelope would carry, which
	/// is the codec's own serialization, not a structural lookalike. The cost is one
	/// hash pass over the payload at construction — never per parse or per failure.
	fn finish(plan: RuntimePlan) -> Result<Self, ArtifactError> {
		Ok(Self { payload_digest: plan.payload_digest()?, plan })
	}

	/// Borrows the validated immutable runtime data.
	pub fn as_plan(&self) -> &RuntimePlan { &self.plan }

	/// The artifact-payload identity of this plan (see the field documentation).
	pub fn payload_digest(&self) -> ArtifactDigest { self.payload_digest }
}

/// The single authoritative execution input selected by an [`ExecutionPlan`].
///
/// Entry points capture it once per execution and pass the captured value to
/// every phase of that run (identity binding, recognition, failure
/// materialization), so this enum is both the *selection* and the *binding*: a
/// run cannot consult a second selection later and end up describing two plans.
#[derive(Clone, Copy, Debug)]
pub enum ExecutionPlanInput<'a> {
	/// Mutable/public wire data; the executor validates it before use.
	Unvalidated(&'a RuntimePlan),
	/// Immutable data whose structural validation is already carried by the handle.
	Validated(&'a ValidatedPlan),
}

/// Adapter seam for generator-produced compiled plans and decoded runtime plans.
/// Implementors return exactly one authoritative input; the executor never
/// accepts separate mutable and validated views that could disagree. It never
/// reaches back into a generator or source grammar.
pub trait ExecutionPlan {
	/// Selects the one runtime view used for this parse.
	///
	/// This is the *only* authority the trait exposes. Diagnostic provenance (the
	/// identity stamped into captured failure contexts) is derived from exactly the
	/// input this method selects — there is deliberately no second digest method that
	/// an implementation could steer away from the executed plan, because an
	/// independently supplied identity is precisely the pairing defect the stamp
	/// exists to prevent.
	///
	/// One authority is only useful if it is also consulted once, and this executor
	/// guarantees that: every execution entry point calls this method exactly once
	/// at its own boundary and threads the captured [`ExecutionPlanInput`] through
	/// the whole run. The guarantee is needed because the method takes `&self` and
	/// is publicly implementable, so nothing stops an implementation from returning
	/// a *different* plan on successive calls — a `Cell<usize>` alternating between
	/// two plans is enough, and an ordinary stateful adapter (a lazily reloaded
	/// table, a staged/canary pair) drifts the same way without intending to. Were
	/// an entry point to call twice, it could bind one plan's payload identity,
	/// recognize another plan's tables and expand the captured coordinates against
	/// the first plan's names again: plans with the same coordinate shape pass every
	/// coordinate check the diagnostic pairing performs, so the result is a
	/// confidently mis-attributed failure in safe Rust. The executable owner of that
	/// property is `core/tests/plan_selection_single_call.rs`.
	fn execution_input(&self) -> ExecutionPlanInput<'_>;
}

impl ExecutionPlan for RuntimePlan {
	fn execution_input(&self) -> ExecutionPlanInput<'_> { ExecutionPlanInput::Unvalidated(self) }
}

impl ExecutionPlan for ValidatedPlan {
	fn execution_input(&self) -> ExecutionPlanInput<'_> { ExecutionPlanInput::Validated(self) }
}

/// Canonical topology retained by an executable runtime plan.
///
/// The topology carries only facts the current executor needs: stable names for
/// observations, reducibility, labeled transitions, rule entry and axiom. It
/// does not contain grammar-source provenance or the generator's source model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeGrammar {
	pub rules: Vec<RuntimeRule>,
	pub nodes: Vec<RuntimeNode>,
	pub edges: Vec<RuntimeEdge>,
	pub axiom_rule: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeRule {
	pub name: String,
	pub entry_node: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeNode {
	pub rule: u32,
	pub reducible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeEdge {
	pub from: u32,
	pub symbol: RuntimeSymbol,
	pub to: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RuntimeSymbol {
	Terminal(String),
	Nonterminal(u32),
}

/// Static ELR execution data. Runtime candidate rho, origins and stack are
/// intentionally absent and are created afresh for every parse. These wire
/// sections use plan-local coordinates: state IDs index `states`, node IDs index
/// `grammar.nodes`, rule IDs index `grammar.rules`, and terminal IDs are positions
/// in the sorted `dispatch.terminals` vocabulary. None is a source-occurrence ID.
/// Structural validation checks bounded table shape and cross-section references;
/// it does not prove grammar provenance, language equivalence, or termination for
/// arbitrary untrusted inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimePlan {
	/// Canonical topology and rule/node names retained for execution and events.
	pub grammar: RuntimeGrammar,
	/// State coordinate in this plan's state table.
	pub start_state: u32,
	/// Static state contexts: grouped pi envelopes and shifted base-node subsets.
	pub states: Vec<RuntimeState>,
	/// Inspectable state transitions, separate from runtime candidate-flow edges.
	pub transitions: Vec<RuntimeTransition>,
	/// Dense action/goto payload with plan-local terminal/rule coordinates.
	pub dispatch: RuntimeDispatch,
	/// Initial-node terminal/nullable facts used to seed closure summaries.
	pub initial_terminals: Vec<RuntimeInitialSet>,
	/// Per-state, per-symbol, per-source physical candidate transitions.
	pub candidate_flows: Vec<RuntimeCandidateFlow>,
	/// Static closure summaries keyed by state and physical source node.
	pub closure_recipes: Vec<RuntimeClosureRecipe>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeState {
	/// Contiguous state-table coordinate, local to this artifact.
	pub id: u32,
	/// Static pi envelopes; execution refines them into origin-specific rho sets.
	pub candidates: Vec<RuntimeCandidate>,
	/// Shifted-in base subset, distinct from closure candidates.
	pub base_nodes: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeCandidate {
	/// Physical graph-node coordinate in `RuntimeGrammar::nodes`.
	pub node: u32,
	/// Static grouped pi context, not the dynamic per-origin runtime rho.
	pub lookahead: Vec<RuntimeLookahead>,
}

/// EOF is a distinct control atom, never an authored terminal spelling.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RuntimeLookahead {
	Terminal(String),
	EndOfInput,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeTransition {
	pub from: u32,
	pub to: u32,
	pub symbol: RuntimeSymbol,
}

/// Dense artifact-local action/goto storage produced with the parser plan.
/// Terminal IDs are indices into this strictly sorted plan-local vocabulary;
/// nonterminal coordinates are grammar rule IDs. The final action column is
/// genuine EOF and never occupies an authored-terminal coordinate.
///
/// There is no terminal goto table. A shift's destination *is* its action code:
/// the driver's shift step takes `code − 1` as the state to enter, so a
/// `states × terminals` array of state-id-plus-one targets would carry the same
/// destinations a second time, be validated a second time, and still be read by
/// nothing — no decision indexes it. `nonterminal_targets` is the one goto table
/// execution consults, because a reduction's destination is not implied by the
/// reduce code (which selects a reduction descriptor, not a state). The generator
/// keeps its own terminal goto table inside the pilot, where the canonical-edge
/// cross-check and the diagnostic read-out do use it, and projects only the
/// columns execution reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeDispatch {
	/// Sorted unique authored terminal names; indexes are plan-local IDs.
	pub terminals: Vec<String>,
	/// Rule IDs in this plan's grammar domain.
	pub nonterminals: Vec<u32>,
	/// Row-major action payload, including one trailing EOF column per state.
	/// A code in `1..=state_count` is a shift into state `code − 1`, so this field
	/// is the plan's only carrier of shift destinations.
	pub action_codes: Vec<u32>,
	/// Row-major nonterminal goto targets encoded as state-id-plus-one, read after
	/// a reduction at `restored_state * nonterminals.len() + lhs_column`.
	pub nonterminal_targets: Vec<u32>,
	/// Reduction descriptors referenced by action codes.
	pub reductions: Vec<RuntimeReduction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeReduction {
	pub node: u32,
	pub initial: bool,
	pub lhs_rule: u32,
	pub dispatch_id: Option<u32>,
	pub flow_id: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeInitialSet {
	/// Physical graph-node coordinate in the owning plan.
	pub node: u32,
	/// Sorted unique authored names from the owning plan's terminal vocabulary.
	pub terminals: Vec<String>,
	/// Whether the associated call can return without consuming a terminal.
	pub nullable: bool,
}

/// Runtime edge lookup row; every coordinate belongs to this plan's state or
/// grammar-node domain, and `symbol` preserves terminal-name/rule-ID identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeCandidateFlow {
	/// State-table coordinate where this transition is active.
	pub state: u32,
	/// Authored terminal name or plan-local grammar rule ID.
	pub symbol: RuntimeSymbol,
	/// Physical source node in `grammar.nodes`.
	pub source_node: u32,
	/// Physical target node in `grammar.nodes`.
	pub target_node: u32,
}

/// Static closure payload keyed by a state and a physical source candidate.
/// Terminal names in its steps must resolve in the owning plan's dispatch
/// vocabulary; closure creates dynamic rho sets from these names at execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeClosureRecipe {
	/// State-table coordinate.
	pub state: u32,
	/// Physical source node in `grammar.nodes`.
	pub source_node: u32,
	/// Closure expansions indexed by their callee entry node and terminal facts.
	pub steps: Vec<RuntimeClosureStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeClosureStep {
	/// Physical callee-entry node in the owning plan's grammar graph.
	pub callee_entry: u32,
	/// Sorted unique authored names resolved through the plan-local dispatch IDs.
	pub initial_terminals: Vec<String>,
	/// When true, closure unions the caller candidate's dynamic rho into the seed.
	pub nullable: bool,
}

/// A typed failure to validate a decoded runtime plan before execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanValidationError {
	Empty(&'static str),
	InvalidReference(&'static str, u32),
	NonContiguousState(u32),
	InvalidTopology(&'static str),
	/// The plan is structurally valid but cannot be deployed: its payload exceeds
	/// the codec's per-section item bound or artifact byte limits, so no envelope —
	/// and therefore no deployable payload identity — exists for it. The reason
	/// names which bound was exceeded and which counted section crossed it (with
	/// the multiplying dimensions for the dense dispatch tables), so a caller knows
	/// what to shrink; see `RuntimePlan::deployability_diagnostic` (private classifier).
	Unencodable(String),
}

impl fmt::Display for PlanValidationError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Empty(section) => write!(f, "runtime plan has empty {section}"),
			Self::InvalidReference(section, id) => {
				write!(f, "runtime plan {section} reference {id} is invalid")
			}
			Self::NonContiguousState(id) => write!(f, "runtime plan state id {id} is not contiguous"),
			Self::InvalidTopology(reason) => write!(f, "runtime plan topology is invalid: {reason}"),
			Self::Unencodable(reason) => write!(f, "runtime plan cannot be deployed: {reason}"),
		}
	}
}

impl std::error::Error for PlanValidationError {}

const MAGIC: &[u8; 8] = b"PYGRUN\0\0";
/// PLAN payload layout version.
///
/// Version 2 removed the terminal goto column: the payload field sequence after
/// `action_codes` is `nonterminal_targets` and then the reduction descriptors,
/// where version 1 wrote a `states × terminals` terminal goto array between them.
/// The version sits at a fixed header offset and [`frame_envelope`] checks it
/// before a single payload byte is interpreted as a field, so the refusal is clean
/// in **both** directions: this runtime answers a version-1 envelope with
/// `UnsupportedVersion(1)` rather than reading its third array as reductions, and
/// a deployed version-1 binary answers this one with `UnsupportedVersion(2)`
/// rather than reading this payload's goto array through the version-1 offset —
/// the mis-decode hazard that gave the diagnostic sidecar its own new section
/// identity (see [`SECTION_DIAGNOSTIC_PROJECTION_V2`]) does not arise here, because
/// one envelope-level version gates the whole payload.
/// No cross-version compatibility is offered in either direction.
const FORMAT_VERSION: u16 = 2;
const BACKEND_ELR1: u8 = 1;
const SECTION_PLAN: u32 = 0x504c_414e;
/// Optional second envelope section carrying the derived diagnostic projection.
///
/// Was additive within `FORMAT_VERSION` 1: a consumer that could not read it rejected
/// the envelope instead of ignoring the section, so a sidecar could never be silently
/// dropped by a consumer that would then present plain expectations as authored evidence.
/// Section identity of the **v1** diagnostic projection format, retained solely so a
/// v2 loader can *name* a legacy sidecar instead of misreading it: v1 records embed
/// owner and symbol strings and share no layout with v2, so no v1 payload is ever
/// parsed by this runtime. The identity itself is never written again.
const SECTION_DIAGNOSTIC_PROJECTION: u32 = 0x4450_524a;

/// Section identity of the current (v2) diagnostic projection format: flat 14-byte
/// edge-keyed records, no shipped names, source-snapshot digest in the header.
///
/// v2 deliberately got a **new section identity** rather than reusing `DPRJ` with a
/// version field bumped to 2. The version field alone protects this loader (it gates
/// before layout interpretation), but it cannot protect a deployed v1 reader: that
/// reader would classify the v2 section as its own kind and attempt a v1 layout
/// decode, yielding a *plausible garbage* capability table or a truncated-report —
/// mis-decode, not refusal. Under a distinct identity a v1 reader sees an unknown
/// section leading the tail and refuses it by name (`UnrecognizedSection`), while the
/// independently validated plan beside it still loads. Cross-version matrix, pinned
/// by tests in both directions: v2 reader + v1 section = typed legacy defect; v2
/// reader + v2 section with a foreign version field = typed unsupported version; v1
/// reader + v2 section = typed unknown section (fixed behavior of deployed binaries,
/// stated here for maintainers reading both sources).
const SECTION_DIAGNOSTIC_PROJECTION_V2: u32 = 0x4450_5256;
/// The framed-artifact byte bound the codec enforces, published so tooling and
/// documentation quote the enforced number instead of restating it (the private
/// constant stays the single enforcement site).
pub const MAX_PLAN_ARTIFACT_BYTES: usize = MAX_ARTIFACT_BYTES;
/// The per-counted-section entry bound the codec's writer enforces, published for
/// the same reason as [`MAX_PLAN_ARTIFACT_BYTES`]. Dense dispatch tables are the
/// shapes that reach it: validity pins them to states x symbols (see
/// [`RuntimePlan::validate`]), so a grammar family's distance to this bound is the
/// product of its state count and its symbol width.
pub const MAX_PLAN_SECTION_ITEMS: usize = MAX_ITEMS;

/// Byte offset of the PLAN section's declared payload length inside an envelope:
/// 8-byte magic + u16 version + u8 backend tag + u32 section identity. This is the
/// one written-down definition of the framing; the encoder patches through
/// [`Writer::patch_plan_payload_length`] and every decode/digest path routes through
/// [`frame_envelope`], so a helper can never drift from the layout it re-parses.
const PLAN_PAYLOAD_LENGTH_OFFSET: usize = 15;
/// Byte offset at which the PLAN payload itself begins (the length prefix adds four).
const PLAN_PAYLOAD_OFFSET: usize = PLAN_PAYLOAD_LENGTH_OFFSET + 4;

/// Internal split of an envelope into its plan and the *declared* framing that
/// isolated the plan payload from everything after it.
///
/// `payload_digest` is the digest of exactly the declared PLAN payload slice, and
/// `tail` begins at the declared payload end — never at a decoder's incidental
/// stopping position. Declaration, decoded contents and hashed bytes agree by
/// construction: the PLAN decode reads only the bounded payload slice and must
/// consume it entirely, so a length lie is a malformed envelope (a question-1
/// failure), not a digest that quietly covers different bytes than were executed.
pub(in crate::recognizer) struct DecodedEnvelope<'a> {
	plan: RuntimePlan,
	payload_digest: evidence::ArtifactDigest,
	tail: &'a [u8],
}

/// Structure-first framing of an envelope, shared by every consumer of the bytes.
///
/// Checks the fixed header and section identity, extracts the PLAN payload using
/// only checked arithmetic against the buffer, and returns the declared tail. This
/// is the single answer to *"is the envelope structurally well-formed enough to
/// locate and identify its PLAN section?"* — an artifact that fails here has no
/// trustworthy plan or section boundary, so no loader may treat anything about it
/// as merely an absent optional capability.
pub(in crate::recognizer) fn frame_envelope(
	bytes: &[u8],
) -> Result<(&[u8], &[u8], evidence::ArtifactDigest), ArtifactError> {
	if bytes.len() > MAX_ARTIFACT_BYTES {
		return Err(ArtifactError::TooLarge);
	}
	let mut header = Reader::new(bytes);
	if header.take(8)? != MAGIC {
		return Err(ArtifactError::InvalidMagic);
	}
	let version = header.u16()?;
	if version != FORMAT_VERSION {
		return Err(ArtifactError::UnsupportedVersion(version));
	}
	match header.u8()? {
		BACKEND_ELR1 => {}
		other => return Err(ArtifactError::UnsupportedBackend(other)),
	}
	let section = header.u32()?;
	if section != SECTION_PLAN {
		return Err(ArtifactError::WrongSection(section));
	}
	let payload_len = header.u32()? as usize;
	// The declared length bounds both the payload slice and the tail, so this is
	// also the check that stops a lying length from smuggling section bytes into
	// the plan payload (or its digest).
	let payload_end =
		PLAN_PAYLOAD_OFFSET.checked_add(payload_len).ok_or(ArtifactError::InvalidLength)?;
	if payload_end > bytes.len() {
		return Err(ArtifactError::Truncated);
	}
	let payload = &bytes[PLAN_PAYLOAD_OFFSET..payload_end];
	let tail = &bytes[payload_end..];
	let payload_digest = evidence::section_digest(payload);
	Ok((payload, tail, payload_digest))
}

/// Errors from the portable runtime envelope/ELR codec's **structural** boundary: an
/// `Err` here always means the envelope or its PLAN section itself is unusable (bad
/// framing, declared lengths disagreeing with decoded contents, malformed or invalid
/// plan), never that the optional diagnostic capability is missing or broken. The
/// capability is a separate typed answer on [`LoadedArtifact::projection`] — a defective
/// sidecar must not deny a consumer the independently validated plan beside it, and a
/// malformed envelope must not be silently downgraded into "capability absent".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtifactError {
	Truncated,
	InvalidMagic,
	UnsupportedVersion(u16),
	UnsupportedBackend(u8),
	WrongSection(u32),
	/// A declared length disagrees with the decoded contents: the PLAN payload was
	/// declared longer than it decodes, or carries bytes the codec did not consume.
	InvalidLength,
	TooLarge,
	InvalidUtf8,
	InvalidTag(u8),
	InvalidPlan(PlanValidationError),
	/// Bytes follow the declared PLAN payload for a loader that accepts no sections
	/// ([`RuntimePlan::from_bytes`]). Other loaders classify those bytes as the
	/// diagnostic capability instead of refusing the artifact.
	TrailingBytes,
	/// A *producer* detected its own inconsistent output and refused to emit it.
	///
	/// Distinct from every other variant, which describes a defect found in bytes
	/// arriving from elsewhere: `encode_artifact` uses this when its own payload
	/// serialization or digest pairing fails, so "the producer caught itself" is a
	/// reportable fact different from "a buffer had the wrong length". Collapsing the
	/// two loses exactly the signal that made the producer-side check worth having.
	ProducerRejected(&'static str),
}

impl fmt::Display for ArtifactError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Truncated => f.write_str("truncated runtime artifact"),
			Self::InvalidMagic => f.write_str("invalid runtime artifact magic"),
			Self::UnsupportedVersion(v) => write!(f, "unsupported runtime artifact version {v}"),
			Self::UnsupportedBackend(v) => write!(f, "unsupported runtime artifact backend {v}"),
			Self::WrongSection(v) => write!(f, "unexpected runtime artifact section {v:#x}"),
			Self::InvalidLength => f.write_str("invalid runtime artifact length or count"),
			Self::TooLarge => f.write_str("runtime artifact exceeds allocation bound"),
			Self::InvalidUtf8 => f.write_str("runtime artifact contains malformed UTF-8"),
			Self::InvalidTag(v) => write!(f, "invalid runtime artifact tag {v}"),
			Self::InvalidPlan(e) => write!(f, "invalid runtime plan: {e}"),
			Self::TrailingBytes => f.write_str("runtime artifact has trailing bytes"),
			Self::ProducerRejected(reason) => write!(f, "producer rejected: {reason}"),
		}
	}
}
impl std::error::Error for ArtifactError {}

impl RuntimePlan {
	/// Names the plan-internal owner rule and symbol of one grammar-edge ordinal.
	///
	/// The deployed diagnostic record carries only the edge ordinal (see the projection
	/// module's v2 record contract): the owner rule name and the edge's symbol are the
	/// two facts a consumer needs to *phrase* an authored pointer, and both already live
	/// in the plan's own tables, so the sidecar ships neither — a deployed artifact
	/// cannot then carry a name that disagrees with the tables its digest binds. The
	/// cost is exactly what the drop saves: two table lookups and one name clone per
	/// phrased pointer, on failure paths only. Returns `None` for an ordinal outside
	/// `grammar.edges`; projection entries are range-checked against the coordinate
	/// frame before any coordinate frame validation runs, so this guards the accessor
	/// itself, not the projection path.
	pub fn edge_description(&self, edge: u32) -> Option<(&str, &RuntimeSymbol)> {
		let edge = self.grammar.edges.get(edge as usize)?;
		let owner_rule =
			self.grammar.rules.get(self.grammar.nodes.get(edge.from as usize)?.rule as usize)?;
		Some((&owner_rule.name, &edge.symbol))
	}

	/// The artifact-payload identity of this plan's serialization.
	///
	/// Same bytes, same identity — two independent loads of one artifact agree, which
	/// is the intended equivalence for diagnostic pairing. Cost: one serialization and
	/// hash pass per call; cached by [`ValidatedPlan`], computed on demand here.
	///
	/// Canonical round-trip note: this digest covers `plan_payload_bytes()` — the
	/// codec's own serialization — while a loaded artifact's stored digest covers the
	/// payload bytes it decoded. The codec is canonical (M1's framing tests pin
	/// `decode(encode(plan)) == plan` and `encode(decode(bytes)) == bytes`), and the
	/// round-trip property test below re-pins equality of the two routes on real
	/// artifact bytes, because if they ever diverged every legitimate failure capture
	/// would silently become a foreign-context refusal — the worst possible failure
	/// mode for this mechanism, so it is tested rather than assumed.
	/// Returns `Err(ArtifactError::TooLarge)` when the payload cannot fit the codec's
	/// own limits — the honest refusal shared by every deploy route. The decode routes
	/// can never observe this error, because their decoders enforce the same bounds the
	/// encoder writes back into ([`ValidatedPlan::from_decoded` records the argument]);
	/// only a hand-built plan, which skipped the encoder, can arrive oversized.
	pub(in crate::recognizer) fn payload_digest(&self) -> Result<ArtifactDigest, ArtifactError> {
		evidence::plan_digest(self)
	}

	/// Estimates retained heap capacity of this immutable plan.
	///
	/// The estimate sums vector capacities and owned string capacities, excluding
	/// allocator metadata, alignment padding and per-parse execution allocations.
	pub fn estimated_retained_bytes(&self) -> usize {
		fn vec_bytes<T>(capacity: usize) -> usize { capacity.saturating_mul(std::mem::size_of::<T>()) }
		fn string_bytes(value: &String) -> usize { value.capacity() }
		fn symbol_bytes(value: &RuntimeSymbol) -> usize {
			match value {
				RuntimeSymbol::Terminal(name) => string_bytes(name),
				RuntimeSymbol::Nonterminal(_) => 0,
			}
		}
		let mut bytes = std::mem::size_of::<Self>();
		bytes += vec_bytes::<RuntimeRule>(self.grammar.rules.capacity());
		bytes += self.grammar.rules.iter().map(|rule| string_bytes(&rule.name)).sum::<usize>();
		bytes += vec_bytes::<RuntimeNode>(self.grammar.nodes.capacity());
		bytes += vec_bytes::<RuntimeEdge>(self.grammar.edges.capacity());
		bytes += self.grammar.edges.iter().map(|edge| symbol_bytes(&edge.symbol)).sum::<usize>();
		bytes += vec_bytes::<RuntimeState>(self.states.capacity());
		for state in &self.states {
			bytes += vec_bytes::<RuntimeCandidate>(state.candidates.capacity());
			bytes += vec_bytes::<u32>(state.base_nodes.capacity());
			for candidate in &state.candidates {
				bytes += vec_bytes::<RuntimeLookahead>(candidate.lookahead.capacity());
				bytes += candidate
					.lookahead
					.iter()
					.map(|atom| match atom {
						RuntimeLookahead::Terminal(name) => string_bytes(name),
						RuntimeLookahead::EndOfInput => 0,
					})
					.sum::<usize>();
			}
		}
		bytes += vec_bytes::<RuntimeTransition>(self.transitions.capacity());
		bytes += self.transitions.iter().map(|edge| symbol_bytes(&edge.symbol)).sum::<usize>();
		bytes += vec_bytes::<String>(self.dispatch.terminals.capacity());
		bytes += self.dispatch.terminals.iter().map(string_bytes).sum::<usize>();
		bytes += vec_bytes::<u32>(self.dispatch.nonterminals.capacity());
		bytes += vec_bytes::<u32>(self.dispatch.action_codes.capacity());
		bytes += vec_bytes::<u32>(self.dispatch.nonterminal_targets.capacity());
		bytes += vec_bytes::<RuntimeReduction>(self.dispatch.reductions.capacity());
		bytes += vec_bytes::<RuntimeInitialSet>(self.initial_terminals.capacity());
		for set in &self.initial_terminals {
			bytes += vec_bytes::<String>(set.terminals.capacity());
			bytes += set.terminals.iter().map(string_bytes).sum::<usize>();
		}
		bytes += vec_bytes::<RuntimeCandidateFlow>(self.candidate_flows.capacity());
		bytes += self.candidate_flows.iter().map(|flow| symbol_bytes(&flow.symbol)).sum::<usize>();
		bytes += vec_bytes::<RuntimeClosureRecipe>(self.closure_recipes.capacity());
		for recipe in &self.closure_recipes {
			bytes += vec_bytes::<RuntimeClosureStep>(recipe.steps.capacity());
			for step in &recipe.steps {
				bytes += vec_bytes::<String>(step.initial_terminals.capacity());
				bytes += step.initial_terminals.iter().map(string_bytes).sum::<usize>();
			}
		}
		bytes
	}

	/// Validates this mutable plan, then encodes it as a bounded fixed-width little-endian artifact.
	pub fn to_bytes(&self) -> Result<Vec<u8>, ArtifactError> {
		self.validate().map_err(ArtifactError::InvalidPlan)?;
		// Use the capacity estimate conservatively so a plan accepted for encoding
		// can also fit the decoder's aggregate retained-allocation bound.
		if self.estimated_retained_bytes().saturating_sub(std::mem::size_of::<Self>())
			> MAX_DECODED_ALLOCATION_BYTES
		{
			return Err(ArtifactError::TooLarge);
		}
		// The payload is serialized first so the declared length is written forward at
		// the one framing offset that belongs to it — through the same constant every
		// decoder reads — instead of back-patching a hard-coded slice after the fact.
		let payload = self.plan_payload_bytes()?;
		let mut w = Writer::new();
		w.extend_from_slice(MAGIC);
		w.u16(FORMAT_VERSION);
		w.u8(BACKEND_ELR1);
		w.u32(SECTION_PLAN);
		w.patch_plan_payload_length(payload.len())?;
		w.extend_from_slice(&payload);
		if w.len() > MAX_ARTIFACT_BYTES {
			return Err(ArtifactError::TooLarge);
		}
		Ok(w.into_bytes())
	}

	/// Serializes exactly the PLAN payload bytes — the byte sequence [`frame_envelope`]
	/// extracts at [`PLAN_PAYLOAD_OFFSET`] and whose digest binds a projection to a plan.
	/// Producers derive payloads and digests from this operation instead of reslicing an
	/// encoded envelope at hard-coded offsets.
	///
	/// Does not re-validate: the bytes describe whatever shape the value has; the
	/// envelope entry points validate before encoding and after decoding.
	pub(in crate::recognizer) fn plan_payload_bytes(&self) -> Result<Vec<u8>, ArtifactError> {
		let mut w = Writer::new();
		self.write_plan_payload(&mut w)?;
		// The byte bound is enforced once, outside the write body, so a reader of the
		// diagnostics can measure the exact payload length of a plan whose counts all
		// pass by re-running the same write with no size question in flight.
		if w.len() > MAX_ARTIFACT_BYTES {
			return Err(ArtifactError::TooLarge);
		}
		Ok(w.into_bytes())
	}

	/// Writes the PLAN payload field sequence into `w`. Enforces only the item bound
	/// (every `Writer::count`, including string lengths); the byte bound lives in the
	/// [`RuntimePlan::plan_payload_bytes`] wrapper, never here.
	fn write_plan_payload(&self, w: &mut Writer) -> Result<(), ArtifactError> {
		w.count(self.grammar.rules.len())?;
		for r in &self.grammar.rules {
			w.string(&r.name)?;
			w.u32(r.entry_node);
		}
		w.count(self.grammar.nodes.len())?;
		for n in &self.grammar.nodes {
			w.u32(n.rule);
			w.u8(u8::from(n.reducible));
		}
		w.count(self.grammar.edges.len())?;
		for e in &self.grammar.edges {
			w.u32(e.from);
			w.symbol(&e.symbol)?;
			w.u32(e.to);
		}
		w.u32(self.grammar.axiom_rule);
		w.u32(self.start_state);
		w.count(self.states.len())?;
		for s in &self.states {
			w.u32(s.id);
			w.count(s.candidates.len())?;
			for c in &s.candidates {
				w.u32(c.node);
				w.count(c.lookahead.len())?;
				for atom in &c.lookahead {
					match atom {
						RuntimeLookahead::Terminal(name) => {
							w.u8(0);
							w.string(name)?;
						}
						RuntimeLookahead::EndOfInput => w.u8(1),
					}
				}
			}
			w.count(s.base_nodes.len())?;
			for node in &s.base_nodes {
				w.u32(*node);
			}
		}
		w.count(self.transitions.len())?;
		for t in &self.transitions {
			w.u32(t.from);
			w.u32(t.to);
			w.symbol(&t.symbol)?;
		}
		w.strings(&self.dispatch.terminals)?;
		w.count(self.dispatch.nonterminals.len())?;
		for &rule in &self.dispatch.nonterminals {
			w.u32(rule);
		}
		w.words(&self.dispatch.action_codes)?;
		w.words(&self.dispatch.nonterminal_targets)?;
		w.count(self.dispatch.reductions.len())?;
		for reduction in &self.dispatch.reductions {
			w.u32(reduction.node);
			w.u8(u8::from(reduction.initial));
			w.u32(reduction.lhs_rule);
			w.option_u32(reduction.dispatch_id);
			w.option_u32(reduction.flow_id);
		}
		w.count(self.initial_terminals.len())?;
		for s in &self.initial_terminals {
			w.u32(s.node);
			w.u8(u8::from(s.nullable));
			w.strings(&s.terminals)?;
		}
		w.count(self.candidate_flows.len())?;
		for f in &self.candidate_flows {
			w.u32(f.state);
			w.symbol(&f.symbol)?;
			w.u32(f.source_node);
			w.u32(f.target_node);
		}
		w.count(self.closure_recipes.len())?;
		for r in &self.closure_recipes {
			w.u32(r.state);
			w.u32(r.source_node);
			w.count(r.steps.len())?;
			for s in &r.steps {
				w.u32(s.callee_entry);
				w.u8(u8::from(s.nullable));
				w.strings(&s.initial_terminals)?;
			}
		}
		Ok(())
	}

	/// Names the deployment-limit violation that made payload serialization refuse
	/// this plan, so a caller who hit [`PlanValidationError::Unencodable`] knows
	/// *what to shrink* instead of guessing.
	///
	/// The encoder ([`RuntimePlan::plan_payload_bytes`]) is the sole authority that
	/// refuses; this mirror exists only to make the refusal actionable. It walks
	/// the same counted sections in the same encode order against the same two
	/// constants, so it can differ from the encoder only in *which* violation it
	/// names first, never in whether a refusal exists; it must never gate acceptance
	/// in the encoder's place.
	///
	/// Every refusal the digest path can raise is one of two families, and the
	/// message says which: the entry bound ([`MAX_ITEMS`], enforced by *every*
	/// `Writer::count` — the top-level sections, the per-state and per-recipe
	/// nested lists, and every string's length, which the encoder also writes as a
	/// count) or the unframed-payload byte bound ([`MAX_ARTIFACT_BYTES`], enforced
	/// once at the end of [`RuntimePlan::plan_payload_bytes`]). The framed-artifact
	/// bound and the decoder's retained-allocation bound are enforced only by the
	/// envelope route in [`RuntimePlan::to_bytes`]; this diagnostic observes the
	/// digest route, cannot tell those two apart from the byte bound, and does not
	/// claim to.
	///
	/// Structural validity does not bound lengths against `MAX_ITEMS` — it checks
	/// ids and shape only — so this walk is the only place those counts are
	/// observed, and its count mirror must cover every `Writer::count` site or the
	/// fallback misattributes a nested overflow to the byte bound. The dense
	/// dispatch tables are the shapes that reach these in practice — structural
	/// validity forces their entries to be the product of two dimensions (see the
	/// dimension checks in [`RuntimePlan::validate`]) — so their violation names
	/// both factors, not just the product.
	fn deployability_diagnostic(&self) -> String {
		let state_count = self.states.len();
		let action_width = self.dispatch.terminals.len().saturating_add(1);
		// Counted sections in `plan_payload_bytes` order; the third element names
		// the two dimensions for the dense tables whose length validity pins to
		// their product (states x action slots, states x terminals, states x
		// nonterminals). The per-state nested counts ride with `states` because
		// the encoder checks them inside the states loop.
		let candidate_max = self.states.iter().map(|s| s.candidates.len()).max().unwrap_or(0);
		let lookahead_max = self
			.states
			.iter()
			.flat_map(|s| s.candidates.iter().map(|c| c.lookahead.len()))
			.max()
			.unwrap_or(0);
		let base_max = self.states.iter().map(|s| s.base_nodes.len()).max().unwrap_or(0);
		let initial_set_max =
			self.initial_terminals.iter().map(|set| set.terminals.len()).max().unwrap_or(0);
		let closure_step_max =
			self.closure_recipes.iter().map(|recipe| recipe.steps.len()).max().unwrap_or(0);
		let step_terminal_max = self
			.closure_recipes
			.iter()
			.flat_map(|recipe| recipe.steps.iter().map(|step| step.initial_terminals.len()))
			.max()
			.unwrap_or(0);
		// Strings are counted by their length at every site that writes them, so
		// one long string is an item-bound violation exactly like a long list;
		// the longest one stands for all of them under the encode-order-first
		// attribution convention.
		let (longest_string_len, longest_string_site) = self.longest_authored_string();
		// (section name, counted entries, dense-table dimensions when the shape's
		// validity pins the count to a product).
		type SectionFacts<'a> = (&'a str, usize, Option<(usize, &'a str, usize)>);
		let sections: [SectionFacts; 19] = [
			("grammar.rules", self.grammar.rules.len(), None),
			("grammar.nodes", self.grammar.nodes.len(), None),
			("grammar.edges", self.grammar.edges.len(), None),
			("states", state_count, None),
			("state candidate lists", candidate_max, None),
			("state candidate lookahead sets", lookahead_max, None),
			("state base-node lists", base_max, None),
			("transitions", self.transitions.len(), None),
			("dispatch.terminals", self.dispatch.terminals.len(), None),
			("dispatch.nonterminals", self.dispatch.nonterminals.len(), None),
			(
				"dispatch.action_codes",
				self.dispatch.action_codes.len(),
				Some((
					state_count,
					"action slots (one terminal plus end-of-input per state)",
					action_width,
				)),
			),
			(
				"dispatch.nonterminal_targets",
				self.dispatch.nonterminal_targets.len(),
				Some((state_count, "nonterminals per state", self.dispatch.nonterminals.len())),
			),
			("dispatch.reductions", self.dispatch.reductions.len(), None),
			("initial_terminals", self.initial_terminals.len(), None),
			("initial-terminal sets", initial_set_max, None),
			("candidate_flows", self.candidate_flows.len(), None),
			("closure_recipes", self.closure_recipes.len(), None),
			("closure recipe steps", closure_step_max, None),
			("closure step terminal lists", step_terminal_max, None),
		];
		for (name, len, dims) in sections {
			if len <= MAX_ITEMS {
				continue;
			}
			return match dims {
				Some((a, unit, b)) => format!(
					"payload exceeds the artifact item bound: counted list '{name}' holds {len} entries, past the {MAX_ITEMS}-entry limit for one counted list; the dense table is {a} states multiplied by {b} {unit}"
				),
				None => format!(
					"payload exceeds the artifact item bound: counted list '{name}' holds {len} entries, past the {MAX_ITEMS}-entry limit for one counted list"
				),
			};
		}
		// A string's length is a count too, and it is the one violation class the
		// list scan cannot see; check it separately so the fallback below is a
		// conclusion and not a guess.
		if longest_string_len > MAX_ITEMS {
			return format!(
				"payload exceeds the artifact item bound: the longest authored string holds {longest_string_len} bytes, past the {MAX_ITEMS}-entry length limit, written at {longest_string_site}"
			);
		}
		// Every counted list and string is in range and `validate` only bounds ids
		// and shape — no length-versus-item check exists there — so the encoder's
		// only remaining refusal is the byte bound at the end of
		// `plan_payload_bytes`. With counts proven in range, re-running the write
		// body reproduces the exact payload length: the unchecked part of the
		// encoder ran to completion by the argument above.
		let mut w = Writer::new();
		let payload_len = match self.write_plan_payload(&mut w) {
			Ok(()) => w.len(),
			// Unreachable by that argument; degrade rather than misattribute.
			Err(_) => 0,
		};
		format!(
			"payload exceeds the artifact byte bound: every counted list and string is within the {MAX_ITEMS}-entry bound, and the serialized payload measures {payload_len} bytes, past the {MAX_ARTIFACT_BYTES}-byte limit on the unframed payload"
		)
	}

	/// (length, write site) of the longest authored string the encoder counts.
	/// The site names the string's owner; long names are truncated so the
	/// refusal message stays a sentence and not a payload dump.
	fn longest_authored_string(&self) -> (usize, String) {
		fn short(name: &str) -> String {
			let cut = name.char_indices().nth(32).map(|(i, _)| i).unwrap_or(name.len());
			if cut < name.len() { format!("'{}…'", &name[..cut]) } else { format!("'{name}'") }
		}
		let mut best: Option<(usize, String)> = None;
		let mut consider = |len: usize, site: String| {
			if best.as_ref().is_none_or(|(best_len, _)| len > *best_len) {
				best = Some((len, site));
			}
		};
		for rule in &self.grammar.rules {
			consider(rule.name.len(), format!("grammar.rule '{}' name", short(&rule.name)));
		}
		for edge in &self.grammar.edges {
			if let RuntimeSymbol::Terminal(name) = &edge.symbol {
				consider(name.len(), format!("grammar.edge symbol {}", short(name)));
			}
		}
		for state in &self.states {
			for candidate in &state.candidates {
				for atom in &candidate.lookahead {
					if let RuntimeLookahead::Terminal(name) = atom {
						consider(name.len(), format!("state candidate lookahead {}", short(name)));
					}
				}
			}
		}
		for transition in &self.transitions {
			if let RuntimeSymbol::Terminal(name) = &transition.symbol {
				consider(name.len(), format!("transition symbol {}", short(name)));
			}
		}
		for name in &self.dispatch.terminals {
			consider(name.len(), format!("dispatch.terminal {}", short(name)));
		}
		for set in &self.initial_terminals {
			for name in &set.terminals {
				consider(name.len(), format!("initial-terminal set member {}", short(name)));
			}
		}
		for recipe in &self.closure_recipes {
			for step in &recipe.steps {
				for name in &step.initial_terminals {
					consider(name.len(), format!("closure step terminal {}", short(name)));
				}
			}
		}
		best.unwrap_or((0, "no authored strings".to_string()))
	}

	/// Strict plan-only load: decodes the envelope and validates the plan, and refuses
	/// any envelope carrying trailing sections.
	///
	/// This refusal is the declared policy of a strict whole-artifact consumer: a plan
	/// alone cannot tell a matching diagnostic section from a stale one, so silently
	/// dropping the section would let an unverified projection's presence or absence
	/// mean nothing. A consumer that wants recognition independently of the diagnostic
	/// capability uses [`LoadedArtifact::from_bytes`], which keeps the validated plan
	/// and reports the capability as a separate typed answer.
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, ArtifactError> {
		let decoded = Self::decode_envelope(bytes)?;
		if !decoded.tail.is_empty() {
			return Err(ArtifactError::TrailingBytes);
		}
		Ok(decoded.plan)
	}

	/// Decodes and validates the plan, derives the digest of its exact payload bytes,
	/// and classifies the optional diagnostic section that follows — the capability
	/// selection behind [`LoadedArtifact::from_bytes`].
	///
	/// An `Err` here means the envelope or PLAN itself is unusable. Well-framed
	/// envelopes always yield the plan plus a [`ProjectionCapability`] that answers the
	/// separate question "is the diagnostic capability present and valid for this exact
	/// plan": `Absent`, `Available` (verified against this plan payload), or `Invalid`
	/// with the typed reason.
	///
	/// Crate-internal by decision: the split return (plan + digest + separately
	/// verified capability) is a loader implementation detail, and handing it out
	/// publicly would keep open a door through which a consumer could assemble plan A
	/// beside capability B and bypass verification. The single supported public path
	/// is [`LoadedArtifact::from_bytes`], where plan, digest and capability cannot be
	/// re-paired. A future split need must arrive with a stated contract.
	pub(in crate::recognizer) fn from_bytes_with_projection(
		bytes: &[u8],
	) -> Result<(Self, ArtifactDigest, ProjectionCapability), ArtifactError> {
		let decoded = Self::decode_envelope(bytes)?;
		let capability =
			evidence::classify_projection_section(decoded.tail, &decoded.plan, decoded.payload_digest);
		Ok((decoded.plan, decoded.payload_digest, capability))
	}

	/// Frames the envelope (header, section identity, declared PLAN bounds), decodes
	/// the PLAN payload **through only its declared slice**, and derives the tail from
	/// the declared length rather than from where the decoder happened to stop.
	///
	/// The three byte identities this enforces are load-bearing: the declared payload
	/// slice, the bytes actually decoded, and the bytes the digest covers must be the
	/// same bytes. A decode stopping before the declared payload end is a lying length
	/// (`InvalidLength`); a decode running past it is `Truncated`. Both must fail the
	/// envelope outright: either would otherwise let one envelope present different
	/// contents under one digest, which is exactly the corruption a digest pairing is
	/// supposed to make impossible.
	fn decode_envelope(bytes: &[u8]) -> Result<DecodedEnvelope<'_>, ArtifactError> {
		let (payload, tail, payload_digest) = frame_envelope(bytes)?;
		// One reader, one shared allocation budget, over exactly the declared payload.
		let mut r = Reader::new(payload);
		let (mut rules, rule_count) = r.vector::<RuntimeRule>()?;
		for _ in 0..rule_count {
			rules.push(RuntimeRule { name: r.string()?, entry_node: r.u32()? });
		}
		let (mut nodes, node_count) = r.vector::<RuntimeNode>()?;
		for _ in 0..node_count {
			nodes.push(RuntimeNode { rule: r.u32()?, reducible: r.bool()? });
		}
		let (mut edges, edge_count) = r.vector::<RuntimeEdge>()?;
		for _ in 0..edge_count {
			edges.push(RuntimeEdge { from: r.u32()?, symbol: r.symbol()?, to: r.u32()? });
		}
		let grammar = RuntimeGrammar { rules, nodes, edges, axiom_rule: r.u32()? };
		let start_state = r.u32()?;
		let (mut states, state_count) = r.vector::<RuntimeState>()?;
		for _ in 0..state_count {
			let id = r.u32()?;
			let (mut candidates, candidate_count) = r.vector::<RuntimeCandidate>()?;
			for _ in 0..candidate_count {
				let node = r.u32()?;
				let (mut lookahead, lookahead_count) = r.vector::<RuntimeLookahead>()?;
				for _ in 0..lookahead_count {
					lookahead.push(match r.u8()? {
						0 => RuntimeLookahead::Terminal(r.string()?),
						1 => RuntimeLookahead::EndOfInput,
						tag => return Err(ArtifactError::InvalidTag(tag)),
					});
				}
				candidates.push(RuntimeCandidate { node, lookahead });
			}
			let (mut base_nodes, base_count) = r.vector::<u32>()?;
			for _ in 0..base_count {
				base_nodes.push(r.u32()?);
			}
			states.push(RuntimeState { id, candidates, base_nodes });
		}
		let (mut transitions, transition_count) = r.vector::<RuntimeTransition>()?;
		for _ in 0..transition_count {
			transitions.push(RuntimeTransition { from: r.u32()?, to: r.u32()?, symbol: r.symbol()? });
		}
		let terminals = r.strings()?;
		let nonterminals = r.words()?;
		let action_codes = r.words()?;
		let nonterminal_targets = r.words()?;
		let (mut reductions, reduction_count) = r.vector::<RuntimeReduction>()?;
		for _ in 0..reduction_count {
			reductions.push(RuntimeReduction {
				node: r.u32()?,
				initial: r.bool()?,
				lhs_rule: r.u32()?,
				dispatch_id: r.option_u32()?,
				flow_id: r.option_u32()?,
			});
		}
		let dispatch =
			RuntimeDispatch { terminals, nonterminals, action_codes, nonterminal_targets, reductions };
		let (mut initial_terminals, initial_count) = r.vector::<RuntimeInitialSet>()?;
		for _ in 0..initial_count {
			initial_terminals.push(RuntimeInitialSet {
				node: r.u32()?,
				nullable: r.bool()?,
				terminals: r.strings()?,
			});
		}
		let (mut candidate_flows, flow_count) = r.vector::<RuntimeCandidateFlow>()?;
		for _ in 0..flow_count {
			candidate_flows.push(RuntimeCandidateFlow {
				state: r.u32()?,
				symbol: r.symbol()?,
				source_node: r.u32()?,
				target_node: r.u32()?,
			});
		}
		let (mut closure_recipes, recipe_count) = r.vector::<RuntimeClosureRecipe>()?;
		for _ in 0..recipe_count {
			let state = r.u32()?;
			let source_node = r.u32()?;
			let (mut steps, step_count) = r.vector::<RuntimeClosureStep>()?;
			for _ in 0..step_count {
				steps.push(RuntimeClosureStep {
					callee_entry: r.u32()?,
					nullable: r.bool()?,
					initial_terminals: r.strings()?,
				});
			}
			closure_recipes.push(RuntimeClosureRecipe { state, source_node, steps });
		}
		// The plan decoded inside its declared payload; anything left over there means
		// the declared length lies about the payload's contents. The decoded bytes, the
		// hashed bytes and the PLAN section bytes must be the same bytes, and leftover
		// payload bytes are never a section boundary — the tail is the declared end.
		if r.position() != payload.len() {
			return Err(ArtifactError::InvalidLength);
		}
		let plan = Self {
			grammar,
			start_state,
			states,
			transitions,
			dispatch,
			initial_terminals,
			candidate_flows,
			closure_recipes,
		};
		plan.validate().map_err(ArtifactError::InvalidPlan)?;
		Ok(DecodedEnvelope { plan, payload_digest, tail })
	}

	/// Validates and executes this plan with fresh candidate rho, origins and stack state.
	///
	/// The plan is revalidated on each parse because its fields are public and may
	/// have been mutated since decoding. Invalid plans return a typed internal parse
	/// error instead of reaching executor indexing.
	pub fn parse(
		&self,
		tokens: &mut dyn RuntimeTokenSource,
		observer: Option<&mut dyn RuntimeObserver>,
	) -> Result<(), ParseError> {
		driver::parse(self, tokens, observer)
	}

	/// Reject malformed cross-section references before any executor indexing.
	/// Checks structural table shape, bounded coordinates, cross-section references,
	/// and sorted indexes required by execution. It does not authenticate the
	/// generator, prove grammar semantics, or guarantee bounded parse execution.
	pub fn validate(&self) -> Result<(), PlanValidationError> {
		if self.states.is_empty() {
			return Err(PlanValidationError::Empty("states"));
		}
		if self.grammar.rules.is_empty() {
			return Err(PlanValidationError::Empty("rules"));
		}
		if self.grammar.nodes.is_empty() {
			return Err(PlanValidationError::Empty("nodes"));
		}
		if self.start_state as usize >= self.states.len() {
			return Err(PlanValidationError::InvalidReference("start-state", self.start_state));
		}
		if self.grammar.axiom_rule as usize >= self.grammar.rules.len() {
			return Err(PlanValidationError::InvalidReference("axiom-rule", self.grammar.axiom_rule));
		}
		// Validate candidate names against a borrowed index once. Re-scanning all
		// grammar edges for every pi atom is quadratic and cloned each name.
		let grammar_terminals: HashSet<&str> = self
			.grammar
			.edges
			.iter()
			.filter_map(|edge| match &edge.symbol {
				RuntimeSymbol::Terminal(name) => Some(name.as_str()),
				RuntimeSymbol::Nonterminal(_) => None,
			})
			.collect();
		let dispatch_terminals: HashSet<&str> =
			self.dispatch.terminals.iter().map(String::as_str).collect();
		for (index, state) in self.states.iter().enumerate() {
			if state.candidates.windows(2).any(|pair| pair[0].node >= pair[1].node) {
				return Err(PlanValidationError::InvalidTopology(
					"state candidates are not strictly node-sorted",
				));
			}
			if state.id as usize != index {
				return Err(PlanValidationError::NonContiguousState(state.id));
			}
			for candidate in &state.candidates {
				if candidate.node as usize >= self.grammar.nodes.len() {
					return Err(PlanValidationError::InvalidReference("candidate-node", candidate.node));
				}
				if candidate.lookahead.is_empty() {
					return Err(PlanValidationError::InvalidTopology("empty static candidate pi"));
				}
				for atom in &candidate.lookahead {
					if let RuntimeLookahead::Terminal(name) = atom {
						if !grammar_terminals.contains(name.as_str())
							|| !dispatch_terminals.contains(name.as_str())
						{
							return Err(PlanValidationError::InvalidTopology(
								"candidate lookahead is absent from grammar or dispatch terminals",
							));
						}
					}
				}
			}
			for &node in &state.base_nodes {
				if node as usize >= self.grammar.nodes.len() {
					return Err(PlanValidationError::InvalidReference("base-node", node));
				}
				if state.candidates.binary_search_by_key(&node, |candidate| candidate.node).is_err() {
					return Err(PlanValidationError::InvalidTopology(
						"base node absent from candidate context",
					));
				}
			}
		}
		for rule in &self.grammar.rules {
			if rule.entry_node as usize >= self.grammar.nodes.len() {
				return Err(PlanValidationError::InvalidReference("rule-entry", rule.entry_node));
			}
		}
		for node in &self.grammar.nodes {
			if node.rule as usize >= self.grammar.rules.len() {
				return Err(PlanValidationError::InvalidReference("node-rule", node.rule));
			}
		}
		for edge in &self.grammar.edges {
			if edge.from as usize >= self.grammar.nodes.len()
				|| edge.to as usize >= self.grammar.nodes.len()
			{
				return Err(PlanValidationError::InvalidTopology("edge endpoint"));
			}
			if let RuntimeSymbol::Nonterminal(rule) = edge.symbol {
				if rule as usize >= self.grammar.rules.len() {
					return Err(PlanValidationError::InvalidReference("edge-rule", rule));
				}
			}
		}
		// Candidate-flow rows are cross-section references into this labeled
		// topology. Index each edge once so untrusted flow counts cannot multiply
		// validation work by repeatedly scanning the full grammar graph.
		let grammar_edges: HashSet<_> =
			self.grammar.edges.iter().map(|edge| (edge.from, &edge.symbol, edge.to)).collect();
		for transition in &self.transitions {
			if transition.from as usize >= self.states.len()
				|| transition.to as usize >= self.states.len()
			{
				return Err(PlanValidationError::InvalidTopology("pilot transition endpoint"));
			}
		}
		if self.dispatch.terminals.windows(2).any(|pair| pair[0] >= pair[1]) {
			return Err(PlanValidationError::InvalidTopology(
				"dispatch terminals are not strictly sorted",
			));
		}
		let state_count = self.states.len();
		let action_width = self
			.dispatch
			.terminals
			.len()
			.checked_add(1)
			.ok_or(PlanValidationError::InvalidTopology("action width overflow"))?;
		if self.dispatch.action_codes.len()
			!= state_count
				.checked_mul(action_width)
				.ok_or(PlanValidationError::InvalidTopology("action table size overflow"))?
		{
			return Err(PlanValidationError::InvalidTopology("action table dimensions"));
		}
		if self.dispatch.nonterminal_targets.len()
			!= state_count
				.checked_mul(self.dispatch.nonterminals.len())
				.ok_or(PlanValidationError::InvalidTopology("nonterminal table size overflow"))?
		{
			return Err(PlanValidationError::InvalidTopology("nonterminal table dimensions"));
		}
		for code in &self.dispatch.action_codes {
			if *code != u32::MAX && *code as usize > state_count + self.dispatch.reductions.len() {
				return Err(PlanValidationError::InvalidReference("action-code", *code));
			}
		}
		for target in &self.dispatch.nonterminal_targets {
			if *target as usize > state_count {
				return Err(PlanValidationError::InvalidReference("transition-target-plus-one", *target));
			}
		}
		for rule in &self.dispatch.nonterminals {
			if *rule as usize >= self.grammar.rules.len() {
				return Err(PlanValidationError::InvalidReference("dispatch-rule", *rule));
			}
		}
		for reduction in &self.dispatch.reductions {
			if reduction.node as usize >= self.grammar.nodes.len() {
				return Err(PlanValidationError::InvalidReference("reduction-node", reduction.node));
			}
			if reduction.lhs_rule as usize >= self.grammar.rules.len() {
				return Err(PlanValidationError::InvalidReference("reduction-rule", reduction.lhs_rule));
			}
			let node = &self.grammar.nodes[reduction.node as usize];
			if node.rule != reduction.lhs_rule
				|| reduction.initial
					!= (self.grammar.rules[reduction.lhs_rule as usize].entry_node == reduction.node)
			{
				return Err(PlanValidationError::InvalidTopology(
					"reduction descriptor does not match grammar rule/node",
				));
			}
			for id in [reduction.dispatch_id, reduction.flow_id].into_iter().flatten() {
				if id as usize > MAX_ITEMS {
					return Err(PlanValidationError::InvalidReference("reduction-index", id));
				}
			}
		}
		for set in &self.initial_terminals {
			if set.node as usize >= self.grammar.nodes.len() {
				return Err(PlanValidationError::InvalidReference("initial-node", set.node));
			}
			if set.terminals.windows(2).any(|pair| pair[0] >= pair[1]) {
				return Err(PlanValidationError::InvalidTopology(
					"initial terminal names are not strictly sorted",
				));
			}
			if set.terminals.iter().any(|name| {
				!grammar_terminals.contains(name.as_str()) || !dispatch_terminals.contains(name.as_str())
			}) {
				return Err(PlanValidationError::InvalidTopology(
					"initial terminal is absent from grammar or dispatch terminals",
				));
			}
		}
		if self.candidate_flows.windows(2).any(|pair| {
			(pair[0].state, &pair[0].symbol, pair[0].source_node, pair[0].target_node)
				>= (pair[1].state, &pair[1].symbol, pair[1].source_node, pair[1].target_node)
		}) {
			return Err(PlanValidationError::InvalidTopology(
				"candidate-flow rows are not strictly sorted",
			));
		}
		for flow in &self.candidate_flows {
			if flow.state as usize >= self.states.len()
				|| flow.source_node as usize >= self.grammar.nodes.len()
				|| flow.target_node as usize >= self.grammar.nodes.len()
			{
				return Err(PlanValidationError::InvalidTopology("candidate-flow reference"));
			}
			if !grammar_edges.contains(&(flow.source_node, &flow.symbol, flow.target_node)) {
				return Err(PlanValidationError::InvalidTopology(
					"candidate-flow edge has no grammar topology source",
				));
			}
			if let RuntimeSymbol::Terminal(name) = &flow.symbol {
				if !dispatch_terminals.contains(name.as_str()) {
					return Err(PlanValidationError::InvalidTopology(
						"candidate-flow terminal is absent from dispatch vocabulary",
					));
				}
			}
		}
		if self
			.closure_recipes
			.windows(2)
			.any(|pair| (pair[0].state, pair[0].source_node) >= (pair[1].state, pair[1].source_node))
		{
			return Err(PlanValidationError::InvalidTopology("closure recipes are not strictly sorted"));
		}
		for recipe in &self.closure_recipes {
			if recipe.state as usize >= self.states.len()
				|| recipe.source_node as usize >= self.grammar.nodes.len()
			{
				return Err(PlanValidationError::InvalidTopology("closure recipe key"));
			}
			let state_candidates = &self.states[recipe.state as usize].candidates;
			if state_candidates
				.binary_search_by_key(&recipe.source_node, |candidate| candidate.node)
				.is_err()
			{
				return Err(PlanValidationError::InvalidTopology(
					"closure recipe source is absent from state candidate context",
				));
			}
			for step in &recipe.steps {
				if step.callee_entry as usize >= self.grammar.nodes.len() {
					return Err(PlanValidationError::InvalidReference("closure callee", step.callee_entry));
				}
				if state_candidates
					.binary_search_by_key(&step.callee_entry, |candidate| candidate.node)
					.is_err()
				{
					return Err(PlanValidationError::InvalidTopology(
						"closure callee is absent from state candidate context",
					));
				}
				if step.initial_terminals.windows(2).any(|pair| pair[0] >= pair[1]) {
					return Err(PlanValidationError::InvalidTopology(
						"closure initial terminal names are not strictly sorted",
					));
				}
				if step.initial_terminals.iter().any(|name| {
					!grammar_terminals.contains(name.as_str()) || !dispatch_terminals.contains(name.as_str())
				}) {
					return Err(PlanValidationError::InvalidTopology(
						"closure initial terminal is absent from grammar or dispatch terminals",
					));
				}
			}
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {

	#[test]
	fn the_error_display_names_its_coordinate_as_plan_local() {
		// ARCHITECTURE's plan-local-coordinate paragraph leans on the qualification
		// existing in the string consumers copy; pin the qualification, not the
		// full kind rendering.
		let error = ParseError {
			kind: ParseErrorKind::UnexpectedToken,
			span: None,
			state_id: 7,
			expected: Vec::new(),
			expected_atoms: Vec::new(),
		};
		let text = error.to_string();
		assert!(
			text.contains("parse failed at plan state 7")
				&& text.contains("compiled-plan table coordinate, not a source or input position"),
			"display must carry the plan-local qualification: {text}"
		);
	}
	use super::*;

	fn minimal() -> RuntimePlan {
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

	fn terminal_plan() -> RuntimePlan {
		let mut plan = minimal();
		plan.grammar.edges.push(RuntimeEdge {
			from: 0,
			symbol: RuntimeSymbol::Terminal("T".into()),
			to: 0,
		});
		plan.states[0].candidates[0].lookahead =
			vec![RuntimeLookahead::Terminal("T".into()), RuntimeLookahead::EndOfInput];
		plan.dispatch.terminals = vec!["T".into()];
		plan.dispatch.action_codes = vec![0, 2];
		plan.initial_terminals[0].terminals = vec!["T".into()];
		plan.closure_recipes = vec![RuntimeClosureRecipe {
			state: 0,
			source_node: 0,
			steps: vec![RuntimeClosureStep {
				callee_entry: 0,
				nullable: false,
				initial_terminals: vec!["T".into()],
			}],
		}];
		plan
	}

	#[test]
	fn runtime_plan_validates_topology_and_cross_section_ids() {
		assert_eq!(minimal().validate(), Ok(()));
		let mut invalid = minimal();
		invalid.grammar.edges.push(RuntimeEdge {
			from: 0,
			symbol: RuntimeSymbol::Nonterminal(9),
			to: 0,
		});
		assert_eq!(invalid.validate(), Err(PlanValidationError::InvalidReference("edge-rule", 9)));
	}

	#[test]
	fn closure_initial_terminals_are_checked_against_the_dispatch_vocabulary() {
		let valid = terminal_plan();
		assert_eq!(valid.validate(), Ok(()));
		let mut invalid = valid.clone();
		invalid.closure_recipes[0].steps[0].initial_terminals[0] = "X".into();
		assert!(matches!(
			invalid.validate(),
			Err(PlanValidationError::InvalidTopology(
				"closure initial terminal is absent from grammar or dispatch terminals"
			))
		));
		assert!(matches!(
			invalid.to_bytes(),
			Err(ArtifactError::InvalidPlan(PlanValidationError::InvalidTopology(_)))
		));

		// The v1 envelope has no checksum field; a same-length payload mutation
		// keeps its framing valid and reaches typed semantic validation on decode.
		let mut bytes = valid.to_bytes().unwrap();
		*bytes.last_mut().unwrap() = b'X';
		assert!(matches!(
			RuntimePlan::from_bytes(&bytes),
			Err(ArtifactError::InvalidPlan(PlanValidationError::InvalidTopology(
				"closure initial terminal is absent from grammar or dispatch terminals"
			)))
		));
	}

	#[test]
	fn closure_recipe_coordinates_must_belong_to_their_state_candidate_context() {
		let mut invalid_callee = terminal_plan();
		invalid_callee.grammar.nodes.push(RuntimeNode { rule: 0, reducible: true });
		invalid_callee.closure_recipes[0].steps[0].callee_entry = 1;
		assert_eq!(
			invalid_callee.validate(),
			Err(PlanValidationError::InvalidTopology(
				"closure callee is absent from state candidate context"
			))
		);

		let mut invalid_source = terminal_plan();
		invalid_source.grammar.nodes.push(RuntimeNode { rule: 0, reducible: true });
		invalid_source.closure_recipes[0].source_node = 1;
		assert_eq!(
			invalid_source.validate(),
			Err(PlanValidationError::InvalidTopology(
				"closure recipe source is absent from state candidate context"
			))
		);
	}

	#[test]
	fn decoder_validates_large_candidate_and_flow_sections_without_quadratic_scans() {
		const NODES: u32 = 24_000;
		let nodes = vec![RuntimeNode { rule: 0, reducible: true }; NODES as usize];
		let edges: Vec<_> = (0..NODES - 1)
			.map(|from| RuntimeEdge { from, symbol: RuntimeSymbol::Terminal("T".into()), to: from + 1 })
			.collect();
		let candidates: Vec<_> = (0..NODES)
			.map(|node| RuntimeCandidate {
				node,
				lookahead: vec![RuntimeLookahead::Terminal("T".into())],
			})
			.collect();
		let base_nodes: Vec<_> = (0..NODES).collect();
		let candidate_flows: Vec<_> = (0..NODES - 1)
			.map(|source_node| RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Terminal("T".into()),
				source_node,
				target_node: source_node + 1,
			})
			.collect();
		let plan = RuntimePlan {
			grammar: RuntimeGrammar {
				rules: vec![RuntimeRule { name: "Start".into(), entry_node: 0 }],
				nodes,
				edges,
				axiom_rule: 0,
			},
			start_state: 0,
			states: vec![RuntimeState { id: 0, candidates, base_nodes }],
			transitions: vec![],
			dispatch: RuntimeDispatch {
				terminals: vec!["T".into()],
				nonterminals: vec![],
				action_codes: vec![u32::MAX; 2],
				nonterminal_targets: vec![],
				reductions: vec![],
			},
			initial_terminals: vec![],
			candidate_flows,
			closure_recipes: vec![],
		};
		let bytes = plan.to_bytes().expect("large adversarial plan is valid and bounded");
		let started = std::time::Instant::now();
		let decoded = RuntimePlan::from_bytes(&bytes).expect("large valid artifact decodes");
		assert_eq!(decoded.states[0].base_nodes.len(), NODES as usize);
		assert_eq!(decoded.candidate_flows.len(), NODES as usize - 1);
		assert!(
			started.elapsed() < std::time::Duration::from_secs(5),
			"validation must not scan candidates×base nodes or edges×candidate flows"
		);
	}

	/// The dense dispatch tables are `states × symbols`, so the codec's per-section
	/// item bound is reachable with a structurally valid hand-built plan: 1001 states
	/// and 1001 dispatch rules make `nonterminal_targets` 1,002,001 entries — just
	/// past `MAX_ITEMS` — and a chain grammar of ~1024 rules produces the same shape
	/// for real (measured: 1,048,575 entries on the 1024-rule chain that motivated
	/// this contract). Construction must refuse with a typed error, never panic: the
	/// payload identity of a plan that can never have an envelope does not exist, and
	/// the in-memory deploy route is exactly where the old panic was reachable.
	#[test]
	fn oversized_dense_plan_is_refused_at_construction_not_panicked() {
		let base = minimal();
		let states: Vec<RuntimeState> =
			(0..1_001u32).map(|id| RuntimeState { id, ..base.states[0].clone() }).collect();
		let plan = RuntimePlan {
			start_state: 0,
			states,
			dispatch: RuntimeDispatch {
				nonterminals: vec![0; 1_001],
				action_codes: vec![2; 1_001],
				nonterminal_targets: vec![0; 1_001 * 1_001],
				..base.dispatch
			},
			..base
		};
		plan.validate().expect("the oversized plan is structurally valid — size is not shape");
		assert!(
			matches!(plan.payload_digest(), Err(ArtifactError::TooLarge)),
			"the item bound must refuse the payload, not truncate or panic"
		);
		// The capture entry point promises a stamped identity, so it refuses the same
		// plans construction refuses, before executing them; recognition-only entry
		// points have no identity promise and admit them on structural validity.
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&[]), None);
		assert!(
			outcome.result.is_err() && outcome.failure.is_none(),
			"the capture route refuses, it does not run unstamped"
		);
		let error = ValidatedPlan::new(plan).expect_err("construction refuses the oversized plan");
		assert!(
			matches!(error, PlanValidationError::Unencodable(_)),
			"the refusal is the deployability variant, not a disguised validation failure: {error:?}"
		);
		// The refusal must be actionable: bound family, offending section, the
		// product it came from and the limit it crossed.
		let message = error.to_string();
		for fact in ["item bound", "dispatch.nonterminal_targets", "1002001", "1000000", "1001 states"]
		{
			assert!(message.contains(fact), "refusal names {fact:?}: {message}");
		}
	}
	/// The byte bound and the item bound are different refusals, and until this
	/// test nothing on the digest path ever crossed the byte bound. The fixture
	/// keeps every counted list and every string at or below `MAX_ITEMS` — 70
	/// distinct 1,000,000-byte terminal names, individually legal counts — so the
	/// only violated limit is the unframed payload byte bound. This is exactly
	/// the family `validate()` cannot see: it bounds ids and shape, never length
	/// against items or bytes, and the dense tables stay small here.
	#[test]
	fn oversized_payload_bytes_refuse_as_the_byte_bound_not_a_blamed_section() {
		let base = minimal();
		let terminals: Vec<String> = (0..70u32)
			.map(|index| {
				let mut name = format!("t{index:0>3}");
				name.push_str(&"x".repeat(1_000_000 - name.len()));
				name
			})
			.collect();
		let state_count = base.states.len();
		let width = terminals.len();
		let mut dispatch = base.dispatch.clone();
		dispatch.terminals = terminals;
		dispatch.action_codes = vec![2; state_count * (width + 1)];
		let plan = RuntimePlan { dispatch, ..base };
		plan.validate().expect("shape stays valid; only the serialized size is wrong");
		let error =
			ValidatedPlan::new(plan).expect_err("a payload past the byte bound must be refused");
		let PlanValidationError::Unencodable(message) = error else {
			panic!("expected the deployability refusal: {error:?}");
		};
		assert!(message.contains("byte bound") && message.contains("unframed"), "{message}");
		assert!(
			!message.contains("past the 1000000-entry"),
			"no item-bound cause may be claimed when every count passes: {message}"
		);
		assert!(
			!message.contains("counted list '"),
			"the fallback may not blame a counted section for a byte-bound refusal: {message}"
		);
		// The refusal must state the payload length it relies on, and that length
		// must be the computed one — past the published limit — not an assertion
		// of the limit itself.
		let measured: usize = message
			.split("measures ")
			.nth(1)
			.expect("the refusal states the measured payload length")
			.split(" bytes")
			.next()
			.unwrap()
			.parse()
			.expect("the stated length is a number");
		assert!(
			measured > MAX_PLAN_ARTIFACT_BYTES,
			"measured {measured} must exceed {MAX_PLAN_ARTIFACT_BYTES}"
		);
	}
	#[test]
	fn validated_plan_carries_validation_without_mutable_access() {
		let raw = minimal();
		let validated = ValidatedPlan::new(raw.clone()).unwrap();
		assert!(matches!(ExecutionPlan::execution_input(&raw), ExecutionPlanInput::Unvalidated(_)));
		assert!(matches!(ExecutionPlan::execution_input(&validated), ExecutionPlanInput::Validated(_)));
		assert_eq!(validated.as_plan(), &raw);
	}

	#[test]
	fn direct_parse_reports_malformed_public_plan_instead_of_panicking() {
		let mut invalid = minimal();
		invalid.grammar.axiom_rule = 9;
		let mut source = EmptyInput;
		let error = invalid.parse(&mut source, None).expect_err("publicly mutated plan is rejected");
		assert_eq!(error.state_id, 0);
		assert!(
			matches!(error.kind, ParseErrorKind::Internal(message) if message.contains("axiom-rule"))
		);
	}

	struct EmptyInput;
	impl RuntimeTokenSource for EmptyInput {
		fn peek(&mut self) -> Option<&str> { None }
		fn bump(&mut self) {}
	}
	/// Pretokenized source over authored terminal spellings. Spellings outside the
	/// plan's vocabulary are representable on purpose: the unknown-terminal control
	/// path must stay reachable without a scanner.
	pub(super) struct Tokens {
		names: Vec<String>,
		index: usize,
	}
	impl Tokens {
		pub(super) fn new(names: &[&str]) -> Self {
			Self { names: names.iter().map(|name| (*name).to_string()).collect(), index: 0 }
		}
	}
	impl RuntimeTokenSource for Tokens {
		fn peek(&mut self) -> Option<&str> { self.names.get(self.index).map(String::as_str) }
		fn bump(&mut self) { self.index += 1; }
	}
	#[derive(Default)]
	struct Events(Vec<RuntimeEvent>);
	impl RuntimeObserver for Events {
		fn on_event(&mut self, event: RuntimeEvent) { self.0.push(event); }
	}

	/// Plan whose terminal vocabulary literally contains a spelling conventionally
	/// used to display end-of-input. Column 0 is that authored terminal (a shift into
	/// state 0); the trailing column is the dedicated EOF control atom, whose
	/// actionability the caller controls. The two coordinates must never be conflated
	/// by the expected-atom projection.
	pub(super) fn named_eof_plan(dedicated_eof_actionable: bool) -> RuntimePlan {
		let mut plan = terminal_plan();
		plan.grammar.edges =
			vec![RuntimeEdge { from: 0, symbol: RuntimeSymbol::Terminal("EOF".into()), to: 0 }];
		plan.states[0].candidates[0].lookahead =
			vec![RuntimeLookahead::Terminal("EOF".into()), RuntimeLookahead::EndOfInput];
		plan.dispatch.terminals = vec!["EOF".into()];
		plan.dispatch.action_codes = vec![1, if dedicated_eof_actionable { 2 } else { 0 }];
		plan.initial_terminals[0].terminals = vec!["EOF".into()];
		plan.candidate_flows = vec![RuntimeCandidateFlow {
			state: 0,
			symbol: RuntimeSymbol::Terminal("EOF".into()),
			source_node: 0,
			target_node: 0,
		}];
		plan.closure_recipes = vec![RuntimeClosureRecipe {
			state: 0,
			source_node: 0,
			steps: vec![RuntimeClosureStep {
				callee_entry: 0,
				nullable: false,
				initial_terminals: vec!["EOF".into()],
			}],
		}];
		plan
	}

	/// Two-terminal capture fixture. Columns `A`, `B` and the dedicated EOF column are
	/// all actionable in state 0, so the static action row expects all three. Candidate
	/// flows exist for `A` (from node 0) only, so a `B` expectation cannot be supported
	/// by any candidate flow. `candidate_eof` toggles whether the state's static
	/// lookahead for node 0 mentions end-of-input, which is what the closure admission
	/// test uses to admit or reject a recipe-derived candidate.
	pub(super) fn capture_plan(candidate_eof: bool) -> RuntimePlan {
		let mut plan = minimal();
		plan.grammar.edges =
			vec![RuntimeEdge { from: 0, symbol: RuntimeSymbol::Terminal("A".into()), to: 0 }];
		plan.states[0].candidates = vec![RuntimeCandidate {
			node: 0,
			lookahead: if candidate_eof {
				vec![RuntimeLookahead::Terminal("A".into()), RuntimeLookahead::EndOfInput]
			} else {
				vec![RuntimeLookahead::Terminal("A".into())]
			},
		}];
		plan.dispatch.terminals = vec!["A".into(), "B".into()];
		plan.dispatch.action_codes = vec![1, 2, 2];
		plan.initial_terminals =
			vec![RuntimeInitialSet { node: 0, terminals: vec!["A".into()], nullable: false }];
		plan.candidate_flows = vec![RuntimeCandidateFlow {
			state: 0,
			symbol: RuntimeSymbol::Terminal("A".into()),
			source_node: 0,
			target_node: 0,
		}];
		plan.closure_recipes = vec![];
		plan
	}

	#[test]
	fn failure_context_reports_the_typed_atom_and_surviving_candidates() {
		let plan = ValidatedPlan::new(capture_plan(false)).unwrap();
		let mut source = Tokens::new(&["not-a-spelling"]);
		let outcome = parse_with_failure_context(&plan, &mut source, None);
		let plain = plan.as_plan().parse(&mut Tokens::new(&["not-a-spelling"]), None).unwrap_err();
		assert_eq!(outcome.result, Err(plain.clone()));
		let failure = outcome.failure.expect("a failing configuration is captured");
		assert_eq!(failure.state_id, plain.state_id);
		assert_eq!(
			failure.observed,
			ObservedAtom::UnknownTerminal { spelling: Some("not-a-spelling".into()) },
			"an out-of-vocabulary spelling is an unexpected token, never end-of-input"
		);
		assert_eq!(failure.boundary_states, vec![0], "no shift was taken, so one state was acted on");
		assert_eq!(failure.candidates.len(), 1);
		// The failing frame's candidate carries the axiom seed's dynamic rho. The
		// state's static `pi` envelope is not copied into the candidate, so this is the
		// dynamic eligibility set and not a renamed copy of `pi`.
		assert_eq!(failure.candidates[0].rho, vec![RuntimeLookahead::EndOfInput]);
	}

	#[test]
	fn the_boundary_row_is_the_executors_own_expected_set() {
		let plan = ValidatedPlan::new(capture_plan(false)).unwrap();
		let mut source = Tokens::new(&["not-a-spelling"]);
		let failure = parse_with_failure_context(&plan, &mut source, None).failure.expect("captured");
		let plain = plan.as_plan().parse(&mut Tokens::new(&["not-a-spelling"]), None).unwrap_err();
		// The diagnostic's primary expected set and the plain entry point's typed
		// expectation are the same computation over the same boundary row, so they
		// agree by construction — pinned here so no future filter can reintroduce a
		// second authority over "what was expected".
		assert_eq!(failure.static_row(plan.as_plan()), plain.expected_atoms);
		// The surviving candidate's rho is {EndOfInput} — the reduction-eligibility
		// follows-set for the axiom frame — while the row is actionable for `A`, `B`
		// and end-of-input. Neither flow rows nor rho membership tracks consumability
		// at this boundary; the executor's shift dispatch consults only the row.
		assert_eq!(failure.candidates[0].rho, vec![RuntimeLookahead::EndOfInput]);
	}

	#[test]
	fn capture_matches_the_recognition_result_and_records_nothing_on_success() {
		let plan = ValidatedPlan::new(minimal()).unwrap();
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&[]), None);
		assert_eq!(outcome.result, Ok(()));
		assert!(outcome.failure.is_none(), "a successful parse has no failing configuration");
		// The capture entry point must not change the recognition result, including the
		// accepted empty-axiom case and the plan-validation rejection case.
		let broken = RuntimePlan { states: vec![], ..minimal() };
		let rejected = parse_with_failure_context(&broken, &mut Tokens::new(&[]), None);
		assert!(rejected.result.is_err());
		assert!(
			rejected.failure.is_none(),
			"a plan rejected before execution has no configuration to report"
		);
	}

	#[test]
	fn a_consuming_shift_restarts_the_boundary_chain() {
		let plan = ValidatedPlan::new(named_eof_plan(true)).unwrap();
		// Shift the authored `EOF` terminal, then fail on an out-of-vocabulary spelling.
		// The chain names only the post-shift state, so a consumer can tell that the
		// failure is at the pre-lookahead boundary of a *fresh* frame rather than
		// somewhere reached by lookahead-conditioned reductions.
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&["EOF", "zz"]), None);
		let failure = outcome.failure.expect("captured");
		assert_eq!(failure.boundary_states, vec![0]);
		assert_eq!(failure.observed, ObservedAtom::UnknownTerminal { spelling: Some("zz".into()) });
	}

	/// Pretokenized source whose acquisition fails: it serves the given names and
	/// then reports a lexical failure at a locator derived from the exhausted
	/// index, instead of end-of-input. Keeps a lexical acquisition failure
	/// reachable without a scanner, and keeps the failure's span honest: the
	/// locator of the token the source could not produce, not a guess about
	/// where it would have been.
	struct LexicalFailureTokens {
		names: Vec<&'static str>,
		index: usize,
	}
	impl LexicalFailureTokens {
		fn new(names: &[&'static str]) -> Self { Self { names: names.to_vec(), index: 0 } }
	}
	impl RuntimeTokenSource for LexicalFailureTokens {
		fn peek(&mut self) -> Option<&str> { self.names.get(self.index).copied() }
		fn bump(&mut self) { self.index += 1; }
		fn no_token_cause(&self) -> NoTokenCause {
			NoTokenCause::LexicalFailure(Some(TargetSpan { start: self.index, end: self.index + 1 }))
		}
	}

	/// Reduction-cascade fixture: a shift into a chain of states where every
	/// later step is a non-consuming reduction on the same end-of-input atom.
	///
	/// Shape (with `rungs = k`): the start state shifts terminal `t` into state
	/// 1; state `j` (1 ≤ j ≤ k) reduces node `n_j` to rule `L_j` on the
	/// dedicated EOF column, and the goto at the start state builds state
	/// `j + 1` carrying candidate `n_{j+1}`; the final state's EOF column is
	/// unactionable, so the cascade ends in `EarlyEof`. Every cascade step is
	/// therefore a non-consuming decision, and the boundary chain accumulates
	/// from the post-shift state: `k` reductions and `k + 1` boundary states
	/// before the single rejection.
	///
	/// The cascade reduces *non-entry* nodes of each rule. That is forced by
	/// both halves of the runtime: validation ties a reduction's `initial` flag
	/// to `node == rule entry`, and a non-initial reduction on a restored
	/// candidate requires a positive arity. An entry-node reduction at the top
	/// of the stack would instead be an initial reduction — and an initial
	/// reduction of the axiom rule at EOF is the accept path, which would end
	/// the ladder at its first rung.
	fn ladder_plan(rungs: usize) -> RuntimePlan {
		let k = rungs;
		let mut plan = minimal();
		// Rules: the axiom (id 0, entry node 0) plus one rule per rung.
		plan.grammar.rules = (0..=k)
			.map(|id| RuntimeRule {
				name: format!("Ladder{id}"),
				entry_node: if id == 0 { 0 } else { id as u32 },
			})
			.collect();
		// Nodes: `e_ax = 0`; per rung `j`: entry `e_j = j` and body `n_j = k + j`;
		// the final carried node `n_{k+1} = 2k + 1` belongs to the last rule but
		// is never reduced — it is the failing frame's candidate.
		let mut nodes = vec![RuntimeNode { rule: 0, reducible: true }];
		for j in 1..=k {
			nodes.push(RuntimeNode { rule: j as u32, reducible: true });
		}
		for j in 1..=k {
			nodes.push(RuntimeNode { rule: j as u32, reducible: true });
		}
		nodes.push(RuntimeNode { rule: k as u32, reducible: true });
		plan.grammar.nodes = nodes;
		// A reduction's goto re-expands from the *restored* frame's candidates
		// (`stack[origin]`), and every cascade candidate keeps origin 0, so all
		// cascade flows share the start frame's source node `e_ax = 0`; the
		// symbol selects the rung and the target carries the next node forward.
		plan.grammar.edges = {
			let mut edges = vec![RuntimeEdge {
				from: 0,
				symbol: RuntimeSymbol::Terminal("t".into()),
				to: (k + 1) as u32,
			}];
			for j in 1..=k {
				edges.push(RuntimeEdge {
					from: 0,
					symbol: RuntimeSymbol::Nonterminal(j as u32),
					to: (k + j + 1) as u32,
				});
			}
			edges
		};
		plan.states = (0..=k + 1)
			.map(|state| RuntimeState {
				id: state as u32,
				candidates: vec![RuntimeCandidate {
					node: if state == 0 {
						0
					} else if state <= k {
						(k + state) as u32
					} else {
						(2 * k + 1) as u32
					},
					lookahead: if state == 0 {
						vec![RuntimeLookahead::Terminal("t".into()), RuntimeLookahead::EndOfInput]
					} else {
						vec![RuntimeLookahead::EndOfInput]
					},
				}],
				base_nodes: vec![],
			})
			.collect();
		plan.dispatch.terminals = vec!["t".into()];
		// Action rows, width 2 (terminal `t` plus the dedicated EOF column): the
		// start state shifts `t` (code 2 → target state 1); state `j` reduces
		// via `L_j` (code `k + 2 + j` → reduction id `j - 1`); the final state
		// is unactionable on both columns, ending the cascade.
		plan.dispatch.action_codes = {
			let mut codes = vec![2, 0];
			for j in 1..=k {
				codes.push(0);
				codes.push((k + 2 + j) as u32);
			}
			codes.push(0);
			codes.push(0);
			codes
		};
		plan.dispatch.nonterminals = (1..=k).map(|j| j as u32).collect();
		// Goto rows are consulted at the start state only (every cascade
		// candidate keeps origin 0, so restoration never leaves the start
		// frame); the plus-one encoding means state `j + 1` is stored as `j + 2`.
		plan.dispatch.nonterminal_targets = {
			let mut targets = vec![0; (k + 2) * k];
			for j in 1..=k {
				targets[j - 1] = (j + 2) as u32;
			}
			targets
		};
		plan.dispatch.reductions = (1..=k)
			.map(|j| RuntimeReduction {
				node: (k + j) as u32,
				initial: false,
				lhs_rule: j as u32,
				dispatch_id: None,
				flow_id: None,
			})
			.collect();
		plan.initial_terminals =
			vec![RuntimeInitialSet { node: 0, terminals: vec!["t".into()], nullable: false }];
		plan.candidate_flows = {
			let mut flows = vec![RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Terminal("t".into()),
				source_node: 0,
				target_node: (k + 1) as u32,
			}];
			for j in 1..=k {
				flows.push(RuntimeCandidateFlow {
					state: 0,
					symbol: RuntimeSymbol::Nonterminal(j as u32),
					source_node: 0,
					target_node: (k + j + 1) as u32,
				});
			}
			flows
		};
		plan.closure_recipes = vec![];
		plan
	}

	#[test]
	fn a_lexical_failure_after_a_committed_shift_captures_the_post_shift_frame() {
		let plan = ValidatedPlan::new(ladder_plan(1)).unwrap();
		let outcome = parse_with_failure_context(&plan, &mut LexicalFailureTokens::new(&["t"]), None);
		let error = outcome.result.unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::LexicalFailure);
		assert_eq!(error.span, Some(TargetSpan { start: 1, end: 2 }));
		assert_eq!(error.state_id, 1);
		// The eager slot could not record this case honestly: it still held the
		// last decision's prior-token context (the pre-shift atom `t`). The
		// deferred trail records the acquisition site instead — the frame the
		// executor actually holds when lookahead acquisition failed.
		let failure = outcome.failure.expect("an acquisition failure names the frame held at it");
		assert_eq!(failure.state_id, error.state_id, "the failing frame is the one the error names");
		assert_eq!(
			failure.observed,
			ObservedAtom::NoToken,
			"no atom existed at an acquisition failure"
		);
		assert_eq!(
			failure.boundary_states,
			Vec::new(),
			"an acquisition failure follows no decision since the last committed shift"
		);
		// The post-shift frame's dynamic candidates, not the axiom seed's: the
		// shift flow carried node `n_1 = 2` into state 1.
		assert_eq!(failure.candidates.len(), 1);
		assert_eq!(failure.candidates[0].node, 2);
		assert_eq!(failure.candidates[0].rho, vec![RuntimeLookahead::EndOfInput]);
		// Capture changes what is reported about a failure, never the failure.
		let plain = plan.as_plan().parse(&mut LexicalFailureTokens::new(&["t"]), None).unwrap_err();
		assert_eq!(plain, error);
	}

	#[test]
	fn physical_end_of_input_is_observed_as_the_control_atom_not_a_lexical_failure() {
		let plan = ValidatedPlan::new(named_eof_plan(false)).unwrap();
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&[]), None);
		let error = outcome.result.unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::EarlyEof);
		let failure = outcome.failure.expect("captured");
		// A genuine end-of-input is an atom the executor actually observed. It
		// is deliberately distinct from the acquisition failure's `NoToken`:
		// the source ran out, it did not fail to produce.
		assert_eq!(failure.observed, ObservedAtom::EndOfInput);
		assert_eq!(failure.boundary_states, vec![0]);
		// The state cannot act on end-of-input at all, so the only typed
		// expectation is the authored terminal spelled `EOF` — the control atom
		// is legitimately absent, and the captured row is the error's own set.
		assert_eq!(error.expected_atoms, vec![RuntimeLookahead::Terminal("EOF".into())]);
		assert_eq!(failure.static_row(plan.as_plan()), error.expected_atoms);
	}

	#[test]
	fn ordinary_rejections_observe_the_token_they_could_not_act_on() {
		// An out-of-vocabulary spelling: the observed atom is the unknown
		// terminal, never end-of-input, and the expectation set is the full
		// actionable row — including end-of-input, which this state can act on.
		let plan = ValidatedPlan::new(capture_plan(false)).unwrap();
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&["not-a-spelling"]), None);
		let error = outcome.result.unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
		let failure = outcome.failure.expect("captured");
		assert_eq!(
			failure.observed,
			ObservedAtom::UnknownTerminal { spelling: Some("not-a-spelling".into()) }
		);
		assert_eq!(
			error.expected_atoms,
			vec![
				RuntimeLookahead::Terminal("A".into()),
				RuntimeLookahead::Terminal("B".into()),
				RuntimeLookahead::EndOfInput,
			]
		);
		assert_eq!(failure.static_row(plan.as_plan()), error.expected_atoms);
		// The converse coordinate: end-of-input is expected, but a token
		// arrived — the expectation set stays the control atom, and the
		// observed atom stays the token.
		let plan = ValidatedPlan::new(minimal()).unwrap();
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&["X"]), None);
		let error = outcome.result.unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
		let failure = outcome.failure.expect("captured");
		assert_eq!(failure.observed, ObservedAtom::UnknownTerminal { spelling: Some("X".into()) });
		assert_eq!(error.expected_atoms, vec![RuntimeLookahead::EndOfInput]);
		assert_eq!(failure.static_row(plan.as_plan()), error.expected_atoms);
	}

	#[test]
	fn a_named_eof_terminal_expectation_is_never_the_control_atom() {
		let plan = ValidatedPlan::new(named_eof_plan(true)).unwrap();
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&["not-a-spelling"]), None);
		let error = outcome.result.unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
		let failure = outcome.failure.expect("captured");
		// The authored terminal spelled `EOF` is expected as a token and the
		// EOF control atom is expected as itself: two entries, two meanings.
		assert_eq!(
			error.expected_atoms,
			vec![RuntimeLookahead::Terminal("EOF".into()), RuntimeLookahead::EndOfInput,]
		);
		assert_eq!(failure.static_row(plan.as_plan()), error.expected_atoms);
		assert_eq!(
			failure.observed,
			ObservedAtom::UnknownTerminal { spelling: Some("not-a-spelling".into()) }
		);
	}

	#[test]
	fn a_long_non_consuming_chain_materializes_once_at_the_rejection() {
		const RUNGS: usize = 500;
		let plan = ValidatedPlan::new(ladder_plan(RUNGS)).unwrap();
		let before = driver::materialized_failure_contexts();
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&["t"]), None);
		let error = outcome.result.unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::EarlyEof);
		assert_eq!(error.state_id, (RUNGS + 1) as u32);
		let failure = outcome.failure.expect("the executed failure is captured");
		// The chain is exactly the post-shift decisions: one boundary state per
		// cascade step, in order, and nothing from before the consuming shift.
		assert_eq!(failure.boundary_states, (1..=(RUNGS as u32 + 1)).collect::<Vec<_>>());
		assert_eq!(failure.state_id, error.state_id);
		assert_eq!(failure.observed, ObservedAtom::EndOfInput);
		// The deferral invariant: RUNGS + 1 recorded decisions produced exactly
		// one owned materialization. Per-step evidence construction would have
		// made the counter scale with the chain (and the old eager slot cloned
		// the cumulative chain on every step).
		assert_eq!(driver::materialized_failure_contexts(), before + 1);
		// The failing frame is the cascade's last one.
		assert_eq!(failure.candidates.len(), 1);
		assert_eq!(failure.candidates[0].node, (2 * RUNGS + 1) as u32);
		assert_eq!(failure.candidates[0].rho, vec![RuntimeLookahead::EndOfInput]);
		// Capture changes what is reported about a failure, never the failure.
		let plain = plan.as_plan().parse(&mut Tokens::new(&["t"]), None).unwrap_err();
		assert_eq!(plain, error);
	}

	#[test]
	fn capture_and_plain_runs_emit_identical_observer_events() {
		// A failing cascade: one shift, two reductions, rejection.
		let plan = ValidatedPlan::new(ladder_plan(2)).unwrap();
		let mut plain_events = Events::default();
		let plain =
			plan.as_plan().parse(&mut Tokens::new(&["t"]), Some(&mut plain_events)).unwrap_err();
		let mut capture_events = Events::default();
		let outcome =
			parse_with_failure_context(&plan, &mut Tokens::new(&["t"]), Some(&mut capture_events));
		assert_eq!(outcome.result, Err(plain));
		// The deferred trail is observation for the rejection path only; it
		// never enters speculation and never changes what an observer sees.
		assert_eq!(capture_events.0, plain_events.0);
		assert_eq!(
			plain_events
				.0
				.iter()
				.filter(|event| matches!(event, RuntimeEvent::ProductionReduced { .. }))
				.count(),
			2,
		);
		// The same equality holds on a successful run, where capture must not
		// even build evidence to withhold it.
		let plan = ValidatedPlan::new(minimal()).unwrap();
		let mut plain_events = Events::default();
		assert_eq!(plan.as_plan().parse(&mut Tokens::new(&[]), Some(&mut plain_events)), Ok(()));
		let mut capture_events = Events::default();
		let outcome =
			parse_with_failure_context(&plan, &mut Tokens::new(&[]), Some(&mut capture_events));
		assert_eq!(outcome.result, Ok(()));
		assert_eq!(capture_events.0, plain_events.0);
	}

	#[test]
	fn a_successful_capture_parse_materializes_no_owned_evidence() {
		let before = driver::materialized_failure_contexts();
		// A successful parse after decisions: the accept path is a decision, so
		// a successful capture-enabled parse records observations and builds no
		// owned evidence at all.
		let outcome = parse_with_failure_context(
			&ValidatedPlan::new(minimal()).unwrap(),
			&mut Tokens::new(&[]),
			None,
		);
		assert_eq!(outcome.result, Ok(()));
		assert!(outcome.failure.is_none());
		assert_eq!(
			driver::materialized_failure_contexts(),
			before,
			"a successful capture-enabled parse materializes no owned FailureContext"
		);
		// A plan rejected before execution: no capture site fires, so there is
		// nothing to build and nothing is built.
		let broken = RuntimePlan { states: vec![], ..minimal() };
		let rejected = parse_with_failure_context(&broken, &mut Tokens::new(&[]), None);
		assert!(rejected.result.is_err());
		assert!(rejected.failure.is_none());
		assert_eq!(driver::materialized_failure_contexts(), before);
		// One ordinary rejection materializes exactly one owned context...
		let plan = ValidatedPlan::new(capture_plan(false)).unwrap();
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&["not-a-spelling"]), None);
		assert!(outcome.result.is_err());
		assert!(outcome.failure.is_some());
		assert_eq!(driver::materialized_failure_contexts(), before + 1);
		// ...and a second independent rejection exactly one more: the trail does
		// not accumulate owned evidence across runs.
		let outcome = parse_with_failure_context(&plan, &mut Tokens::new(&["not-a-spelling"]), None);
		assert!(outcome.result.is_err());
		assert_eq!(driver::materialized_failure_contexts(), before + 2);
	}

	/// The deferral contract's cost shape, measured warm. A run of successful
	/// capture-enabled parses materializes no owned evidence at all, while a run of
	/// ordinary rejections materializes exactly one owned context per run: the
	/// owned-evidence cost is flat (zero) for valid parses and linear (one per run)
	/// for rejected parses, with no accumulation across warm runs in either
	/// direction. This is the cost comparison a wall-clock measurement would try to
	/// make, pinned exactly through the materialization counter instead of timing
	/// noise: at fixture scale the wall-clock difference is dominated by scheduling
	/// noise, so timing cannot pin the cost shape, while the counter can.
	#[test]
	fn warm_runs_keep_the_owned_evidence_cost_flat_for_valid_and_one_per_rejection() {
		const RUNS: usize = 64;
		let valid = ValidatedPlan::new(minimal()).unwrap();
		let rejecting = ValidatedPlan::new(capture_plan(false)).unwrap();

		// Warm valid parses: the accept path is a decision, so a successful
		// capture-enabled run records observations and builds no owned evidence.
		let before = driver::materialized_failure_contexts();
		for _ in 0..RUNS {
			let outcome = parse_with_failure_context(&valid, &mut Tokens::new(&[]), None);
			assert_eq!(outcome.result, Ok(()));
		}
		assert_eq!(
			driver::materialized_failure_contexts(),
			before,
			"warm successful capture parses materialize no owned evidence"
		);

		// Warm rejected parses: each ordinary rejection materializes exactly one
		// owned context, so the counter advances linearly with the run count.
		for run in 1..=RUNS {
			let outcome =
				parse_with_failure_context(&rejecting, &mut Tokens::new(&["not-a-spelling"]), None);
			assert!(outcome.result.is_err());
			assert_eq!(
				driver::materialized_failure_contexts(),
				before + run,
				"each warm rejection materializes exactly one owned context"
			);
		}
	}

	#[test]
	fn a_captured_failure_is_refused_against_a_different_plan_identity() {
		let plan_a = ladder_plan(1);
		let valid_a = ValidatedPlan::new(plan_a.clone()).unwrap();
		let failure =
			parse_with_failure_context(&valid_a, &mut LexicalFailureTokens::new(&["t"]), None)
				.failure
				.expect("captured");
		// Identity is stamped at capture from the executed plan's payload digest.
		assert_eq!(failure.bound, plan_digest(&plan_a).unwrap());
		// The context is domain-resolvable in its own plan: the materialized
		// coordinates address its own tables.
		assert!(failure.resolvable_in(&plan_a));
		// A different plan — numerically compatible here, so no domain check
		// could catch it — is refused by identity, not by coincidence of
		// coordinate ranges. A stale plan identity must never resolve as fresh.
		let plan_b = minimal();
		assert_ne!(plan_digest(&plan_b).unwrap(), failure.bound);
		let bytes = encode_artifact(&plan_b, Some(&empty_capability(&plan_b))).unwrap();
		let loaded = LoadedArtifact::from_bytes(&bytes).unwrap();
		assert_eq!(loaded.explain(&failure), Err(ExplainBlocked::ForeignContext));
		// The same context explains through its own artifact: the refusal is
		// identity, not a general inability to explain a captured failure.
		let bytes = encode_artifact(&plan_a, Some(&empty_capability(&plan_a))).unwrap();
		let loaded = LoadedArtifact::from_bytes(&bytes).unwrap();
		assert!(loaded.explain(&failure).is_ok());
	}

	#[test]
	fn actionable_eof_column_is_reported_as_a_typed_atom() {
		let plan = minimal();
		let mut source = Tokens::new(&["X"]);
		let error = plan.parse(&mut source, None).unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
		// The empty axiom has no terminal columns at all; its only actionable entry is
		// the dedicated EOF column, so the correct expectation is end-of-input and the
		// name-only view is legitimately empty rather than "nothing is expected".
		assert_eq!(error.expected_atoms, vec![RuntimeLookahead::EndOfInput]);
		assert!(error.expected.is_empty());
	}

	#[test]
	fn named_eof_terminal_and_end_of_input_are_separate_expectations() {
		let plan = named_eof_plan(true);
		let mut source = Tokens::new(&["not-a-spelling"]);
		let error = plan.parse(&mut source, None).unwrap_err();
		assert_eq!(
			error.expected_atoms,
			vec![RuntimeLookahead::Terminal("EOF".into()), RuntimeLookahead::EndOfInput],
			"an authored terminal spelled EOF and the EOF control atom are distinct entries"
		);
		// The name-only view can only carry the authored terminal, which is exactly
		// why consumers needing the complete expectation read `expected_atoms`.
		assert_eq!(error.expected, vec!["EOF".to_string()]);
	}

	#[test]
	fn unactionable_eof_column_is_omitted_from_early_eof_expectations() {
		let plan = named_eof_plan(false);
		let mut source = Tokens::new(&[]);
		let error = plan.parse(&mut source, None).unwrap_err();
		assert_eq!(error.kind, ParseErrorKind::EarlyEof);
		// The authored terminal spelled `EOF` is expected as a token; the control atom
		// is not expected, because this state cannot act on end-of-input at all.
		assert_eq!(error.expected_atoms, vec![RuntimeLookahead::Terminal("EOF".into())]);
		assert_eq!(error.expected, vec!["EOF".to_string()]);
	}

	#[test]
	fn decoded_plan_executes_empty_axiom_without_generator() {
		let loaded = RuntimePlan::from_bytes(&minimal().to_bytes().unwrap()).unwrap();
		let mut source = EmptyInput;
		let mut events = Events::default();
		loaded.parse(&mut source, Some(&mut events)).unwrap();
		assert_eq!(
			events.0,
			vec![RuntimeEvent::ProductionReduced { final_node: 0, arity: 0 }, RuntimeEvent::Accepted,]
		);
	}

	#[cfg(feature = "backend-bench")]
	#[test]
	fn profiled_empty_axiom_counts_runtime_operations_without_changing_result() {
		let plan = ValidatedPlan::new(minimal()).unwrap();
		let mut source = EmptyInput;
		let (result, profile) = parse_runtime_plan_profiled(&plan, &mut source, None);
		assert!(result.is_ok());
		assert_eq!(profile.steps, 1);
		assert_eq!(profile.action_lookups, 1);
		assert_eq!(profile.reductions, 1);
		assert_eq!(profile.accepted, 1);
		assert_eq!(profile.no_progress_snapshot_count, 1);
		assert_eq!(profile.no_progress_snapshot_entries, 1);
		assert_eq!(profile.nonterminal_map_builds, 1);
		assert_eq!(profile.closure_activations, 1);
	}

	#[test]
	fn decoder_caps_aggregate_vector_capacity_before_allocation() {
		let mut counts = Vec::new();
		for _ in 0..3 {
			counts.extend_from_slice(&(MAX_ITEMS as u32).to_le_bytes());
		}
		let mut reader = Reader::new(&counts);
		let (first, n1) = reader.vector::<String>().unwrap();
		let (second, n2) = reader.vector::<String>().unwrap();
		assert_eq!((n1, n2), (MAX_ITEMS, MAX_ITEMS));
		assert_eq!(reader.vector::<String>(), Err(ArtifactError::TooLarge));
		drop((first, second));
	}

	#[test]
	fn versioned_codec_round_trips_and_rejects_truncation() {
		let bytes = minimal().to_bytes().unwrap();
		assert_eq!(RuntimePlan::from_bytes(&bytes).unwrap(), minimal());
		assert_eq!(RuntimePlan::from_bytes(&bytes[..bytes.len() - 1]), Err(ArtifactError::Truncated));
		assert_eq!(RuntimePlan::from_bytes(&bytes[..8]), Err(ArtifactError::Truncated));
	}

	#[test]
	fn version_and_backend_errors_are_typed() {
		let bytes = minimal().to_bytes().unwrap();
		let mut version = bytes.clone();
		version[8] = 3;
		assert_eq!(RuntimePlan::from_bytes(&version), Err(ArtifactError::UnsupportedVersion(3)));
		// The other direction is the one a deployed binary pays for: the version *below*
		// the supported layout is refused too, never reinterpreted, because a version-1
		// payload carries a third dense array between the action codes and the goto array
		// and reading it through the version-2 field offsets would decode garbage rather
		// than fail. One envelope-level version gates the whole payload, in both ways.
		let mut legacy = bytes.clone();
		legacy[8] = 1;
		assert_eq!(RuntimePlan::from_bytes(&legacy), Err(ArtifactError::UnsupportedVersion(1)));
		let mut backend = bytes;
		backend[10] = 2;
		assert_eq!(RuntimePlan::from_bytes(&backend), Err(ArtifactError::UnsupportedBackend(2)));
	}

	#[test]
	fn malformed_utf8_and_invalid_references_are_rejected() {
		let mut bytes = minimal().to_bytes().unwrap();
		// Rule-name length is followed by the name in the first payload record.
		bytes[23..27].copy_from_slice(&1u32.to_le_bytes());
		bytes[27] = 0xff;
		assert_eq!(RuntimePlan::from_bytes(&bytes), Err(ArtifactError::InvalidUtf8));

		let mut invalid = minimal();
		invalid.dispatch.action_codes[0] = 99;
		assert!(matches!(invalid.to_bytes(), Err(ArtifactError::InvalidPlan(_))));

		let mut corrupt = minimal().to_bytes().unwrap();
		// Corrupt the only dispatch code while preserving the envelope length.
		corrupt[94..98].copy_from_slice(&99u32.to_le_bytes());
		assert!(matches!(RuntimePlan::from_bytes(&corrupt), Err(ArtifactError::InvalidPlan(_))));
	}

	/// A structurally valid diagnostic deployment with zero evidence rows for the
	/// minimal plan, isolating framing and identity behavior from evidence evaluation.
	fn empty_capability(plan: &RuntimePlan) -> evidence::DiagnosticProjection {
		evidence::DiagnosticProjection {
			format_version: evidence::PROJECTION_FORMAT_VERSION,
			plan_digest: evidence::plan_digest(plan).unwrap(),
			// No companion text backs this fixture, so the snapshot identity is the
			// digest of nothing: excerpt rendering against any real source refuses
			// SourceMismatch, which is the honest answer for a source-less fixture.
			source_digest: evidence::content_digest(&[]),
			coordinates: evidence::CoordinateFrame::of_plan(plan),
			entries: Vec::new(),
		}
	}

	fn declared_plan_length(bytes: &[u8]) -> usize {
		u32::from_le_bytes(bytes[15..19].try_into().unwrap()) as usize
	}

	fn reparse_through(loaded: &LoadedArtifact) {
		let mut source = EmptyInput;
		let mut events = Events::default();
		parse_runtime_plan(loaded.plan(), &mut source, Some(&mut events))
			.expect("recognition never consults the diagnostic capability");
		assert!(matches!(
			events.0.as_slice(),
			[RuntimeEvent::ProductionReduced { .. }, RuntimeEvent::Accepted]
		));
	}

	#[test]
	fn declared_plan_length_must_match_the_bytes_it_claims() {
		let bytes = minimal().to_bytes().unwrap();
		// The payload's final field is the closure-recipe count; shortening the declared
		// length by exactly that field makes framing pass while the bounded decoder runs
		// out of payload — a framing lie, rejected by both loaders and never answered
		// with a partially decoded plan or a capability question.
		let shortened = |bytes: &[u8]| {
			let declared = (declared_plan_length(bytes) - 4) as u32;
			let mut bytes = bytes.to_vec();
			bytes[15..19].copy_from_slice(&declared.to_le_bytes());
			bytes
		};
		assert_eq!(RuntimePlan::from_bytes(&shortened(&bytes)), Err(ArtifactError::Truncated));
		assert!(matches!(
			LoadedArtifact::from_bytes(&shortened(&bytes)),
			Err(ArtifactError::Truncated)
		));
		// Extending past the buffer end claims bytes that do not exist.
		let extended = |bytes: &[u8]| {
			let declared = (declared_plan_length(bytes) + 4) as u32;
			let mut bytes = bytes.to_vec();
			bytes[15..19].copy_from_slice(&declared.to_le_bytes());
			bytes
		};
		assert_eq!(RuntimePlan::from_bytes(&extended(&bytes)), Err(ArtifactError::Truncated));
		assert!(matches!(LoadedArtifact::from_bytes(&extended(&bytes)), Err(ArtifactError::Truncated)));
	}

	#[test]
	fn plan_length_extension_over_a_sidecar_never_pairs_or_passes() {
		let plan = minimal();
		let projection = empty_capability(&plan);
		let bytes = encode_artifact(&plan, Some(&projection)).unwrap();
		let section_len = bytes.len() - (PLAN_PAYLOAD_OFFSET + declared_plan_length(&bytes));
		let mut extended = bytes.clone();
		extended[15..19]
			.copy_from_slice(&((declared_plan_length(&bytes) + section_len) as u32).to_le_bytes());
		// The swallowed section bytes now sit *inside* the declared PLAN payload. The
		// decoder stops at the real plan end, so leftover payload bytes make this a
		// malformed envelope for both loaders; the capability loader must not report the
		// absorbed sidecar as `Available`, and the digest can no longer paper over the
		// mismatch because the hashed bytes are the declared slice, not the decoded one.
		assert_eq!(RuntimePlan::from_bytes(&extended), Err(ArtifactError::InvalidLength));
		assert!(matches!(LoadedArtifact::from_bytes(&extended), Err(ArtifactError::InvalidLength)));
	}

	#[test]
	fn capability_defects_never_deny_the_plan_and_are_never_reported_as_absence() {
		let plan = minimal();
		let projection = empty_capability(&plan);
		let good = encode_artifact(&plan, Some(&projection)).unwrap();
		let section_at = PLAN_PAYLOAD_OFFSET + declared_plan_length(&good);

		// A deployed diagnostic section is validly framed; it stays within the framing
		// the strict whole-artifact loader defines, so it reports the section as trailing.
		assert_eq!(RuntimePlan::from_bytes(&good), Err(ArtifactError::TrailingBytes));

		// An unrecognized section identity might be some other format's capability; it
		// is neither this one's corruption nor its absence.
		let mut unknown = good.clone();
		unknown[section_at..section_at + 4].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
		let loaded = LoadedArtifact::from_bytes(&unknown).expect("the plan still loads");
		assert_eq!(
			loaded.projection(),
			&ProjectionCapability::Invalid(ProjectionDefect::UnrecognizedSection {
				identity: 0xDEAD_BEEF
			})
		);
		reparse_through(&loaded);

		// A section whose declared payload overruns the artifact is malformed evidence.
		let mut overrun = good.clone();
		overrun[section_at + 4..section_at + 8].copy_from_slice(&u32::MAX.to_le_bytes());
		let loaded = LoadedArtifact::from_bytes(&overrun).expect("the plan still loads");
		assert!(matches!(
			loaded.projection(),
			ProjectionCapability::Invalid(ProjectionDefect::Malformed(SidecarError::Truncated))
		));
		reparse_through(&loaded);

		// Bytes beyond the declared section payload are unaccounted, not silently ignored.
		let mut extra = good.clone();
		extra.extend_from_slice(b"junk");
		let loaded = LoadedArtifact::from_bytes(&extra).expect("the plan still loads");
		assert_eq!(
			loaded.projection(),
			&ProjectionCapability::Invalid(ProjectionDefect::TrailingBytes)
		);
		reparse_through(&loaded);
	}

	#[test]
	fn plain_and_diagnostic_deployments_round_trip_through_both_loaders() {
		let plan = minimal();
		let plain = plan.to_bytes().unwrap();
		let strict = RuntimePlan::from_bytes(&plain).unwrap();
		assert_eq!(strict, plan);
		let loaded = LoadedArtifact::from_bytes(&plain).unwrap();
		assert!(matches!(loaded.projection(), ProjectionCapability::Absent));
		assert_eq!(loaded.plan_digest(), evidence::plan_digest(&plan).unwrap());
		reparse_through(&loaded);

		let capability = empty_capability(&plan);
		let bytes = encode_artifact(&plan, Some(&capability)).unwrap();
		let loaded = LoadedArtifact::from_bytes(&bytes).unwrap();
		let ProjectionCapability::Available(decoded) = loaded.projection() else {
			panic!("a paired encoding must load as a verified capability");
		};
		assert_eq!(decoded.as_ref(), &capability);
		assert_eq!(loaded.plan_digest(), capability.plan_digest);
		assert_eq!(loaded.plan().as_plan(), &plan);
		reparse_through(&loaded);
	}

	// Closed-boundary checkpoints are the driver's internal resume mechanism: there is
	// no public facade, and these tests are the executable evidence behind it. They use
	// the hand-built execution fixtures rather than the generator because this module
	// tree compiles — and its evidence must therefore run — in the generator-free build.

	/// The ordinary parse route materializes no checkpoint at all: `parse` builds no
	/// capture, so nothing reaches the one site that copies a boundary. The counter is
	/// the gate for that claim instead of an inference from the type layout.
	#[test]
	fn the_ordinary_parse_route_materializes_no_checkpoint() {
		let plan = minimal();
		let before = driver::materialized_checkpoints();
		plan.parse(&mut EmptyInput, None).expect("the minimal plan accepts end-of-input");
		assert_eq!(
			driver::materialized_checkpoints() - before,
			0,
			"a parse that arms no capture must not copy a single boundary"
		);
	}

	/// The seed configuration is itself a closed boundary: before the first recognition
	/// step the frame stack, its digest chain and the token index 0 are all settled, and
	/// resuming from that boundary reproduces the ordinary acceptance exactly — including
	/// the observer's event alphabet, which is what makes a resumed run observable as a
	/// parse rather than as a partial one.
	#[test]
	fn a_capture_run_keeps_the_seed_boundary_and_resume_from_it_accepts() {
		let plan = minimal();
		let mut capture =
			driver::CheckpointCapture::new(&plan, 1, 4).expect("plan identity is derivable");
		let before = driver::materialized_checkpoints();
		driver::run_checkpoints(&plan, &mut EmptyInput, &mut capture, usize::MAX)
			.expect("the same acceptance the ordinary route reports");
		assert_eq!(driver::materialized_checkpoints() - before, 1, "exactly the boundary it kept");

		let checkpoints = capture.checkpoints();
		assert_eq!(checkpoints.len(), 1);
		let seed = &checkpoints[0];
		assert_eq!(seed.committed_tokens(), 0, "the seed boundary sits before any token");
		assert_eq!(seed.configuration_shape(), (1, 1), "one seed frame, one digest");
		assert_eq!(seed.plan_digest(), plan.payload_digest().expect("digestible plan"));

		let mut fresh_events = Events::default();
		plan.parse(&mut EmptyInput, Some(&mut fresh_events)).expect("ordinary acceptance");
		let mut resumed_events = Events::default();
		assert!(matches!(
			driver::resume_from_checkpoint(&plan, seed, &mut EmptyInput, Some(&mut resumed_events)),
			driver::ResumeRun::Accepted
		));
		assert_eq!(resumed_events.0, fresh_events.0, "a seed resume is observationally a full parse");
	}

	/// A closed boundary exists after every successful shift, so a ladder that shifts
	/// one token and then fails leaves behind the boundary of the prefix it closed
	/// successfully — one per committed prefix, capped by the caller's limit, with the
	/// run's own failure reported as the typed fact it is.
	#[test]
	fn a_capture_run_keeps_one_boundary_per_committed_prefix() {
		let plan = ladder_plan(2);
		let mut capture =
			driver::CheckpointCapture::new(&plan, 1, 8).expect("plan identity is derivable");
		let before = driver::materialized_checkpoints();
		let error =
			match driver::run_checkpoints(&plan, &mut Tokens::new(&["t"]), &mut capture, usize::MAX) {
				Err(driver::CheckpointRunError::Parse(error)) => error,
				other => panic!("the ladder fixture must reject after its cascade, got {other:?}"),
			};
		assert_eq!(error.kind, ParseErrorKind::EarlyEof, "a syntax fact of the input, typed as one");
		let indexes: Vec<usize> = capture.checkpoints().iter().map(|c| c.committed_tokens()).collect();
		assert_eq!(indexes, vec![0, 1], "the seed plus the boundary closed by the single shift");
		assert_eq!(driver::materialized_checkpoints() - before, 2);

		// The limit caps materialization at the selection site, so a capped caller pays
		// for what it keeps and not for what the run reached.
		let mut capped =
			driver::CheckpointCapture::new(&plan, 1, 1).expect("plan identity is derivable");
		let before = driver::materialized_checkpoints();
		let _ = driver::run_checkpoints(&plan, &mut Tokens::new(&["t"]), &mut capped, usize::MAX);
		assert_eq!(capped.checkpoints().len(), 1);
		assert_eq!(
			driver::materialized_checkpoints() - before,
			1,
			"the cap must stop the copy, not merely hide the kept boundary"
		);
	}

	/// A resumed rejection is the identical typed error of the fresh rejection, and the
	/// resumed run's events are a proper suffix of the fresh run's: the prefix replayed
	/// by the capture run is exactly what the resume does not redo.
	#[test]
	fn a_resumed_rejection_is_the_same_typed_error_as_the_fresh_rejection() {
		let plan = ladder_plan(2);
		let mut fresh_tokens = Tokens::new(&["t"]);
		let mut fresh_events = Events::default();
		let fresh = plan
			.parse(&mut fresh_tokens, Some(&mut fresh_events))
			.expect_err("the ladder fixture rejects");

		let mut capture =
			driver::CheckpointCapture::new(&plan, 1, 8).expect("plan identity is derivable");
		let mut source = Tokens::new(&["t"]);
		let run = driver::run_checkpoints(&plan, &mut source, &mut capture, usize::MAX);
		assert!(
			matches!(run, Err(driver::CheckpointRunError::Parse(_))),
			"the capture run rejects too: {run:?}"
		);
		let boundary = &capture.checkpoints()[1];
		assert_eq!(boundary.committed_tokens(), 1);

		// The caller aligns its own source: one token was committed to reach the
		// boundary, and the executor cannot check that because aligning a sequence is
		// acquisition, not state restoration.
		let mut suffix = Tokens::new(&["t"]);
		suffix.bump();
		let mut resumed_events = Events::default();
		let resumed =
			match driver::resume_from_checkpoint(&plan, boundary, &mut suffix, Some(&mut resumed_events))
			{
				driver::ResumeRun::Rejected(error) => error,
				other => panic!("the suffix must end in the same rejection, got {other:?}"),
			};
		assert_eq!(resumed, fresh, "kind, span, plan state and expected atoms are identical");
		assert_eq!(resumed.to_string(), fresh.to_string());
		assert!(
			resumed_events.0.len() < fresh_events.0.len() && fresh_events.0.ends_with(&resumed_events.0),
			"the resumed events are a proper suffix of the fresh events: {:?} vs {:?}",
			resumed_events.0,
			fresh_events.0
		);
	}

	/// Plan identity gates a resume before any state is restored: a checkpoint produced
	/// by one plan is refused by a different plan, reporting both digests, because every
	/// node index below the top frame is a plan coordinate.
	#[test]
	fn resume_refuses_a_plan_whose_payload_identity_differs() {
		let plan = ladder_plan(2);
		let mut capture =
			driver::CheckpointCapture::new(&plan, 1, 8).expect("plan identity is derivable");
		let _ = driver::run_checkpoints(&plan, &mut Tokens::new(&["t"]), &mut capture, usize::MAX);
		let boundary = &capture.checkpoints()[1];

		// A genuinely different plan — another vocabulary, another action row, built by
		// a different fixture rather than by mutating a loaded plan, so the refusal
		// cannot be an artifact of a hand-edited digest.
		let other = capture_plan(false);
		let mut events = Events::default();
		let refusal = match driver::resume_from_checkpoint(
			&other,
			boundary,
			&mut Tokens::new(&["t"]),
			Some(&mut events),
		) {
			driver::ResumeRun::Refused(refusal) => refusal,
			other => panic!("a foreign checkpoint must be refused, got {other:?}"),
		};
		let driver::CheckpointRefusal::PlanMismatch { checkpoint, plan: other_digest } = refusal else {
			panic!("the plan mismatch is the only refusal this pair can justify, got {refusal:?}");
		};
		assert_eq!(checkpoint, boundary.plan_digest());
		assert_eq!(other_digest, other.payload_digest().expect("digestible plan"));
		assert_ne!(checkpoint, other_digest);
		assert!(events.0.is_empty(), "a refusal emits no event: it is not a parse outcome");
	}

	/// A malformed boundary is refused rather than repaired. The check is a shape check
	/// — one digest per frame — and not a recomputation, which is a stated limitation:
	/// validating digest *values* would need the closure facts a checkpoint deliberately
	/// does not carry, and would certify a configuration no run reached.
	#[test]
	fn resume_refuses_a_malformed_boundary_instead_of_repairing_it() {
		let plan = ladder_plan(2);
		let mut capture =
			driver::CheckpointCapture::new(&plan, 1, 8).expect("plan identity is derivable");
		let _ = driver::run_checkpoints(&plan, &mut Tokens::new(&["t"]), &mut capture, usize::MAX);
		let boundary = capture.checkpoints()[1].clone();

		let mut suffix = Tokens::new(&["t"]);
		suffix.bump();
		let broken = boundary.with_stack_digests(Vec::new());
		let refusal = driver::resume_from_checkpoint(&plan, &broken, &mut suffix, None);
		assert_eq!(
			refusal,
			driver::ResumeRun::Refused(driver::CheckpointRefusal::InvalidBoundary {
				reason: "stack digest chain does not carry one digest per frame",
			}),
			"an unpaired digest chain is refused, not recomputed"
		);

		// The complementary limitation, pinned so it cannot quietly become a promise:
		// a chain of the right length whose values were overwritten is *not* detected.
		// The digest chain keys the cycle guard's buckets while frame equality decides,
		// so a tampered chain perturbs bucketing, not soundness — and no run produces
		// such a value, only the test helper does.
		let frames = boundary.configuration_shape();
		let tampered = boundary.with_stack_digests(vec![7; frames.1]);
		assert!(matches!(
			driver::resume_from_checkpoint(&plan, &tampered, &mut Tokens::new(&[]), None),
			driver::ResumeRun::Rejected(_)
		));
	}

	/// A work-budget refusal is a resource fact about one run, never a statement about
	/// the input's syntax, and it leaves the boundaries captured before it intact: the
	/// same plan and the same token stream still accept once the parse is not budgeted.
	#[test]
	fn a_budget_refusal_is_a_resource_fact_and_keeps_earlier_boundaries() {
		let plan = ladder_plan(2);
		let mut capture =
			driver::CheckpointCapture::new(&plan, 1, 8).expect("plan identity is derivable");
		let mut source = Tokens::new(&["t"]);
		let refusal = driver::run_checkpoints(&plan, &mut source, &mut capture, 1);
		assert!(
			matches!(refusal, Err(driver::CheckpointRunError::ResourceExhausted)),
			"a one-unit budget refuses for resources, not for syntax: {refusal:?}"
		);
		let boundary = capture.checkpoints().first().expect("the seed boundary was reached first");
		assert_eq!(boundary.committed_tokens(), 0);

		// The seed boundary of a refused run is still an exact restart point: the
		// unbudgeted route over the same tokens reproduces its own outcome, unchanged by
		// the run that ran out of budget.
		let mut unbudgeted = Tokens::new(&["t"]);
		let direct = plan.parse(&mut unbudgeted, None).expect_err("the fixture rejects");
		let mut suffix = Tokens::new(&["t"]);
		let resumed = driver::resume_from_checkpoint(&plan, boundary, &mut suffix, None);
		assert_eq!(resumed, driver::ResumeRun::Rejected(direct));
	}

	/// A capture belongs to the plan it was built for. Running a different plan against
	/// it is refused before recognition and records nothing, because a boundary reached
	/// under one plan and stamped with another plan's identity would be refused by the
	/// resume check that keeps resumes honest — so the mismatch is answered where it is
	/// created, as a statement about the two inputs, not as a parse result.
	#[test]
	fn a_capture_built_for_one_plan_refuses_to_record_another_plan_run() {
		let owned_by_capture = ladder_plan(2);
		let foreign_run = capture_plan(false);
		let mut capture = driver::CheckpointCapture::new(&owned_by_capture, 1, 4)
			.expect("a fixture plan has a payload identity");
		let materialized_before = driver::materialized_checkpoints();
		let mut tokens = Tokens::new(&["t"]);
		assert!(matches!(
			driver::run_checkpoints(&foreign_run, &mut tokens, &mut capture, usize::MAX),
			Err(driver::CheckpointRunError::CapturePlanMismatch)
		));
		assert!(capture.checkpoints().is_empty(), "a refused capture records no boundary");
		// A delta, not an absolute: the counter is per thread and other tests on the same
		// thread may legitimately have materialized boundaries before this one ran.
		assert_eq!(
			driver::materialized_checkpoints() - materialized_before,
			0,
			"the refusal materializes nothing at all"
		);
	}
}
