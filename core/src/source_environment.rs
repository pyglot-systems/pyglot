//! Combined `.pyglot` source environment with optional `lexer`/`parser` sections.
//!
//! A combined source places the two declaration domains of one language in a
//! single file: an optional `lexer` section (authored lexer-source rules,
//! fragments, groups, and dominance) and an optional `parser` section
//! (grammar-source rules, terminals, and the axiom). A section is introduced
//! by a bare `lexer` or `parser` word at column 0, optionally followed by a
//! `#` comment; everything between two headers belongs to the section it
//! follows. Indentation-based layout is retained — there are no brace
//! wrappers — and every declaration keeps its `(section, byte-span)` identity
//! in the original combined source.
//!
//! # Linkage solved once
//!
//! The combined environment does **not** synthesize declarations or
//! concatenate section text. Instead it generalizes the grammar resolver's
//! terminal input to the *already-resolved visible terminal environment*: the
//! terminals emitted by the linked lexical rules (from their lowered
//! dispositions) plus the explicitly declared parser-facing terminals. The
//! grammar resolver then resolves references against that environment, refuses
//! quoted literals the scanner cannot produce, and diagnoses grammar rules
//! that collide with an emitted terminal identity. Linkage is resolved once,
//! at resolve time, with every diagnostic span in original combined-source
//! coordinates.
//!
//! A quoted literal in a linked parser section names a terminal *identity*,
//! never a text predicate: a lexical rule whose pattern matches the spelling
//! but emits a different terminal does not produce the identity, so a text
//! match is not a producer. Conversely, an explicit emission (`KW = "if" -> if`)
//! produces the terminal `if` and links the literal `"if"`, while a bare
//! `KW = "if"` emits terminal `KW` and does not.
//!
//! # Projections, not a second authority
//!
//! The standalone units remain first-class and are projections of the same
//! front ends, not duplicates: a scanner-only unit is [`lexer_source::parse`](crate::lexer_source::parse)
//! (which never requires an axiom), a parser-only unit with host-provided
//! terminals is [`ParserPlan::build`], and a combined source is this module's
//! [`compile`]. A parser-only combined source (no `lexer` section) compiles
//! with the unlinked projection: bare literals stay external terminal
//! identities for the host token stream. Concise notation elaborates to
//! existing semantics; nothing here is a second semantic authority.
//!
//! # Recognizing text: one build, many inputs
//!
//! `TextLanguage::build` (and `build_with` for optional evidence) turns a
//! combined source straight into the owned reusable text product in one call.
//! It composes the same two authoritative operations as the two-step route:
//! `compile_with` resolves and validates the source with the selected evidence
//! options, and `LinkedLanguage::into_text_language` builds the
//! [`GlobalScannerPlan`] once and returns the owned [`TextLanguage`] holding both
//! validated plans. Each `TextLanguage::recognize` call constructs only a
//! [`GlobalScanner`] over the input — no scanner-plan build, no generator call
//! per input. The product exposes no `LexicalSpec`: the [`GlobalScannerPlan`] it
//! owns keeps the specification that plan was validated from, and hands it to no
//! caller, while the linked specification and terminal-linkage evidence stay on
//! the two-step owner. Nothing reachable from a `TextLanguage` can drive a
//! rebuild, so the product itself is the evidence.
//!
//! Keep the two-step route when the intermediate owner is the point:
//! `compile_with` alone keeps the [`LexicalSpec`] and the terminal linkage
//! evidence, and `LinkedLanguage::recognize` is the one-shot convenience that
//! rebuilds the scanner plan on each call without consuming the owner, so
//! `external_terminals()` and `parser()` remain available alongside it.
//!
//! # Optional evidence: opt-in, no second authority
//!
//! `BuildOptions` (the parser boundary's [`BuildOptions`],
//! re-exported here) gates which optional projections are composed from the same
//! validated snapshot and lowering. The default is recognition-only parity with
//! `ParserPlan::build`, and the same value drives the standalone grammar route
//! `ParserPlan::build_with`, so both authored frontends select evidence with one
//! vocabulary:
//!
//! - `authored_roles`: calls `grammar_source::prepare_roles` and embeds the
//!   `Arc<RoleProjectionPlan>` inside the `ParserPlan`. `StructuralPlan::new`
//!   picks it up automatically — no second role owner, no separate paired type
//!   needed for structural consumers.
//! - `diagnostics`: retains the per-edge `ProjectionEntry` records built during
//!   deployment. Access via `LinkedLanguage::source_diagnostics()` or
//!   `TextLanguage::diagnostic_entries()`.
//!
//! Recognition bytes are identical for all four option combinations.
//!
//! # Constraints of the first slice
//!
//! - One section per domain per source. A repeated `lexer` or `parser` section
//!   is refused; merging repeated sections (rule-set density, cross-section
//!   dominance) is deferred.
//! - Unmarked combined sources are refused by this entry point. Unmarked
//!   inference is deferred; standalone units use their dedicated entry points.
//! - Section headers are bare words at column 0 on logically terminated lines
//!   (every supported logical line terminator ends a header line; see
//!   [`crate::logical_lines`]). A declaration line that merely *starts* with
//!   `lexer`/`parser` (e.g. a rule named `lexer`) is not a header; a bare
//!   `lexer`/`parser` word alone on a continuation line inside a multi-line
//!   expression would be read as a header, so avoid those names for rules
//!   referenced on their own line.
//! - The section splitter is line-shaped and inspects no lexeme ownership, so
//!   the one form that can carry a header spelling across lines — a legacy raw
//!   regex literal whose pattern text contains a line terminator and a bare
//!   `lexer`/`parser` word — is header-split at that line: the section ends
//!   there and the spelling acts as a header (a real second header then fails
//!   `DuplicateSection`). A multi-line raw regex is therefore not a supported
//!   combined-source form; use native spellings, which cannot cross a line
//!   (quoted literals and classes refuse raw terminators). Migration off raw
//!   regex is in progress and retires this hazard; the splitter deliberately
//!   gains no lexer of its own. `split_sections`' tests pin the exact
//!   frontier behavior.
//! - A combined source must carry a `parser` section. A lexer-only combined
//!   source is a scanner-only unit: use [`lexer_source::parse`](crate::lexer_source::parse), which needs
//!   no axiom.

use crate::grammar_source::EmittedTerminal;
use crate::grammar_source::{
	GrammarSourceError, LinkedTerminals, lower, parse_and_resolve_section, prepare_roles,
};
use crate::lex::{GlobalScanner, GlobalScannerPlan, LexError, LexicalSpec};
use crate::lexer_source::LexerSourceError;
use crate::parser::{ParseFailure, ParserBuildError, ParserPlan, map_lowering_failure};
use crate::runtime::scanner::ScannerArtifactError;
use std::ops::Range;

/// Half-open UTF-8 byte range `[start, end)` into a combined source.
///
/// Domain-distinct from lexer-source and grammar-source spans, although in a
/// combined source all three address the same original bytes: each section
/// front end reports original coordinates, so a lexer-section span and a
/// parser-section span never collide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
	pub start: usize,
	pub end: usize,
}

impl Span {
	/// Constructs the half-open range `[start, end)`.
	pub fn new(start: usize, end: usize) -> Self { Self { start, end } }
}

