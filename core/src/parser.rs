//! Public generated-parser lifecycle boundary.
//!
//! Parser generation and scanner generation are separate semantic operations:
//!
//! ```text
//! authored grammar source              LexicalSpec
//!          |                                |
//!          v                                v
//!      ParserPlan                    GlobalScannerPlan
//!          |                                |
//!          |                         input -> GlobalScanner
//!          |                                |
//!          +---------- TokenSource <--------+
//!                       |
//!                       v
//!                 per-parse runtime
//! ```
//!
//! [`ParserPlan`] is an opaque reusable artifact. It owns the lowered grammar and
//! the executable parser pilot that were generated from that same grammar, making
//! a mismatched grammar/pilot pair unrepresentable at this API boundary. Scanner
//! policy is not intrinsic parser state and therefore remains independently
//! generated and reusable through [`crate::lex::GlobalScannerPlan`].
//!
//! The selected executable backend is the compiled direct ELR(1) path over the
//! canonical ELR pilot. Ordinary parsing keeps static dispatch/flow coordinates
//! private and keeps candidate `rho`, physical origins, variable-length handle
//! restoration, convergence, and root/EOF completion in the per-parse runtime.
//! [`ParserPlan::inspect`] is a separate, opt-in ELR-specific diagnostic view of
//! canonical topology; its coordinates are artifact-local, it is not an
//! interchange format, and it does not expose runtime or proof provenance.
//!
//! For structural/semantic consumers, [`ParserPlan::parse_observed`] projects the
//! already-existing derivation observation as source-facing
//! [`SourceParseEvent`]s (authored terminal/component names and the optional
//! target-input spans supplied by the token source). This is the generic
//! generated-parser observation surface; it is component-collapsed and does not
//! expose backend or grammar-node identity (see [`SourceParseEvent`]).

use crate::grammar_source::{
	LoweringFailure, build_source_elr_1, lower, parse_and_resolve, prepare_roles,
};
use crate::graph::grammar::{BasicGrammar, GrammarCodecError, GrammarNode, GrammarNodePayload};
use crate::graph::symbol::Symbol;
use crate::lexer::vec_token_source::VecTokenSource;
use crate::pilot::elr1::lookahead::LookaheadAtom;
use crate::pilot::elr1::pilot::{
	CompiledElr1Artifact, Elr1Build, Elr1Conflict, Elr1ConflictKind, build_elr_1,
};
use crate::pilot::token::{TargetSpan, TerminalSymbol};
use crate::pilot::types::{
	ParseError as RuntimeParseError, ParseErrorKind as RuntimeParseErrorKind, ParseEvent,
	ParseObserver, TokenSource,
};
use crate::roles::RoleProjectionPlan;
use std::io::Read;

pub use crate::grammar_source::{
	GrammarSourceError as SourceError, GrammarSourceErrorKind as SourceErrorKind,
	Span as GrammarSourceSpan,
};

const PARSER_ARTIFACT_MAGIC: &[u8; 8] = b"PYGLPAR\0";
const PARSER_ARTIFACT_VERSION: u16 = 1;
const PARSER_ARTIFACT_KIND: u8 = 1;
// Keep envelope decoding bounded before copying attacker-controlled payloads.
// The canonical grammar codec applies tighter per-container limits afterward.
const MAX_PARSER_GRAMMAR_BYTES: u32 = 64 * 1024 * 1024;

/// Failure while decoding a versioned parser-plan artifact envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParserArtifactError {
	InvalidMagic,
	UnsupportedVersion(u16),
	UnsupportedKind(u8),
	Truncated,
	InvalidValue(&'static str),
	Grammar(GrammarCodecError),
	IdentityMismatch,
}

impl std::fmt::Display for ParserArtifactError {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::InvalidMagic => write!(formatter, "invalid parser artifact magic"),
			Self::UnsupportedVersion(version) => {
				write!(formatter, "unsupported parser artifact version {version}")
			}
			Self::UnsupportedKind(kind) => write!(formatter, "unsupported parser artifact kind {kind}"),
			Self::Truncated => write!(formatter, "truncated parser artifact"),
			Self::InvalidValue(field) => write!(formatter, "invalid parser artifact field: {field}"),
			Self::Grammar(error) => write!(formatter, "invalid embedded grammar artifact: {error}"),
			Self::IdentityMismatch => {
				write!(formatter, "parser artifact identity does not match regenerated execution state")
			}
		}
	}
}

impl std::error::Error for ParserArtifactError {}

/// Why the current generated-parser pipeline cannot prepare an authored grammar.
///
/// These are source-facing capability classes, not names for the current ELR
/// backend mechanisms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnsupportedGrammar {
	/// Source-faithful direct lowering needs determinization that the current
	/// bounded lowering does not yet implement.
	RequiresDeterminization { rule: String, span: GrammarSourceSpan },
	/// A repeated operand is structurally nullable, which the current bounded
	/// source-faithful lowering deliberately rejects.
	StructurallyNullableRepeatedOperand { rule: String, span: GrammarSourceSpan },
}

/// Stable source-facing classification of a parser-generation conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParserConflictKind {
	ShiftReduce,
	ReduceReduce,
	Convergence,
}

