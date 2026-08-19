//! Scanner-generation diagnostics.
//!
//! These errors are produced while constructing derived recognition/scanner
//! artifacts from a [`LexicalSpec`](crate::lex::spec::LexicalSpec). They are
//! distinct from runtime lexical failure: a validated `GlobalScannerPlan` should
//! not encounter lexical ambiguity at runtime, and a running [`GlobalScanner`]
//! reports a structured no-match instead.

use std::fmt;

use crate::lex::spec::LexicalRuleId;

/// A rule-scoped regex/analysis problem.
///
/// `rule` is `None` only when the diagnostic is not attributable to a single
/// authored rule, for example a whole-plan resource-limit failure while
/// compiling the combined backend machine (any rule may be responsible) or an
/// empty specification.
#[derive(Clone, Debug)]
pub struct RegexDiagnostic {
	/// The authored rule this diagnostic concerns, if rule-scoped.
	pub rule: Option<LexicalRuleId>,
	/// Human-oriented description of the problem.
	pub message: String,
}

/// A rejected static lexical competition with a source-attributed witness.
#[derive(Clone, Debug)]
pub struct LexicalConflict {
	/// Shortest accepted byte string that makes the conflict observable as a
	/// maximal lexeme.
	pub witness: String,
	/// The conflicting authored rules accepting exactly `witness`.
	pub rules: Vec<LexicalRuleId>,
	/// The set that survived explicit dominance (undominated), when non-singleton.
	pub undominated: Vec<LexicalRuleId>,
	/// Relevant explicit dominance edges among the candidates.
	pub dominance_edges: Vec<(LexicalRuleId, LexicalRuleId)>,
}

/// A rule that can never be selected by a validated global plan.
#[derive(Clone, Debug)]
pub struct NeverSelected {
	pub rule: LexicalRuleId,
}

/// Structured generation errors from [`RecognizerPlan::compile`](crate::lex::recognizer::RecognizerPlan::compile)
/// and [`GlobalScannerPlan::build`](crate::lex::plan::GlobalScannerPlan::build).
#[derive(Clone, Debug)]
pub enum LexError {
	/// A regex could not be parsed or translated by the frontend.
	RegexParse { rule: Option<LexicalRuleId>, pattern: String, detail: String },
	/// A validated-out rule (nullable, non-UTF-8, look, non-greedy).
	Unsupported(RegexDiagnostic),
	/// A rule whose language is empty (useless, but not non-progressing).
	EmptyLanguage(RegexDiagnostic),
	/// Resource-limit exhaustion while compiling the backend machine.
	ResourceLimit(RegexDiagnostic),
	/// Static global lexical competition could not be resolved.
	Conflict(LexicalConflict),
}

fn fmt_rule(rule: &Option<LexicalRuleId>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
	match rule {
		Some(id) => write!(f, "rule {id:?}"),
		None => write!(f, "whole-plan"),
	}
}

impl fmt::Display for LexError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			LexError::RegexParse { rule, pattern, detail } => {
				fmt_rule(rule, f)?;
				write!(f, " regex {pattern:?}: {detail}")
			}
			LexError::Unsupported(d) => {
				fmt_rule(&d.rule, f)?;
				write!(f, ": {}", d.message)
			}
			LexError::EmptyLanguage(d) => {
				fmt_rule(&d.rule, f)?;
				write!(f, ": {}", d.message)
			}
			LexError::ResourceLimit(d) => {
				fmt_rule(&d.rule, f)?;
				write!(f, ": {}", d.message)
			}
			LexError::Conflict(c) => {
				write!(
					f,
					"lexical conflict on {witness:?} among {rules:?}",
					witness = c.witness,
					rules = c.rules
				)
			}
		}
	}
}

impl std::error::Error for LexError {}