/// Structured failure while reading a combined source.
///
/// Front-end failures wrap the originating error, whose span already addresses
/// the combined source directly; the environment's own failures (section
/// structure) carry their spans inline.
#[derive(Clone, Debug, PartialEq)]
pub struct CombinedSourceError {
	pub kind: CombinedSourceErrorKind,
}

/// Lexical, section-structure, and linkage failure kinds for the combined
/// source environment.
#[derive(Clone, Debug, PartialEq)]
pub enum CombinedSourceErrorKind {
	/// The source carries no `lexer`/`parser` section marker.
	///
	/// Unmarked combined sources are refused by this entry point: unmarked
	/// inference is deferred, and standalone units use their dedicated front
	/// ends ([`crate::lexer_source::parse`] / [`ParserPlan::build`]).
	MissingSectionMarker,
	/// Declaration content precedes the first section marker.
	DeclarationBeforeSectionMarker(Span),
	/// A `lexer` or `parser` section appears more than once in one source.
	///
	/// Merging repeated sections is deferred; declarations belong in one
	/// section per domain.
	DuplicateSection(&'static str, Span),
	/// The source declares a lexer section but no parser section.
	///
	/// A combined source builds a linked parser. A scanner-only unit uses
	/// [`crate::lexer_source::parse`], which never requires an axiom. The span
	/// is the lexer section's header word.
	MissingParserSection(Span),
	/// The lexer section failed; the wrapped error's span addresses the
	/// combined source directly.
	Lexical(LexerSourceError),
	/// The parser section failed; the wrapped error's span addresses the
	/// combined source directly.
	Parser(GrammarSourceError),
	/// Grammar lowering or parser-plan construction failed.
	Build(ParserBuildError),
}

/// Options controlling which optional evidence this frontend composes during
/// [`compile_with`].
///
/// This is the parser boundary's [`BuildOptions`], re-exported here because
/// it names the optional products of this module's own entries; the standalone
/// grammar frontend takes the same value at
/// [`ParserPlan::build_with`](crate::parser::ParserPlan::build_with), so one option
/// vocabulary describes the same four combinations on either route.
pub use crate::parser::BuildOptions;

/// One compiled combined source: the linked parser plan plus the lexical
/// specification and terminal linkage evidence it was compiled against.
pub struct LinkedLanguage {
	parser: ParserPlan,
	lexical: Option<LexicalSpec>,
	/// Terminal identities with a lexical producer, first-authored order,
	/// deduplicated (two rules emitting one terminal list it once).
	emitted_terminals: Vec<String>,
	/// Explicitly declared parser-facing (external) terminal identities,
	/// authored order.
	declared_terminals: Vec<String>,
	/// Declared terminal identities that have no lexical producer (declared
	/// minus emitted), authored order. Raw-text recognition fails at the first
	/// such position as `ParseFailureKind::LexicalFailure` because the scanner
	/// cannot produce the required terminal and has no way to know the parser
	/// expected one; see `external_terminals()` for the up-front declaration
	/// check.
	external_terminals: Vec<String>,
}

impl LinkedLanguage {
	/// The compiled parser plan for the `parser` section.
	pub fn parser(&self) -> &ParserPlan { &self.parser }

	/// The lowered lexical specification of the `lexer` section, or `None` for
	/// a parser-only combined source (host-supplied terminals).
	pub fn lexical_spec(&self) -> Option<&LexicalSpec> { self.lexical.as_ref() }

	/// Terminal identities the linked lexical section produces, first-authored
	/// order, deduplicated.
	pub fn emitted_terminals(&self) -> &[String] { &self.emitted_terminals }

	/// Explicitly declared parser-facing terminal identities, authored order.
	pub fn declared_terminals(&self) -> &[String] { &self.declared_terminals }

	/// Three distinct facts about a declared terminal identity (kept separate here;
	/// do not conflate):
	///
	/// 1. **Declaration**: this method returns declared identities with no lexer
	///    rule that emits them — the declaration-minus-emission gap.
	/// 2. **Scanner output**: what the scanner can actually produce at a given
	///    byte position depends on which lexer rules cover that byte. A position
	///    covered by another rule may produce a different token even when an
	///    external terminal is required.
	/// 3. **Parser requirement**: what terminal identity the parser expects at the
	///    current position. `GlobalScanner` has no knowledge of this; it reports
	///    [`NoTokenCause::LexicalFailure`](crate::runtime::NoTokenCause::LexicalFailure) for any unmatched byte. An external
	///    terminal the scanner cannot produce therefore surfaces as
	///    [`ParseFailureKind::LexicalFailure`](crate::parser::ParseFailureKind::LexicalFailure) — indistinguishable from an
	///    ordinary unmatched-byte failure — when that byte is not covered by any
	///    emitting rule. If another rule covers the byte, the failure is
	///    `UnexpectedToken` instead.
	///
	/// A non-empty `external_terminals()` list means raw-text recognition may
	/// fail at positions where one of these terminals is required AND no other
	/// emitting rule covers the byte. It does not prove failure in every case
	/// (a grammar with alternative branches can accept where the external would
	/// fail). Use a custom [`crate::pilot::types::TokenSource`] to supply those
	/// terminals when recognition must cover all positions.
	pub fn external_terminals(&self) -> &[String] { &self.external_terminals }

	/// Authored diagnostic records derived during deployment of this language's
	/// parser plan. Each record attributes one deployed edge ordinal to the
	/// authored grammar-source relation it was derived from, including the
	/// authored span in combined-source coordinates.
	///
	/// Returns an empty slice when this language was compiled without
	/// [`BuildOptions::diagnostics`]. The records are the same those serialized
	/// by [`ParserPlan::runtime_artifact_bytes_with_diagnostics`].
	pub fn source_diagnostics(&self) -> &[crate::runtime::ProjectionEntry] {
		self.parser.diagnostic_entries()
	}

	/// Builds a validated scanner plan from this language's lexical specification.
	///
	/// Returns `None` if the combined source had no `lexer` section (host token
	/// source mode: no scanner is derivable). Returns `Err` when scanner
	/// generation fails — for example a nullable rule that violates the scanner
	/// progress requirement. The error is positioned at the offending rule via
	/// `RuleDiagnostic`'s rule identity and authored provenance.
	///
	/// Advanced consumers build the plan once and reuse it for each input via
	/// [`GlobalScanner::new`] + [`ParserPlan::parse`](crate::parser::ParserPlan::parse).
	/// For the durable raw-text product, use [`LinkedLanguage::into_text_language`]
	/// which owns both validated plans together. For a one-shot raw-text call,
	/// use [`LinkedLanguage::recognize`].
	pub fn scanner_plan(&self) -> Option<Result<GlobalScannerPlan, LexError>> {
		self.lexical.as_ref().map(GlobalScannerPlan::build_default)
	}

