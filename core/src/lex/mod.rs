//! Generated conventional lexical subsystem.
//!
//! This module owns Pyglot's generated conventional lexical policies: a semantic
//! [`LexicalSpec`], a derived multi-pattern `RecognizerPlan`, a globally
//! deterministic [`GlobalScannerPlan`] plus its transactional [`GlobalScanner`],
//! and a finite-context [`ContextualScannerPlan`] plus proposal/commit
//! [`ContextualScanner`] runtime.
//!
//! The semantic layering keeps authored language identity separate from derived
//! backend machinery and branches only when scanner policy is applied:
//!
//! ```text
//! LexicalSpec          canonical lexical/source snapshot (authored identity)
//!     ↓ compile regular languages
//! RecognizerPlan       derived regular-recognition artifact (+ PatternID map)
//!     ├─ validate all rules ───────> GlobalScannerPlan → GlobalScanner
//!     └─ validate admitted contexts > ContextualScannerPlan → ContextualScanner
//!                                      (per-context proof)   (request / commit)
//! ```
//!
//! The names describe semantic/artifact responsibilities, not a single
//! monolithic type. Recognition is independent of one scanner policy, and
//! backend coordinates (DFA states, `PatternID`s) are never treated as
//! canonical lexical identity.

mod contextual;
mod contextual_scanner;
/// Lexical language equivalence checking with shortest distinguishing witnesses.
///
/// Feature-gated because its surface exists to reach crate-private recognition
/// machinery for equivalence evidence, not to widen the default public API. See the
/// module documentation for why an out-of-crate checker cannot be equivalent in
/// strength to this one.
#[cfg(feature = "lex-equivalence")]
pub mod equivalence;
pub mod error;
#[cfg(test)]
mod experimental;
#[cfg(test)]
mod json;
pub mod plan;
mod recognizer;
pub mod regular;
pub mod scanner;
pub mod spec;
mod suffix_memo;
#[cfg(test)]
mod thompson_nfa_probe;

#[cfg(test)]
mod tests;

pub use contextual::{
	ContextHandle, ContextId, ContextValidation, ContextualConflict, ContextualNeverSelected,
	ContextualPlanError, ContextualPlanLimits, ContextualPlanValidation, ContextualScannerPlan,
	ContextualValidationSummary,
};
pub use contextual_scanner::{
	ContextualLexicalFailure, ContextualRequest, ContextualScanError, ContextualScanner, LexicalSpan,
	TokenProposal,
};
pub use error::{ConflictRule, ExpressionOwner, LexError, LexicalConflict, RuleDiagnostic};
pub use plan::{GlobalScannerPlan, PlanValidation};
pub use recognizer::Limits;
pub use regular::{RegularExpression, UnicodePropertyQuery, UnicodeScalarRange};
pub use scanner::GlobalScanner;
pub use spec::{
	Disposition, LexicalDefinition, LexicalDefinitionId, LexicalRule, LexicalRuleId, LexicalSpec,
	LexicalSpecBuilder, Pattern,
};
pub use suffix_memo::ContextualSuffixMemo;