/// Backend evidence projected into a diagnostic-safe parser-generation record.
/// Grammar-node coordinates are intentionally not exposed here; richer source
/// provenance remains available through the lower-level source-pilot evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParserConflict {
	pub kind: ParserConflictKind,
	pub lookahead: String,
	pub symbol: Option<String>,
	pub participant_count: usize,
}

/// An owned diagnostic projection of canonical ELR pilot inspection data.
///
/// This is an ELR-specific inspection snapshot, not a stable interchange format
/// or a general parser-state API. Callers may mutate the returned vectors without
/// affecting the `ParserPlan`. State indices are valid only within this snapshot;
/// vector order, state numbering, and machine positions are not persistent or
/// cross-build identities. Candidate lookahead is kept candidate-indexed: a
/// state-wide union would erase ELR control distinctions. This view does not
/// expose runtime `rho`, origin/restoration state, proof provenance, or authored
/// source-occurrence IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParserInspection {
	pub start_state: usize,
	pub states: Vec<InspectedPilotState>,
	pub transitions: Vec<InspectedPilotTransition>,
}

/// Canonical ELR state contents projected to consumer-friendly owned data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectedPilotState {
	/// Artifact-local coordinate, valid only within the containing inspection.
	pub index: usize,
	pub candidates: Vec<InspectedCandidate>,
}

/// One grammar-machine candidate and its static pilot lookahead.
///
/// Its display identity is the tuple `(state index, component, machine position)`
/// inside one inspection snapshot. `machine_position` is rule-local, not an
/// authored source occurrence ID. `base` distinguishes candidates shifted into
/// the state from closure-added candidates; `lookahead` is static candidate `pi`,
/// not active runtime `rho`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectedCandidate {
	/// Authored rule/component name; unique within this generated grammar.
	pub component: String,
	/// Rule-local machine node coordinate, not an authored source occurrence ID.
	pub machine_position: usize,
	/// Whether the grammar-machine node is final/reducible.
	pub reducible: bool,
	/// Whether the candidate belongs to the state's shifted-in base set.
	pub base: bool,
	/// Non-empty canonical static lookahead for this candidate.
	pub lookahead: Vec<InspectedLookahead>,
}

/// Typed static one-symbol lookahead; genuine EOF cannot collide with a
/// terminal spelling such as `EOF`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectedLookahead {
	Terminal(String),
	EndOfInput,
}

/// A labeled canonical pilot transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectedPilotTransition {
	/// Source state coordinate in the containing inspection snapshot.
	pub from: usize,
	/// Target state coordinate in the containing inspection snapshot.
	pub to: usize,
	/// Authored terminal or nonterminal spelling.
	pub symbol: String,
	/// Symbol kind; names in the terminal and nonterminal domains are distinct.
	pub terminal: bool,
}

/// Structured failure while generating a reusable [`ParserPlan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParserBuildError {
	/// Grammar-definition text failed lexical, syntactic, or semantic resolution.
	Source(SourceError),
	/// The authored grammar is valid, but the current source-faithful lowering
	/// does not support this source-language case.
	Unsupported(UnsupportedGrammar),
	/// Parser generation found a conflict and therefore could not produce a
	/// deterministic executable parser.
	///
	/// This deliberately does not classify the conflict as source ambiguity,
	/// parser-class limitation, or another cause until source-facing conflict
	/// evidence justifies that distinction.
	Conflict { diagnostics: Vec<ParserConflict> },
	/// A representational limit was exceeded while lowering an otherwise valid
	/// grammar.
	ResourceLimit { rule: String },
	/// An invariant expected from validated source lowering or parser generation
	/// was violated. The message is diagnostic, not semantic identity.
	Internal(String),
	/// A canonical grammar artifact could not be decoded or regenerated.
	Artifact(ParserArtifactError),
}

fn project_conflict(conflict: &Elr1Conflict) -> ParserConflict {
	let kind = match conflict.kind {
		Elr1ConflictKind::ShiftReduce => ParserConflictKind::ShiftReduce,
		Elr1ConflictKind::ReduceReduce => ParserConflictKind::ReduceReduce,
		Elr1ConflictKind::Convergence => ParserConflictKind::Convergence,
	};
	let lookahead = match &conflict.lookahead {
		LookaheadAtom::Terminal(terminal) => terminal.name().to_string(),
		LookaheadAtom::EndOfInput => "<eof>".to_string(),
	};
	ParserConflict {
		kind,
		lookahead,
		symbol: conflict.symbol.as_ref().map(|symbol| symbol.name().to_string()),
		participant_count: conflict.participants.len(),
	}
}

fn project_conflicts(conflicts: &[Elr1Conflict]) -> Vec<ParserConflict> {
	conflicts.iter().map(project_conflict).collect()
}

/// Backend-independent target-input parse-failure category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseFailureKind {
	UnexpectedToken,
	EarlyEof,
	LexicalFailure,
	/// Runtime parsing could not select one unambiguous action/derivation.
	///
	/// This deliberately does not expose the current runtime's S/R, R/R, or
	/// reduction-origin taxonomy, and does not by itself claim source ambiguity.
	Conflict,
	/// A generated-parser/runtime invariant failed. The contained text is
	/// diagnostic only and is not a stable backend contract.
	Internal(String),
}

