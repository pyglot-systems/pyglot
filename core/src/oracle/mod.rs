//! Independent ELR(1) reference oracle and correspondence machinery.
//!
//! This module provides evidence that the production canonical ELR(1) builder
//! and vector-stack runtime implement the intended recursive-machine-net
//! semantics, independently of their own tests.
//!
//! It is reference/evidence machinery, not a production parser path: it is not a
//! public API, is not promoted to a canonical grammar/IR, and carries a few
//! descriptive fields (conflict details, state ids, terminal names) retained for
//! inspectability rather than as asserted contract.
#![allow(dead_code)]
//!
//! ## Independence boundary
//!
//! The only shared input is the validated recursive machine net (a
//! [`crate::graph::grammar::BasicGrammar`]: components, nodes, edge-labelled
//! symbols). Everything else here is computed from scratch with structurally
//! different algorithms:
//!
//! - [`right_linear`] right-linearizes the machine net into an independent CFG
//!   with one nonterminal per machine state plus an augmented start.
//! - [`lr1`] builds an ordinary canonical LR(1) automaton from that CFG (dotted
//!   productions, per-item lookahead, CLOSURE/GOTO, exact-item-set interning).
//!   This shares no closure/successor/action machinery with the production ELR(1)
//!   pilot.
//! - [`runtime`] is a plain LR(1) pushdown driver over a token stream plus an
//!   implicit EOF marker, returning acceptance/rejection.
//! - [`exhaustive`] is a bounded least-fixed-point recognizer over the machine
//!   net that computes the bounded terminal-string language directly, without any
//!   LR or ELR automaton.
//!
//! ## Basis and correspondence
//!
//! Breveglieri et al. 2013 (Theorem 3.6) and Borsotti et al. 2018 (Theorem 1)
//! establish that a recursive machine net is ELR(1) — deterministic,
//! conflict-free — exactly when its right-linearized grammar is LR(1), and the
//! two accept the same language. The oracle therefore checks:
//!
//! - **parser class**: production ELR(1) `Ready` ⟺ reference LR(1) has no
//!   conflict;
//! - **language**: production ELR(1) accepts a token stream ⟺ reference LR(1)
//!   accepts it ⟺ (for bounded cases) the exhaustive recognizer contains it.
//!
//! ## Adequacy profile (what this does NOT claim)
//!
//! The LR(1) reference introduces no helper reductions for the chosen
//! right-linearization, but ELR(1) grouping/convergence can still produce
//! different reduction *counts/timing* and different conflict *kinds* in edge
//! cases (e.g. production's `Convergence` class). So this module compares
//! *language* and *conflict-free-ness* (and SR-vs-RR existence where the mapping
//! is known) — never raw reduction-event equality. Target-input error-class
//! semantics, `rho`/origin internals, and convergence classifications remain
//! covered by production-internal evidence and are outside this reference's
//! profile.

pub mod exhaustive;
pub mod grammar;
pub mod lr1;
pub mod right_linear;
pub mod runtime;

#[cfg(test)]
mod correspondence;
