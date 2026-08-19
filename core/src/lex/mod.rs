//! Generated conventional lexical subsystem.
//!
//! This module owns Pyglot's generated conventional scanner: a semantic
//! [`LexicalSpec`], a derived multi-pattern [`RecognizerPlan`], a validated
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
//! monolithic type. The separation exists so that recognition can be reused by
//! a future scanner policy (for example parser-informed contextual
//! participation) without re-deriving the backend machine, and so backend
//! coordinates (DFA states, `PatternID`s) are never treated as canonical
//! lexical identity.

pub mod error;
pub mod plan;
pub mod recognizer;
pub mod scanner;
pub mod spec;

#[cfg(test)]
mod tests;

pub use error::{LexError, LexicalConflict, RegexDiagnostic};
pub use plan::{GlobalScannerPlan, PlanValidation};
pub use recognizer::{Limits, Recognition, RecognizerPlan};
pub use scanner::GlobalScanner;
pub use spec::{Disposition, LexicalRule, LexicalRuleId, LexicalSpec, LexicalSpecBuilder, Pattern};