/// Target-input parse failure at the public generated-parser boundary.
///
/// Parser backend state ids and grammar-node coordinates are intentionally not
/// exposed. Target spans and expected-terminal spellings are retained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseFailure {
	pub kind: ParseFailureKind,
	pub span: Option<TargetSpan>,
	pub expected: Vec<String>,
}

/// Result of the bounded tokenized-input recovery profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryOutcome {
	/// The original token stream was accepted without edits.
	Accepted,
	/// One token was deleted and the resulting stream was accepted.
	Recovered { deleted_index: usize, deleted_terminal: TerminalSymbol },
}

/// Source-facing derivation event projected through [`ParserPlan`].
///
/// This is the generic generated-parser structural/semantic observation surface
/// for an external consumer. It exposes the already-existing derivation
/// observation through the high-level reusable parser boundary, projected to
/// source-facing identities (authored terminal names and authored
/// component/rule names) rather than grammar-local backend coordinates such as
/// [`crate::pilot::types::ItemKey`].
///
/// - [`SourceParseEvent::TerminalRead`] carries the authored terminal name and
///   the **optional** target-input span supplied by the [`TokenSource`]: when
///   the source provides byte-accurate locations (as
///   [`crate::lex::GlobalScanner`] does), those exact spans are preserved;
///   when it supplies none, the span is `None` and is never fabricated into a
///   coordinate;
/// - [`SourceParseEvent::ComponentReduced`] carries the authored component/rule
///   name and the child arity of the completed production;
/// - [`SourceParseEvent::Accepted`] / [`SourceParseEvent::Failed`] carry the
///   high-level parse outcome.
///
/// What this projection preserves is the composition of authored components:
/// which component completed, over how many child symbols, and the target-input
/// span of every terminal read, when the source supplies one. This is
/// deliberately **component-collapsed**: a
/// [`SourceParseEvent::ComponentReduced`] identifies the owning authored
/// component, not every authored EBNF occurrence, alternative, grouping, or
/// repetition/optional operator inside it. Grammar-node coordinates and the
/// richer per-occurrence derivation structure the lower-level runtime
/// (`pilot::value::SemanticFold`) can fold over are intentionally hidden at this
/// boundary.
///
/// This surface is not claimed to preserve every possible future
/// semantic-action/tree observation; source-observation sufficiency is
/// observation-relative. The first external consumer has demonstrated that
/// terminal spans plus bottom-up component reductions are sufficient to
/// aggregate exact source ranges into caller-owned values and evidence handles,
/// and no universal syntax tree is introduced. Richer authored-occurrence
/// observation remains an open boundary.
#[derive(Clone, Debug)]
pub enum SourceParseEvent<'a> {
	/// A terminal was read as a leaf in the derivation (bottom-up/postorder).
	/// `span` is the optional target-input span supplied by the token source;
	/// it is `None` when the source provides no locations, and an absent span is
	/// never fabricated into a coordinate.
	TerminalRead { terminal: &'a str, span: Option<TargetSpan> },
	/// The authored component/rule completed over `arity` child symbols.
	ComponentReduced { component: &'a str, arity: usize },
	/// The axiom was reduced at end-of-input: the parse succeeded.
	Accepted,
	/// The parse failed.
	Failed { kind: ParseFailureKind },
}

/// Observer for source-facing [`SourceParseEvent`]s emitted through
/// [`ParserPlan::parse_observed`].
///
/// Observation is a side-channel: `on_event` cannot alter or abort the parse,
/// and the borrowed terminal/component names are valid only for the duration of
/// the call (they are not retained across calls). A consumer that needs to keep
/// evidence must copy the spans/text into its own storage, as the playground
/// fold does.
pub trait SourceParseObserver {
	fn on_event(&mut self, _event: SourceParseEvent<'_>) {}
}

fn map_runtime_parse_error(error: RuntimeParseError) -> ParseFailure {
	let kind = map_failure_kind(&error.kind);
	ParseFailure { kind, span: error.span, expected: error.expected }
}

fn map_failure_kind(kind: &RuntimeParseErrorKind) -> ParseFailureKind {
	match kind {
		RuntimeParseErrorKind::UnexpectedToken => ParseFailureKind::UnexpectedToken,
		RuntimeParseErrorKind::EarlyEof => ParseFailureKind::EarlyEof,
		RuntimeParseErrorKind::LexicalFailure => ParseFailureKind::LexicalFailure,
		RuntimeParseErrorKind::ShiftReduceConflict
		| RuntimeParseErrorKind::ReduceReduceConflict
		| RuntimeParseErrorKind::AmbiguousReduction => ParseFailureKind::Conflict,
		RuntimeParseErrorKind::UnsupportedMapping => {
			ParseFailureKind::Internal("parser runtime encountered an unsupported mapping".to_string())
		}
		RuntimeParseErrorKind::NullableReductionCycle => ParseFailureKind::Internal(
			"parser runtime detected a zero-progress nullable reduction cycle".to_string(),
		),
		RuntimeParseErrorKind::Internal(message) => ParseFailureKind::Internal(message.clone()),
	}
}

/// Reusable generated parser for one authored grammar.
///
/// Construction owns the pairing between the lowered grammar and the immutable
/// compiled ELR artifact. Per-input tokenization, parser candidates, stacks,
/// restoration state, and observer state are not retained here.
pub struct ParserPlan {
	artifact: CompiledElr1Artifact,
}

/// Recognition plan paired with the authored role metadata prepared from the
/// same source snapshot. It cannot be assembled from arbitrary source text and a
/// separately generated parser, so role schema identity remains tied to its owner.
pub struct ParserPlanWithRoles {
	parser: ParserPlan,
	role_projection: std::sync::Arc<RoleProjectionPlan>,
}

impl ParserPlanWithRoles {
	/// The ordinary executable parser paired with this source snapshot.
	pub fn parser(&self) -> &ParserPlan { &self.parser }
	/// Immutable optional role metadata reusable by structural or semantic consumers.
	pub fn role_projection(&self) -> &RoleProjectionPlan { &self.role_projection }
	pub(crate) fn shared_role_projection(&self) -> std::sync::Arc<RoleProjectionPlan> {
		std::sync::Arc::clone(&self.role_projection)
	}
}

impl ParserPlan {
	/// Generates reusable recognition-only parser state from authored grammar source.
	pub fn build(grammar_source: &str) -> Result<Self, ParserBuildError> {
		let validated = parse_and_resolve(grammar_source).map_err(ParserBuildError::Source)?;
		let lowered = lower(&validated).map_err(map_lowering_failure)?;
		Self::from_lowered(lowered)
	}

	/// Generates a parser and matching optional role interpretation from one
	/// authored snapshot. The ordinary [`ParserPlan::build`] path does not retain
	/// role descriptors or prepare source-position replay tables.
	pub fn build_with_roles(grammar_source: &str) -> Result<ParserPlanWithRoles, ParserBuildError> {
		let validated = parse_and_resolve(grammar_source).map_err(ParserBuildError::Source)?;
		let lowered = lower(&validated).map_err(map_lowering_failure)?;
		let role_projection = prepare_roles(&validated, &lowered);
		let parser = Self::from_lowered(lowered)?;
		Ok(ParserPlanWithRoles { parser, role_projection: std::sync::Arc::new(role_projection) })
	}

	fn from_lowered(
		lowered: crate::grammar_source::LoweredGrammar,
	) -> Result<Self, ParserBuildError> {
		let pilot = match build_source_elr_1(&lowered) {
			Ok(Elr1Build::Ready(pilot)) => pilot,
			Ok(Elr1Build::Conflict(result)) => {
				return Err(ParserBuildError::Conflict {
					diagnostics: project_conflicts(&result.conflicts),
				});
			}
			Err(_) => {
				return Err(ParserBuildError::Internal(
					"generated parser failed normalization validation".to_string(),
				));
			}
		};
		let grammar = lowered.grammar;
		let artifact = CompiledElr1Artifact::new(grammar, pilot).map_err(ParserBuildError::Internal)?;
		Ok(Self { artifact })
	}

	/// Internal source for constructing snapshot-bound structural schemas.
	pub(crate) fn grammar_model(&self) -> &BasicGrammar { self.artifact.grammar() }

	/// Exports the canonical grammar owned by this parser plan. The returned
	/// bytes are versioned and portable as a grammar artifact; they do not claim
	/// to serialize the private, build-sensitive executable pilot.
	pub fn canonical_grammar_bytes(&self) -> Vec<u8> { self.artifact.grammar().to_bytes() }

	/// Rebuilds a parser plan from an imported canonical grammar artifact.
	/// Backend-specific pilot state is regenerated and validated locally.
	pub fn from_canonical_grammar_bytes(bytes: &[u8]) -> Result<Self, ParserBuildError> {
		let grammar = BasicGrammar::from_bytes(bytes)
			.map_err(|error| ParserBuildError::Artifact(ParserArtifactError::Grammar(error)))?;
		Self::from_validated_grammar(grammar)
	}

	fn from_validated_grammar(grammar: BasicGrammar) -> Result<Self, ParserBuildError> {
		let pilot = match build_elr_1(&grammar)
			.map_err(|error| ParserBuildError::Internal(format!("{error:?}")))?
		{
			Elr1Build::Ready(pilot) => pilot,
			Elr1Build::Conflict(result) => {
				return Err(ParserBuildError::Conflict {
					diagnostics: project_conflicts(&result.conflicts),
				});
			}
		};
		let artifact = CompiledElr1Artifact::new(grammar, pilot).map_err(ParserBuildError::Internal)?;
		Ok(Self { artifact })
	}

	/// Exports a validated parser-plan envelope. The envelope persists canonical
	/// grammar content and build identity evidence; import regenerates private
	/// backend state rather than claiming the current pilot layout is portable.
	pub fn artifact_bytes(&self) -> Vec<u8> {
		let grammar = self.canonical_grammar_bytes();
		let mut bytes = Vec::with_capacity(8 + 2 + 1 + 8 + 8 + 4 + grammar.len());
		bytes.extend_from_slice(PARSER_ARTIFACT_MAGIC);
		bytes.extend_from_slice(&PARSER_ARTIFACT_VERSION.to_le_bytes());
		bytes.push(PARSER_ARTIFACT_KIND);
		bytes.extend_from_slice(&self.artifact.grammar().content_fingerprint().to_le_bytes());
		bytes.extend_from_slice(&self.artifact.fingerprint_value().to_le_bytes());
		bytes.extend_from_slice(&(grammar.len() as u32).to_le_bytes());
		bytes.extend_from_slice(&grammar);
		bytes
	}

	/// Imports a parser-plan envelope, validates its embedded grammar and identity
	/// evidence, regenerates the local pilot, and returns a usable parser plan.
	pub fn from_artifact_bytes(bytes: &[u8]) -> Result<Self, ParserBuildError> {
		let mut reader = ParserArtifactReader { bytes, position: 0 };
		if reader.take(8).map_err(ParserBuildError::Artifact)? != PARSER_ARTIFACT_MAGIC {
			return Err(ParserBuildError::Artifact(ParserArtifactError::InvalidMagic));
		}
		let version = reader.u16().map_err(ParserBuildError::Artifact)?;
		if version != PARSER_ARTIFACT_VERSION {
			return Err(ParserBuildError::Artifact(ParserArtifactError::UnsupportedVersion(version)));
		}
		let kind = reader.u8().map_err(ParserBuildError::Artifact)?;
		if kind != PARSER_ARTIFACT_KIND {
			return Err(ParserBuildError::Artifact(ParserArtifactError::UnsupportedKind(kind)));
		}
		let grammar_fingerprint = reader.u64().map_err(ParserBuildError::Artifact)?;
		let pilot_fingerprint = reader.u64().map_err(ParserBuildError::Artifact)?;
		let grammar_length = reader.u32().map_err(ParserBuildError::Artifact)?;
		if grammar_length > MAX_PARSER_GRAMMAR_BYTES {
			return Err(ParserBuildError::Artifact(ParserArtifactError::InvalidValue(
				"embedded grammar too large",
			)));
		}
		let grammar_bytes =
			reader.take(grammar_length as usize).map_err(ParserBuildError::Artifact)?.to_vec();
		if !reader.is_empty() {
			return Err(ParserBuildError::Artifact(ParserArtifactError::InvalidValue("trailing bytes")));
		}
		let grammar = BasicGrammar::from_bytes(&grammar_bytes)
			.map_err(|error| ParserBuildError::Artifact(ParserArtifactError::Grammar(error)))?;
		if grammar.content_fingerprint() != grammar_fingerprint {
			return Err(ParserBuildError::Artifact(ParserArtifactError::IdentityMismatch));
		}
		let plan = Self::from_validated_grammar(grammar)?;
		if plan.artifact.fingerprint_value() != pilot_fingerprint {
			return Err(ParserBuildError::Artifact(ParserArtifactError::IdentityMismatch));
		}
		Ok(plan)
	}

	/// Writes the validated parser-plan envelope to an application-owned stream.
	pub fn write_artifact<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
		writer.write_all(&self.artifact_bytes())
	}

	/// Reads a validated parser-plan envelope from an application-owned stream.
	pub fn from_artifact_reader<R: std::io::Read>(reader: &mut R) -> Result<Self, ParserBuildError> {
		let mut bytes = Vec::new();
		reader.take(u64::from(MAX_PARSER_GRAMMAR_BYTES) + 129).read_to_end(&mut bytes).map_err(
			|error| ParserBuildError::Internal(format!("parser artifact read failed: {error}")),
		)?;
		// The extra header allowance lets the byte decoder report its typed
		// envelope error while preventing an unbounded stream allocation.
		if bytes.len() > (MAX_PARSER_GRAMMAR_BYTES as usize + 128) {
			return Err(ParserBuildError::Artifact(ParserArtifactError::InvalidValue(
				"parser artifact too large",
			)));
		}
		Self::from_artifact_bytes(&bytes)
	}

	/// Writes the canonical grammar artifact to an application-owned stream.
	pub fn write_canonical_grammar<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
		writer.write_all(&self.canonical_grammar_bytes())
	}

	/// Reads a canonical grammar artifact from an application-owned stream.
	///
	/// Input is bounded before decoding so an untrusted stream cannot force an
	/// unbounded allocation. The one-byte allowance distinguishes an oversized
	/// stream from a valid artifact exactly at the configured limit.
	pub fn from_canonical_grammar_reader<R: std::io::Read>(
		reader: &mut R,
	) -> Result<Self, ParserBuildError> {
		let mut bytes = Vec::new();
		reader.take(u64::from(MAX_PARSER_GRAMMAR_BYTES) + 1).read_to_end(&mut bytes).map_err(
			|error| ParserBuildError::Internal(format!("canonical grammar read failed: {error}")),
		)?;
		if bytes.len() > MAX_PARSER_GRAMMAR_BYTES as usize {
			return Err(ParserBuildError::Artifact(ParserArtifactError::InvalidValue(
				"canonical grammar artifact too large",
			)));
		}
		Self::from_canonical_grammar_bytes(&bytes)
	}

	/// Parses one token source with fresh per-call runtime state.
	///
	/// The steady-state boundary is deliberately the immutable artifact: this
	/// method does not rebuild or validate the grammar, dispatch tables, or
	/// candidate-flow rows. Runtime allocations are execution-owned (the ELR
	/// vector stack and per-state candidate vectors); the artifact's dense
	/// action tables and packed flow/closure rows are borrowed throughout. The
	/// current token contract returns an owned [`TerminalSymbol`] from `peek`, so
	/// a token identity is cloned while selecting the action. Its immutable symbol
	/// storage is shared across clones; this is separate from parser-plan storage.
	///
	/// Scanner generation is intentionally separate: callers may feed a fresh
	/// [`crate::lex::GlobalScanner`] built over a reusable
	/// [`crate::lex::GlobalScannerPlan`], or another compatible token source.
	pub fn parse(&self, tokens: &mut dyn TokenSource) -> Result<(), ParseFailure> {
		crate::pilot::elr1::driver::recognize_elr1(
			self.artifact.pilot(),
			self.artifact.grammar(),
			tokens,
			None,
		)
		.map_err(map_runtime_parse_error)
	}

	/// Benchmark-only direct-ELR entry point with a const-selected no-progress
	/// snapshot representation. `ROOT_MODE` is 0 for vector, 1 for persistent
	/// arena, and 2 for hash-consed IDs. The method preserves this parser plan's
	/// public error projection and is unavailable without `backend-bench`.
	#[cfg(feature = "backend-bench")]
	#[doc(hidden)]
	#[inline]
	pub fn parse_with_snapshot_root_mode<const ROOT_MODE: u8>(
		&self,
		tokens: &mut dyn TokenSource,
	) -> Result<(), ParseFailure> {
		crate::pilot::elr1::driver::recognize_elr1_with_snapshot_root_mode::<ROOT_MODE>(
			self.artifact.pilot(),
			self.artifact.grammar(),
			tokens,
		)
		.map_err(map_runtime_parse_error)
	}

	/// Parses one token source while projecting source-facing derivation events
	/// to `observer`.
	///
	/// This is the generic structural/semantic observation surface for a
	/// consumer: it is identical to [`ParserPlan::parse`] except that the
	/// already-existing derivation observation is projected as source-facing
	/// [`SourceParseEvent`]s (authored terminal/component names and the optional
	/// target-input spans supplied by the token source) instead of being
	/// discarded.
	pub fn parse_observed(
		&self,
		tokens: &mut dyn TokenSource,
		observer: &mut dyn SourceParseObserver,
	) -> Result<(), ParseFailure> {
		let mut adapter = SourceObserverAdapter { plan: self, observer };
		crate::pilot::elr1::driver::recognize_elr1(
			self.artifact.pilot(),
			self.artifact.grammar(),
			tokens,
			Some(&mut adapter),
		)
		.map_err(map_runtime_parse_error)
	}

	/// Returns a detached, owned diagnostic snapshot of this plan's canonical pilot.
	///
	/// This ELR-specific projection performs work only when called; ordinary parsing
	/// retains no additional allocations. State and machine-position coordinates are
	/// local to this snapshot and are not persistent or stable across builds.
	/// Candidates retain their own static `pi` lookahead. The view omits runtime
	/// candidate `rho`, origin/restoration state, and source-occurrence provenance.
	pub fn inspect(&self) -> ParserInspection {
		let grammar = self.artifact.grammar();
		let pilot = &self.artifact.pilot().inner;
		let states = pilot
			.states
			.iter()
			.map(|state| InspectedPilotState {
				index: state.id,
				candidates: state
					.candidates
					.iter()
					.map(|(key, lookahead)| {
						let component = grammar
							.symbol_of_rule(key.rule)
							.expect("pilot candidate rule must resolve in its owning grammar")
							.name()
							.to_owned();
						let node =
							grammar.node(*key).expect("pilot candidate node must resolve in its owning grammar");
						InspectedCandidate {
							component,
							machine_position: key.node.0 as usize,
							reducible: node.payload().is_reducible(),
							base: state.base_nodes.contains(key),
							lookahead: lookahead
								.iter()
								.map(|atom| match atom {
									LookaheadAtom::Terminal(terminal) => {
										InspectedLookahead::Terminal(terminal.name().to_owned())
									}
									LookaheadAtom::EndOfInput => InspectedLookahead::EndOfInput,
								})
								.collect(),
						}
					})
					.collect(),
			})
			.collect();
		let transitions = pilot
			.transitions
			.iter()
			.map(|transition| InspectedPilotTransition {
				from: transition.from,
				to: transition.to,
				symbol: transition.symbol.name().to_owned(),
				terminal: transition.symbol.is_terminal(),
			})
			.collect();
		ParserInspection { start_state: pilot.start_state, states, transitions }
	}

	/// Attempts bounded single-token deletion recovery over an already-tokenized
	/// input. Every candidate uses fresh parser/source state; the observer is
	/// called only for the accepted original or recovered attempt, never for
	/// speculative failures. Candidates are tried in ascending token-index order,
	/// so the first successful deletion is the deterministic repair policy. If no
	/// deletion succeeds, the original parse failure is returned. This profile has
	/// no source spans because its input contract is terminal identities rather
	/// than a rewindable scanner, and it cannot recover lexical/source failures.
	pub fn parse_with_single_token_deletion(
		&self,
		tokens: &[TerminalSymbol],
		observer: &mut dyn SourceParseObserver,
	) -> Result<RecoveryOutcome, ParseFailure> {
		let original_failure = {
			let mut source = VecTokenSource::new(tokens.to_vec());
			match self.parse(&mut source) {
				Ok(()) => {
					let mut observed_source = VecTokenSource::new(tokens.to_vec());
					self.parse_observed(&mut observed_source, observer)?;
					return Ok(RecoveryOutcome::Accepted);
				}
				Err(error) => error,
			}
		};
		// There is no token whose deletion could produce a distinct candidate.
		// Return the structured original failure rather than panicking on an empty
		// search.
		if tokens.is_empty() {
			return Err(original_failure);
		}
		for deleted_index in 0..tokens.len() {
			let mut candidate = tokens.to_vec();
			let deleted_terminal = candidate.remove(deleted_index);
			let mut source = VecTokenSource::new(candidate.clone());
			if let Ok(()) = self.parse(&mut source) {
				let mut observed_source = VecTokenSource::new(candidate);
				self.parse_observed(&mut observed_source, observer)?;
				return Ok(RecoveryOutcome::Recovered { deleted_index, deleted_terminal });
			}
		}
		Err(original_failure)
	}
}

