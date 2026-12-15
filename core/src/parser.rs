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
//! generated and reusable through [`crate::lexer::GlobalScannerPlan`].
//!
//! The construction routes differ in the *shape of the input*, never in the
//! semantic authority they reach: authored grammar source enters through the one
//! options-bearing entry [`ParserPlan::build_with`] — with [`ParserPlan::build`],
//! [`ParserPlan::build_with_diagnostics`] and [`ParserPlan::build_with_roles`] as
//! named shortcuts that delegate to it — a programmatically built topology enters
//! through [`ParserPlan::from_grammar`], and the canonical-grammar and parser-artifact
//! byte routes decode their input and call that same graph construction. Every route
//! ends in the same canonical pilot build and the same compiled artifact. What the
//! [`BuildOptions`] value selects on the source routes is only which optional
//! authored evidence the resulting plan *retains* (role projection, diagnostic
//! records); recognition, deployed artifact bytes and the source-event stream are the
//! same for all four combinations.
//!
//! The selected executable backend is the compiled ELR(1) projection of the
//! canonical pilot. `ParserPlan` facades and decoded runtime plans share the
//! executor owned by the `runtime` module through its `ExecutionPlan` adapter. Ordinary
//! parsing keeps static dispatch/flow coordinates private and keeps candidate
//! `rho`, physical origins, variable-length handle restoration, convergence, and
//! root/EOF completion in the per-parse runtime. [`ParserPlan::inspect`] is a
//! separate, opt-in ELR-specific diagnostic view of canonical topology; its
//! coordinates are artifact-local, it is not an interchange format, and it does
//! not expose runtime or proof provenance.
//!
//! Production parsing has one executor: `ParserPlan` retains a prevalidated
//! `CompiledElr1Artifact` projection and decoded runtime plans use the same
//! generator-independent `crate::recognizer` executor. Runtime `ProductionReduced` events carry
//! an exact plan-local index into `RuntimeGrammar::nodes`; the core stores the
//! inverse vector created in that same projection and maps the index to the exact
//! canonical `GrammarNodeKey` required by semantic folds. The coordinate is neither
//! portable across plans nor authored occurrence/path identity.
//!
//! The former default-public direct recognizer is now `recognize_elr1_reference`,
//! compiled only for tests or the opt-in `legacy-elr1-reference`/`backend-bench`
//! modes. It exists for differential/benchmark evidence, not application parsing.
//! No per-call projection shim is offered: callers should build and reuse
//! `ParserPlan` (or a validated runtime artifact), rather than regenerate and
//! revalidate a runtime plan for each parse.
//!
//! There are two intentionally distinct observation surfaces. The public
//! [`ParserPlan::parse_observed`] adapter projects runtime observations as
//! source-facing [`SourceParseEvent`]s (authored terminal/component names and
//! optional token spans); reductions remain component-collapsed and expose no
//! grammar-node identity. The internal derivation observer used by semantic folds
//! receives `ParseEvent` with exact `GrammarNodeKey`s restored through the runtime
//! artifact's projection inverse. Neither surface reports backend control steps.

use crate::graph::grammar::{
	BasicGrammar, GrammarCodecError, GrammarNode, GrammarNodeKey, GrammarNodePayload,
};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::elr1::lookahead::LookaheadAtom;
use crate::pilot::elr1::pilot::{
	CompiledElr1Artifact, Elr1Build, Elr1Conflict, Elr1ConflictKind, Elr1ValidationError, build_elr_1,
};
use crate::pilot::token::{TargetSpan, TerminalSymbol};
#[cfg(any(test, feature = "backend-bench"))]
use crate::pilot::types::{
	ParseError as RuntimeParseError, ParseErrorKind as RuntimeParseErrorKind,
};
use crate::pilot::types::{ParseEvent, ParseObserver, TokenSource};
use crate::pilot::vec_token_source::VecTokenSource;
use crate::roles::RoleProjectionPlan;
use crate::syntax::grammar::{
	LoweringFailure, build_source_elr_1, lower, parse_and_resolve, prepare_roles,
};
use std::io::Read;
use std::sync::Arc;

pub use crate::syntax::grammar::{
	GrammarSourceError as SourceError, GrammarSourceErrorKind as SourceErrorKind,
	Span as GrammarSourceSpan,
};

/// Generator-independent runtime-plan model. This lower-level model is separate
/// from `ParserPlan::artifact_bytes`, which continues to encode canonical grammar
/// for reconstruction; conversion of compiled plans into this model is a distinct
/// operation.
pub use crate::recognizer::{
	EvidenceGrade, GrammarSpan, ProjectionEntry, RelationKind, RuntimeCandidate,
	RuntimeCandidateFlow, RuntimeClosureRecipe, RuntimeClosureStep, RuntimeDispatch, RuntimeEdge,
	RuntimeGrammar, RuntimeInitialSet, RuntimeLookahead, RuntimeNode, RuntimePlan, RuntimeReduction,
	RuntimeRule, RuntimeState, RuntimeSymbol, RuntimeTransition,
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
///
/// The record carries exactly the facts an author needs to locate and fix a
/// collision — which conflict class, in which generation state, over which
/// complete lookahead overlap, between candidates of which authored rules (and,
/// for shift-side classes, against which shift symbol). Machine-internal detail
/// stays hidden: participant identity is the authored rule-component name, never
/// a grammar-node coordinate, and `state` is an artifact-local coordinate valid
/// only within this build-error snapshot — the same snapshot-scoped convention
/// as [`ParserInspection`] state indices, never a persistent or cross-build
/// identity. Richer source provenance remains available through the lower-level
/// source-pilot evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParserConflict {
	pub kind: ParserConflictKind,
	/// Generation-state coordinate of the collision, valid only within the
	/// snapshot identified by this build failure.
	pub state: usize,
	/// One lookahead atom involved in the conflict; `overlap` is the complete set.
	/// Kept distinct from the full overlap because single-atom overlaps — the
	/// common shift/reduce case — read more clearly than a one-element list.
	pub lookahead: String,
	/// The complete overlapping lookahead set the participants collide over.
	/// An author fixing a reduce/reduce needs every atom here: the representative
	/// `lookahead` names only one.
	pub overlap: Vec<String>,
	/// The shift (or convergence goto) symbol the reducing candidate contends
	/// with; `None` for pure reduce/reduce collisions.
	pub symbol: Option<String>,
	/// Authored rule-component name of each conflicting candidate, in the
	/// backend's deterministic participant order. Shift/reduce records the
	/// reducing candidate's rule (the shift side is named by `symbol`);
	/// reduce/reduce and convergence name both participants. Rule names are the
	/// author's own vocabulary — two identical rule names inside a reduce/reduce
	/// mean the collision is between distinct machine positions of one authored
	/// rule, which is a different fix than a name-vs-name collision.
	pub participants: Vec<String>,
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

/// Which bounded resource a [`ParserBuildError::ResourceLimit`] refusal reports.
///
/// These are the dimensions the grammar build can actually refuse, not a
/// taxonomy of conceivable ones: one advertised, corpus-calibrated budget over
/// authored structure, and one representational coordinate domain of the
/// published machine. A refusal states a fact about that quantity and nothing
/// else — never a language, productivity, emptiness or correctness claim — which
/// is why it is a distinct refusal kind from
/// [`ParserBuildError::Unsupported`] (a capability the current lowering does not
/// implement) and from [`ParserBuildError::Internal`] (a violated invariant).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParserResourceDimension {
	/// Structural FOLLOW cause membership of one authored rule outgrew the
	/// shared position-relation cause budget, so `limit` is that budget and
	/// `observed` the gate's saturated membership count. This is the dimension
	/// reachable on authored input: a run of optional positions behind one
	/// mandatory position charges `n(n+1)/2` boundary memberships, so an author
	/// can write a rule past a calibrated budget without doing anything wrong.
	RelationCauseMembership,
	/// A rule-local machine node coordinate does not fit the `u32` node-id
	/// domain of the published grammar, so `limit` is `u32::MAX` and `observed`
	/// the saturated node index. This is a representational ceiling rather than
	/// an advertised budget, and no authored textual grammar reaches it — a rule
	/// would need more than four billion authored positions, while the relation
	/// budget above refuses wide rules orders of magnitude earlier — so this
	/// dimension stays defensive, projected from the coordinate conversion that
	/// actually checks it.
	MachineNodeId,
}

/// Structured failure while generating a reusable [`ParserPlan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParserBuildError {
	/// Grammar-definition text failed lexical, syntactic, or semantic resolution.
	Source(SourceError),
	/// The authored grammar is valid, but the current source-faithful lowering
	/// does not support this source-language case.
	Unsupported(UnsupportedGrammar),
	/// A caller-supplied grammar graph — built through the programmatic
	/// constructors on [`BasicGrammar`], or decoded from a canonical grammar
	/// artifact — is invalid input to canonical ELR(1) construction: no explicit
	/// axiom, an unresolved nonterminal call, or a topology that is not a
	/// normalized deterministic machine net.
	///
	/// This refusal kind is reachable only through graph-shaped input
	/// ([`ParserPlan::from_grammar`] and the byte routes that call it). The
	/// authored-source route cannot produce it: source lowering is *required*
	/// to emit a normalized net, so a lowering that failed validation there is
	/// a violated invariant ([`ParserBuildError::Internal`]), not a caller
	/// refusal.
	///
	/// The payload is the canonical validation refusal itself, so the caller
	/// sees the exact failing coordinate (node key, symbol) instead of a
	/// debug-rendered string. It is deliberately distinct from
	/// [`ParserBuildError::Conflict`]: that reports a *valid* normalized
	/// grammar the ELR(1) class cannot execute deterministically, while this
	/// reports an input the canonical construction refuses to interpret at all.
	GraphValidation(Elr1ValidationError),
	/// Parser generation found a conflict and therefore could not produce a
	/// deterministic executable parser.
	///
	/// This deliberately does not classify the conflict as source ambiguity,
	/// parser-class limitation, or another cause until source-facing conflict
	/// evidence justifies that distinction.
	Conflict { diagnostics: Vec<ParserConflict> },
	/// A resource budget or representational limit was exceeded while lowering
	/// an otherwise valid grammar: expected engineering behavior at a documented
	/// gate, never a malfunction, and never a claim about the authored language.
	///
	/// The payload is the complete refusal, so a consumer classifies and reports
	/// it from fields rather than from rendered text:
	///
	/// * `rule` — the authored rule name whose construction was refused; the
	///   refusal is per rule, so this is what tells the author what to narrow.
	/// * `dimension` — which bounded resource refused; see
	///   [`ParserResourceDimension`].
	/// * `limit` — the budget or representational ceiling that was exceeded.
	/// * `observed` — a *lower bound* on the quantity the construction needed,
	///   saturated at `limit + 1`: the exact count while the budget holds, and
	///   `min(exact, limit + 1)` beyond it, because a gate decides the moment the
	///   budget is crossed and never computes the true figure past that point.
	///   Read it as "at least this much", never as the size of the relation.
	/// * `span` — the authored rule-name span of the refused rule, the same
	///   anchor the [`ParserBuildError::Unsupported`] refusals carry. Both
	///   dimensions producible today know it, so both report `Some`; `None`
	///   exists for a future dimension whose refusal site has no authored
	///   coordinate, and is never filled with a fabricated substitute.
	ResourceLimit {
		rule: String,
		dimension: ParserResourceDimension,
		limit: usize,
		observed: usize,
		span: Option<GrammarSourceSpan>,
	},
	/// An invariant expected from validated source lowering or parser generation
	/// was violated. The message is diagnostic, not semantic identity.
	Internal(String),
	/// A canonical grammar artifact could not be decoded or regenerated.
	Artifact(ParserArtifactError),
}

fn lookahead_name(atom: &LookaheadAtom) -> String {
	match atom {
		LookaheadAtom::Terminal(terminal) => terminal.name().to_string(),
		LookaheadAtom::EndOfInput => "<eof>".to_string(),
	}
}

