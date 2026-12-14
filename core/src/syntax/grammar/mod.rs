//! Source-faithful frontend for Pyglot grammar definitions.
//!
//! The frontend lexes, parses, and resolves restricted EBNF with quoted terminal
//! literals and declared named target terminals into one complete source snapshot
//! or one typed error with a half-open UTF-8
//! byte span. Validated source may subsequently be lowered transactionally into
//! `BasicGrammar` for the supported deterministic source-position subset.
//!
//! The representation is source-faithful: authored grouping, declaration
//! order, duplicate occurrences, spans, and reference provenance remain
//! observable until a later lowering phase.
//!
//! Lowering is direct over authored source rules and does not desugar EBNF
//! operators into helper source rules or synthetic source grammar structure.
//! Within lowering, each rule first becomes a source-position component
//! (structural relations with ordered causes, then a canonically ordered
//! finite component), before the grammar-specific determinism and
//! nullable-repetition gates and publication. Literal positions denote
//! terminal identities and rule-reference positions are atomic calls; this
//! label contract is the grammar instantiation of the component-compiler
//! label domain and is distinct from the local regular-expression semantics
//! of authored lexical expressions. The design discriminators for this layer
//! are pinned in `tests/component_discriminators.rs`.
//!
//! # Example
//!
//! ```text
//! axiom Expr
//! Expr = Term ("+" Term)*
//! Term = "number" | "(" Expr ")"
//! ```
//!
//! The frontend preserves authored grouping, alternatives, sequence, and
//! repetition nodes, assigns snapshot-local identities to every expression
//! occurrence, and resolves each `Term` and `Expr` reference to its source
//! declaration. Same-symbol branching that needs provenance-aware determinization
//! and structurally nullable repeated operands (under `*` and `+`) are rejected
//! during lowering. Parser end-of-input is control state rather than an authored
//! Grammar Graph symbol; EOF-like literal spellings remain ordinary terminals.
//!
//! # Syntax
//! ```text
//! grammar := NEWLINE* (declaration declaration-end NEWLINE*)* EOF
//! declaration := "axiom" IDENT
//!              | "terminal" IDENT
//!              | IDENT "=" expression
//! declaration-end := ";" | NEWLINE | &EOF
//! expression := alternative
//! alternative := sequence ("|" sequence)*
//! sequence := postfix+
//! postfix := atom ("?" | "*" | "+")?
//! atom := ("@" IDENT)? (IDENT | STRING) | "(" expression ")"
//! ```
//! Postfix binds tighter than sequence, which binds tighter than alternative.
//! `axiom` is ordinary identifier text: only the declaration-boundary prefix
//! `axiom IDENT` introduces the axiom directive, while `axiom = expression` is a
//! rule named `axiom`. Expression references always use identifiers, including
//! the word `axiom`. Identifiers in expressions are authored references that resolve to either
//! source rules or declared named target terminals; quoted strings are terminal
//! literals. Named terminal declarations introduce parser-facing terminal
//! identities; they do not define target-language lexing.
//! `+` denotes one-or-more and binds at the same postfix level as `?` and `*`.
//! An optional `@name` prefixes exactly one reference or quoted literal; the
//! label attaches before postfix application, so `@items Item*` marks the atomic
//! `Item` position inside the repetition. Labels may occur inside groups,
//! alternatives, and postfix expressions, but cannot label a composite group.
//! A role name is unique within its owning rule; repeated declarations are
//! rejected rather than silently merged. Role labels do not resolve as grammar
//! references and do not alter recognizer positions. The grammar-source frontend
//! has no editor-classification API; external editor/highlighting consumers must
//! classify `@name` themselves using this syntax contract.
//! A logical newline normally separates complete top-level declarations. A
//! semicolon is an explicit hard separator, allowing declarations on one line,
//! and may trail the final declaration. Horizontal whitespace alone is never a
//! declaration separator. Declaration headers themselves remain line-local.
//! Newlines continue RHS expression formatting: after
//! `=`, before a leading `|`, inside groups, around postfix operators, and in a
//! sequence whose next line does not look like a declaration header.
//!
//! # Lexical boundary
//! Source is UTF-8. Horizontal Unicode whitespace is skipped and logical
//! newlines are retained for layout. The newline set is LF, VT, FF, CR, NEL,
//! LINE SEPARATOR, and PARAGRAPH SEPARATOR; CRLF is one logical newline.
//! Identifiers are ASCII
//! `[A-Za-z_][A-Za-z0-9_]*`. Strings allow unescaped UTF-8 scalar values except
//! raw quote, backslash, and logical newline; their only escapes are `\"`, `\\`,
//! `\n`, `\r`, and `\t`. A `#` starts an ordinary line comment (source trivia, not a
//! token) that runs to the end of the line before any Unicode newline; a `#`
//! inside a quoted string remains literal string content. Comments do not
//! participate in grammar identity or spans; original-source byte coordinates
//! remain authoritative.
//! Identifier capitalization has no syntactic category meaning. Rule and named
//! terminal references are classified only by explicit declarations and exact,
//! case-sensitive name resolution.
//!
//! # Identity and completion
//! Spans are half-open source byte ranges. Rule and occurrence IDs are
//! snapshot-local, and equal-valued occurrences remain distinct; their numeric
//! values are not persistent across edits or parser versions. Grouping remains
//! explicit. A successful result has one resolved axiom and every authored
//! reference resolves to either a source rule or a declared named target terminal;
//! failure returns no partial snapshot.
//!
//! # Deliberate exclusions
//! No explicit epsilon syntax, actions, recovery, imports, macros,
//! machine normalization, or target-language lexing is present.

