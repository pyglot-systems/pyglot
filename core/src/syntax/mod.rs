//! Authored source text: the combined `.pyglot` environment and its two frontends.
//!
//! This module owns one question — *how does text a language author wrote become
//! the validated inputs of recognition?* — and answers it for three source
//! surfaces that share the line model, the coordinate algebra and the expression
//! layer:
//!
//! * [`environment`] is the combined source: one `.pyglot` file with an optional
//!   `lexer` section and a `parser` section, compiled to a [`TextLanguage`] (or,
//!   for a caller who wants the halves separately, a [`LinkedLanguage`]). It is a
//!   projection over the two frontends below with emitted-terminal linkage
//!   resolved once, not a third description language and not a third lowering.
//! * [`grammar`] is the source-faithful grammar frontend: restricted EBNF with
//!   quoted terminal literals and declared named terminals, lowered
//!   transactionally into the graph the pilot consumes.
//! * [`lexer`] is the authored lexer frontend: `.lex` definitions lowered into the
//!   same [`LexicalSpec`](crate::lexer::LexicalSpec) model the programmatic
//!   builder produces.
//!
//! These are conveniences over the same semantic authorities a programmatic
//! caller may drive directly — `ParserPlan::from_grammar`, `LexicalSpec::builder`,
//! `GlobalScannerPlan::build` — so nothing below is a prerequisite for using the
//! library, and nothing here re-decides a lexical or recognition rule: the
//! frontends parse, resolve and lower, and the lexical and parser domains own
//! validation and execution. The distinct states stay distinct: a source snapshot
//! (authored structure, spans, declaration order) is not the lowered net, the
//! lowered net is not a validated plan, and a validated plan is not a deployed
//! artifact.
//!
//! All of this is the `generator` capability: the recognizer executes artifacts
//! and never compiles text, so none of these items exist in a
//! `default-features = false` build.

pub mod environment;
pub mod grammar;
pub mod lexer;

// The combined environment is the ordinary entry point for a text language, so its
// vocabulary is reachable from the domain root without naming the submodule twice.
pub use environment::{
	BuildOptions, CombinedSourceError, CombinedSourceErrorKind, LinkedLanguage, RecognitionError,
	Span, TextLanguage, TextLanguageArtifactError, TextLanguageBuildError, compile, compile_with,
};