/// Projects one backend conflict against the pilot's rule-symbol table so
/// participants become authored rule names. A participant whose rule id is
/// absent from the table (defensive: construction always registers rule ids)
/// degrades to the rule's numeric coordinate rather than dropping the
/// participant, so participant cardinality survives projection exactly.
fn project_conflict(
	conflict: &Elr1Conflict,
	rule_symbols: &std::collections::BTreeMap<
		crate::graph::grammar::RuleId,
		crate::graph::symbol::SimpleSymbol,
	>,
) -> ParserConflict {
	let kind = match conflict.kind {
		Elr1ConflictKind::ShiftReduce => ParserConflictKind::ShiftReduce,
		Elr1ConflictKind::ReduceReduce => ParserConflictKind::ReduceReduce,
		Elr1ConflictKind::Convergence => ParserConflictKind::Convergence,
	};
	ParserConflict {
		kind,
		state: conflict.state,
		lookahead: lookahead_name(&conflict.lookahead),
		overlap: conflict.overlap.iter().map(lookahead_name).collect(),
		symbol: conflict.symbol.as_ref().map(|symbol| symbol.name().to_string()),
		participants: conflict
			.participants
			.iter()
			.map(|participant| {
				rule_symbols
					.get(&participant.rule)
					.map(|symbol| symbol.name().to_string())
					.unwrap_or_else(|| format!("<rule {}>", participant.rule.0))
			})
			.collect(),
	}
}

fn project_conflicts(
	conflicts: &[Elr1Conflict],
	rule_symbols: &std::collections::BTreeMap<
		crate::graph::grammar::RuleId,
		crate::graph::symbol::SimpleSymbol,
	>,
) -> Vec<ParserConflict> {
	conflicts.iter().map(|conflict| project_conflict(conflict, rule_symbols)).collect()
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
/// exposed. Target spans, expected-terminal spellings and the complete typed
/// expectation set are retained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseFailure {
	pub kind: ParseFailureKind,
	pub span: Option<TargetSpan>,
	/// Name-only view of the expected terminal spellings, in vocabulary order.
	/// Genuine end-of-input has no spelling and never appears here; read
	/// [`ParseFailure::expected_atoms`] for the complete expectation.
	pub expected: Vec<String>,
	/// Complete typed next-atom expectation for action failures, in the compiled
	/// table's terminal-id order (vocabulary order for every build-produced
	/// dispatch and every validated runtime artifact), with the end-of-input
	/// control atom last when its column is actionable. A grammar that authors a
	/// terminal *spelled* `EOF` (or `<eof>`, or
	/// any other EOF-like spelling) reports [`RuntimeLookahead::Terminal`] for it:
	/// the two coordinates never share a representation, so a consumer cannot
	/// mistake a real end-of-input expectation for "shift the token called EOF".
	/// The set is non-empty whenever the failing coordinate admits any atom —
	/// including states where only genuine end-of-input is executable and the
	/// name-only view is empty. Failure sites that record no action expectation
	/// (lexical failures, internal errors, most conflict projections) leave it
	/// empty, mirroring the name-only view.
	pub expected_atoms: Vec<RuntimeLookahead>,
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
///   [`crate::lexer::GlobalScanner`] does), those exact spans are preserved;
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

struct RuntimeDerivationObserverAdapter<'a> {
	observer: &'a mut dyn ParseObserver,
	runtime_node_keys: &'a [GrammarNodeKey],
}

impl crate::recognizer::RuntimeObserver for RuntimeDerivationObserverAdapter<'_> {
	fn on_event(&mut self, event: crate::recognizer::RuntimeEvent) {
		match event {
			crate::recognizer::RuntimeEvent::TerminalRead { terminal, span } => {
				let terminal = SimpleSymbol::terminal(terminal);
				self.observer.on_event(ParseEvent::TerminalRead {
					terminal: &terminal,
					span: span.map(|span| TargetSpan::new(span.start, span.end)),
				});
			}
			crate::recognizer::RuntimeEvent::ProductionReduced { final_node, arity } => {
				let node = *self
					.runtime_node_keys
					.get(final_node as usize)
					.expect("validated runtime reduction node has a projection inverse");
				self.observer.on_event(ParseEvent::ProductionReduced { node, arity });
			}
			crate::recognizer::RuntimeEvent::Accepted => self.observer.on_event(ParseEvent::Accepted),
			// The runtime's terminal failure event has only a kind. The adapter sends
			// the complete error immediately after execution returns, below.
			crate::recognizer::RuntimeEvent::Failed { .. } => {}
		}
	}
}

fn map_runtime_error_for_fold(
	error: &crate::recognizer::ParseError,
) -> crate::pilot::types::ParseError {
	let kind = match &error.kind {
		crate::recognizer::ParseErrorKind::UnexpectedToken => {
			crate::pilot::types::ParseErrorKind::UnexpectedToken
		}
		crate::recognizer::ParseErrorKind::EarlyEof => crate::pilot::types::ParseErrorKind::EarlyEof,
		crate::recognizer::ParseErrorKind::ShiftReduceConflict => {
			crate::pilot::types::ParseErrorKind::ShiftReduceConflict
		}
		crate::recognizer::ParseErrorKind::ReduceReduceConflict => {
			crate::pilot::types::ParseErrorKind::ReduceReduceConflict
		}
		crate::recognizer::ParseErrorKind::AmbiguousReduction => {
			crate::pilot::types::ParseErrorKind::AmbiguousReduction
		}
		crate::recognizer::ParseErrorKind::UnsupportedMapping => {
			crate::pilot::types::ParseErrorKind::UnsupportedMapping
		}
		crate::recognizer::ParseErrorKind::NullableReductionCycle => {
			crate::pilot::types::ParseErrorKind::NullableReductionCycle
		}
		crate::recognizer::ParseErrorKind::LexicalFailure => {
			crate::pilot::types::ParseErrorKind::LexicalFailure
		}
		crate::recognizer::ParseErrorKind::Internal(message) => {
			crate::pilot::types::ParseErrorKind::Internal(message.clone())
		}
	};
	crate::pilot::types::ParseError {
		kind,
		span: error.span.map(|span| TargetSpan::new(span.start, span.end)),
		state_id: error.state_id,
		expected: error.expected.clone(),
		expected_atoms: error
			.expected_atoms
			.iter()
			.map(|atom| match atom {
				RuntimeLookahead::Terminal(name) => {
					LookaheadAtom::Terminal(TerminalSymbol::terminal(name.clone()))
				}
				RuntimeLookahead::EndOfInput => LookaheadAtom::EndOfInput,
			})
			.collect(),
	}
}

#[cfg(any(test, feature = "backend-bench"))]
fn map_runtime_parse_error(error: RuntimeParseError) -> ParseFailure {
	let kind = map_failure_kind(&error.kind);
	ParseFailure {
		kind,
		span: error.span,
		expected: error.expected,
		expected_atoms: error
			.expected_atoms
			.into_iter()
			.map(|atom| match atom {
				LookaheadAtom::Terminal(terminal) => {
					RuntimeLookahead::Terminal(terminal.name().to_string())
				}
				LookaheadAtom::EndOfInput => RuntimeLookahead::EndOfInput,
			})
			.collect(),
	}
}

fn map_standalone_runtime_error(error: crate::recognizer::ParseError) -> ParseFailure {
	let kind = match error.kind {
		crate::recognizer::ParseErrorKind::UnexpectedToken => ParseFailureKind::UnexpectedToken,
		crate::recognizer::ParseErrorKind::EarlyEof => ParseFailureKind::EarlyEof,
		crate::recognizer::ParseErrorKind::LexicalFailure => ParseFailureKind::LexicalFailure,
		crate::recognizer::ParseErrorKind::ShiftReduceConflict
		| crate::recognizer::ParseErrorKind::ReduceReduceConflict
		| crate::recognizer::ParseErrorKind::AmbiguousReduction => ParseFailureKind::Conflict,
		crate::recognizer::ParseErrorKind::Internal(text) => ParseFailureKind::Internal(text),
		other => ParseFailureKind::Internal(format!("runtime failure: {other:?}")),
	};
	ParseFailure {
		kind,
		span: error.span.map(|span| TargetSpan::new(span.start, span.end)),
		expected: error.expected,
		expected_atoms: error.expected_atoms,
	}
}

struct RuntimeTokenSourceAdapter<'a> {
	source: &'a mut dyn TokenSource,
	current: Option<TerminalSymbol>,
}
impl<'a> RuntimeTokenSourceAdapter<'a> {
	fn new(source: &'a mut dyn TokenSource) -> Self { Self { source, current: None } }
}
impl crate::recognizer::RuntimeTokenSource for RuntimeTokenSourceAdapter<'_> {
	fn peek(&mut self) -> Option<&str> {
		self.current = self.source.peek();
		self.current.as_ref().map(TerminalSymbol::name)
	}
	fn bump(&mut self) {
		self.source.bump();
		self.current = None;
	}
	fn token_span(&self) -> Option<crate::recognizer::TargetSpan> {
		self
			.source
			.token_span()
			.map(|span| crate::recognizer::TargetSpan { start: span.start, end: span.end })
	}
	fn eof_location(&self) -> Option<crate::recognizer::TargetSpan> {
		self
			.source
			.eof_location()
			.map(|span| crate::recognizer::TargetSpan { start: span.start, end: span.end })
	}
	fn no_token_cause(&self) -> crate::recognizer::NoTokenCause {
		match self.source.no_token_cause() {
			crate::pilot::types::NoTokenCause::EndOfInput => crate::recognizer::NoTokenCause::EndOfInput,
			crate::pilot::types::NoTokenCause::LexicalFailure { span } => {
				crate::recognizer::NoTokenCause::LexicalFailure(
					span.map(|span| crate::recognizer::TargetSpan { start: span.start, end: span.end }),
				)
			}
		}
	}
}

struct RuntimeSourceObserverAdapter<'a> {
	observer: &'a mut dyn SourceParseObserver,
	runtime_node_keys: &'a [GrammarNodeKey],
	grammar: &'a BasicGrammar,
}
impl crate::recognizer::RuntimeObserver for RuntimeSourceObserverAdapter<'_> {
	fn on_event(&mut self, event: crate::recognizer::RuntimeEvent) {
		match event {
			crate::recognizer::RuntimeEvent::TerminalRead { terminal, span } => {
				self.observer.on_event(SourceParseEvent::TerminalRead {
					terminal: &terminal,
					span: span.map(|span| TargetSpan::new(span.start, span.end)),
				})
			}
			crate::recognizer::RuntimeEvent::ProductionReduced { final_node, arity } => {
				let key = *self
					.runtime_node_keys
					.get(final_node as usize)
					.expect("validated runtime reduction node has a projection inverse");
				let component = self
					.grammar
					.symbol_of_rule(key.rule)
					.expect("projected grammar rule has an authored component name");
				self
					.observer
					.on_event(SourceParseEvent::ComponentReduced { component: component.name(), arity });
			}
			crate::recognizer::RuntimeEvent::Accepted => {
				self.observer.on_event(SourceParseEvent::Accepted)
			}
			crate::recognizer::RuntimeEvent::Failed { kind } => {
				let kind = match kind {
					crate::recognizer::ParseErrorKind::UnexpectedToken => ParseFailureKind::UnexpectedToken,
					crate::recognizer::ParseErrorKind::EarlyEof => ParseFailureKind::EarlyEof,
					crate::recognizer::ParseErrorKind::LexicalFailure => ParseFailureKind::LexicalFailure,
					crate::recognizer::ParseErrorKind::ShiftReduceConflict
					| crate::recognizer::ParseErrorKind::ReduceReduceConflict
					| crate::recognizer::ParseErrorKind::AmbiguousReduction => ParseFailureKind::Conflict,
					crate::recognizer::ParseErrorKind::Internal(text) => ParseFailureKind::Internal(text),
					other => ParseFailureKind::Internal(format!("runtime failure: {other:?}")),
				};
				self.observer.on_event(SourceParseEvent::Failed { kind });
			}
		}
	}
}

#[cfg(any(test, feature = "backend-bench"))]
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

