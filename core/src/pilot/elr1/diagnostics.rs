//! Experimental ELR runtime and artifact diagnostics.
//!
//! Physical row sharing, logical state sharing, and direct compact
//! construction are distinct mechanisms. Equality of stored rows does
//! not establish behavioral equivalence of parser configurations.
//!
//! The dispatch infrastructure provides feature-gated accessors for
//! action, goto, candidate-flow, and closure tables.
//! A complete decoded diagnostic interface and runtime-state trace
//! interface remain to be implemented.
//!
//! State identifiers are local to a pilot artifact. Grammar node
//! identifiers are grammar-qualified.
//!
//! Diagnostic functionality is opt-in through `elr-diagnostics`.

/// Layout version reserved for decoded diagnostic representations.
pub const SEAM_VERSION: u32 = 1;