/// Adapts the lower-level derivation [`ParseEvent`] stream into the source-facing
/// [`SourceParseEvent`] projection. Grammar-node coordinates are resolved here
/// to authored component/rule names and never escape this boundary.
struct SourceObserverAdapter<'a> {
	plan: &'a ParserPlan,
	observer: &'a mut dyn SourceParseObserver,
}

impl ParseObserver for SourceObserverAdapter<'_> {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::TerminalRead { terminal, span } => {
				self.observer.on_event(SourceParseEvent::TerminalRead { terminal: terminal.name(), span });
			}
			ParseEvent::ProductionReduced { node, arity } => {
				// `ParserPlan` owns the lowered grammar and the pilot built from
				// that same grammar, so every reduced rule must resolve to its
				// owning authored component. Failure is an internal invariant
				// violation (grammar/pilot corruption), not an authored component
				// named "<unknown>", so it must not be fabricated into the
				// source-facing projection.
				let component = self
					.plan
					.artifact
					.grammar()
					.symbol_of_rule(node.rule)
					.expect("reduced grammar rule must resolve to its owned component symbol")
					.name();
				self.observer.on_event(SourceParseEvent::ComponentReduced { component, arity });
			}
			ParseEvent::Accepted => self.observer.on_event(SourceParseEvent::Accepted),
			ParseEvent::Failed { error } => {
				let kind = map_failure_kind(&error.kind);
				self.observer.on_event(SourceParseEvent::Failed { kind });
			}
		}
	}
}

