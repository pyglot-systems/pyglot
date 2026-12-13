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
//! front ends, not duplicates: a scanner-only unit is [`lexer_source::parse`]
//! (which never requires an axiom), a parser-only unit with host-provided
//! terminals is [`ParserPlan::build`], and a combined source is this module's
//! [`compile`]. A parser-only combined source (no `lexer` section) compiles
//! with the unlinked projection: bare literals stay external terminal
//! identities for the host token stream. Concise notation elaborates to
//! existing semantics; nothing here is a second semantic authority.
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
//!   source is a scanner-only unit: use [`lexer_source::parse`], which needs
//!   no axiom.

use crate::grammar_source::EmittedTerminal;
use crate::grammar_source::{
	GrammarSourceError, LinkedTerminals, lower, parse_and_resolve_section,
};
use crate::lex::{GlobalScanner, GlobalScannerPlan, LexError, LexicalSpec};
use crate::lexer_source::LexerSourceError;
use crate::parser::{ParseFailure, ParserBuildError, ParserPlan, map_lowering_failure};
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
	/// For a one-shot raw-text recognition call, use [`LinkedLanguage::recognize`].
	pub fn scanner_plan(&self) -> Option<Result<GlobalScannerPlan, LexError>> {
		self.lexical.as_ref().map(GlobalScannerPlan::build_default)
	}

	/// Recognizes raw text end-to-end: lexes with the linked lexical
	/// specification and parses with the linked parser plan, in one call.
	///
	/// Internally builds a [`GlobalScannerPlan`] from the stored
	/// [`LexicalSpec`], creates a [`GlobalScanner`] over the input, and feeds
	/// it to [`ParserPlan::parse`](crate::parser::ParserPlan::parse). This is
	/// the straightforward raw-text recognition for the combined-language
	/// handle: one call, one error type, the full generation pipeline exercised.
	///
	/// Returns [`RecognitionError::NoLexerSection`] when the source had no lexer
	/// section (use [`LinkedLanguage::parser`] with an external token source).
	/// Returns [`RecognitionError::ScannerGeneration`] when the lexical spec
	/// violates the scanner boundary (nullable rule, empty language, conflict).
	/// Returns [`RecognitionError::Parse`] when the generated scanner and parser
	/// together reject the input: the wrapped [`ParseFailure`] carries kinds
	/// including unexpected token, early end-of-input, and lexical failure
	/// surfaced mid-parse (an input byte the scanner cannot match at the current
	/// position). Raw-text recognition does not yet distinguish an unmet
	/// external-token acquisition requirement from an ordinary lexical failure.
	///
	/// The scanner plan is rebuilt on each call. For repeated recognition of
	/// many inputs, build the plan once via [`scanner_plan`](Self::scanner_plan)
	/// and create a scanner per input:
	///
	/// ```
	/// use pyglot::lex::GlobalScanner;
	/// use pyglot::source_environment::compile;
	///
	/// let source = "lexer\nNUMBER = [0-9]+ -> NUMBER\nparser\naxiom E\nE = NUMBER\n";
	/// let lang = compile(source).expect("compiles");
	/// let plan = lang.scanner_plan().unwrap().expect("scanner builds");
	/// for input in ["1", "2", "42"] {
	///     let mut scanner = GlobalScanner::new(input, &plan);
	///     lang.parser().parse(&mut scanner).expect("parses");
	/// }
	/// ```
	pub fn recognize(&self, text: &str) -> Result<(), RecognitionError> {
		let spec = self.lexical.as_ref().ok_or(RecognitionError::NoLexerSection)?;
		let plan =
			GlobalScannerPlan::build_default(spec).map_err(RecognitionError::ScannerGeneration)?;
		let mut scanner = GlobalScanner::new(text, &plan);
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
			.field("has_lexical_spec", &self.lexical.is_some())
			.finish_non_exhaustive()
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
pub fn compile(source: &str) -> Result<LinkedLanguage, CombinedSourceError> {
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
	// The plan keeps the whole combined source as its grammar-source text: the
	// parser section's spans are already combined-source coordinates, so any
	// diagnostic rendered against this text addresses the original file.
	let plan = ParserPlan::from_lowered(lowered, false, source)
		.map_err(|error| CombinedSourceError { kind: CombinedSourceErrorKind::Build(error) })?;

	let declared_terminals =
		validated.named_terminals.iter().map(|terminal| terminal.name.clone()).collect();
	Ok(LinkedLanguage { parser: plan, lexical, emitted_terminals, declared_terminals })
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