/// Which optional authored evidence a construction composes into a [`ParserPlan`].
///
/// The options describe what a construction may *retain* beyond recognition, not how
/// a particular frontend is written, so the type lives at the parser boundary and one
/// definition serves both authored-source routes: the standalone
/// [`ParserPlan::build_with`] and the combined-source
/// [`compile_with`](crate::syntax::environment::compile_with), which re-exports this
/// definition as `syntax::environment::BuildOptions` next to the products it selects
/// for that frontend. Two option vocabularies would have to be kept in step for no
/// consumer benefit; one means the same four combinations mean the same thing on
/// either route, and a consumer that switches frontend keeps its options value.
///
/// The default is recognition-only — no role descriptors, no diagnostic records —
/// which is the [`ParserPlan::build`] contract.
///
/// Each field gates a distinct allocation, and neither one changes recognition or the
/// deployed artifact bytes:
///
/// * `authored_roles` drives one `syntax::grammar::prepare_roles` call over the same
///   validated snapshot and lowering the plan is built from, and embeds the result
///   inside the plan: [`ParserPlan::authored_roles`] then answers `Some` and
///   [`StructuralPlan::new`](crate::structural::StructuralPlan::new) picks the
///   authored field schema up from the plan with no paired type.
/// * `diagnostics` drives the per-edge lowering-companion consultation during
///   deployment and retains the `Vec<ProjectionEntry>` record vector:
///   [`ParserPlan::diagnostic_entries`] is then non-empty and
///   [`ParserPlan::runtime_artifact_bytes_with_diagnostics`] writes the sidecar
///   beside the same plan bytes.
///
/// ```
/// use pyglot::parser::{BuildOptions, ParserPlan};
///
/// let source = "axiom Pair; Pair = @left ITEM @right ITEM; ITEM = \"x\";";
/// let evidence = BuildOptions { authored_roles: true, diagnostics: true };
/// let plan = ParserPlan::build_with(source, evidence).expect("compiles with evidence");
/// assert!(plan.authored_roles().is_some());
/// assert!(!plan.diagnostic_entries().is_empty());
/// ```
#[derive(Clone, Copy, Default)]
pub struct BuildOptions {
	/// Prepare the authored role projection and embed it inside the `ParserPlan`.
	/// When set, [`ParserPlan::authored_roles`] returns `Some`, and
	/// [`StructuralPlan::new`](crate::structural::StructuralPlan::new) carries
	/// authored field metadata without a separate paired type.
	pub authored_roles: bool,
	/// Build the per-edge diagnostic sidecar during parser-plan deployment.
	/// When set, [`ParserPlan::diagnostic_entries`] returns non-empty records
	/// attributed to the authored grammar source.
	pub diagnostics: bool,
}

/// Reusable generated parser for one authored grammar.
///
/// Construction owns the pairing between the lowered grammar and the immutable
/// compiled ELR artifact. Per-input tokenization, parser candidates, stacks,
/// restoration state, and observer state are not retained here.
pub struct ParserPlan {
	artifact: CompiledElr1Artifact,
	/// Authored role projection prepared from the same source snapshot as this
	/// parser, present only when explicitly requested at construction. Carried
	/// inside the plan so `StructuralPlan::new(&parser)` picks it up without a
	/// second paired owner; absent for ordinary recognition-only builds.
	authored_roles: Option<Arc<RoleProjectionPlan>>,
}

impl ParserPlan {
	/// Generates a reusable parser from authored grammar source, composing the
	/// optional evidence selected by `options`.
	///
	/// This is the options-bearing construction entry for the standalone grammar
	/// frontend: one call resolves, lowers, prepares the optional role projection
	/// when asked for, and generates once through the same `from_lowered` semantic
	/// preparation owner (crate-internal) that
	/// [`compile_with`](crate::syntax::environment::compile_with) uses, so the
	/// consumer chooses *what the plan retains* rather than choosing a constructor
	/// by name. [`Self::build`], [`Self::build_with_diagnostics`] and
	/// [`Self::build_with_roles`] are the named shortcuts for the three single- and
	/// default-combination shapes and delegate here; they are aliases with
	/// documented names, not parallel implementations, and the executed evidence is
	/// that all four option combinations agree with them byte for byte.
	///
	/// The four combinations differ only in retained evidence and its preparation
	/// cost. Recognition, [`Self::runtime_artifact_bytes`] output and the source-event
	/// stream are identical across them, and each optional projection is present only
	/// where it was selected: roles absent and entries empty for the default, so the
	/// ordinary path never pays for a projection nobody asked for. Neither option
	/// touches the accepted language or the deployed plan bytes — diagnostic records
	/// ride only in the sidecar that
	/// [`Self::runtime_artifact_bytes_with_diagnostics`] writes.
	///
	/// Spans keep the caller's own coordinates: the source is consumed exactly as
	/// given, with no section header prepended and no rewriting, so role declaration
	/// and target spans, and the authored spans the diagnostic records carry, address
	/// `syntax::grammar` itself. That is what keeps this route distinct from the
	/// combined-source frontend, which addresses its parser section to combined-source
	/// coordinates.
	///
	/// # Errors
	///
	/// Exactly as [`Self::build`]: the frontend refusals of the source, then typed
	/// conflict or internal artifact failures. Options select retained evidence only,
	/// so no option combination turns a refusal into an acceptance or the reverse.
	///
	/// ```
	/// use pyglot::parser::{BuildOptions, ParserPlan};
	///
	/// let source = "axiom Pair; Pair = @left ITEM @right ITEM; ITEM = \"x\";";
	/// let plain = ParserPlan::build_with(source, BuildOptions::default()).expect("compiles");
	/// let evidence = ParserPlan::build_with(
	///     source,
	///     BuildOptions { authored_roles: true, diagnostics: true },
	/// )
	/// .expect("same source, more retained evidence");
	/// // Retained evidence differs; the deployed plan bytes do not.
	/// assert!(plain.authored_roles().is_none() && plain.diagnostic_entries().is_empty());
	/// assert!(evidence.authored_roles().is_some() && !evidence.diagnostic_entries().is_empty());
	/// assert_eq!(plain.runtime_artifact_bytes(), evidence.runtime_artifact_bytes());
	/// ```
	pub fn build_with(grammar_source: &str, options: BuildOptions) -> Result<Self, ParserBuildError> {
		let validated = parse_and_resolve(grammar_source).map_err(ParserBuildError::Source)?;
		let lowered = lower(&validated).map_err(map_lowering_failure)?;
		// Role preparation has to read both snapshots before `from_lowered` consumes
		// them, which is why the options are resolved here rather than inside the
		// artifact construction. One resolution and one lowering serve every option
		// combination: the optional projections are composed from the snapshots this
		// plan is generated from, never from a second pass over the source.
		let authored_roles = options.authored_roles.then(|| prepare_roles(&validated, &lowered));
		Self::from_lowered(lowered, options.diagnostics, grammar_source, authored_roles)
	}

	/// Generates reusable recognition-only parser state from authored grammar source.
	///
	/// Named shortcut for [`Self::build_with`] with [`BuildOptions::default`]. The
	/// ordinary construction deploys no optional projections: the lowering is
	/// consumed by pilot building and dropped, and the compiled artifact carries zero
	/// diagnostic records. Constructions that want an artifact able to deploy authored
	/// diagnostic evidence ask for it explicitly ([`Self::build_with_diagnostics`]).
	/// The executed guarantee — ordinary encodings are byte-identical with and without
	/// any diagnostics code path compiled in, and load with an absent capability —
	/// lives in the tests, not in prose.
	pub fn build(grammar_source: &str) -> Result<Self, ParserBuildError> {
		Self::build_with(grammar_source, BuildOptions::default())
	}

	/// Generates a parser whose runtime artifact *can* deploy authored diagnostic
	/// evidence: the lowering companion is handed to artifact construction, where the
	/// runtime projection joins authored transition relations to edge ordinals at the
	/// moment the emission loop assigns them (see
	/// `CompiledElr1Artifact::project_runtime_plan`).
	///
	/// Named shortcut for [`Self::build_with`] with [`BuildOptions::diagnostics`] set.
	/// Recognition behavior and `runtime_artifact_bytes` output are identical to
	/// [`Self::build`]'s — records ride only in the opt-in sidecar section written by
	/// [`Self::runtime_artifact_bytes_with_diagnostics`]. What this construction pays
	/// extra for is one transition-table consultation per terminal edge at build time
	/// plus a retained per-edge record vector. In the standalone grammar path that
	/// cost is charged only to consumers who opt in via this constructor, not to the
	/// ordinary recognition-only path. The combined-source [`compile`] pipeline can
	/// retain the sidecar for every build when the consumer needs it, because that
	/// deployment already keeps the full lowering for linkage — the extra cost is the
	/// 16 B/entry record vector alone.
	///
	/// [`compile`]: crate::syntax::environment::compile_with
	pub fn build_with_diagnostics(grammar_source: &str) -> Result<Self, ParserBuildError> {
		Self::build_with(grammar_source, BuildOptions { diagnostics: true, ..BuildOptions::default() })
	}

	/// Generates a parser that carries the authored role projection prepared
	/// from one authored snapshot, in addition to its executable plan.
	///
	/// This is the standalone grammar-source route to authored roles, and the named
	/// shortcut for [`Self::build_with`] with [`BuildOptions::authored_roles`] set.
	/// The role descriptors and the replay program come from the *same* validated
	/// snapshot and lowering that the plan is built from, so role identity stays bound
	/// to the parser it was prepared with; the ordinary [`Self::build`] path retains no
	/// role descriptors and prepares no replay tables. A plan built here always embeds
	/// the projection — [`Self::authored_roles`] returns `Some` — and
	/// [`StructuralPlan::new`](crate::structural::StructuralPlan::new) and
	/// [`RoleAwareSemanticFold::new`](crate::pilot::value::RoleAwareSemanticFold::new)
	/// read it back from the plan, so no paired type travels with the plan.
	///
	/// This route is not replaced by the combined-source route
	/// ([`compile_with`](crate::syntax::environment::compile_with) /
	/// [`TextLanguage::build`](crate::syntax::environment::TextLanguage::build))
	/// with `authored_roles` enabled, because that front end requires section
	/// headers and therefore re-addresses every authored span to the rewritten
	/// combined-source coordinates. Authoring that must keep its own offsets, or
	/// that has no lexer section at all, belongs here.
	///
	/// The wrapper this constructor used to return is retired: the plan owns the
	/// optional projection, so the paired type only re-exported `parser()` and
	/// `expect`-unwrapped `authored_roles()` — a panic path for a state its own
	/// constructors exclude, and a type-level mask over the distinction that
	/// consumers must handle anyway (a recognition-only, graph-route or
	/// grammar-reimported plan has *no* authored role evidence, which is not the
	/// same fact as an empty role set).
	pub fn build_with_roles(grammar_source: &str) -> Result<Self, ParserBuildError> {
		Self::build_with(
			grammar_source,
			BuildOptions { authored_roles: true, ..BuildOptions::default() },
		)
	}

	/// Crate-visible so the combined source environment can build a parser
	/// plan from an already lowered, already validated grammar snapshot.
	pub(crate) fn from_lowered(
		lowered: crate::syntax::grammar::LoweredGrammar,
		with_diagnostics: bool,
		grammar_source: &str,
		authored_roles: Option<RoleProjectionPlan>,
	) -> Result<Self, ParserBuildError> {
		let pilot = match build_source_elr_1(&lowered) {
			Ok(Elr1Build::Ready(pilot)) => pilot,
			Ok(Elr1Build::Conflict(result)) => {
				return Err(ParserBuildError::Conflict {
					diagnostics: project_conflicts(&result.conflicts, &result.pilot.rule_symbols),
				});
			}
			Err(_) => {
				return Err(ParserBuildError::Internal(
					"generated parser failed normalization validation".to_string(),
				));
			}
		};
		// The lowering companion is consumed only by the diagnostics construction;
		// the ordinary path hands the artifact the bare topology, so nothing ever
		// consults or allocates transition evidence there.
		let artifact = if with_diagnostics {
			CompiledElr1Artifact::new_with_diagnostics(pilot, lowered, grammar_source)
		} else {
			CompiledElr1Artifact::new(lowered.grammar, pilot)
		}
		.map_err(ParserBuildError::Internal)?;
		Ok(Self { artifact, authored_roles: authored_roles.map(Arc::new) })
	}

	/// Internal source for constructing snapshot-bound structural schemas.
	pub(crate) fn grammar_model(&self) -> &BasicGrammar { self.artifact.grammar() }

	/// Exports the canonical grammar owned by this parser plan. The returned
	/// bytes are versioned and portable as a grammar artifact; they do not claim
	/// to serialize the private, build-sensitive executable pilot.
	pub fn canonical_grammar_bytes(&self) -> Vec<u8> { self.artifact.grammar().to_bytes() }