	/// Consumes this intermediate owner and returns the durable raw-text product
	/// that owns both validated plans.
	///
	/// This is the second half of [`TextLanguage::build`], which composes this
	/// conversion with [`compile_with`]; call `build` instead when the caller has
	/// only the source text and no use for the linkage evidence this owner
	/// carries. Both routes share this one scanner build, so the products are
	/// identical for the same source and options.
	///
	/// The returned [`TextLanguage`] owns the `ParserPlan` (including any authored
	/// roles or diagnostic entries carried by the build options that produced this
	/// language) and a freshly-built `GlobalScannerPlan`. It owns no `LexicalSpec`
	/// of its own — only the two validated plans, the scanner's having retained the
	/// specification it was compiled from for its own use — and no reference to this
	/// `LinkedLanguage`, so it can be stored, moved, and kept alive independently.
	/// Each [`recognize`](TextLanguage::recognize)
	/// call constructs only a [`GlobalScanner`] — no scanner-plan build, no
	/// generator call per input.
	///
	/// Returns [`TextLanguageBuildError::NoLexerSection`] when the source had no
	/// `lexer` section (use [`LinkedLanguage::parser`] with an external token
	/// source instead). Returns
	/// [`TextLanguageBuildError::ScannerGeneration`] when the lexical spec
	/// violates the scanner boundary (nullable rule, empty language, unresolved
	/// competition) — a build-time refusal: no input is attempted. This route
	/// compiles nothing, so it never returns
	/// [`TextLanguageBuildError::Source`].
	///
	/// ```
	/// use pyglot::source_environment::{compile, BuildOptions};
	///
	/// let source = "lexer\nNUMBER = [0-9]+ -> NUMBER\nparser\naxiom E\nE = NUMBER\n";
	/// let lang = compile(source).expect("compiles");
	/// let text = lang.into_text_language().expect("scanner builds");
	/// for input in ["1", "2", "42", "100"] {
	///     text.recognize(input).expect("parses");
	/// }
	/// ```
	pub fn into_text_language(self) -> Result<TextLanguage, TextLanguageBuildError> {
		let spec = self.lexical.ok_or(TextLanguageBuildError::NoLexerSection)?;
		let scanner_plan =
			GlobalScannerPlan::build_default(&spec).map_err(TextLanguageBuildError::ScannerGeneration)?;
		Ok(TextLanguage { parser: self.parser, scanner_plan })
	}

	/// Recognizes raw text end-to-end: lexes with the linked lexical
	/// specification and parses with the linked parser plan, in one call.
	///
	/// The scanner plan is rebuilt on each call. For repeated recognition of
	/// many inputs, use [`into_text_language`](Self::into_text_language) — it
	/// builds the plan once and the returned product reuses it for every input.
	///
	/// Returns [`RecognitionError::NoLexerSection`] when the source had no lexer
	/// section (use [`LinkedLanguage::parser`] with an external token source).
	/// Returns [`RecognitionError::ScannerGeneration`] when the lexical spec
	/// violates the scanner boundary (nullable rule, empty language, conflict).
	/// Returns [`RecognitionError::Parse`] when the generated scanner and parser
	/// together reject the input.
	///
	/// ```
	/// use pyglot::source_environment::compile;
	///
	/// let source = "lexer\nNUMBER = [0-9]+ -> NUMBER\nparser\naxiom E\nE = NUMBER\n";
	/// let lang = compile(source).expect("compiles");
	/// lang.recognize("42").expect("recognizes");
	/// ```
	pub fn recognize(&self, text: &str) -> Result<(), RecognitionError> {
		let spec = self.lexical.as_ref().ok_or(RecognitionError::NoLexerSection)?;
		let scanner_plan =
			GlobalScannerPlan::build_default(spec).map_err(RecognitionError::ScannerGeneration)?;
		let mut scanner = GlobalScanner::new(text, &scanner_plan);
		self.parser.parse(&mut scanner).map_err(RecognitionError::Parse)
	}
}

// Manual `Debug`: the parser plan owns a compiled artifact without a `Debug`
// projection, so the handle reports its linkage evidence and whether a
// lexical specification is present.
impl std::fmt::Debug for LinkedLanguage {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("LinkedLanguage")
			.field("emitted_terminals", &self.emitted_terminals)
			.field("declared_terminals", &self.declared_terminals)
			.field("external_terminals", &self.external_terminals)
			.field("has_lexical_spec", &self.lexical.is_some())
			.finish_non_exhaustive()
	}
}

/// Construction-time error for the reusable text-recognition handle.
///
/// Both variants are build-time failures: the handle cannot be created, so no
/// input is ever attempted. Distinguished from `RecognitionError`, which is
/// the one-shot `recognize()` error and additionally carries target rejection
/// (which requires an already-built plan and some input).
#[derive(Debug)]
pub enum TextLanguageBuildError {
	/// The combined source itself did not compile: section structure, lexer
	/// front end, linkage, lowering, or parser generation refused it. The
	/// wrapped [`CombinedSourceError`] carries the front-end error with its
	/// original combined-source span.
	///
	/// Reachable only from the one-call [`TextLanguage::build_with`], which
	/// compiles the source as its first stage.
	/// [`LinkedLanguage::into_text_language`] cannot produce it — it receives an
	/// already compiled source — so a `match` over this variant is dead code for
	/// that route rather than a missing case.
	Source(CombinedSourceError),
	/// The combined source had no `lexer` section; raw-text recognition is
	/// unavailable. Use [`LinkedLanguage::parser`] with an externally supplied
	/// [`crate::pilot::types::TokenSource`] instead.
	NoLexerSection,
	/// Scanner generation failed: the lowered [`LexicalSpec`] is structurally
	/// valid source but violates the scanner language boundary (nullable rule,
	/// empty language, unresolved competition). The wrapped [`LexError`]
	/// identifies the offending rule and its authored provenance.
	ScannerGeneration(LexError),
}

impl std::fmt::Display for TextLanguageBuildError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			// `CombinedSourceError` is a structured value (a `kind` enum with
			// front-end spans), not a `std::error::Error`; it is rendered here the
			// same way `RecognitionError` renders a `ParseFailure`, and consumers
			// classify it by matching `kind` rather than by string.
			Self::Source(e) => write!(f, "source compilation: {e:?}"),
			Self::NoLexerSection => {
				write!(f, "no lexer section: use an external token source for recognition")
			}
			Self::ScannerGeneration(e) => write!(f, "scanner generation: {e}"),
		}
	}
}

impl std::error::Error for TextLanguageBuildError {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Self::ScannerGeneration(e) => Some(e),
			// Structured values matched by kind, as in `RecognitionError`.
			Self::Source(_) | Self::NoLexerSection => None,
		}
	}
}

/// Why a compiled text language could not be written out as its two deployable documents.
///
/// Both halves are the encoding refusals of the documents themselves; the pair adds no third
/// failure class. The pair is *not* re-checked for terminal-vocabulary compatibility here, and that
/// is deliberate: both documents come from one compilation, whose linkage and admissibility checks
/// already refused a lexer that cannot emit the grammar's terminals, so an encode-time re-check
/// would be an error variant no caller can act on. Compatibility is validated where the two
/// documents can actually disagree — independently replaced files meeting at
/// [`RuntimeLanguage::load`](crate::runtime::RuntimeLanguage::load), which refuses a scanner whose
/// vocabulary does not cover the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextLanguageArtifactError {
	/// The parser plan could not be encoded as a `PYGRUN` artifact.
	Plan(ParserBuildError),
	/// The scanner plan could not be encoded as a `PYGSAN` artifact.
	Scanner(ScannerArtifactError),
}

