//! Scanner-generation diagnostics.
//!
//! These errors are produced while constructing derived recognition/scanner
//! artifacts from a [`LexicalSpec`](crate::lexer::spec::LexicalSpec). They are
//! distinct from runtime lexical failure: a validated `GlobalScannerPlan` should
//! not encounter lexical ambiguity at runtime, and a running
//! [`GlobalScanner`](crate::lexer::scanner::GlobalScanner)
//! reports a structured no-match instead.
//!
//! Rule-scoped diagnostics (`Unsupported`, `EmptyLanguage`, `RegexParse`) are
//! attributed to exactly one authored [`LexicalRuleId`]. Native-expression
//! diagnostics identify either a rule or a separate named definition.
//! Plan-scoped diagnostics (`EmptySpecification`, `ResourceLimit`, `Backend`)
//! are not attributable to a single rule: the combined backend machine is built
//! from the whole specification.

use std::fmt;

use crate::lexer::regular::UnicodePropertyQuery;
use crate::lexer::spec::{LexicalDefinitionId, LexicalRuleId};

/// The semantic expression whose validation failed.
///
/// The label makes a native-expression diagnostic identify the authored name
/// when one exists: for a scanner rule the optional provenance is the authored
/// rule name (absent for programmatically built rules), and for a named
/// definition its authoritative semantic name is always present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExpressionOwner {
	/// A scanner rule's structured pattern, with its optional authored
	/// provenance (rule name).
	Rule(LexicalRuleId, Option<String>),
	/// A named reusable lexical definition, with its authoritative semantic name.
	Definition(LexicalDefinitionId, String),
}

/// A rule-scoped validation/analysis problem.
///
/// This is the carrier for rule-level problems shared by **both** literal and
/// regex patterns (nullable, empty-language, look-around, non-UTF-8,
/// non-greedy). It is named for the rule it concerns, not for the regex
/// frontend: a literal rule can be the subject too.
#[derive(Clone, Debug)]
pub struct RuleDiagnostic {
	/// The authored rule this diagnostic concerns.
	pub rule: LexicalRuleId,
	/// Optional authored/source evidence carried on that rule, when the
	/// specification supplied it (e.g. the authored rule name from lexer source).
	/// Kept separate from rule identity: absent for programmatically built rules.
	pub provenance: Option<String>,
	/// Human-oriented description of the problem.
	pub message: String,
}

/// One lexical rule participating in a rejected static conflict, together with
/// its optional authored source provenance.
///
/// Provenance and rule identity remain separate domains: `rule` identifies the
/// authored rule within the specification, while `provenance` is optional
/// authored/source evidence carried on the rule. Provenance is absent for rules
/// built programmatically without it.
#[derive(Clone, Debug)]
pub struct ConflictRule {
	/// The authored lexical rule accepting the conflict witness.
	pub rule: LexicalRuleId,
	/// Optional authored/source evidence for that rule.
	pub provenance: Option<String>,
}