/// `ast`, `candidate`, `publish`, `resolve` and `span` below are crate-visible
/// rather than frontend-private because the authored-role bridge
/// (`crate::roles::grammar`) compiles `@role` labels against this frontend's
/// resolved and lowered states. Widening them to `pub` would expose frontend
/// internals that are not a supported API.
pub(crate) mod ast;
pub(crate) mod candidate;
mod error;
mod lexer;
mod lexer_generated;
mod lowering;
mod parser;
mod positions;
mod projection;
pub(crate) mod publish;
pub(crate) mod resolve;
mod semantics;
mod source_pilot;
pub(crate) mod span;

pub(crate) use lowering::LoweringFailure;
pub(crate) use projection::{authored_occurrence_counts, authored_records};
pub(crate) use publish::LoweredGrammar;
pub(crate) use resolve::{EmittedTerminal, LinkedTerminals};
pub(crate) use source_pilot::build_source_elr_1;

pub use error::{GrammarSourceError, GrammarSourceErrorKind};
pub use span::Span;

/// Crate-internal grammar-source parsing and resolution entry point.
pub(crate) fn parse_and_resolve(
	source: &str,
) -> Result<resolve::ValidatedGrammarSource, error::GrammarSourceError> {
	parser::parse_and_resolve(source)
}

/// Crate-internal entry for one `parser` section of a combined source: parses
/// and resolves the slice with every span in combined-source coordinates
/// (`base` is the slice's offset there), resolving references against the
/// resolved visible terminal environment. `linked` carries the `lexer`
/// section's emission environment, or `None` for a parser-only section where
/// literals remain external terminal identities.
pub(crate) fn parse_and_resolve_section(
	source: &str,
	base: usize,
	linked: Option<&resolve::LinkedTerminals>,
) -> Result<resolve::ValidatedGrammarSource, error::GrammarSourceError> {
	parser::parse_and_resolve_linked(lexer::SectionLexer::new(source, base), linked)
}

/// Lowers a validated grammar while retaining its source-evidence companion.
///
/// Detailed lowering evidence remains inside the grammar-source subsystem.
/// The crate-facing projection preserves actionable authored source coordinates
/// and distinguishes capability/resource failures from internal contradictions.
pub(crate) fn lower(
	source: &resolve::ValidatedGrammarSource,
) -> Result<LoweredGrammar, LoweringFailure> {
	publish::lower(source).map_err(LoweringFailure::from)
}

/// Compiles the opt-in role projection from the exact authored snapshot and
/// graph lowering already paired by parser construction.
pub(crate) fn prepare_roles(
	source: &resolve::ValidatedGrammarSource,
	lowered: &LoweredGrammar,
) -> crate::roles::RoleProjectionPlan {
	crate::roles::grammar::prepare(source, lowered)
}

#[cfg(test)]
mod tests;
