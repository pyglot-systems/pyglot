//! Authored textual lexer-definition frontend.
//!
//! A small generic source language for lexical definitions that lowers into the
//! existing programmatic [`LexicalSpec`] model. This is the authored-language
//! route for lexical definitions, analogous in role to the parser grammar-source
//! frontend for syntax.
//!
//! # Frontend pipeline
//!
//! The frontend is organized as a source-faithful frontend followed by an
//! explicit semantic lowering, so authored structure and coordinates survive
//! long enough to explain the lowering and to attribute diagnostics:
//!
//! ```text
//! authored lexer source
//!   -> tokenize                       (lexer)
//!   -> source-faithful snapshot       (parser/ast: declarations + expression
//!                                      occurrences, spans, occurrence identity,
//!                                      explicit grouping, declaration order)
//!   -> source-local validation        (parser: source namespaces, dominance
//!                                      operands, source syntax)
//!   -> explicit lowering              (lowering: source snapshot -> LexicalSpec)
//!   -> scanner-semantic validation    (GlobalScannerPlan::build_default)
//!   -> recognizer / scanner backend
//! ```
//!
//! `lexer_source::parse` is a convenience facade returning the semantic
//! [`LexicalSpec`]; internally it uses a richer source snapshot (`ast::SourceLexerSpec`)
//! and an explicit lowering step. The source
//! snapshot is deliberately not a large public AST API: source fidelity is
//! preserved where the semantic boundary needs it (grouping, occurrence
//! identity, spans, declaration order) and then lowered deliberately, rather
//! than parsing directly into whichever semantic shape is convenient.
//!
//! # Semantic ownership
//!
//! This frontend owns authored **source syntax and source-local name
//! resolution**: rule names, fragment names, the typed fragment/rule/dominance
//! namespaces, expression structure, dispositions, explicit dominance, source
//! spans, and source-to-semantic correspondence. Source-local resolution covers
//! namespaces and source references (duplicate rules/fragments, dominance
//! operands as scanner-rule references, equal spellings across namespaces).
//! It deliberately does **not** resolve *fragment references inside native
//! expressions*: `RegularExpression::Reference(name)` resolution against
//! definitions, unknown-definition and cycle diagnostics, and all
//! regular-language semantics are owned by `GlobalScannerPlan::build_default`
//! (the `crate::lex::regular::RegularResolver`). `lexer_source::parse()`
//! therefore does not reject an expression reference to a rule name; the
//! downstream semantic layer reports it as an unknown fragment, which is the
//! intended ownership split.
//!
//! The frontend likewise does **not** validate regex/scanner semantics: that is
//! the existing canonical responsibility of `GlobalScannerPlan::build_default`,
//! which rejects invalid, nullable, empty, look-around, non-UTF-8, or non-greedy
//! regexes, resolves and validates native named fragments, and detects
//! unresolved lexical competition. Do not duplicate that semantic validation
//! here merely to produce an earlier rejection — it would create a second regex
//! semantic owner.
//!
//! The semantic layers continue to own exact regular-language semantics,
//! fragment expansion, nullable/empty-language scanner progress rules, the raw
//! regex supported subset, HIR lowering, recognizer construction, maximal
//! munch, lexical competition, and explicit dominance semantics.
//!
//! # Declaration language
//!
//! ```text
//! # reusable named lexical fragment (never a scanner competitor)
//! fragment NAME = expression
//!
//! # emit parser terminal NAME (rule name sugar)
//! NAME = PATTERN
//! # emit parser terminal TERMINAL
//! NAME = PATTERN -> TERMINAL
//! # skip/trivia rule
//! NAME = PATTERN -> skip
//!
//! # explicit non-transitive lexical dominance
//! A > B
//! ```
//!
//! A lexer-source file is the declaration list directly; there is no enclosing
//! `lexer { ... }` wrapper. A logical newline normally separates complete
//! declarations. A semicolon is an explicit hard separator, allowing declarations
//! on the same line, and is also accepted after the final declaration. Horizontal
//! whitespace by itself never separates declarations. Declaration names, `=`,
//! dominance syntax, and the arrow's disposition remain together on their
//! respective lines; newline is not a generic token-by-token continuation
//! mechanism.
//!
//! `#` starts an ordinary line comment: trivia of the lexer-source
//! meta-language, consumed while reading the source and never emitted into the
//! returned [`LexicalSpec`] (it creates no [`crate::lex::LexicalRule`], consumes
//! no rule identity, and is not target skip/dominance/provenance). A comment
//! runs to the end of the line (before any Unicode newline); a `#` inside a
//! quoted literal, raw regex, or character class remains literal content.
//!
//! # Namespaces
//!
//! Reusable fragments and scanner-visible rules are distinct typed namespaces:
//! a fragment is referenced by name from expressions and is never a scanner
//! competitor, while a rule is a top-level scanner participant. Because the
//! namespaces are distinct, a fragment and a rule may legitimately share a
//! textual name without conflation: an expression reference resolves only in
//! the fragment namespace, and dominance operands resolve only in the rule
//! namespace. Duplicates within one namespace are source errors. Declaration
//! order is never lexical priority; dominance is explicit, directed, and
//! non-transitive.
//!
//! # Consuming patterns
//!
//! `fragment` is a reserved word: it is the fragment-declaration keyword and
//! cannot be used as a rule, fragment, or terminal name.
//! Other identifiers use the ASCII spelling `[A-Za-z_][A-Za-z0-9_]*`. `skip`
//! is contextual: outside an arrow disposition it is an ordinary identifier;
//! after `->` it denotes the skip disposition rather than a terminal name.
//!
//! A rule's consuming pattern (`PATTERN` above) is one of:
//!
//! - a whole-rule raw regex literal (`/[A-Za-z_][A-Za-z0-9_]*/`), which lowers
//!   to [`crate::lex::Pattern::Regex`] (the deliberately opaque
//!   interoperability/reference path);
//! - a native expression, which includes quoted literals, classes, references,
//!   sequence, alternation, postfix, and grouping. Every native rule RHS is
//!   uniformly a source `SourceExpression`; semantic lowering decides whether
//!   a lone exact literal specializes to the dedicated
//!   [`crate::lex::Pattern::Literal`] or stays [`crate::lex::Pattern::Regular`].
//!   Grouping is precedence-only source structure the semantic layer does not
//!   observe, so whether the author wrote `"a"` or `("a")` cannot change the
//!   lowered specialization: both lower to `Pattern::Literal`.
//!
//! A raw regex literal is delimited by unescaped `/`; a slash that should be
//! part of the pattern is written `\/` and is retained verbatim in the regex
//! source (e.g. `/a\/b/` denotes the pattern `a\/b`, which matches the literal
//! text `a/b`). A raw regex is a whole-rule pattern only: it cannot be combined
//! with native expression atoms, and it never appears inside a `fragment`.
//!
//! Every native expression, and every `fragment`,
//! lowers structurally to the Pyglot-owned [`crate::lex::regular::RegularExpression`]
//! model and are compiled directly to regex-syntax HIR without generating and
//! reparsing regex text. Rule identity (`NAME`), reusable fragment identity, and
//! emitted parser terminal identity may all differ (e.g. two rules `DEC` and
//! `HEX` both emitting `NUMBER`), and `skip` is an explicit disposition.
//!
//! # Native expression language
//!
//! The native expression language used by a rule RHS and by every `fragment` is:
//!
//! ```text
//! expression  := alternation
//! alternation := sequence ("|" sequence)*
//! sequence    := postfix+
//! postfix     := atom ("?" | "*" | "+")?
//! atom        := quoted_literal | class | IDENT | "(" expression ")"
//! class       := "[" "^"? element* "]"
//! element     := scalar | scalar "-" scalar
//! scalar      := bare_char | quoted_scalar
//! ```
//!
//! - a quoted literal is one exact UTF-8 string;
//! - a class is a union of Unicode scalar values and inclusive ranges, e.g.
//!   `[0-9a-fA-F_]` and `[" " \t \r \n]`; a `^` immediately after the opening
//!   `[` complements the class over the full scalar space, e.g. `[^\n]` matches
//!   any scalar except line feed;
//! - `IDENT` is an exact, case-sensitive reference to a reusable `fragment` name
//!   (never a rule name and never an implicit scanner competitor);
//! - juxtaposition is sequence, `|` is alternation, and `?`/`*`/`+` are postfix
//!   (zero-or-one, zero-or-more, one-or-more);
//! - parentheses group and affect precedence.
//!
//! Postfix binds tightest, then sequence, then alternation: `"a" | "b"*` is
//! `"a"` or (`"b"` repeated). At most one postfix operator applies per atom; a
//! second (e.g. `"a"*?`) is a source-syntax [`LexerSourceErrorKind::ChainedPostfix`]
//! error, matching the parser grammar-source frontend.
//!
//! A class `[` `]` is a single atom and must not contain a raw logical newline.
//! Inside a class, whitespace separates elements and a bare `-` is always the
//! range operator, so a literal space or hyphen is written as a quoted scalar
//! (`" "`, `"-"`). Bare `\X` escapes are supported for the common cases `\t`
//! `\n` `\r` `\\` `\"` `\]` `\[` `\-` `\^`, so a whitespace class is
//! `[" " \t \r \n]` and a literal leading caret is `[\^]`. A quoted scalar in a
//! class must decode to exactly one Unicode scalar and admits the same escapes
//! as a quoted literal. Reversed ranges are diagnosed by the semantic layer
//! (not here). An empty class `[]` lowers to the semantic empty language; it is
//! valid reusable structure, while a scanner rule that remains empty is rejected
//! by scanner-plan construction. A negated class `[^ ... ]` whose authored
//! ranges cover every scalar is likewise empty.
//!
//! # Newline continuation
//!
//! Within a rule RHS or a `fragment`, newlines continue the expression where its
//! structure earns it: after `=`, after `|`, inside `( )`, before a postfix
//! operator, and between sequence atoms when the next line does not begin a new
//! declaration (a `fragment` keyword, or an `IDENT` followed by `=` or `>`).
//! Declaration headers stay line-local; a sequence line that looks like a new
//! declaration header ends the current declaration.
//!
//! # Provenance and correspondence
//!
//! Semantic entities carry authored evidence across the lowering boundary: a
//! source rule's authored name is retained as [`crate::lex::LexicalRule`]
//! provenance, and a source fragment's authored name becomes its semantic
//! [`crate::lex::LexicalDefinition`] name. Native-expression diagnostics
//! therefore name the authored rule/fragment rather than only an opaque
//! snapshot-local id. An authored name is authored spelling evidence, distinct
//! from authored source span, from source-unit identity, and from the semantic
//! rule/fragment/terminal/backend identities; the source snapshot retains the
//! exact UTF-8 byte spans for source-local diagnostics.