impl std::fmt::Display for TextLanguageArtifactError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			// `ParserBuildError` is a structured value (kind plus plan-local coordinates),
			// not a `std::error::Error`; it is rendered here the way `TextLanguageBuildError`
			// renders a front-end error, and consumers classify it by matching `kind`.
			Self::Plan(error) => write!(f, "parser artifact encoding: {error:?}"),
			Self::Scanner(error) => write!(f, "scanner artifact encoding: {error}"),
		}
	}
}

impl std::error::Error for TextLanguageArtifactError {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			// Structured value matched by kind, so it is not a `source`.
			Self::Plan(_) => None,
			Self::Scanner(error) => Some(error),
		}
	}
}

/// The durable raw-text compilation product for one combined language.
///
/// Constructed in one call by [`TextLanguage::build`] (or
/// [`TextLanguage::build_with`] when optional evidence is wanted), or in two
/// steps by [`LinkedLanguage::into_text_language`], which consumes an
/// intermediate `LinkedLanguage` the caller already holds — for its linkage
/// evidence or its host-token parser. Both routes reach the same compilation and
/// the same single scanner build; the one-call route exists so the ordinary task
/// does not have to name the intermediate owner. The product owns the compiled
/// [`ParserPlan`] (with authored roles and/or diagnostic entries when
/// those were requested) and a validated [`GlobalScannerPlan`] (built once here,
/// never rebuilt). It owns no `LexicalSpec` of its own and no reference to any
/// `LinkedLanguage`, so it can be moved, stored in a cache, and kept alive
/// without a self-referential lifetime; the specification the scanner plan was
/// compiled from stays inside that plan, reachable by nothing outside the crate.
///
/// Each [`recognize`](Self::recognize) call constructs only a [`GlobalScanner`]
/// over the input text and runs the owned parser — no scanner-plan construction,
/// no generator call per input.
///
/// # Reuse pattern
///
/// ```
/// use pyglot::source_environment::TextLanguage;
///
/// let source = "lexer\nNUMBER = [0-9]+ -> NUMBER\nparser\naxiom E\nE = NUMBER\n";
/// let text = TextLanguage::build(source).expect("one-time build");
/// for input in ["1", "2", "42", "100"] {
///     text.recognize(input).expect("parses");
/// }
/// ```
pub struct TextLanguage {
	parser: ParserPlan,
	scanner_plan: GlobalScannerPlan,
}

// Manual `Debug`: the scanner plan and parser plan own compiled artifacts
// without a public `Debug` projection; the product reports only its identity.
impl std::fmt::Debug for TextLanguage {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("TextLanguage").finish_non_exhaustive()
	}
}

impl TextLanguage {
	/// Compiles one combined source into the reusable raw-text product in one
	/// call: source sections, linkage, grammar lowering, parser generation and
	/// the validated scanner plan, with recognition-only evidence.
	///
	/// This is the ordinary entry point for a host that has a `.pyglot` source
	/// and wants to recognize text with it. It composes the same two
	/// authoritative operations the two-step route uses — [`compile_with`] with
	/// [`BuildOptions::default()`], then [`LinkedLanguage::into_text_language`]
	/// — so it is not a second builder: the executable plan and the scanner plan
	/// it returns are byte-for-byte the ones the two-step route produces for the
	/// same source and options (pinned by a test). Nothing is generated per
	/// input afterwards: each [`recognize`](Self::recognize) builds only a
	/// [`GlobalScanner`].
	///
	/// Use the two-step route instead when the intermediate owner is wanted on
	/// its own terms: `compile_with` keeps the [`LexicalSpec`], the emitted /
	/// declared / external terminal linkage evidence, and a `ParserPlan` usable
	/// with a host token source for a source with no `lexer` section — none of
	/// which the text product carries or can express.
	///
	/// # Errors
	///
	/// * [`TextLanguageBuildError::Source`] — the source did not compile
	///   (section structure, lexer front end, linkage, lowering, or parser
	///   generation; the wrapped error carries the original span).
	/// * [`TextLanguageBuildError::NoLexerSection`] — a parser-only source has
	///   no lexical rules, so no scanner is derivable and raw text cannot be
	///   recognized; compile it and parse with a host
	///   [`crate::pilot::types::TokenSource`] instead.
	/// * [`TextLanguageBuildError::ScannerGeneration`] — the lexical rules are
	///   valid source but violate the scanner boundary (nullable rule, empty
	///   language, unresolved competition); refused before any input is
	///   attempted.
	///
	/// ```
	/// use pyglot::source_environment::{TextLanguage, TextLanguageBuildError};
	///
	/// let text = TextLanguage::build("lexer\nNUMBER = [0-9]+ -> NUMBER\nparser\naxiom E\nE = NUMBER\n")
	///     .expect("recognizes text");
	/// assert!(text.recognize("42").is_ok());
	/// assert!(text.recognize("4x").is_err());
	///
	/// // A parser-only source stays a host-token language, refused by name.
	/// let refusal = TextLanguage::build("parser\naxiom E\nE = \"a\"\n").unwrap_err();
	/// assert!(matches!(refusal, TextLanguageBuildError::NoLexerSection));
	/// ```
	pub fn build(source: &str) -> Result<Self, TextLanguageBuildError> {
		Self::build_with(source, BuildOptions::default())
	}

	/// Compiles one combined source into the reusable raw-text product in one
	/// call, retaining the optional evidence selected by `options`.
	///
	/// Same compilation and same single scanner build as [`Self::build`]; the
	/// options only decide which optional projections the plan carries:
	///
	/// * [`BuildOptions::authored_roles`] — the product's
	///   [`ParserPlan::authored_roles`] is `Some`, so
	///   [`StructuralPlan::new`](crate::structural::StructuralPlan::new) picks
	///   the authored field schema up from the plan with no paired type.
	/// * [`BuildOptions::diagnostics`] — the product's
	///   [`diagnostic_entries`](Self::diagnostic_entries) carries the per-edge
	///   authored records.
	///
	/// Recognition is identical for all four option combinations (executed
	/// guarantee in the tests); the options change retained evidence and its
	/// construction cost, not the accepted language. The options are applied inside
	/// that one compilation: the validated snapshot and the lowering they read are
	/// consumed there, so evidence this call did not retain cannot be recovered from
	/// the product afterwards — asking for it here is the only way to get it. A
	/// lexical specification would not change that: what the text product holds is
	/// the compiled [`GlobalScannerPlan`] (which keeps its own specification
	/// internally, for scanning), and the linked [`LexicalSpec`] with the
	/// emitted-terminal linkage stays on the two-step [`LinkedLanguage`].
	///
	/// # Errors
	///
	/// Exactly as [`Self::build`].
	///
	/// ```
	/// use pyglot::source_environment::{BuildOptions, TextLanguage};
	///
	/// let source = "lexer\nNUMBER = [0-9]+ -> NUMBER\nWS = [\\x20]+ -> skip\n\
	///     parser\naxiom Pair\nPair = @left NUMBER @right NUMBER\n";
	/// let evidence = BuildOptions { authored_roles: true, diagnostics: true };
	/// let text = TextLanguage::build_with(source, evidence).expect("compiles with evidence");
	/// assert!(text.parser().authored_roles().is_some());
	/// assert!(!text.diagnostic_entries().is_empty());
	/// assert!(text.recognize("1 2").is_ok());
	/// ```
	pub fn build_with(source: &str, options: BuildOptions) -> Result<Self, TextLanguageBuildError> {
		compile_with(source, options).map_err(TextLanguageBuildError::Source)?.into_text_language()
	}

