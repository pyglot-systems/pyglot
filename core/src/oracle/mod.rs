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
//! The right-linearized grammar represents each machine state as a nonterminal,
//! expands nonterminal calls as callee-start followed by the caller
//! continuation, and adds an augmented start. Its raw LR reduction structure is
//! therefore *not* the direct recursive-machine ELR completion/event structure:
//! reduction counts and timing (and hence raw `ParseEvent` equality) can differ
//! even without ELR grouping/convergence. ELR(1) grouping/convergence can
//! additionally report different conflict *kinds* than LR(1) (e.g. production's
//! `Convergence` class). So this module compares *language* and *parser class*
//! (`Ready` ⟺ conflict-free, plus SR-vs-RR existence where the mapping is known)
//! — never raw reduction-event equality. Target-input error-class semantics,
//! `rho`/origin internals, and convergence classifications remain covered by
//! production-internal evidence and are outside this reference's profile.
//!
//! ## What each compacting reference is, and what it is not
//!
//! [`direct_compact`] is a canonical-first partition refinement over a materialized
//! native ELR(1) pilot: it quotients existing states to test whether a proposed
//! state identity survives lookahead and transition observations. [`ielr`] is the
//! same shape over ordinary LR(1) on the right-linearized grammar: a
//! contribution-refinement adequacy reference, not the complete Denny/Malloy
//! algorithm. The ordinary-LR **quotient correspondence** those two are measured
//! against is a third reference: [`lalr`] builds the canonical-first LALR merge over
//! the right-linearized CFG with its own relation comparator and conflict
//! contribution witnesses, so it is the executable statement of what a proven LR(1)
//! quotient is expected to preserve — and it lives on the CFG side of the bridge,
//! which is exactly why a native-ELR state count cannot be compared with it without
//! naming the representation in between. Neither of the two compacting references
//! above is a compact *generator* — both enumerate the canonical
//! family first, so their state counts measure quotient quality and never
//! construction cost — and neither is an approved production path. A state-count
//! reduction here is evidence about logical state identity and stored-table size
//! only; construction memory, construction time and runtime speed are separate
//! measurements that these modules do not make.
//!
//! ## Relationship to the pre-existing whole-net language oracle
//!
//! Pyglot already has a bounded least-fixed-point language reference over
//! *resolved authored source EBNF* (the grammar-source whole-net oracle), which
//! begins before machine lowering and therefore also supplies source-to-machine
//! language evidence. This module's [`exhaustive`] reference is deliberately
//! narrower: it consumes the shared immutable `BasicGrammar` machine net and
//! gives a structurally independent language reference localized to the ELR(1)
//! construction/runtime gate, working directly for machine-net witnesses
//! (including hand-built ones with no source EBNF). The two are complementary
//! evidence paths, not two names for one oracle.

pub mod defaulted;
pub mod dense;
pub mod direct_compact;
pub mod displaced;
pub mod exhaustive;
pub mod grammar;
pub mod ielr;
pub mod lalr;
pub mod lr1;
pub mod packed;
pub mod pushdown;
pub mod right_linear;

#[cfg(test)]
mod correspondence;