mod ast;
mod lexer;
mod lowering;
mod parser;

use crate::lex::LexicalSpec;

use ast::SourceLexerSpec;

/// Half-open UTF-8 byte range `[start, end)` into lexer-source text.
///
/// Domain-distinct from grammar-source `Span` and target-input `TargetSpan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
	pub start: usize,
	pub end: usize,
}

impl crate::source_expr::ByteSpan for Span {
	fn span(start: usize, end: usize) -> Self { Self { start, end } }
	fn start(self) -> usize { self.start }
	fn end(self) -> usize { self.end }
}

/// Structured failure while parsing authored lexer source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexerSourceError {
	pub kind: LexerSourceErrorKind,
	pub span: Span,
}

/// Lexical, source-syntax, and source-resolution failure kinds for the
/// lexer-source frontend.
///
/// Scanner/regular-language semantic failures (invalid or nullable or empty
/// regexes, unknown or cyclic fragment references, reversed ranges, lexical
/// competition) are deliberately NOT produced here; they belong to
/// [`crate::lex::GlobalScannerPlan::build_default`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LexerSourceErrorKind {
	/// A character that is not valid lexer-source syntax.
	InvalidCharacter(char),
	ExpectedRuleName,
	/// A `fragment` declaration was not followed by a fragment name.
	ExpectedFragmentName,
	ExpectedEquals,
	/// A native expression (or non-literal/regex pattern) was expected.
	ExpectedExpression,
	ExpectedRightParen,
	/// A `|` was followed by no alternative.
	EmptyAlternative,
	/// A second postfix operator applied to an already-postfixed atom (e.g.
	/// `"a"*?`), matching the parser grammar-source frontend.
	ChainedPostfix,
	ExpectedSkipOrTerminal,
	/// A completed declaration was not followed by a logical newline,
	/// semicolon, or end of file.
	ExpectedDeclarationSeparator,
	UnterminatedString,
	UnterminatedRegex,
	/// A `[` character class had no closing `]`.
	UnterminatedClass,
	/// A raw logical newline appeared inside a quoted literal.
	NewlineInString,
	/// A raw logical newline appeared inside a `[ ... ]` character class.
	NewlineInClass,
	/// An escape sequence that is not in the supported set.
	UnsupportedEscape(char),
	/// A rule with this name was declared more than once (rule namespace).
	DuplicateRule(String),
	/// A reusable fragment with this name was declared more than once
	/// (fragment namespace).
	DuplicateFragment(String),
	/// A raw regex literal was combined with other pattern atoms or used where
	/// only a native expression is allowed.
	RawRegexInExpression,
	/// A bare scalar character that cannot be a character-class element.
	InvalidClass(char),
	/// A quoted scalar in a class did not decode to exactly one character.
	ClassScalarNotSingle,
	/// A dominance relation referenced a rule with this name that was never
	/// declared (at the exact authored occurrence of that name).
	UnknownRuleInDominance(String),
	/// A dominance relation declared a rule as dominating itself.
	SelfDominance(String),
}

/// Parses authored lexer-source text into the existing [`LexicalSpec`] semantic
/// model.
///
/// The returned [`LexicalSpec`] is semantically equivalent to what the
/// programmatic [`crate::lex::LexicalSpecBuilder`] API would produce for the
/// same rules and fragments (same order, patterns/expressions, emit/skip
/// dispositions, and explicit dominance), and in addition retains each authored
/// rule name as `LexicalRule` provenance so scanner-generation diagnostics can
/// identify the authored rule. The result is then compiled and validated by
/// [`crate::lex::GlobalScannerPlan::build_default`].
pub fn parse(source: &str) -> Result<LexicalSpec, LexerSourceError> {
	let tokens = lexer::lex(source)?;
	let snapshot: SourceLexerSpec = parser::Parser::new(&tokens).parse()?;
	Ok(lowering::lower(snapshot))
}
