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
//! The current executable backend is canonical ELR(1), but ELR topology, state
//! identifiers, conflict classes, and grammar-node coordinates are deliberately
//! absent from this high-level API.
//!
//! For structural/semantic consumers, [`ParserPlan::parse_observed`] projects the
//! already-existing derivation observation as source-facing
//! [`SourceParseEvent`]s (authored terminal/component names and the optional
//! target-input spans supplied by the token source). This is the generic
//! generated-parser observation surface; it is component-collapsed and does not
//! expose backend or grammar-node identity (see [`SourceParseEvent`]).

use crate::grammar_source::{LoweringFailure, build_source_elr_1, lower, parse_and_resolve};
use crate::graph::grammar::{BasicGrammar, GrammarCodecError};
use crate::graph::symbol::Symbol;
use crate::pilot::elr1::lookahead::LookaheadAtom;
use crate::pilot::elr1::pilot::{
	CompiledElr1Artifact, Elr1Build, Elr1Conflict, Elr1ConflictKind, build_elr_1,
};
use crate::pilot::token::TargetSpan;
use crate::pilot::types::{
	ParseError as RuntimeParseError, ParseErrorKind as RuntimeParseErrorKind, ParseEvent,
	ParseObserver, TokenSource,
};

pub use crate::grammar_source::{
	GrammarSourceError as SourceError, GrammarSourceErrorKind as SourceErrorKind,
	Span as GrammarSourceSpan,
};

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
	Artifact(GrammarCodecError),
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

impl ParserPlan {
	/// Generates reusable parser state from authored Pyglot grammar source.
	pub fn build(grammar_source: &str) -> Result<Self, ParserBuildError> {
		let validated = parse_and_resolve(grammar_source).map_err(ParserBuildError::Source)?;
		let lowered = lower(&validated).map_err(map_lowering_failure)?;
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

	/// Exports the canonical grammar owned by this parser plan. The returned
	/// bytes are versioned and portable as a grammar artifact; they do not claim
	/// to serialize the private, build-sensitive executable pilot.
	pub fn canonical_grammar_bytes(&self) -> Vec<u8> { self.artifact.grammar().to_bytes() }

	/// Rebuilds a parser plan from an imported canonical grammar artifact.
	/// Backend-specific pilot state is regenerated and validated locally.
	pub fn from_canonical_grammar_bytes(bytes: &[u8]) -> Result<Self, ParserBuildError> {
		let grammar = BasicGrammar::from_bytes(bytes).map_err(ParserBuildError::Artifact)?;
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

	/// Writes the canonical grammar artifact to an application-owned stream.
	pub fn write_canonical_grammar<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
		writer.write_all(&self.canonical_grammar_bytes())
	}

	/// Reads a canonical grammar artifact from an application-owned stream.
	pub fn from_canonical_grammar_reader<R: std::io::Read>(
		reader: &mut R,
	) -> Result<Self, ParserBuildError> {
		let mut bytes = Vec::new();
		reader.read_to_end(&mut bytes).map_err(|error| {
			ParserBuildError::Internal(format!("canonical grammar read failed: {error}"))
		})?;
		Self::from_canonical_grammar_bytes(&bytes)
	}

	/// Parses one token source with fresh per-call runtime state.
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

#[cfg(test)]
mod tests {
	use super::{ParseFailureKind, map_runtime_parse_error};
	use crate::pilot::types::{ParseError, ParseErrorKind};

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