	/// The compiled parser plan. Use this for structural pairing:
	/// `StructuralPlan::new(text_language.parser())` picks up authored roles
	/// automatically when the plan was compiled with
	/// [`BuildOptions::authored_roles`] set.
	///
	/// [`BuildOptions::authored_roles`]: BuildOptions::authored_roles
	pub fn parser(&self) -> &ParserPlan { &self.parser }

	/// The validated scanner plan. Pass to [`StructuralDocument::parse`](crate::structural::StructuralDocument::parse) alongside
	/// a [`StructuralPlan`](crate::structural::StructuralPlan) for structural
	/// observation, or to [`GlobalScanner::new`] for token-stream access.
	pub fn scanner_plan(&self) -> &GlobalScannerPlan { &self.scanner_plan }

	/// Authored diagnostic records carried by the parser plan. Returns an empty
	/// slice when the language was compiled without [`BuildOptions::diagnostics`].
	///
	/// [`BuildOptions::diagnostics`]: BuildOptions::diagnostics
	pub fn diagnostic_entries(&self) -> &[crate::runtime::ProjectionEntry] {
		self.parser.diagnostic_entries()
	}

	/// Recognizes one input: constructs a [`GlobalScanner`] over `text` using
	/// the already-built plan and runs the owned parser. No scanner plan is
	/// built here; no generator is called.
	///
	/// Returns the parser's [`ParseFailure`] if the scanner-and-parser pair
	/// rejects the input. Because the scanner is already validated, there is no
	/// scanner-generation variant here — those failures were excluded at
	/// product construction.
	pub fn recognize(&self, text: &str) -> Result<(), ParseFailure> {
		let mut scanner = GlobalScanner::new(text, &self.scanner_plan);
		self.parser.parse(&mut scanner)
	}

	/// Writes this product out as the two documents a generator-free target deploys: the `PYGRUN`
	/// parser envelope and the `PYGSAN` scanner envelope.
	///
	/// This is the host half of deployed text recognition, the counterpart of
	/// [`RuntimeLanguage`](crate::runtime::RuntimeLanguage). Two documents rather than one
	/// container, because the two are produced by different semantic operations, versioned
	/// independently and replaced independently, and the parser envelope's optional second section
	/// is already spoken for by the diagnostic sidecar
	/// ([`ParserPlan::runtime_artifact_bytes_with_diagnostics`]): a host that built diagnostic
	/// evidence pairs *that* encoding with the same scanner bytes and loads the two-section envelope
	/// through the same [`RuntimeLanguage::load`](crate::runtime::RuntimeLanguage::load) call, since
	/// evidence travels with the plan it describes. Nothing here is per input: the pair is written
	/// once and each deployed recognition then decodes nothing.
	///
	/// The scanner document is the *self-checked* encoding —
	/// [`GlobalScannerPlan::runtime_artifact_bytes`] re-decodes what it encoded before returning it,
	/// so bytes handed back here already round-tripped once.
	///
	/// # Errors
	///
	/// [`TextLanguageArtifactError::Plan`] or [`TextLanguageArtifactError::Scanner`] if either
	/// document cannot be encoded. A product this call built always recognizes on the host; the
	/// deployment claim is that the same language recognizes there without the generator.
	///
	/// ```
	/// use pyglot::runtime::RuntimeLanguage;
	/// use pyglot::source_environment::TextLanguage;
	///
	/// let source = "lexer\nNUMBER = [0-9]+ -> NUMBER\nWS = [ \\t]+ -> skip\n\
	///     parser\naxiom Pair\nPair = NUMBER NUMBER\n";
	/// let authored = TextLanguage::build(source).expect("one-time host compilation");
	/// let (plan_bytes, scanner_bytes) =
	///     authored.runtime_artifact_pair().expect("two deployable documents");
	/// let deployed = RuntimeLanguage::load(&plan_bytes, &scanner_bytes).expect("deploys");
	/// for input in ["1 2", "42 7", "  8 9 "] {
	///     assert_eq!(authored.recognize(input).is_ok(), deployed.recognize(input).is_ok());
	/// }
	/// assert!(deployed.recognize("42 x").is_err());
	/// ```
	pub fn runtime_artifact_pair(&self) -> Result<(Vec<u8>, Vec<u8>), TextLanguageArtifactError> {
		let plan = self.parser.runtime_artifact_bytes().map_err(TextLanguageArtifactError::Plan)?;
		let scanner =
			self.scanner_plan.runtime_artifact_bytes().map_err(TextLanguageArtifactError::Scanner)?;
		Ok((plan, scanner))
	}
}

/// Error from raw-text recognition through a [`LinkedLanguage`].
///
/// Distinguishes the two generation stages that can fail: scanner generation
/// (the lexical spec is valid source but produces a non-executable scanner)
/// and target recognition (the scanner produced a token stream the parser
/// rejected). A combined source with no lexer section cannot recognize raw
/// text; use [`LinkedLanguage::parser`] with a host token source instead.
#[derive(Debug)]
pub enum RecognitionError {
	/// The combined source had no `lexer` section; raw-text recognition is
	/// unavailable. Parse via [`LinkedLanguage::parser`] with an externally
	/// supplied [`crate::pilot::types::TokenSource`] instead.
	NoLexerSection,
	/// Scanner generation failed: the lowered [`LexicalSpec`] is structurally
	/// valid source but violates the scanner language boundary (nullable rule,
	/// empty language, unresolved competition). The wrapped [`LexError`] identifies
	/// the offending rule and its authored provenance.
	ScannerGeneration(LexError),
	/// The scanner and parser together rejected the input. The wrapped
	/// [`ParseFailure`] carries kinds including unexpected token, early
	/// end-of-input, and lexical failure surfaced mid-parse.
	Parse(ParseFailure),
}

impl std::fmt::Display for RecognitionError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::NoLexerSection => {
				write!(f, "no lexer section: use an external token source for recognition")
			}
			Self::ScannerGeneration(e) => write!(f, "scanner generation: {e}"),
			Self::Parse(e) => write!(f, "parse failure: {e:?}"),
		}
	}
}

impl std::error::Error for RecognitionError {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Self::ScannerGeneration(e) => Some(e),
			// ParseFailure is a structured value (not a std::error::Error); the
			// Display impl above renders it.
			Self::Parse(_) | Self::NoLexerSection => None,
		}
	}
}

/// Compiles one combined `.pyglot` source into a linked language.
///
/// The source must carry at least a `parser` section (a lexer-only combined
/// source is a scanner-only unit — see the module documentation). Elaboration
/// proceeds in four stages: split the source into located sections; parse the
/// `lexer` section through the lexer-source front end into a lowered
/// specification plus emission evidence; build the resolved visible terminal
/// environment (emitted plus declared terminals); and parse/resolve/lower the
/// `parser` section against that environment, then build the parser plan.
///
/// Semantic content is exactly the union of the two dedicated front ends':
/// the same lexical rules, the same grammar resolution, the same lowering. The
/// combined environment adds only the linkage the two domains share.
///
/// Recognition-only convenience equivalent to
/// `compile_with(source, BuildOptions::default())`.
pub fn compile(source: &str) -> Result<LinkedLanguage, CombinedSourceError> {
	compile_with(source, BuildOptions::default())
}

