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

pub mod analysis;
#[cfg(feature = "elr-diagnostics")]
pub mod diagnostics;
pub(crate) mod dispatch;
pub mod driver;
pub mod lookahead;
pub mod pilot;