fn map_lowering_failure(error: LoweringFailure) -> ParserBuildError {
	match error {
		LoweringFailure::RequiresDeterminization { rule, span } => {
			ParserBuildError::Unsupported(UnsupportedGrammar::RequiresDeterminization { rule, span })
		}
		LoweringFailure::StructurallyNullableRepeatedOperand { rule, span } => {
			ParserBuildError::Unsupported(UnsupportedGrammar::StructurallyNullableRepeatedOperand {
				rule,
				span,
			})
		}
		LoweringFailure::ResourceLimit { rule } => ParserBuildError::ResourceLimit { rule },
		LoweringFailure::Internal(message) => ParserBuildError::Internal(message),
	}
}

struct ParserArtifactReader<'a> {
	bytes: &'a [u8],
	position: usize,
}

impl<'a> ParserArtifactReader<'a> {
	fn take(&mut self, length: usize) -> Result<&'a [u8], ParserArtifactError> {
		let end = self.position.checked_add(length).ok_or(ParserArtifactError::Truncated)?;
		let result = self.bytes.get(self.position..end).ok_or(ParserArtifactError::Truncated)?;
		self.position = end;
		Ok(result)
	}

	fn u8(&mut self) -> Result<u8, ParserArtifactError> {
		Ok(*self.take(1)?.first().expect("one byte exists"))
	}

	fn u16(&mut self) -> Result<u16, ParserArtifactError> {
		Ok(u16::from_le_bytes(self.take(2)?.try_into().expect("two bytes exist")))
	}

	fn u32(&mut self) -> Result<u32, ParserArtifactError> {
		Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("four bytes exist")))
	}

	fn u64(&mut self) -> Result<u64, ParserArtifactError> {
		Ok(u64::from_le_bytes(self.take(8)?.try_into().expect("eight bytes exist")))
	}

	fn is_empty(&self) -> bool { self.position == self.bytes.len() }
}