/// Compiles one combined source and composes the selected optional evidence
/// from the same validated snapshot and lowering used for the parser plan.
///
/// This is the primary entry point for combined-source compilation. The
/// `options` control which optional projections are built and retained:
///
/// - [`BuildOptions::authored_roles`]: calls `grammar_source::prepare_roles`
///   (which needs the `validated` and `lowered` snapshots before they are
///   consumed by `from_lowered`) and embeds the result inside the `ParserPlan`.
///   `StructuralPlan::new(&parser)` then carries authored field metadata without
///   a separate paired type.
///
/// - [`BuildOptions::diagnostics`]: passes `with_diagnostics: true` to
///   `from_lowered`, retaining the per-edge `ProjectionEntry` records inside the
///   parser artifact. Unlike the standalone `build_with_diagnostics` constructor,
///   the lowering is already computed when `from_lowered` is called; opting in
///   here costs one walk of the already-lowered companion and the ~16 B/entry
///   record vector, not a second lowering pass.
///
/// Recognition behavior is identical for all four `BuildOptions` combinations;
/// the executed guarantee — all four produce byte-identical `runtime_artifact_bytes`
/// — lives in the tests.
///
/// ```
/// use pyglot::source_environment::{compile_with, BuildOptions};
///
/// let source = "lexer\nNUMBER = [0-9]+ -> NUMBER\nparser\naxiom Pair\nPair = @left NUMBER @right NUMBER\n";
/// let with_evidence = BuildOptions { authored_roles: true, diagnostics: true };
/// let lang = compile_with(source, with_evidence).expect("compiles");
/// assert!(lang.parser().authored_roles().is_some());
/// assert!(!lang.source_diagnostics().is_empty());
/// ```
pub fn compile_with(
	source: &str,
	options: BuildOptions,
) -> Result<LinkedLanguage, CombinedSourceError> {
	let sections = split_sections(source)?;
	let parser_section =
		sections.iter().find(|section| section.kind == SectionKind::Parser).ok_or_else(|| {
			// split_sections guarantees at least one section, so a source
			// without a parser section necessarily has a lexer section whose
			// header the diagnostic can point at.
			let lexer_header = sections
				.iter()
				.find(|section| section.kind == SectionKind::Lexer)
				.expect("a section without a parser must be a lexer section")
				.header_span;
			CombinedSourceError { kind: CombinedSourceErrorKind::MissingParserSection(lexer_header) }
		})?;

	// Stage: lexer section (optional) — lowered specification plus emission
	// evidence, in original combined-source coordinates.
	let mut lexical = None;
	let mut linked = None;
	let mut emitted_terminals = Vec::new();
	if let Some(section) = sections.iter().find(|section| section.kind == SectionKind::Lexer) {
		let output =
			crate::lexer_source::parse_section(&source[section.content.clone()], section.content.start)
				.map_err(|error| CombinedSourceError { kind: CombinedSourceErrorKind::Lexical(error) })?;
		let emissions: Vec<(String, EmittedTerminal)> = output
			.emissions
			.iter()
			.map(|evidence| {
				(
					evidence.terminal.clone(),
					// Domain boundary: lexer-source evidence spans convert to
					// grammar-source spans; both address the same original
					// combined-source bytes, so the conversion is exact.
					EmittedTerminal {
						rule_name: evidence.rule_name.clone(),
						rule_span: crate::grammar_source::Span {
							start: evidence.rule_span.start,
							end: evidence.rule_span.end,
						},
					},
				)
			})
			.collect();
		for evidence in &output.emissions {
			if !emitted_terminals.contains(&evidence.terminal) {
				emitted_terminals.push(evidence.terminal.clone());
			}
		}
		linked = Some(LinkedTerminals::new(emissions));
		lexical = Some(output.spec);
	}

	// Stage: parser section — resolved against the visible terminal environment
	// (emitted terminals when a lexer section is present; unlinked otherwise,
	// where bare literals remain external terminal identities).
	let validated = parse_and_resolve_section(
		&source[parser_section.content.clone()],
		parser_section.content.start,
		linked.as_ref(),
	)
	.map_err(|error| CombinedSourceError { kind: CombinedSourceErrorKind::Parser(error) })?;
	let lowered = lower(&validated).map_err(|error| CombinedSourceError {
		kind: CombinedSourceErrorKind::Build(map_lowering_failure(error)),
	})?;
	// Prepare the authored role projection from the same validated snapshot and
	// lowering that will be consumed by the parser plan. This must precede
	// `from_lowered`, which takes `lowered` by value.
	let role_projection = options.authored_roles.then(|| prepare_roles(&validated, &lowered));
	// The plan keeps the whole combined source as its grammar-source text: the
	// parser section's spans are already combined-source coordinates, so any
	// diagnostic rendered against this text addresses the original file.
	let plan = ParserPlan::from_lowered(lowered, options.diagnostics, source, role_projection)
		.map_err(|error| CombinedSourceError { kind: CombinedSourceErrorKind::Build(error) })?;

	let declared_terminals: Vec<String> =
		validated.named_terminals.iter().map(|terminal| terminal.name.clone()).collect();
	// External terminals: declaration fact only (declared minus emitted). This
	// says nothing about whether a specific input will fail — an alternative
	// grammar branch can accept without requiring the external terminal. When
	// the parser does require one at a byte not covered by any emitting rule,
	// the scanner reports no token and the failure surfaces as LexicalFailure;
	// when another rule covers the byte, the scanner succeeds and the failure
	// surfaces as UnexpectedToken. See `LinkedLanguage::external_terminals()`
	// for the full three-facts documentation.
	let external_terminals: Vec<String> =
		declared_terminals.iter().filter(|name| !emitted_terminals.contains(name)).cloned().collect();
	Ok(LinkedLanguage {
		parser: plan,
		lexical,
		emitted_terminals,
		declared_terminals,
		external_terminals,
	})
}

/// Which declaration domain a section introduces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SectionKind {
	Lexer,
	Parser,
}

impl SectionKind {
	fn word(self) -> &'static str {
		match self {
			Self::Lexer => "lexer",
			Self::Parser => "parser",
		}
	}
}

/// One located section of a combined source.
#[derive(Debug)]
struct Section {
	kind: SectionKind,
	/// Span of the header word (`lexer`/`parser`) at column 0.
	header_span: Span,
	/// Byte range of the section's declaration content: after the header line's
	/// terminator, up to the next header line or end of source. Trailing blank
	/// lines and comments before the next header belong to this section; both
	/// front ends skip them.
	content: Range<usize>,
}

