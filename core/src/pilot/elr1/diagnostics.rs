//! Experimental ELR runtime and artifact diagnostics.
//!
//! Physical row sharing, logical state sharing and direct compact
//! construction are distinct mechanisms. Equality of stored rows does
//! not establish behavioral equivalence of parser configurations.
//!
//! Runtime traces retain canonical state identities and dynamic candidate
//! configurations. They establish observations for the traced executions,
//! not general reachability or equivalence.
//!
//! State identifiers are local to a pilot artifact. Grammar node
//! identifiers are grammar-qualified.
//!
//! Diagnostic functionality is opt-in through `elr-diagnostics`.

use crate::graph::grammar::GrammarNodeKey;
use super::lookahead::LookaheadAtom;

/// Layout version of the diagnostic snapshots.
pub const SEAM_VERSION: u32 = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeCandidateSnapshot {
    pub node: GrammarNodeKey,
    pub rho: Vec<LookaheadAtom>,
    pub origin: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeFrameSnapshot {
    pub canonical_state: usize,
    pub candidates: Vec<RuntimeCandidateSnapshot>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeStepSnapshot {
    pub step: usize,
    pub tokens_consumed: usize,
    pub stack: Vec<RuntimeFrameSnapshot>,
}