/// A rejected static lexical competition, with its observable witness.
///
/// `witness` is a reconstructed accepted UTF-8 source string: under the
/// scanner's UTF-8-safe language boundary it is the actual lexeme on which the
/// competition is observable (semantic evidence, not a fabricated coordinate).
/// `rules` are the authored rules accepting exactly the witness; surviving
/// (`undominated`) rules and relevant explicit dominance edges are also
/// reported.
#[derive(Clone, Debug)]
pub struct LexicalConflict {
	/// Shortest accepted byte string that makes the conflict observable as a
	/// maximal lexeme.
	pub witness: String,
	/// The authored rules accepting exactly `witness` (identity + provenance).
	pub rules: Vec<ConflictRule>,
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

/// Structured generation errors produced while building a recognition or
/// scanner plan from a [`LexicalSpec`](crate::lexer::spec::LexicalSpec), for
/// example from [`GlobalScannerPlan::build`](crate::lexer::plan::GlobalScannerPlan::build).
#[derive(Clone, Debug)]
pub enum LexError {
	/// The lexical specification contains no rules.
	EmptySpecification,
	/// A regex could not be parsed or translated by the frontend.
	RegexParse {
		rule: LexicalRuleId,
		pattern: String,
		detail: String,
		/// Optional authored/source evidence carried on the rule (e.g. the
		/// authored rule name), when the specification supplied it.
		provenance: Option<String>,
	},
	/// Two semantic definitions use the same exact name.
	DuplicateDefinition { name: String, first: LexicalDefinitionId, duplicate: LexicalDefinitionId },
	/// A structured expression references no definition with this exact name.
	UnknownDefinition { name: String, owner: ExpressionOwner, chain: Vec<String> },
	/// Named definitions recursively reference one another. The first and last
	/// names are equal, making the deterministic cycle explicit.
	DefinitionCycle { chain: Vec<String> },
	/// A named Unicode property (or property value) that Unicode does not define,
	/// or a property the pinned property tables cannot resolve.
	///
	/// Reported at plan construction, including for a definition no scanner rule
	/// references: an unresolvable property set is a malformed specification, never
	/// a silently empty class.
	UnknownUnicodeProperty { owner: ExpressionOwner, query: UnicodePropertyQuery },
	/// A structured Unicode scalar range has its bounds reversed.
	InvalidCharacterRange { owner: ExpressionOwner, start: char, end: char },
	/// A structured repetition has a maximum below its minimum (`min > max`).
	///
	/// A reversed repetition interval is malformed (there is no repetition count
	/// in `[min, max]`), analogous to a reversed character-class range; it is
	/// rejected rather than silently treated as the empty language.
	InvalidRepetitionBounds { owner: ExpressionOwner, min: u32, max: u32 },
	/// Structural/reference nesting exceeded its configured bound.
	ExpressionDepthLimit { owner: ExpressionOwner, limit: usize },
	/// Expanded expression nodes exceeded their configured bound.
	ExpressionExpansionLimit { owner: ExpressionOwner, limit: usize },
	/// A rule violates the supported scanner language boundary.
	Unsupported(RuleDiagnostic),
	/// A rule whose language is empty (useless, but not non-progressing).
	EmptyLanguage(RuleDiagnostic),
	/// A representational limit was exceeded while constructing the combined
	/// backend machine, and that exhaustion is **positively identified through
	/// the backend API**:
	///
	/// - NFA configured heap exhaustion (`nfa::thompson::BuildError::size_limit`);
	/// - DFA storage, auxiliary determinization heap, or state/start/
	///   match-pattern limits (`dense::BuildError::is_size_limit_exceeded`).
	///
	/// This is a memory/representation bound, not a bound on total frontend work
	/// or on construction time. Backend failures that cannot be positively
	/// attributed to a representational limit — for example an opaque NFA
	/// failure that is not heap exhaustion, or an unsupported operation — are
	/// reported as [`Backend`](Self::Backend) rather than guessed into finer
	/// categories from their message text.
	ResourceLimit { message: String },
	/// A plan-scoped backend/invariant failure that is **not** positively
	/// identified as representational-limit exhaustion (for example an opaque NFA
	/// failure that is not heap exhaustion, or an unsupported backend operation).
	///
	/// This is the conservative bucket: when the backend API cannot establish the
	/// cause, it is reported here rather than mislabeled as a `ResourceLimit`.
	Backend { message: String },
	/// Static global lexical competition could not be resolved.
	Conflict(LexicalConflict),
}

impl fmt::Display for LexError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		fn rule_label(rule: LexicalRuleId, provenance: &Option<String>) -> String {
			match provenance {
				Some(name) => format!("rule {name:?} ({rule:?})"),
				None => format!("rule {rule:?}"),
			}
		}
		fn owner_label(owner: &ExpressionOwner) -> String {
			match owner {
				ExpressionOwner::Rule(id, Some(provenance)) => {
					format!("rule {provenance:?} ({id:?})")
				}
				ExpressionOwner::Rule(id, None) => format!("rule {id:?}"),
				ExpressionOwner::Definition(id, name) => {
					format!("definition {name:?} ({id:?})")
				}
			}
		}
		match self {
			LexError::EmptySpecification => write!(f, "lexical specification contains no rules"),
			LexError::RegexParse { rule, pattern, detail, provenance } => {
				write!(f, "{} regex {pattern:?}: {detail}", rule_label(*rule, provenance))
			}
			LexError::DuplicateDefinition { name, first, duplicate } => {
				write!(f, "duplicate lexical definition {name:?}: {first:?} and {duplicate:?}")
			}
			LexError::UnknownDefinition { name, owner, chain } => {
				write!(
					f,
					"unknown lexical definition {name:?} in {} via {}",
					owner_label(owner),
					chain.join(" -> ")
				)
			}
			LexError::DefinitionCycle { chain } => {
				write!(f, "cyclic lexical definitions: {}", chain.join(" -> "))
			}
			LexError::UnknownUnicodeProperty { owner, query } => {
				let named = match &query.value {
					Some(value) => format!("{}={}", query.name, value),
					None => query.name.clone(),
				};
				write!(f, "unknown Unicode property {named} in {}", owner_label(owner))
			}
			LexError::InvalidCharacterRange { owner, start, end } => {
				write!(f, "invalid Unicode scalar range {start:?}..={end:?} in {}", owner_label(owner))
			}
			LexError::InvalidRepetitionBounds { owner, min, max } => {
				write!(
					f,
					"invalid repetition bounds {min}..={max} (max below min) in {}",
					owner_label(owner)
				)
			}
			LexError::ExpressionDepthLimit { owner, limit } => {
				write!(f, "regular-expression depth limit {limit} exceeded in {}", owner_label(owner))
			}
			LexError::ExpressionExpansionLimit { owner, limit } => {
				write!(f, "regular-expression expansion limit {limit} exceeded in {}", owner_label(owner))
			}
			LexError::Unsupported(d) => {
				write!(f, "{}: {}", rule_label(d.rule, &d.provenance), d.message)
			}
			LexError::EmptyLanguage(d) => {
				write!(f, "{}: {}", rule_label(d.rule, &d.provenance), d.message)
			}
			LexError::ResourceLimit { message } => write!(f, "resource limit: {message}"),
			LexError::Backend { message } => write!(f, "backend: {message}"),
			LexError::Conflict(c) => {
				write!(
					f,
					"lexical conflict on {witness:?} among {rules:?}",
					witness = c.witness,
					rules = c.rules.iter().map(|r| r.rule).collect::<Vec<_>>()
				)
			}
		}
	}
}

impl std::error::Error for LexError {}
