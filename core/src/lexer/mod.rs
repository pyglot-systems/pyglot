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
/// Paired reference surface for the dedicated `contextual_validation` Criterion
/// benchmark: the retired product-BFS validator, exposed only so it can be timed
/// against the shared-state validator at an equal execution boundary. Never
/// enable this feature in production artifacts.
#[cfg(feature = "contextual-bench-reference")]
pub mod contextual_bench_reference {
	pub use super::contextual::build_product_reference;
}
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
/// Handwritten lexers kept as independent behavioural references for the
/// generated scanner; they are not part of the lexical authority and must not be
/// rewritten in terms of it.
pub mod reference;
pub mod regular;
pub mod scanner;
#[cfg(test)]
mod scanner_bridge;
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
// Crate-visible for cross-module evidence tests that check authored components
// against the production recognizer compiled from the same source. Only test
// builds consume it today; the path stays crate-visible for the next one.
#[cfg_attr(not(test), allow(unused_imports))]
pub(crate) use recognizer::RecognizerPlan;
pub use regular::{RegularExpression, UnicodePropertyQuery, UnicodeScalarRange};
pub use scanner::GlobalScanner;
pub use spec::{
	Disposition, LexicalDefinition, LexicalDefinitionId, LexicalRule, LexicalRuleId, LexicalSpec,
	LexicalSpecBuilder, Pattern,
};
pub use suffix_memo::ContextualSuffixMemo;