	/// Encodes the already-compiled executor inputs for consumption by the
	/// `runtime` module. Unlike `artifact_bytes`, this preserves backend-specific
	/// static execution data and its loader does not invoke the generator.
	pub fn runtime_artifact_bytes(&self) -> Result<Vec<u8>, ParserBuildError> {
		self
			.artifact
			.runtime_plan()
			.to_bytes()
			.map_err(|error| ParserBuildError::Internal(error.to_string()))
	}

	/// Authored role projection carried inside this plan, present only when the
	/// plan was built with authored roles (via [`Self::build_with_roles`],
	/// [`Self::build_with`] with [`BuildOptions::authored_roles`] set, or
	/// [`crate::syntax::environment::compile_with`] with the same option set).
	/// `StructuralPlan::new(&parser)` uses this Arc when present so
	/// consumers need no separate paired type.
	///
	/// [`BuildOptions::authored_roles`]: BuildOptions::authored_roles
	pub fn authored_roles(&self) -> Option<&Arc<RoleProjectionPlan>> { self.authored_roles.as_ref() }

	/// Authored diagnostic records derived at deployment; empty when this plan was
	/// built without a lowering companion (the ordinary [`Self::build`] path, or
	/// reloaded from an imported canonical grammar). A plan built with
	/// [`Self::build_with_diagnostics`] — or with [`BuildOptions::diagnostics`] set on
	/// [`Self::build_with`] or on
	/// [`crate::syntax::environment::compile_with`] — carries the per-edge records the
	/// diagnostic sidecar serializes.
	///
	/// [`BuildOptions::diagnostics`]: BuildOptions::diagnostics
	pub fn diagnostic_entries(&self) -> &[crate::recognizer::ProjectionEntry] {
		self.artifact.diagnostic_entries()
	}

	/// Encodes the executor inputs with the diagnostic projection sidecar attached,
	/// producing the envelope a `runtime` diagnostic consumer loads.
	///
	/// Recognition is unaffected: the runtime recognizes from the plan section alone,
	/// and the sidecar is consulted only to attribute an already-captured failing
	/// configuration. The sidecar is bound to this exact plan's serialized payload by
	/// digest, so a consumer verifies identity before presenting any authored
	/// evidence. A plan that carries no authored evidence — built by the ordinary
	/// [`Self::build`] or rebuilt from an imported canonical grammar, which has no
	/// lowering companion — encodes exactly the recognition-only envelope: the honest
	/// absent capability, not an empty sidecar claiming coverage it cannot ground.
	pub fn runtime_artifact_bytes_with_diagnostics(&self) -> Result<Vec<u8>, ParserBuildError> {
		let plan = self.artifact.runtime_plan();
		let entries = self.artifact.diagnostic_entries();
		if entries.is_empty() {
			return self.runtime_artifact_bytes();
		}
		let plan_digest = crate::recognizer::plan_digest(plan)
			.map_err(|error| ParserBuildError::Internal(error.to_string()))?;
		let projection = crate::recognizer::DiagnosticProjection {
			format_version: crate::recognizer::PROJECTION_FORMAT_VERSION,
			plan_digest,
			// Authored-source snapshot identity, kept from the companion that derived
			// the entries. Entries exist exactly when a companion drove construction,
			// and the companion always stamps its source — the expect encodes that
			// pairing invariant rather than papering over a fourth state.
			source_digest: self
				.artifact
				.diagnostic_source_digest()
				.expect("authored entries imply a stamped source identity"),
			coordinates: crate::recognizer::CoordinateFrame::of_plan(plan),
			entries: entries.to_vec(),
		};
		crate::recognizer::encode_artifact(plan, Some(&projection))
			.map_err(|error| ParserBuildError::Internal(error.to_string()))
	}

	/// Builds a reusable parser plan directly from a programmatically
	/// constructed grammar graph.
	///
	/// This is the graph-shaped entry to the single canonical ELR(1) semantic
	/// authority: the given topology goes through the same validation, the same
	/// canonical pilot construction ([`build_elr_1`]) and the same compiled
	/// artifact as every other plan-producing route.
	/// [`Self::from_canonical_grammar_bytes`] and [`Self::from_artifact_bytes`]
	/// decode their input and then call this method — the byte routes are
	/// encodings of this one construction, not second builders.
	///
	/// The equivalence class this guarantees is *one graph*, reached by any of
	/// these routes: a graph and its own canonical bytes always yield plans with
	/// identical recognition and identical [`Self::runtime_artifact_bytes`] output.
	/// The order in which a caller added a node's edges lies inside that class: a
	/// node keeps its outgoing edges sorted by `(symbol, target)` ([`BasicGrammar::add_edge`]),
	/// and that one canonical order is what the grammar codec writes, what the
	/// content fingerprint hashes and what the deployed runtime edge array is
	/// emitted in. Adding the same edges in another order therefore changes no
	/// byte on any route, including the executable artifact.
	///
	/// Byte identity is a route property, not a language oracle: two differently
	/// constructed graphs that merely recognize the same language carry different
	/// components, node coordinates and state topology, and may legitimately
	/// deploy different artifact bytes.
	///
	/// A [`BasicGrammar`] value attests to storage, not to validity: the type
	/// does not imply a normalized machine net. Full canonical validation is
	/// therefore performed here and never skipped — explicit axiom, the
	/// normalized deterministic component-net preconditions, and ELR(1)
	/// determinism. Programmatic callers get the same typed refusals as any
	/// other route, with the graph-shaped refusals (`GraphValidation`) carrying
	/// the exact failing coordinate.
	///
	/// A raw programmatic graph carries no authored occurrence roles and no
	/// target-input spans, and none are fabricated for it: the plan's
	/// [`Self::authored_roles`] is `None` and its diagnostic sidecar stays an
	/// absent capability, exactly as for a plan rebuilt from an imported
	/// canonical grammar. Authored evidence exists only when an authored
	/// source frontend supplied it ([`Self::build_with_roles`],
	/// [`crate::syntax::environment::compile_with`]).
	///
	/// # Errors
	///
	/// * [`ParserBuildError::GraphValidation`] — the graph is invalid input to
	///   canonical construction: [`Elr1ValidationError::MissingAxiom`] when no
	///   axiom was selected, or a normalization violation such as an
	///   [`Elr1ValidationError::UnresolvedCall`] or a nondeterministic node.
	/// * [`ParserBuildError::Conflict`] — the graph is valid and normalized but
	///   not ELR(1): the diagnostics carry the shift/reduce, reduce/reduce or
	///   convergence conflicts with rule-name participants.
	/// * [`ParserBuildError::Internal`] — only artifact construction itself
	///   failed on input validation had already accepted (a violated
	///   invariant, not a caller error).
	pub fn from_grammar(grammar: BasicGrammar) -> Result<Self, ParserBuildError> {
		let pilot = match build_elr_1(&grammar) {
			Ok(Elr1Build::Ready(pilot)) => pilot,
			Ok(Elr1Build::Conflict(result)) => {
				return Err(ParserBuildError::Conflict {
					diagnostics: project_conflicts(&result.conflicts, &result.pilot.rule_symbols),
				});
			}
			Err(error) => return Err(ParserBuildError::GraphValidation(error)),
		};
		let artifact = CompiledElr1Artifact::new(grammar, pilot).map_err(ParserBuildError::Internal)?;
		// A programmatic graph carries no lowering companion, so there is no
		// authored evidence to project; roles and diagnostics stay absent
		// capabilities rather than inventing spans that no authored source
		// contained. The same holds for the byte routes that decode into here.
		Ok(Self { artifact, authored_roles: None })
	}

