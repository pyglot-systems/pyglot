//! Internal reuse boundary for scanner policies.
//!
//! A contextual policy shares the same immutable recognition artifact as the
//! global policy; it changes only candidate participation and arbitration. Keep
//! the backend recognizer crate-private so callers continue to depend on lexical
//! identities and policy-level results, never DFA states or pattern indices.

pub(crate) use super::recognizer::RecognizerPlan;
