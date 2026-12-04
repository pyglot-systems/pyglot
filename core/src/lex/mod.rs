//! Generated conventional lexical subsystem.
//!
//! This module owns Pyglot's generated conventional scanner: a semantic
//! [`LexicalSpec`], a derived multi-pattern `RecognizerPlan`, a validated
//! deterministic [`GlobalScannerPlan`], and a transactional [`GlobalScanner`]
//! runtime that adapts to the current parser `TokenSource` protocol.
//!
//! The semantic layering keeps authored language identity separate from derived
//! backend machinery:
//!
//! ```text
//! LexicalSpec          canonical lexical/source snapshot (authored identity)
//!     ↓ compile regular languages
//! RecognizerPlan       derived regular-recognition artifact (+ PatternID map)
//!     ↓ validate one scanner policy
//! GlobalScannerPlan    derived all-rules deterministic scanner plan (+ witness)
//!     ↓ instantiate on target text
//! GlobalScanner        per-input transactional runtime / TokenSource adapter
//! ```
//!
//! The names describe semantic/artifact responsibilities, not a single
//! monolithic type. Recognition is independent of one scanner policy, and
//! backend coordinates (DFA states, `PatternID`s) are never treated as
//! canonical lexical identity.

mod contextual;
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
#[cfg(test)]
mod thompson_nfa_probe;

#[cfg(test)]
mod tests;

pub use error::{ConflictRule, ExpressionOwner, LexError, LexicalConflict, RuleDiagnostic};
pub use plan::{GlobalScannerPlan, PlanValidation};
pub use recognizer::Limits;
pub use regular::{RegularExpression, UnicodeScalarRange};
pub use scanner::GlobalScanner;
pub use spec::{
	Disposition, LexicalDefinition, LexicalDefinitionId, LexicalRule, LexicalRuleId, LexicalSpec,
	LexicalSpecBuilder, Pattern,
};