	/// Rebuilds a parser plan from an imported canonical grammar artifact.
	/// Backend-specific pilot state is regenerated and validated locally.
	/// Graph validity refusals and conflicts are reported with the same typed
	/// errors as [`Self::from_grammar`], which this route decodes into; only
	/// the byte-level decoding failure is an
	/// [`ParserBuildError::Artifact`] refusal.
	pub fn from_canonical_grammar_bytes(bytes: &[u8]) -> Result<Self, ParserBuildError> {
		let grammar = BasicGrammar::from_bytes(bytes)
			.map_err(|error| ParserBuildError::Artifact(ParserArtifactError::Grammar(error)))?;
		Self::from_grammar(grammar)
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
		let plan = Self::from_grammar(grammar)?;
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

	/// Canonical grammar owned by this parser's compiled artifact.
	pub(crate) fn canonical_grammar(&self) -> &BasicGrammar { self.artifact.grammar() }

	/// Parses one token source with fresh per-call runtime state.
	///
	/// The steady-state boundary is deliberately the immutable artifact. Its
	/// compiled projection is wrapped in `ValidatedPlan` when the parser is built,
	/// so grammar, dispatch, and candidate-flow invariants are checked once rather
	/// than per parse. Runtime allocations are execution-owned (the ELR vector
	/// stack and per-state candidate vectors); the artifact's dense action tables
	/// and packed flow/closure rows are borrowed throughout. The
	/// adapter retains the owned [`TerminalSymbol`] returned by `peek` only while
	/// the runtime borrows its name and maps it to a plan-local dense terminal id;
	/// target spans and payloads stay outside parser-control identity.
	///
	/// Scanner generation is intentionally separate: callers may feed a fresh
	/// [`crate::lexer::GlobalScanner`] built over a reusable
	/// [`crate::lexer::GlobalScannerPlan`], or another compatible token source.
	pub fn parse(&self, tokens: &mut dyn TokenSource) -> Result<(), ParseFailure> {
		let mut adapter = RuntimeTokenSourceAdapter::new(tokens);
		crate::recognizer::parse_runtime_plan(&self.artifact, &mut adapter, None)
			.map_err(map_standalone_runtime_error)
	}

	/// Diagnostic operation-count probe; never use this path for timing.
	#[cfg(feature = "backend-bench")]
	#[doc(hidden)]
	pub fn parse_profiled(
		&self,
		tokens: &mut dyn TokenSource,
	) -> (Result<(), ParseFailure>, crate::recognizer::RuntimeProfile) {
		let mut adapter = RuntimeTokenSourceAdapter::new(tokens);
		let (result, profile) =
			crate::recognizer::parse_runtime_plan_profiled(&self.artifact, &mut adapter, None);
		(result.map_err(map_standalone_runtime_error), profile)
	}

	/// Benchmark-only direct-ELR entry point for the compiled dense-dispatch
	/// engine (vector guard storage, the retired snapshot-mode experiments'
	/// surviving representation). The method preserves this parser plan's
	/// public error projection and is unavailable without `backend-bench`.
	#[cfg(feature = "backend-bench")]
	#[doc(hidden)]
	#[inline]
	pub fn parse_direct_compiled(&self, tokens: &mut dyn TokenSource) -> Result<(), ParseFailure> {
		crate::pilot::elr1::driver::recognize_elr1_compiled(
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
		let mut token_adapter = RuntimeTokenSourceAdapter::new(tokens);
		let mut observer_adapter = RuntimeSourceObserverAdapter {
			observer,
			runtime_node_keys: self.artifact.runtime_node_keys(),
			grammar: self.artifact.grammar(),
		};
		crate::recognizer::parse_runtime_plan(
			&self.artifact,
			&mut token_adapter,
			Some(&mut observer_adapter),
		)
		.map_err(map_standalone_runtime_error)
	}

	/// Parses while exposing exact engine-agnostic reduction keys to an internal fold.
	///
	/// Runtime node coordinates are translated through the projection-time inverse
	/// vector; no component name or arity is used as a reduction identity.
	pub(crate) fn parse_with_derivation_observer(
		&self,
		tokens: &mut dyn TokenSource,
		observer: &mut dyn ParseObserver,
	) -> Result<(), crate::pilot::types::ParseError> {
		let mut token_adapter = RuntimeTokenSourceAdapter::new(tokens);
		let mut observer_adapter = RuntimeDerivationObserverAdapter {
			observer,
			runtime_node_keys: self.artifact.runtime_node_keys(),
		};
		match crate::recognizer::parse_runtime_plan(
			&self.artifact,
			&mut token_adapter,
			Some(&mut observer_adapter),
		) {
			Ok(()) => Ok(()),
			Err(error) => {
				let fold_error = map_runtime_error_for_fold(&error);
				observer_adapter.observer.on_event(ParseEvent::Failed { error: &fold_error });
				Err(fold_error)
			}
		}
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

/// Crate-visible so the combined source environment can map lowering failures
/// through the same projection as the standalone parser entry points.
pub(crate) fn map_lowering_failure(error: LoweringFailure) -> ParserBuildError {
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
		// The public resource refusal is a field-for-field projection of the
		// lowering-side one: the dimension, the exceeded budget and the saturated
		// count were established at the gate or coordinate conversion that
		// refused, and the authored rule-name span is the one that site holds.
		// Nothing is invented here; `span: None` means the producing refusal site
		// had no authored coordinate to report.
		LoweringFailure::ResourceLimit { rule, dimension, limit, observed, span } => {
			ParserBuildError::ResourceLimit { rule, dimension, limit, observed, span }
		}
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
	/// The oversized-plan guard must refuse with a typed build error on the whole-
	/// grammar route too: `ValidatedPlan::new` runs over every compiled plan inside
	/// `build`, and before its Result conversion this construction PANICKED — which is
	/// exactly what casualty tests in consuming repositories observed. The shape is
	/// the cheapest deterministic grammar whose dense action table crosses the
	/// artifact's per-section item bound (1001 terminals × ~1003 states > 1,000,000
	/// u32 entries); a chain grammar of ~1024 rules crosses it through
	/// `nonterminal_targets` at 1,048,575 entries, which is the shape a synthetic
	/// 1024-rule chain grammar produces for real. The table construction costs about
	/// 1.2 s, so this runs in stress verification (`--ignored`) while the precise
	/// boundary and the refusal-without-panic contract are pinned cheaply by the
	/// recognizer module's `oversized_dense_plan_is_refused_at_construction_not_panicked`.
	#[test]
	#[ignore = "1.2 s ELR table construction; part of stress verification via --ignored"]
	fn build_refuses_an_oversized_plan_as_a_typed_error_not_a_panic() {
		let mut grammar = String::from("axiom A\nterminal X\n");
		for index in 0..1_001 {
			grammar.push_str(&format!("terminal T{index}\n"));
		}
		grammar.push_str("A =");
		for index in 0..1_001 {
			grammar.push_str(&format!(" T{index} N{index} |"));
		}
		grammar.push_str(" X\n");
		for index in 0..1_001 {
			grammar.push_str(&format!("N{index} = X\n"));
		}
		let error =
			ParserPlan::build(&grammar).err().expect("the oversized plan is refused, not panicked");
		let message = format!("{error:?}");
		assert!(
			message.contains("cannot be deployed") && message.contains("item bound"),
			"the refusal names deployability and the bound family, not an internal fault: {message}"
		);
	}

	/// Pins the deployability boundary of the dense dispatch representation as an
	/// executable fact on the largest authored-shaped family we know: right-chain
	/// grammars `N0 = N1; N1 = N2; ... ; Nk = X`. A 1000-rule chain is the largest
	/// chain whose payload the codec accepts; 1001 rules push the dense
	/// `dispatch.nonterminal_targets` table (states x nonterminals, a product the
	/// shape must pay per `RuntimePlan::validate`) past the 1000000-entry per-section
	/// bound, and the refusal must name the bound, the section and the multiplying
	/// dimensions. These two builds together are the calibration a downstream author
	/// hits when a generated fixture crosses the line — if a future change raises the
	/// bound or sparsifies the tables, this test moves deliberately, and the
	/// downstream fixtures (the visualizer's chain probes) are calibrated against it.
	/// Real-grammar reachability against these numbers is recorded in BENCHMARKS.md.
	/// ~11 s of ELR table construction, so it stays out of the normal cycle.
	#[test]
	#[ignore = "two chain-grammar ELR builds (~11 s); boundary stress via cargo test --ignored"]
	fn chain_family_deployability_boundary_follows_the_published_item_bound() {
		fn chain(rule_count: usize) -> String {
			let mut grammar = String::from("axiom N0\nterminal X\n");
			for index in 0..rule_count {
				let next = if index + 1 == rule_count { "X".to_owned() } else { format!("N{}", index + 1) };
				grammar.push_str(&format!("N{index} = {next}\n"));
			}
			grammar
		}
		// The boundary is derived from the published bound rather than written as a
		// literal, so the test still means something if the bound moves: a chain of N
		// rules has N+1 states and N-1 nonterminals, so its `nonterminal_targets`
		// table holds (N+1)(N-1) = N^2-1 entries, and the largest deployable chain is
		// the largest N with N^2-1 within one counted section's item bound. Hardcoding
		// 1000 here would let the bound be loosened or tightened silently while this
		// test kept passing.
		let boundary = (crate::recognizer::MAX_PLAN_SECTION_ITEMS + 1).isqrt();
		let entries_at = |rule_count: usize| (rule_count + 1) * (rule_count - 1);
		ParserPlan::build(&chain(boundary))
			.expect("the largest chain inside the item bound must stay deployable");
		let over = boundary + 1;
		let error = ParserPlan::build(&chain(over))
			.err()
			.expect("the next chain crosses the per-section item bound and must be refused");
		let message = format!("{error:?}");
		let over_entries = entries_at(over).to_string();
		// The dimensions are asserted, not just the section name: the refusal is the
		// only thing a downstream operator sees, and a count without the product that
		// produced it does not say what to shrink.
		let dimensions = format!("{} states multiplied by {} nonterminals", over + 1, over - 1);
		for fact in [
			"item bound",
			"dispatch.nonterminal_targets",
			&crate::recognizer::MAX_PLAN_SECTION_ITEMS.to_string(),
			&over_entries,
			&dimensions,
		] {
			assert!(message.contains(fact), "the refusal names {fact:?}: {message}");
		}
	}

	/// Conflict refusals must be actionable on their face: the projected
	/// diagnostic names the conflict class, the generation state, every
	/// lookahead in the overlap, and the authored rules whose candidates
	/// collide — the facts that turn "24 conflicts" into "these two rules
	/// complete on this lookahead in this state".
	///
	/// The fixture is the minimal reduce/reduce, and that minimality is a
	/// recorded boundary, not an omission: the shift/reduce class has no
	/// minimal source-grammar fixture on this backend. A state holding both a
	/// completion and its own extension is precisely the shared-prefix shape
	/// the bounded source-faithful lowering rejects earlier as
	/// [`UnsupportedGrammar::RequiresDeterminization`] (verified: `S = A | A B`
	/// and `S = C D | C` are refused before table construction, `S = S B | A`
	/// builds conflict-free). Shift/reduce conflicts therefore arise only from
	/// larger lookahead interactions — the full C# grammar's seven are the
	/// corpus evidence that the class is distinguished in the projection, via
	/// `kind` and the shift `symbol`.
	#[test]
	fn conflict_diagnostics_name_state_overlap_and_conflicting_rules() {
		// Minimal reduce/reduce: two distinct rules completing on one lookahead.
		let error = ParserPlan::build("axiom S\nterminal A\nS = X | Y\nX = A\nY = A\n")
			.err()
			.expect("X = A and Y = A collide when both complete in the post-A state");
		let ParserBuildError::Conflict { diagnostics } = error else {
			panic!("expected a conflict refusal: {error:?}");
		};
		let reduce_reduce = diagnostics
			.iter()
			.find(|conflict| conflict.kind == ParserConflictKind::ReduceReduce)
			.expect("the fixture refuses as reduce/reduce");
		assert_eq!(reduce_reduce.symbol, None, "reduce/reduce contends with no shift symbol");
		// The collision sits in the state after `A` was shifted, where both
		// completions face the follow set — here, end of input.
		assert!(reduce_reduce.overlap.iter().any(|atom| atom == "<eof>"));
		assert_eq!(
			reduce_reduce.lookahead, "<eof>",
			"the representative atom is drawn from the overlap"
		);
		assert!(
			reduce_reduce.participants.iter().any(|rule| rule == "X")
				&& reduce_reduce.participants.iter().any(|rule| rule == "Y"),
			"both authored rules of the collision are named: {:?}",
			reduce_reduce.participants
		);
		for conflict in &diagnostics {
			assert!(
				!conflict.participants.is_empty() && !conflict.overlap.is_empty(),
				"no diagnostic may drop participants or overlap: {conflict:?}"
			);
		}
	}

	use super::{
		ParseFailure, ParseFailureKind, ParserBuildError, ParserConflictKind, ParserPlan,
		RuntimeLookahead, RuntimeTokenSourceAdapter, map_runtime_parse_error,
	};
	use crate::graph::symbol::Symbol;
	#[cfg(feature = "backend-bench")]
	use crate::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
	#[cfg(feature = "backend-bench")]
	use crate::pilot::token::TerminalSymbol;
	use crate::pilot::types::{ParseError, ParseErrorKind};
	#[cfg(feature = "backend-bench")]
	use crate::pilot::vec_token_source::VecTokenSource;

	#[test]
	fn runtime_reduction_observation_preserves_exact_same_owner_same_arity_keys() {
		use crate::graph::grammar::GrammarNodeKey;
		use crate::pilot::token::TerminalSymbol;
		use crate::pilot::types::{ParseEvent, ParseObserver};
		use crate::pilot::vec_token_source::VecTokenSource;
		use crate::recognizer::{RuntimeEvent, RuntimeObserver};

		#[derive(Default)]
		struct LegacyReductions(Vec<(GrammarNodeKey, usize)>);
		impl ParseObserver for LegacyReductions {
			fn on_event(&mut self, event: ParseEvent<'_>) {
				if let ParseEvent::ProductionReduced { node, arity } = event {
					self.0.push((node, arity));
				}
			}
		}
		#[derive(Default)]
		struct RuntimeReductions(Vec<(u32, usize)>);
		impl RuntimeObserver for RuntimeReductions {
			fn on_event(&mut self, event: RuntimeEvent) {
				if let RuntimeEvent::ProductionReduced { final_node, arity } = event {
					self.0.push((final_node, arity));
				}
			}
		}

		let parser = ParserPlan::build(
			r#"axiom Start
Start = "a" | "b"
"#,
		)
		.expect("same-owner alternatives must build");
		let mut observed = Vec::new();
		for terminal in ["a", "b"] {
			let mut legacy_tokens = VecTokenSource::new(vec![TerminalSymbol::terminal(terminal)]);
			let mut legacy = LegacyReductions::default();
			crate::pilot::elr1::driver::recognize_elr1_reference(
				parser.artifact.pilot(),
				parser.artifact.grammar(),
				&mut legacy_tokens,
				Some(&mut legacy),
			)
			.unwrap();

			let mut runtime_tokens = VecTokenSource::new(vec![TerminalSymbol::terminal(terminal)]);
			let mut runtime_tokens = RuntimeTokenSourceAdapter::new(&mut runtime_tokens);
			let mut runtime = RuntimeReductions::default();
			crate::recognizer::parse_runtime_plan(
				&parser.artifact,
				&mut runtime_tokens,
				Some(&mut runtime),
			)
			.unwrap();
			let inverse: Vec<_> = runtime
				.0
				.into_iter()
				.map(|(node, arity)| {
					(
						*parser
							.artifact
							.runtime_node_keys()
							.get(node as usize)
							.expect("runtime node coordinate resolves"),
						arity,
					)
				})
				.collect();
			assert_eq!(inverse, legacy.0, "runtime event keys must match the independent legacy trace");
			observed.push(inverse);
		}
		assert_eq!(observed[0][0].0.rule, observed[1][0].0.rule);
		assert_eq!(observed[0][0].1, observed[1][0].1);
		assert_ne!(observed[0][0].0, observed[1][0].0);
	}

	#[test]
	fn runtime_semantic_fold_clears_previous_result_on_failed_parse() {
		use crate::pilot::token::TerminalSymbol;
		use crate::pilot::value::SemanticFold;
		use crate::pilot::vec_token_source::VecTokenSource;

		let parser = ParserPlan::build(
			r#"axiom Start
Start = "x" "y"
"#,
		)
		.expect("test grammar must build");
		let mut fold = SemanticFold::new(
			|terminal, _span| terminal.name().to_owned(),
			|_node, children: Vec<String>| children.join("+"),
		);
		let mut valid =
			VecTokenSource::new(vec![TerminalSymbol::terminal("x"), TerminalSymbol::terminal("y")]);
		parser.parse_with_derivation_observer(&mut valid, &mut fold).unwrap();
		assert_eq!(fold.value().map(String::as_str), Some("x+y"));

		let mut invalid =
			VecTokenSource::new(vec![TerminalSymbol::terminal("x"), TerminalSymbol::terminal("x")]);
		assert!(parser.parse_with_derivation_observer(&mut invalid, &mut fold).is_err());
		assert!(fold.value().is_none(), "failure must clear a previously accepted value");
	}

	#[cfg(feature = "backend-bench")]
	#[test]
	fn direct_compiled_matches_parser_plan_results_and_failures() {
		let plan =
			ParserPlan::build("axiom Start\n\nStart = \"x\" \"y\"\n").expect("test grammar must build");
		for input in [vec!["x", "y"], vec!["x", "x"], vec!["x"], vec!["z"]] {
			let make_source =
				|| VecTokenSource::new(input.iter().copied().map(TerminalSymbol::terminal).collect());
			let mut production_source = make_source();
			let production = plan.parse(&mut production_source);
			let mut compiled_source = make_source();
			assert_eq!(plan.parse_direct_compiled(&mut compiled_source), production);
		}

		let mut lexical_spec = LexicalSpec::builder();
		lexical_spec.emit_literal("x", "x");
		lexical_spec.emit_literal("y", "y");
		let scanner_plan = GlobalScannerPlan::build_default(&lexical_spec.build())
			.expect("test scanner plan must build");
		for input in ["xy", "xz", "x"] {
			let mut production_source = GlobalScanner::new(input, &scanner_plan);
			let production = plan.parse(&mut production_source);
			let mut compiled_source = GlobalScanner::new(input, &scanner_plan);
			assert_eq!(plan.parse_direct_compiled(&mut compiled_source), production);
		}
	}

	#[cfg(feature = "backend-bench")]
	#[test]
	fn compiled_grammar_corpus_matches_snapshot_guard_policies_and_guard_counters() {
		// Compiled-grammar policy differential (real pilot compilation, not the
		// crafted cyclic tables): the production non-consuming-snapshot policy and
		// the reference snapshot-on-shift policy must agree on results including
		// failure kind, span, state, and expected set; must never trip the
		// nullable-cycle guard; and must differ in guard work by exactly the
		// per-shift snapshots the reference mode records. The
		// must-not-falsely-reject side is part of the corpus: nullable chains and
		// repetitions produce many consecutive non-consuming steps inside one
		// lookahead window, none of which is a repeated configuration.
		use crate::recognizer::parse_runtime_plan_profiled_full_snapshot_guard;
		use crate::recognizer::parse_runtime_plan_profiled_non_consuming_snapshot_guard;

		struct Words<'a> {
			words: &'a [&'a str],
			index: usize,
		}
		impl crate::recognizer::RuntimeTokenSource for Words<'_> {
			fn peek(&mut self) -> Option<&str> { self.words.get(self.index).copied() }
			fn bump(&mut self) { self.index += 1; }
		}

		fn compare(grammar: &str, input: &[&str]) {
			let plan = ParserPlan::build(grammar).expect("corpus grammar must build");
			let mut production = Words { words: input, index: 0 };
			let (production_result, production_profile) =
				parse_runtime_plan_profiled_non_consuming_snapshot_guard(
					&plan.artifact,
					&mut production,
					None,
				);
			let mut reference = Words { words: input, index: 0 };
			let (reference_result, reference_profile) =
				parse_runtime_plan_profiled_full_snapshot_guard(&plan.artifact, &mut reference, None);
			assert_eq!(
				reference_result, production_result,
				"policies disagree for {grammar:?} / {input:?}"
			);
			assert_eq!(production_profile.shifts, reference_profile.shifts);
			assert_eq!(production_profile.reductions, reference_profile.reductions);
			assert_eq!(production_profile.accepted, reference_profile.accepted);
			// No corpus grammar contains a nullable reduction cycle: the guard
			// must reject none of them under either policy.
			assert_eq!(production_profile.no_progress_cycle_detections, 0);
			assert_eq!(reference_profile.no_progress_cycle_detections, 0);
			// The production policy records one snapshot per non-consuming step:
			// every reduction, plus the step that ends in rejection (it is not a
			// consuming shift either). The reference policy adds exactly one per
			// consuming shift.
			let rejection_step = u64::from(production_result.is_err());
			assert_eq!(
				production_profile.no_progress_snapshot_count,
				production_profile.reductions + rejection_step,
				"snapshot accounting for {grammar:?} / {input:?}"
			);
			assert_eq!(
				reference_profile.no_progress_snapshot_count,
				production_profile.no_progress_snapshot_count + production_profile.shifts,
				"policy difference must be exactly the shift snapshots for {grammar:?} / {input:?}"
			);
			if production_result.is_ok() {
				assert_eq!(production.index, input.len());
				assert_eq!(production_profile.accepted, 1);
			}
		}

		let simple = "axiom Start\n\nStart = \"x\" \"y\"\n";
		compare(simple, &["x", "y"]);
		compare(simple, &["x", "x"]);
		compare(simple, &["x"]);
		compare(simple, &[]);
		compare(simple, &["z"]);

		// Mixed arity (productions of arity 1 and 3), recursion, repetition, and
		// alternation in one compiled plan.
		let expression = "axiom Expr\n\nExpr = Term ((\"+\" | \"-\") Term)*\nTerm = Factor ((\"*\" |\"/\") Factor)*\nFactor = \"n\" | \"(\" Expr \")\"\n";
		compare(expression, &["n"]);
		compare(expression, &["n", "+", "n"]);
		compare(expression, &["(", "n", ")"]);
		compare(expression, &["n", "*", "n", "+", "(", "n", ")"]);
		compare(expression, &["n", "+"]);
		compare(expression, &["(", "n"]);
		compare(expression, &["n", "n"]);

		// Must-not-falsely-reject: nullable chains reduce repeatedly inside a
		// single lookahead window; a guard that confused repeated work with a
		// repeated configuration would reject these.
		let nullable_chain = "axiom Start\n\nStart = A B C\nA = \"a\"*\nB = \"b\"*\nC = \"c\"*\n";
		compare(nullable_chain, &[]);
		compare(nullable_chain, &["a", "b"]);
		compare(nullable_chain, &["a", "b", "c"]);
		compare(nullable_chain, &["a", "c"]);

		// Recursion through a nullable body inside brackets: reduction-heavy and
		// legitimately empty-matching, still never a cycle.
		let recursive_optional = "axiom E\n\nE = T*\nT = \"a\" | \"(\" E \")\"\n";
		compare(recursive_optional, &[]);
		compare(recursive_optional, &["a", "(", ")", "a"]);
		compare(recursive_optional, &["(", ")"]);
	}

	#[test]
	fn runtime_artifact_contains_compiled_plan_without_changing_canonical_interchange() {
		let parser = ParserPlan::build("axiom Start\nterminal A\nStart = A*\n").unwrap();
		let canonical = parser.canonical_grammar_bytes();
		let runtime_bytes = parser.runtime_artifact_bytes().unwrap();
		if let Ok(path) = std::env::var("PYGLOT_RUNTIME_ARTIFACT_OUT") {
			std::fs::write(path, &runtime_bytes).expect("test artifact output path is writable");
		}
		let runtime = crate::recognizer::RuntimePlan::from_bytes(&runtime_bytes).unwrap();
		assert!(matches!(
			crate::recognizer::ExecutionPlan::execution_input(&parser.artifact),
			crate::recognizer::ExecutionPlanInput::Validated(_)
		));
		assert_eq!(runtime.grammar.rules[runtime.grammar.axiom_rule as usize].name, "Start");
		assert!(runtime.states.iter().any(|state| !state.candidates.is_empty()));
		struct EmptyInput;
		impl crate::recognizer::RuntimeTokenSource for EmptyInput {
			fn peek(&mut self) -> Option<&str> { None }
			fn bump(&mut self) {}
		}
		runtime
			.parse(&mut EmptyInput, None)
			.expect("decoded runtime plan accepts the empty repetition");
		#[derive(Debug, PartialEq, Eq)]
		enum Event {
			Terminal(String, Option<crate::pilot::token::TargetSpan>),
			Reduced(String, usize),
			Accepted,
		}
		#[derive(Default)]
		struct Observer(Vec<Event>);
		impl super::SourceParseObserver for Observer {
			fn on_event(&mut self, event: super::SourceParseEvent<'_>) {
				self.0.push(match event {
					super::SourceParseEvent::TerminalRead { terminal, span } => {
						Event::Terminal(terminal.into(), span)
					}
					super::SourceParseEvent::ComponentReduced { component, arity } => {
						Event::Reduced(component.into(), arity)
					}
					super::SourceParseEvent::Accepted => Event::Accepted,
					super::SourceParseEvent::Failed { .. } => panic!("two-token repetition should accept"),
				});
			}
		}
		let mut tokens = crate::pilot::vec_token_source::VecTokenSource::new(
			["A", "A"].into_iter().map(crate::pilot::token::TerminalSymbol::terminal).collect(),
		);
		let mut observer = Observer::default();
		parser.parse_observed(&mut tokens, &mut observer).unwrap();
		assert_eq!(
			observer.0,
			vec![
				Event::Terminal("A".into(), None),
				Event::Terminal("A".into(), None),
				Event::Reduced("Start".into(), 2),
				Event::Accepted,
			]
		);
		assert_eq!(
			ParserPlan::from_canonical_grammar_bytes(&canonical).unwrap().canonical_grammar_bytes(),
			canonical
		);
		assert_ne!(runtime_bytes, parser.artifact_bytes());
	}

	#[test]
	fn decoded_runtime_execution_matches_existing_driver_for_acceptance_and_errors() {
		use crate::pilot::token::TerminalSymbol;
		use crate::pilot::vec_token_source::VecTokenSource;
		struct Input(Vec<&'static str>, usize);
		impl crate::recognizer::RuntimeTokenSource for Input {
			fn peek(&mut self) -> Option<&str> { self.0.get(self.1).copied() }
			fn bump(&mut self) { self.1 += 1; }
		}
		let parser = ParserPlan::build("axiom Start\nterminal A\nStart = A\n").unwrap();
		let decoded =
			crate::recognizer::RuntimePlan::from_bytes(&parser.runtime_artifact_bytes().unwrap())
				.unwrap();
		for input in [vec!["A"], vec![], vec!["X"], vec!["A", "A"]] {
			let mut source =
				VecTokenSource::new(input.iter().map(|name| TerminalSymbol::terminal(*name)).collect());
			let expected = crate::pilot::elr1::driver::recognize_elr1_reference(
				parser.artifact.pilot(),
				parser.artifact.grammar(),
				&mut source,
				None,
			)
			.map_err(map_runtime_parse_error);
			let mut runtime_input = Input(input.clone(), 0);
			let actual = decoded.parse(&mut runtime_input, None).map_err(|error| ParseFailure {
				kind: match error.kind {
					crate::recognizer::ParseErrorKind::UnexpectedToken => ParseFailureKind::UnexpectedToken,
					crate::recognizer::ParseErrorKind::EarlyEof => ParseFailureKind::EarlyEof,
					crate::recognizer::ParseErrorKind::LexicalFailure => ParseFailureKind::LexicalFailure,
					crate::recognizer::ParseErrorKind::ShiftReduceConflict
					| crate::recognizer::ParseErrorKind::ReduceReduceConflict
					| crate::recognizer::ParseErrorKind::AmbiguousReduction => ParseFailureKind::Conflict,
					crate::recognizer::ParseErrorKind::Internal(text) => ParseFailureKind::Internal(text),
					other => ParseFailureKind::Internal(format!("runtime failure: {other:?}")),
				},
				span: error.span.map(|span| crate::pilot::token::TargetSpan::new(span.start, span.end)),
				expected: error.expected,
				expected_atoms: error.expected_atoms,
			});
			assert_eq!(actual, expected, "runtime differential for {input:?}");
		}
	}

	#[test]
	fn decoded_runtime_matches_optimized_driver_on_unicode_spans_folds_nullable_and_deep_recursion() {
		use crate::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
		use crate::pilot::value::{RoleAwareSemanticFold, SemanticFold};
		let parser = ParserPlan::build_with_roles("axiom Start\nStart = \"λ\"*\n").unwrap();
		let bytes = parser.runtime_artifact_bytes().unwrap();
		let decoded = crate::recognizer::RuntimePlan::from_bytes(&bytes).unwrap();
		let source_text = "λλλλ";
		let mut spec = LexicalSpec::builder();
		spec.emit_literal("λ", "λ");
		spec.emit_literal("x", "x");
		let scanner_plan = GlobalScannerPlan::build_default(&spec.build()).unwrap();
		let token_value = |terminal: &str, span: Option<crate::pilot::token::TargetSpan>| {
			format!(
				"{terminal}@{}",
				span.map_or_else(|| "?".into(), |span| format!("{}..{}", span.start, span.end))
			)
		};
		let mut old_fold = SemanticFold::new(
			|terminal, span| token_value(terminal.name(), span),
			|node, children| {
				let component = parser
					.grammar_model()
					.symbol_of_rule(node.rule)
					.expect("reduced rule belongs to generated grammar")
					.name();
				format!("{component}({})", children.join(","))
			},
		);
		let mut old_scanner = GlobalScanner::new(source_text, &scanner_plan);
		crate::pilot::elr1::driver::recognize_elr1_reference(
			parser.artifact.pilot(),
			parser.artifact.grammar(),
			&mut old_scanner,
			Some(&mut old_fold),
		)
		.unwrap();
		let old_value = old_fold.take_value().unwrap();

		let mut new_fold = RoleAwareSemanticFold::new(
			&parser,
			|terminal, span| token_value(terminal, span),
			|component, children, _roles| format!("{component}({})", children.join(",")),
		)
		.expect("build_with_roles embeds the projection");
		let mut new_scanner = GlobalScanner::new(source_text, &scanner_plan);
		let mut token_adapter = super::RuntimeTokenSourceAdapter::new(&mut new_scanner);
		let mut observer_adapter = super::RuntimeSourceObserverAdapter {
			observer: &mut new_fold,
			runtime_node_keys: parser.artifact.runtime_node_keys(),
			grammar: parser.artifact.grammar(),
		};
		decoded.parse(&mut token_adapter, Some(&mut observer_adapter)).unwrap();
		assert_eq!(
			new_fold.take_value().unwrap(),
			old_value,
			"decoded-style runtime fold preserves postorder names, arities and UTF-8 byte spans"
		);

		for invalid in ["x", "λ@"] {
			let mut old_source = GlobalScanner::new(invalid, &scanner_plan);
			let expected = crate::pilot::elr1::driver::recognize_elr1_reference(
				parser.artifact.pilot(),
				parser.artifact.grammar(),
				&mut old_source,
				None,
			)
			.map_err(map_runtime_parse_error);
			let mut new_source = GlobalScanner::new(invalid, &scanner_plan);
			let mut new_source = super::RuntimeTokenSourceAdapter::new(&mut new_source);
			let actual =
				decoded.parse(&mut new_source, None).map_err(super::map_standalone_runtime_error);
			assert_eq!(actual, expected, "decoded runtime failure fields for {invalid:?}");
		}

		let deep = ParserPlan::build("axiom Chain\nChain = \"a\" Chain | \"b\"\n").unwrap();
		let decoded =
			crate::recognizer::RuntimePlan::from_bytes(&deep.runtime_artifact_bytes().unwrap()).unwrap();
		let input = (0..96).map(|_| "a").chain(std::iter::once("b")).collect::<Vec<_>>();
		let make_source = || {
			crate::pilot::vec_token_source::VecTokenSource::new(
				input.iter().map(|name| crate::pilot::token::TerminalSymbol::terminal(*name)).collect(),
			)
		};
		let mut old_source = make_source();
		crate::pilot::elr1::driver::recognize_elr1_reference(
			deep.artifact.pilot(),
			deep.artifact.grammar(),
			&mut old_source,
			None,
		)
		.unwrap();
		let mut new_source =
			input.iter().map(|name| crate::recognizer::Terminal::new(*name)).collect::<Vec<_>>();
		struct Tokens(Vec<crate::recognizer::Terminal>, usize);
		impl crate::recognizer::RuntimeTokenSource for Tokens {
			fn peek(&mut self) -> Option<&str> {
				self.0.get(self.1).map(crate::recognizer::Terminal::name)
			}
			fn bump(&mut self) { self.1 += 1; }
		}
		decoded.parse(&mut Tokens(std::mem::take(&mut new_source), 0), None).unwrap();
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

		let lexical = crate::syntax::lexer::parse("A = \"a\" -> A\n").unwrap();
		let scanner_plan = crate::lexer::GlobalScannerPlan::build_default(&lexical).unwrap();
		let mut scanner = crate::lexer::GlobalScanner::new("a", &scanner_plan);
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
	fn typed_failure_expectations_separate_authored_eof_spellings_from_the_control_atom() {
		// The grammar can shift an authored `EOF` terminal and can also reach genuine
		// end-of-input (the nullable `"x"*` alternative completes at EOF), so the
		// failing state admits both coordinates. The name-only view carries the two
		// terminal spellings and cannot express the EOF control atom; the typed view
		// keeps them distinct, in vocabulary order with EndOfInput last.
		let parser = ParserPlan::build("axiom Start;\nStart = \"EOF\" | \"x\"*;\n").unwrap();
		let mut source = crate::pilot::vec_token_source::VecTokenSource::new(
			["not-a-spelling"]
				.iter()
				.map(|name| crate::pilot::token::TerminalSymbol::terminal(*name))
				.collect(),
		);
		let failure = parser.parse(&mut source).unwrap_err();
		assert_eq!(failure.kind, ParseFailureKind::UnexpectedToken);
		assert_eq!(failure.expected, vec!["EOF".to_string(), "x".to_string()]);
		assert_eq!(
			failure.expected_atoms,
			vec![
				RuntimeLookahead::Terminal("EOF".into()),
				RuntimeLookahead::Terminal("x".into()),
				RuntimeLookahead::EndOfInput,
			],
			"an authored EOF-like terminal and the EOF control atom never share a representation"
		);
	}

	#[test]
	fn typed_failure_expectations_keep_an_authored_eof_spelling_distinct_from_its_rendering() {
		// `lookahead_name` renders the EOF control atom as "<eof>", so a consumer of
		// the name-only view cannot distinguish it from a terminal authored with that
		// spelling. The grammar source documents that EOF-like literal spellings
		// remain ordinary terminals; the typed failure view keeps the coordinates
		// apart.
		let parser = ParserPlan::build("axiom Start;\nStart = \"<eof>\" | \"x\"*;\n").unwrap();
		let mut source = crate::pilot::vec_token_source::VecTokenSource::new(
			["not-a-spelling"]
				.iter()
				.map(|name| crate::pilot::token::TerminalSymbol::terminal(*name))
				.collect(),
		);
		let failure = parser.parse(&mut source).unwrap_err();
		assert_eq!(failure.expected, vec!["<eof>".to_string(), "x".to_string()]);
		assert_eq!(
			failure.expected_atoms,
			vec![
				RuntimeLookahead::Terminal("<eof>".into()),
				RuntimeLookahead::Terminal("x".into()),
				RuntimeLookahead::EndOfInput,
			],
			"the <eof> rendering convention must not blur an authored spelling into the control atom"
		);
	}

	#[test]
	fn typed_failure_expectations_report_an_eof_only_state_the_name_only_view_cannot_express() {
		// After shifting the only token of the chosen alternative, the failing
		// coordinate admits nothing but genuine end-of-input (the reduction to the
		// completed axiom is EOF-permitting; no terminal column is actionable). The
		// name-only view is empty there, so a consumer reading only `expected` cannot
		// tell "nothing may follow" from "no information"; the typed set reports the
		// control atom alone.
		let parser = ParserPlan::build("axiom Start;\nStart = \"x\" | \"y\";\n").unwrap();
		let mut source = crate::pilot::vec_token_source::VecTokenSource::new(
			["x", "z"].iter().map(|name| crate::pilot::token::TerminalSymbol::terminal(*name)).collect(),
		);
		let failure = parser.parse(&mut source).unwrap_err();
		assert_eq!(failure.kind, ParseFailureKind::UnexpectedToken);
		assert!(
			failure.expected.is_empty(),
			"no terminal column is actionable at the failing coordinate: {:?}",
			failure.expected
		);
		assert_eq!(
			failure.expected_atoms,
			vec![RuntimeLookahead::EndOfInput],
			"the typed set must still report the sole admitted atom"
		);
	}

	#[test]
	fn backend_and_runtime_agree_on_typed_failure_expectations() {
		// Differential coverage for the typed projection: the legacy reference and
		// the production runtime must report identical complete expectation sets,
		// including states where the dedicated end-of-input column is actionable.
		struct Input(Vec<&'static str>, usize);
		impl crate::recognizer::RuntimeTokenSource for Input {
			fn peek(&mut self) -> Option<&str> { self.0.get(self.1).copied() }
			fn bump(&mut self) { self.1 += 1; }
		}
		let parser = ParserPlan::build("axiom Start;\nStart = \"EOF\" | \"x\"*;\n").unwrap();
		let decoded =
			crate::recognizer::RuntimePlan::from_bytes(&parser.runtime_artifact_bytes().unwrap())
				.unwrap();
		for input in [
			vec!["not-a-spelling"],
			vec!["x", "y"],
			vec!["x", "EOF"],
			// Shift the authored `EOF` terminal, then fail at the coordinate where
			// only genuine end-of-input is admitted: the name-only view is empty and
			// the typed set carries the control atom alone.
			vec!["EOF", "z"],
		] {
			let mut source = crate::pilot::vec_token_source::VecTokenSource::new(
				input.iter().map(|name| crate::pilot::token::TerminalSymbol::terminal(*name)).collect(),
			);
			let expected = crate::pilot::elr1::driver::recognize_elr1_reference(
				parser.artifact.pilot(),
				parser.artifact.grammar(),
				&mut source,
				None,
			)
			.map_err(map_runtime_parse_error);
			let mut runtime_input = Input(input.clone(), 0);
			let actual =
				decoded.parse(&mut runtime_input, None).map_err(super::map_standalone_runtime_error);
			assert_eq!(actual, expected, "typed-expectation differential for {input:?}");
		}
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
				expected_atoms: Vec::new(),
			});
			assert_eq!(projected.kind, ParseFailureKind::Conflict);
		}
	}

	#[test]
	fn direct_plan_local_token_ids_match_name_mapping_for_results_events_and_spans() {
		let parser = ParserPlan::build("axiom Run\nterminal A\nRun = A\n").unwrap();
		let bytes = parser.runtime_artifact_bytes().unwrap();
		let plan = crate::recognizer::ValidatedPlan::from_bytes(&bytes).unwrap();
		let vocabulary = &plan.as_plan().dispatch.terminals;
		let terminal_id = vocabulary.binary_search_by(|name| name.as_str().cmp("A")).unwrap() as u32;
		let token_span = crate::recognizer::TargetSpan { start: 4, end: 5 };
		let eof_span = crate::recognizer::TargetSpan { start: 5, end: 5 };

		struct NameSource {
			value: Option<String>,
			token_span: crate::recognizer::TargetSpan,
			eof_span: crate::recognizer::TargetSpan,
			lexical_failure: bool,
		}
		impl crate::recognizer::RuntimeTokenSource for NameSource {
			fn peek(&mut self) -> Option<&str> { self.value.as_deref() }
			fn bump(&mut self) { self.value = None; }
			fn token_span(&self) -> Option<crate::recognizer::TargetSpan> {
				self.value.as_ref().map(|_| self.token_span)
			}
			fn eof_location(&self) -> Option<crate::recognizer::TargetSpan> { Some(self.eof_span) }
			fn no_token_cause(&self) -> crate::recognizer::NoTokenCause {
				if self.lexical_failure && self.value.is_none() {
					crate::recognizer::NoTokenCause::LexicalFailure(Some(self.eof_span))
				} else {
					crate::recognizer::NoTokenCause::EndOfInput
				}
			}
		}
		struct IdSource<'a> {
			value: Option<Option<u32>>,
			vocabulary: &'a [String],
			token_span: crate::recognizer::TargetSpan,
			eof_span: crate::recognizer::TargetSpan,
			lexical_failure: bool,
		}
		impl crate::recognizer::RuntimeTokenSource for IdSource<'_> {
			fn peek(&mut self) -> Option<&str> {
				match self.value {
					Some(Some(id)) => self.vocabulary.get(id as usize).map(String::as_str),
					Some(None) => Some("<unknown-terminal>"),
					None => None,
				}
			}
			fn peek_terminal_id(&mut self, vocabulary: &[String]) -> Option<Option<u32>> {
				self.value.map(|id| id.filter(|id| (*id as usize) < vocabulary.len()))
			}
			fn precomputed_terminal_ids(&self) -> bool { true }
			fn bump(&mut self) { self.value = None; }
			fn token_span(&self) -> Option<crate::recognizer::TargetSpan> {
				self.value.map(|_| self.token_span)
			}
			fn eof_location(&self) -> Option<crate::recognizer::TargetSpan> { Some(self.eof_span) }
			fn no_token_cause(&self) -> crate::recognizer::NoTokenCause {
				if self.lexical_failure && self.value.is_none() {
					crate::recognizer::NoTokenCause::LexicalFailure(Some(self.eof_span))
				} else {
					crate::recognizer::NoTokenCause::EndOfInput
				}
			}
		}
		#[derive(Default)]
		struct Events(Vec<crate::recognizer::RuntimeEvent>);
		impl crate::recognizer::RuntimeObserver for Events {
			fn on_event(&mut self, event: crate::recognizer::RuntimeEvent) { self.0.push(event); }
		}

