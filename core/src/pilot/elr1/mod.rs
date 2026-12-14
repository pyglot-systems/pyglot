//! # ELR(1)
//!
//! Canonical direct ELR(1) for recursive machine nets (Breveglieri et al.,
//! "Parsing methods streamlined").
//!
//! ELR(1) adds one-symbol lookahead context to the recursive-machine-net pilot:
//! canonical macro-states are interned by the complete normalization of
//! canonical machine states to lookahead sets, so kernel-equivalent states with
//! different lookahead remain distinct. Shift/reduce, reduce/reduce, and
//! convergence conflicts are classified during construction.
//!
//! Modules:
//! - [`lookahead`]: the parser-analysis lookahead domain (`LookaheadAtom`,
//!   `CanonicalLookaheadSet`), with EOF distinct from authored terminals;
//! - [`analysis`]: whole-net `Ini` (initial terminals) over canonical nodes;
//! - further modules host canonical pilot construction and runtime.
// Reference direct-engine accessors in this module carry `#[allow(dead_code)]` when
// only the compiled reference driver, diagnostics or accounting paths consume them.
// Those consumers compile under `test`, `legacy-elr1-reference` or `backend-bench`
// (see `driver`); the default prepared-runtime build never calls them, so the plain
// build must not treat the retained accessors as dead code.

pub mod analysis;
#[cfg(feature = "elr-diagnostics")]
pub mod diagnostics;
pub(crate) mod dispatch;
/// Legacy direct-engine implementation, compiled only for tests or explicit
/// differential/benchmark reference use; production parsing lives in `crate::recognizer`.
#[cfg(any(test, feature = "legacy-elr1-reference", feature = "backend-bench"))]
pub mod driver;
pub mod lookahead;
pub mod pilot;