#[cfg(test)]
mod tests {
	use super::{ParseFailureKind, ParserPlan, map_runtime_parse_error};
	#[cfg(feature = "backend-bench")]
	use crate::lex::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
	#[cfg(feature = "backend-bench")]
	use crate::lexer::vec_token_source::VecTokenSource;
	#[cfg(feature = "backend-bench")]
	use crate::pilot::token::TerminalSymbol;
	use crate::pilot::types::{ParseError, ParseErrorKind};

	#[cfg(feature = "backend-bench")]
	#[test]
	fn snapshot_root_modes_preserve_parser_plan_results_and_failures() {
		let plan =
			ParserPlan::build("axiom Start\n\nStart = \"x\" \"y\"\n").expect("test grammar must build");
		for input in [vec!["x", "y"], vec!["x", "x"], vec!["x"], vec!["z"]] {
			let make_source =
				|| VecTokenSource::new(input.iter().copied().map(TerminalSymbol::terminal).collect());
			let mut production_source = make_source();
			let production = plan.parse(&mut production_source);
			let mut vector_source = make_source();
			assert_eq!(plan.parse_with_snapshot_root_mode::<0>(&mut vector_source), production);
			let mut arena_source = make_source();
			assert_eq!(plan.parse_with_snapshot_root_mode::<1>(&mut arena_source), production);
			let mut hash_source = make_source();
			assert_eq!(plan.parse_with_snapshot_root_mode::<2>(&mut hash_source), production);
		}

		let mut lexical_spec = LexicalSpec::builder();
		lexical_spec.emit_literal("x", "x");
		lexical_spec.emit_literal("y", "y");
		let scanner_plan = GlobalScannerPlan::build_default(&lexical_spec.build())
			.expect("test scanner plan must build");
		for input in ["xy", "xz", "x"] {
			let mut production_source = GlobalScanner::new(input, &scanner_plan);
			let production = plan.parse(&mut production_source);
			let mut vector_source = GlobalScanner::new(input, &scanner_plan);
			assert_eq!(plan.parse_with_snapshot_root_mode::<0>(&mut vector_source), production);
			let mut arena_source = GlobalScanner::new(input, &scanner_plan);
			assert_eq!(plan.parse_with_snapshot_root_mode::<1>(&mut arena_source), production);
			let mut hash_source = GlobalScanner::new(input, &scanner_plan);
			assert_eq!(plan.parse_with_snapshot_root_mode::<2>(&mut hash_source), production);
		}
	}