/// Splits a combined source into located sections and validates its structure.
///
/// A header is a bare `lexer`/`parser` word at column 0, optionally followed by
/// horizontal whitespace and then end-of-line or a `#` comment. Lines are
/// delimited by the shared logical-line model ([`crate::logical_lines`]):
/// every supported logical terminator (LF, VT, FF, CR, NEL, LS, PS, with CRLF
/// coalesced into one boundary) ends a header line, so section shape does not
/// depend on the container's line endings. A line that merely starts with one
/// of the words (a rule declaration such as `lexer = ...`) is ordinary content,
/// not a header. Declaration content before the first header is refused, as is
/// a repeated section of one domain; a source with no header at all is refused.
fn split_sections(source: &str) -> Result<Vec<Section>, CombinedSourceError> {
	struct Header {
		kind: SectionKind,
		word_span: Span,
		/// Byte offset of the header line's start (column 0).
		line_start: usize,
		/// Byte just past the header line's terminator: the content start.
		content_start: usize,
	}
	let mut headers: Vec<Header> = Vec::new();
	let mut seen = [false; 2];
	let mut preamble_content: Option<Span> = None;
	// One shared iterator owns the line shape: a header is recognized on any
	// logically terminated line, and the header line's terminator is consumed
	// wholesale (CRLF stays one boundary), so the section content starts
	// exactly past it. The iterator's always-emitted final remainder also
	// carries an unterminated last header line, as the previous byte scan did.
	for line in crate::logical_lines::logical_lines(source) {
		let text = &source[line.start..line.content_end];
		match header_kind(text) {
			Some(kind) => {
				let slot = match kind {
					SectionKind::Lexer => 0,
					SectionKind::Parser => 1,
				};
				if seen[slot] {
					return Err(CombinedSourceError {
						kind: CombinedSourceErrorKind::DuplicateSection(
							kind.word(),
							Span::new(line.start, line.start + kind.word().len()),
						),
					});
				}
				seen[slot] = true;
				headers.push(Header {
					kind,
					word_span: Span::new(line.start, line.start + kind.word().len()),
					line_start: line.start,
					content_start: line.next_start,
				});
			}
			None => {
				// Before the first header, only blank lines and comments may
				// appear; declaration content there has no section to belong to.
				if headers.is_empty() && has_declared_content(text) {
					preamble_content.get_or_insert_with(|| Span::new(line.start, line.content_end));
				}
			}
		}
	}
	if let Some(span) = preamble_content {
		return Err(CombinedSourceError {
			kind: CombinedSourceErrorKind::DeclarationBeforeSectionMarker(span),
		});
	}
	if headers.is_empty() {
		return Err(CombinedSourceError { kind: CombinedSourceErrorKind::MissingSectionMarker });
	}

	let mut sections = Vec::with_capacity(headers.len());
	for (index, header) in headers.iter().enumerate() {
		// Content ends at the next header line's start (or EOF): the header
		// line itself belongs to the next section, never to this one.
		let content_end = headers.get(index + 1).map(|next| next.line_start).unwrap_or(source.len());
		sections.push(Section {
			kind: header.kind,
			header_span: header.word_span,
			content: header.content_start..content_end,
		});
	}
	Ok(sections)
}

/// Recognizes a section header line: a bare `lexer`/`parser` word at column 0,
/// optionally followed by horizontal whitespace and then end-of-line or a `#`
/// comment. Leading whitespace disqualifies (the word is not at column 0), and
/// any other trailing content disqualifies (a rule declaration such as
/// `lexer = ...`).
fn header_kind(line: &str) -> Option<SectionKind> {
	for (word, kind) in [("lexer", SectionKind::Lexer), ("parser", SectionKind::Parser)] {
		if let Some(rest) = line.strip_prefix(word) {
			let rest = rest.trim_start_matches([' ', '\t']);
			if rest.is_empty() || rest.starts_with('#') {
				return Some(kind);
			}
		}
	}
	None
}