		for (name, direct_id) in [("A", Some(terminal_id)), ("X", None)] {
			let mut names =
				NameSource { value: Some(name.into()), token_span, eof_span, lexical_failure: false };
			let mut ids = IdSource {
				value: Some(direct_id),
				vocabulary,
				token_span,
				eof_span,
				lexical_failure: false,
			};
			let mut name_events = Events::default();
			let mut id_events = Events::default();
			let name_result =
				crate::recognizer::parse_runtime_plan(&plan, &mut names, Some(&mut name_events));
			let id_result = crate::recognizer::parse_runtime_plan(&plan, &mut ids, Some(&mut id_events));
			assert_eq!(name_result, id_result, "result differs for {name}");
			assert_eq!(name_events.0, id_events.0, "events differ for {name}");
			assert_eq!(
				name_result.as_ref().err().and_then(|error| error.span),
				Some(token_span).filter(|_| name == "X")
			);
		}

		let mut names = NameSource { value: None, token_span, eof_span, lexical_failure: true };
		let mut ids = IdSource { value: None, vocabulary, token_span, eof_span, lexical_failure: true };
		let name_error = crate::recognizer::parse_runtime_plan(&plan, &mut names, None).unwrap_err();
		let id_error = crate::recognizer::parse_runtime_plan(&plan, &mut ids, None).unwrap_err();
		assert_eq!(name_error, id_error);
		assert_eq!(name_error.span, Some(eof_span));
	}

	#[cfg(feature = "backend-bench")]
	#[test]
	fn reduction_and_no_progress_counters_are_observer_independent() {
		let parser = ParserPlan::build("axiom Start\n\nStart = Item\nItem = \"a\" \"b\"\n")
			.expect("mixed-arity reduction grammar builds");
		let bytes = parser.runtime_artifact_bytes().unwrap();
		let plan = crate::recognizer::ValidatedPlan::from_bytes(&bytes).unwrap();
		struct Names(usize);
		impl crate::recognizer::RuntimeTokenSource for Names {
			fn peek(&mut self) -> Option<&str> { ["a", "b"].get(self.0).copied() }
			fn bump(&mut self) { self.0 += 1; }
		}
		#[derive(Default)]
		struct Reductions(Vec<usize>);
		impl crate::recognizer::RuntimeObserver for Reductions {
			fn on_event(&mut self, event: crate::recognizer::RuntimeEvent) {
				if let crate::recognizer::RuntimeEvent::ProductionReduced { arity, .. } = event {
					self.0.push(arity);
				}
			}
		}

		let (plain_result, plain_profile) =
			crate::recognizer::parse_runtime_plan_profiled_non_consuming_snapshot_guard(
				&plan,
				&mut Names(0),
				None,
			);
		let mut reductions = Reductions::default();
		let (observed_result, observed_profile) =
			crate::recognizer::parse_runtime_plan_profiled_non_consuming_snapshot_guard(
				&plan,
				&mut Names(0),
				Some(&mut reductions),
			);
		let mut full_step_reductions = Reductions::default();
		let (full_step_result, full_step_profile) =
			crate::recognizer::parse_runtime_plan_profiled_full_snapshot_guard(
				&plan,
				&mut Names(0),
				Some(&mut full_step_reductions),
			);
		assert!(plain_result.is_ok());
		assert!(observed_result.is_ok());
		assert_eq!(plain_result, full_step_result);
		assert_eq!(plain_profile.shifts, 2);
		assert_eq!(plain_profile.reductions, 2);
		assert_eq!(reductions.0.len(), plain_profile.reductions as usize);
		assert_eq!(plain_profile.steps, plain_profile.shifts + plain_profile.reductions);
		assert_eq!(plain_profile.no_progress_snapshot_count, plain_profile.reductions);
		assert_eq!(observed_profile.reductions, plain_profile.reductions);
		assert_eq!(observed_profile.shifts, plain_profile.shifts);
		assert_eq!(
			observed_profile.no_progress_snapshot_count,
			plain_profile.no_progress_snapshot_count
		);
		assert_eq!(observed_profile.observer_events, full_step_profile.observer_events);
		assert_eq!(reductions.0, full_step_reductions.0);
		assert_eq!(full_step_profile.steps, plain_profile.steps);
		assert_eq!(full_step_profile.reductions, plain_profile.reductions);
		assert_eq!(full_step_profile.no_progress_snapshot_count, full_step_profile.steps);
		assert_eq!(
			full_step_profile.no_progress_snapshot_count,
			plain_profile.no_progress_snapshot_count + plain_profile.shifts
		);
		assert!(reductions.0.contains(&1));
		assert!(reductions.0.contains(&2));
	}

	#[cfg(feature = "backend-bench")]
	#[test]
	fn shift_snapshot_specialization_matches_full_step_guard_for_regression_corpus() {
		use crate::recognizer::{RuntimeEvent, RuntimeObserver, RuntimeTokenSource};

		const TWO_TERMINAL: &str = "axiom Start\n\nStart = Item\nItem = \"a\" \"b\"\n";
		const REDUCE_THEN_TERMINAL: &str = "axiom Start\n\nStart = Pair \"c\"\nPair = \"a\" \"b\"\n";
		const NULLABLE: &str = "axiom Start\n\nStart = \"a\"?\n";

		struct PositionedTokens<'a> {
			values: &'a [&'a str],
			index: usize,
			lexical_failure_at_eof: bool,
		}
		impl RuntimeTokenSource for PositionedTokens<'_> {
			fn peek(&mut self) -> Option<&str> { self.values.get(self.index).copied() }
			fn bump(&mut self) { self.index += 1; }
			fn token_span(&self) -> Option<crate::recognizer::TargetSpan> {
				self
					.values
					.get(self.index)
					.map(|_| crate::recognizer::TargetSpan { start: self.index * 2, end: self.index * 2 + 1 })
			}
			fn eof_location(&self) -> Option<crate::recognizer::TargetSpan> {
				let point = self.values.len() * 2;
				Some(crate::recognizer::TargetSpan { start: point, end: point })
			}
			fn no_token_cause(&self) -> crate::recognizer::NoTokenCause {
				if self.lexical_failure_at_eof && self.index == self.values.len() {
					crate::recognizer::NoTokenCause::LexicalFailure(self.eof_location())
				} else {
					crate::recognizer::NoTokenCause::EndOfInput
				}
			}
		}
		#[derive(Default)]
		struct Events(Vec<RuntimeEvent>);
		impl RuntimeObserver for Events {
			fn on_event(&mut self, event: RuntimeEvent) { self.0.push(event); }
		}

		let cases: &[(
			&str,
			&str,
			&[&str],
			bool,
			Option<(ParseFailureKind, crate::recognizer::TargetSpan)>,
		)] = &[
			("mixed-arity-accept", TWO_TERMINAL, &["a", "b"], false, None),
			("empty-accept", NULLABLE, &[], false, None),
			(
				"eof-before-shift",
				TWO_TERMINAL,
				&[],
				false,
				Some((ParseFailureKind::EarlyEof, crate::recognizer::TargetSpan { start: 0, end: 0 })),
			),
			(
				"shift-then-eof",
				TWO_TERMINAL,
				&["a"],
				false,
				Some((ParseFailureKind::EarlyEof, crate::recognizer::TargetSpan { start: 2, end: 2 })),
			),
			(
				"unexpected-before-shift",
				TWO_TERMINAL,
				&["x"],
				false,
				Some((
					ParseFailureKind::UnexpectedToken,
					crate::recognizer::TargetSpan { start: 0, end: 1 },
				)),
			),
			(
				"unexpected-after-shift",
				TWO_TERMINAL,
				&["a", "x"],
				false,
				Some((
					ParseFailureKind::UnexpectedToken,
					crate::recognizer::TargetSpan { start: 2, end: 3 },
				)),
			),
			(
				"unexpected-after-reduction",
				REDUCE_THEN_TERMINAL,
				&["a", "b", "c", "x"],
				false,
				Some((
					ParseFailureKind::UnexpectedToken,
					crate::recognizer::TargetSpan { start: 6, end: 7 },
				)),
			),
			(
				"eof-after-reduction-prefix",
				REDUCE_THEN_TERMINAL,
				&["a", "b"],
				false,
				Some((ParseFailureKind::EarlyEof, crate::recognizer::TargetSpan { start: 4, end: 4 })),
			),
			(
				"lexical-failure-before-shift",
				TWO_TERMINAL,
				&[],
				true,
				Some((
					ParseFailureKind::LexicalFailure,
					crate::recognizer::TargetSpan { start: 0, end: 0 },
				)),
			),
			(
				"lexical-failure-after-shift",
				TWO_TERMINAL,
				&["a"],
				true,
				Some((
					ParseFailureKind::LexicalFailure,
					crate::recognizer::TargetSpan { start: 2, end: 2 },
				)),
			),
			(
				"lexical-failure-after-reduction",
				REDUCE_THEN_TERMINAL,
				&["a", "b", "c"],
				true,
				Some((
					ParseFailureKind::LexicalFailure,
					crate::recognizer::TargetSpan { start: 6, end: 6 },
				)),
			),
		];

		for (name, grammar, values, lexical_failure_at_eof, expected_error) in cases {
			let parser = ParserPlan::build(grammar).unwrap_or_else(|error| panic!("{name}: {error:?}"));
			let plan = crate::recognizer::ValidatedPlan::from_bytes(
				&parser.runtime_artifact_bytes().expect("runtime artifact encodes"),
			)
			.expect("regression plan validates");
			let source =
				|| PositionedTokens { values, index: 0, lexical_failure_at_eof: *lexical_failure_at_eof };
			let mut full_events = Events::default();
			let (full_result, full_profile) =
				crate::recognizer::parse_runtime_plan_profiled_full_snapshot_guard(
					&plan,
					&mut source(),
					Some(&mut full_events),
				);
			let mut optimized_events = Events::default();
			let (optimized_result, optimized_profile) =
				crate::recognizer::parse_runtime_plan_profiled_non_consuming_snapshot_guard(
					&plan,
					&mut source(),
					Some(&mut optimized_events),
				);
			let full_result = full_result.map_err(super::map_standalone_runtime_error);
			let optimized_result = optimized_result.map_err(super::map_standalone_runtime_error);
			assert_eq!(full_result, optimized_result, "result/error differs for {name}");
			assert_eq!(full_events.0, optimized_events.0, "observer events differ for {name}");
			assert_eq!(full_profile.shifts, optimized_profile.shifts, "shift count differs for {name}");
			assert_eq!(
				full_profile.reductions, optimized_profile.reductions,
				"reduction count differs for {name}"
			);
			assert!(
				full_profile.no_progress_snapshot_count >= optimized_profile.no_progress_snapshot_count
			);
			match expected_error {
				Some((kind, span)) => {
					let error = full_result.expect_err(name);
					assert_eq!(error.kind, *kind, "wrong error kind for {name}");
					assert_eq!(
						error.span.map(|s| (s.start, s.end)),
						Some((span.start, span.end)),
						"wrong error position for {name}"
					);
				}
				None => assert!(full_result.is_ok(), "expected acceptance for {name}"),
			}
		}
	}
}