	#[test]
	fn parser_inspection_preserves_candidate_lookahead_and_local_graph_relations() {
		let plan = ParserPlan::build(
			"axiom Document\nterminal LEFT\nterminal RIGHT\nDocument = Group*\nGroup = LEFT Document RIGHT\n",
		)
		.unwrap();
		let inspection = plan.inspect();
		assert!(!inspection.states.is_empty());
		assert!(inspection.start_state < inspection.states.len());
		assert!(inspection.states.iter().enumerate().all(|(index, state)| state.index == index));
		assert!(!inspection.transitions.is_empty());
		assert!(
			inspection
				.transitions
				.iter()
				.all(|edge| { edge.from < inspection.states.len() && edge.to < inspection.states.len() })
		);
		assert!(
			inspection
				.states
				.iter()
				.flat_map(|state| &state.candidates)
				.all(|candidate| { !candidate.component.is_empty() && !candidate.lookahead.is_empty() })
		);
		assert!(
			inspection.states.iter().any(|state| {
				state.candidates.iter().enumerate().any(|(i, candidate)| {
					state.candidates.iter().skip(i + 1).any(|other| candidate.lookahead != other.lookahead)
				})
			}),
			"fixture should exercise candidate-specific lookahead rather than a state union"
		);
	}

	#[test]
	fn inspection_snapshot_is_detached_and_does_not_change_recognition() {
		let plan = ParserPlan::build("axiom Start\nterminal A\nStart = A\n").unwrap();
		let expected = plan.inspect();
		let mut caller_owned = plan.inspect();
		caller_owned.states.clear();
		caller_owned.transitions.clear();
		assert!(caller_owned.states.is_empty());
		assert!(caller_owned.transitions.is_empty());
		assert_eq!(plan.inspect(), expected);

		let lexical = crate::lexer_source::parse("A = \"a\" -> A\n").unwrap();
		let scanner_plan = crate::lex::GlobalScannerPlan::build_default(&lexical).unwrap();
		let mut scanner = crate::lex::GlobalScanner::new("a", &scanner_plan);
		assert!(plan.parse(&mut scanner).is_ok());
	}

	#[test]
	fn inspection_keeps_terminal_spelling_eof_distinct_from_end_of_input() {
		let plan = ParserPlan::build(
			"axiom Start\nterminal EOF\nterminal LEFT\nStart = Item EOF?\nItem = LEFT\n",
		)
		.unwrap();
		let inspection = plan.inspect();
		assert!(inspection.states.iter().flat_map(|state| &state.candidates).any(|candidate| {
			candidate.lookahead.contains(&super::InspectedLookahead::Terminal("EOF".into()))
				&& candidate.lookahead.contains(&super::InspectedLookahead::EndOfInput)
		}));
	}

	#[test]
	fn runtime_conflict_taxonomy_projects_to_one_backend_independent_failure_class() {
		for kind in [
			ParseErrorKind::ShiftReduceConflict,
			ParseErrorKind::ReduceReduceConflict,
			ParseErrorKind::AmbiguousReduction,
		] {
			let projected = map_runtime_parse_error(ParseError {
				kind,
				span: None,
				state_id: 17,
				expected: Vec::new(),
			});
			assert_eq!(projected.kind, ParseFailureKind::Conflict);
		}
	}
}