/// Whether a line carries declaration content (as opposed to being blank or a
/// pure comment), for the before-first-header check.
fn has_declared_content(line: &str) -> bool {
	let trimmed = line.trim_start();
	!trimmed.is_empty() && !trimmed.starts_with('#')
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn header_recognition_requires_column_zero_and_bare_word() {
		assert_eq!(header_kind("lexer"), Some(SectionKind::Lexer));
		assert_eq!(header_kind("parser"), Some(SectionKind::Parser));
		assert_eq!(header_kind("lexer   "), Some(SectionKind::Lexer));
		assert_eq!(header_kind("parser # declarations"), Some(SectionKind::Parser));
		assert_eq!(header_kind("lexer#c"), Some(SectionKind::Lexer));
		// Not headers: leading whitespace, trailing content, longer words.
		assert_eq!(header_kind(" lexer"), None);
		assert_eq!(header_kind("\tlexer"), None);
		assert_eq!(header_kind("lexer = NUMBER"), None);
		assert_eq!(header_kind("lexerx"), None);
		assert_eq!(header_kind("#lexer"), None);
		assert_eq!(header_kind("Parser"), None);
	}

	#[test]
	fn blank_and_comment_lines_carry_no_content() {
		assert!(!has_declared_content(""));
		assert!(!has_declared_content("   "));
		assert!(!has_declared_content("\t"));
		assert!(!has_declared_content("# comment"));
		assert!(!has_declared_content("   # comment"));
		assert!(has_declared_content("NUMBER = [0-9]+"));
		assert!(has_declared_content("axiom E"));
	}

	#[test]
	fn sections_keep_original_coordinates_and_skip_preamble_comments() {
		let source = "# a preamble comment\n\nlexer\nNUMBER = [0-9]+;\nparser\naxiom E;\nE = NUMBER;\n";
		let sections = split_sections(source).expect("structure must split");
		assert_eq!(sections.len(), 2);
		assert_eq!(sections[0].kind, SectionKind::Lexer);
		assert_eq!(sections[1].kind, SectionKind::Parser);
		// Content slices address the original source: the lexer content starts
		// just after the `lexer` header line and ends at the `parser` header.
		assert_eq!(&source[sections[0].content.clone()], "NUMBER = [0-9]+;\n");
		assert_eq!(&source[sections[1].content.clone()], "axiom E;\nE = NUMBER;\n");
		assert_eq!(&source[sections[0].header_span.start..sections[0].header_span.end], "lexer");
	}

	#[test]
	fn unmarked_and_premature_content_are_refused() {
		let err = split_sections("NUMBER = [0-9]+;\naxiom E;\n").unwrap_err();
		assert_eq!(err.kind, CombinedSourceErrorKind::DeclarationBeforeSectionMarker(Span::new(0, 16)));
		let err = split_sections("# only comments\n\n").unwrap_err();
		assert_eq!(err.kind, CombinedSourceErrorKind::MissingSectionMarker);
		let err = split_sections("").unwrap_err();
		assert_eq!(err.kind, CombinedSourceErrorKind::MissingSectionMarker);
	}

	#[test]
	fn repeated_sections_are_refused_at_the_duplicate_header() {
		let source =
			"lexer\nNUMBER = [0-9]+;\nlexer\nWORD = [a-z]+;\nparser\naxiom E;\nE = NUMBER | WORD;\n";
		let err = split_sections(source).unwrap_err();
		// The duplicate `lexer` header word starts at byte 23: after the first
		// header line (0..6) and the rule line including its newline (6..23).
		assert_eq!(err.kind, CombinedSourceErrorKind::DuplicateSection("lexer", Span::new(23, 28)));
	}

	#[test]
	fn adjacent_sections_have_empty_content() {
		let source = "lexer\nparser\naxiom E;\nE = \"a\";\n";
		let sections = split_sections(source).expect("structure must split");
		assert_eq!(sections.len(), 2);
		assert!(sections[0].content.is_empty());
		assert_eq!(&source[sections[1].content.clone()], "axiom E;\nE = \"a\";\n");
	}

	#[test]
	fn crlf_line_endings_terminate_headers() {
		let source = "lexer\r\nNUMBER = [0-9]+;\r\nparser\r\naxiom E;\r\nE = NUMBER;\r\n";
		let sections = split_sections(source).expect("structure must split");
		assert_eq!(sections.len(), 2);
		assert_eq!(&source[sections[0].content.clone()], "NUMBER = [0-9]+;\r\n");
		assert_eq!(&source[sections[1].content.clone()], "axiom E;\r\nE = NUMBER;\r\n");
	}

	#[test]
	fn a_header_spelling_inside_a_raw_regex_is_header_split_at_that_line() {
		// The documented combined-source limitation, pinned as exact frontier
		// behavior rather than compensated around. The shape:
		//
		// ```text
		// lexer
		// A = /a⏎
		// parser⏎        ← inside the opaque raw regex at lexer level
		// b/⏎
		// parser⏎        ← the actual section header
		// axiom S
		// S = A
		// ```
		//
		// The lexer-source lexer owns the opposite fact (pinned in
		// `lexer_source_frontend`'s tests): the raw regex swallows every
		// logical terminator, so the *declaration* is one rule whose pattern
		// spans lines. The splitter sees no lexeme ownership, so it ends the
		// lexer section at the inner `parser` line and honors it as the parser
		// header; the actual header below then fails `DuplicateSection` at its
		// own word span. This holds for every supported terminator with the
		// duplicate's offset scaled by the terminator's encoded width: the
		// line prefix `lexer⏎A = /a⏎parser⏎b/⏎` is 19 + 4·width bytes.
		for (term, width) in [
			("\n", 1usize),
			("\u{000B}", 1),
			("\u{000C}", 1),
			("\r", 1),
			("\r\n", 2),
			("\u{0085}", 2),
			("\u{2028}", 3),
			("\u{2029}", 3),
		] {
			let joined = |lines: &[&str]| -> String {
				let mut out = String::new();
				for line in lines {
					out.push_str(line);
					out.push_str(term);
				}
				out
			};
			let source = joined(&["lexer", "A = /a", "parser", "b/", "parser", "axiom S", "S = A"]);
			let err = split_sections(&source).expect_err("the second parser is a duplicate");
			let at = 19 + 4 * width;
			assert_eq!(
				err.kind,
				CombinedSourceErrorKind::DuplicateSection("parser", Span::new(at, at + 6)),
				"terminator {term:?}: the duplicate's span scales with the encoded width"
			);
			// The inner spelling really became the parser header: the lexer
			// section's content ends at that line, cutting the raw regex in
			// half — the mis-slice whose lexing consequence the next test
			// pins.
			let control = joined(&["lexer", "A = /a", "parser", "axiom S", "S = A"]);
			let sections = split_sections(&control).expect("one header per domain after the split");
			// `lexer⏎` is 5+width bytes and `A = /a⏎` is 6+width, so the
			// lexer section's content ends exactly where the inner header line
			// starts: offset 11 + 2·width.
			assert_eq!(
				&control[sections[0].content.clone()],
				&format!("A = /a{term}"),
				"terminator {term:?}: the lexer section ends at the header line inside the regex"
			);
			assert_eq!(sections[0].content.end, 11 + 2 * width, "terminator {term:?}");
			assert_eq!(
				&control[sections[1].content.clone()],
				&format!("axiom S{term}S = A{term}"),
				"terminator {term:?}"
			);
		}
	}

	#[test]
	fn a_multi_line_raw_regex_is_not_a_supported_combined_lexer_form() {
		// The lexing consequence of the line-shaped split: with the inner
		// `parser` line as the only parser header, the lexer section's slice
		// ends mid-regex and the lexer front end truthfully reports
		// `UnterminatedRegex` — for a regex the author did close two lines
		// later, in what is now another section's content. Misleading about
		// intent, exact about the frontier, and the reason the module
		// documentation refuses multi-line raw regex in a combined source.
		let lf_source = "lexer\nA = /a\nparser\nb/\naxiom S\nS = A\n";
		let err = compile(lf_source).expect_err("the mis-sliced lexer section cannot lex");
		let CombinedSourceErrorKind::Lexical(lex_error) = err.kind else {
			panic!("expected a lexer-section failure, got {err:?}");
		};
		assert_eq!(
			lex_error.kind,
			crate::lexer_source::LexerSourceErrorKind::UnterminatedRegex,
			"a regex closed inside the next section reads as unterminated in this one"
		);
		// The span runs from the opening slash to the end of the truncated
		// lexer-section slice, in combined-source coordinates: the slice
		// `A = /a⏎` ends at the fake header line's start.
		assert_eq!(
			lex_error.span,
			crate::lexer_source::Span { start: lf_source.find('/').unwrap(), end: 13 }
		);
		// The acceptance face of the frontier: a multi-line raw regex with no
		// header spelling on its continuation lines compiles end to end — the
		// opaque pattern really does span lines inside the section, the
		// emission links, and the generated scanner matches a lexeme that
		// itself contains the terminator (`a⏎b` recognizes; `ab`, the same
		// literals without it, is refused). The limitation is therefore the
		// header-spelling collision exactly, not a lowering or scanning
		// failure of multiline opaque patterns.
		for term in ["\n", "\u{000B}", "\u{000C}", "\r", "\r\n", "\u{0085}", "\u{2028}", "\u{2029}"] {
			let joined = |lines: &[&str]| -> String {
				let mut out = String::new();
				for line in lines {
					out.push_str(line);
					out.push_str(term);
				}
				out
			};
			let source = joined(&["lexer", "A = /a", "b/ -> A", "parser", "axiom S", "S = A"]);
			let language =
				compile(&source).unwrap_or_else(|e| panic!("terminator {term:?} must compile: {e:?}"));
			assert_eq!(language.emitted_terminals(), ["A"], "terminator {term:?}");
			let body = format!("a{term}b");
			language.recognize(&body).unwrap_or_else(|e| panic!("lexeme {body:?} must recognize: {e:?}"));
			let missing = language.recognize("ab");
			assert!(
				matches!(missing, Err(RecognitionError::Parse(_))),
				"terminator {term:?}: the terminator is pattern content, `ab` is not the lexeme"
			);
		}
	}

	#[test]
	fn indented_lexer_section_compiles_with_nested_group_layout() {
		// A combined source's section content is raw authored text: structural
		// indentation inside the lexer section is declaration/group layout, and
		// a group nested at depth one keeps its members one level deeper than
		// its own line. The section compiles end to end: the lowered lexical
		// spec carries the group's member rules in authored order, and the
		// group-level dominance expanded to the members' directed edges.
		let source = "lexer\n\tgroup Keywords\n\t\t\"if\"\n\t\t\"else\"\n\tNAME = [a-z]+\n\tKeywords > NAME\nparser\naxiom Statement\nStatement = \"if\" NAME;\n";
		let linked = compile(source).expect("the indented lexer section compiles");
		let spec = linked.lexical_spec().expect("the lexer section lowers");
		let names: Vec<&str> =
			spec.rules().iter().filter_map(|rule| rule.provenance.as_deref()).collect();
		assert_eq!(names, ["if", "else", "NAME"]);
		// `Keywords > NAME` expands to one edge per member: (if, NAME) and
		// (else, NAME).
		assert_eq!(spec.dominance().len(), 2);
	}
}
