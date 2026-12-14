//! Contract and regression tests for the grammar-source frontend.
//!
//! Exact spans, snapshot-local identities, diagnostic precedence, and
//! resolution targets are asserted because they are part of source
//! correspondence rather than incidental implementation details.

mod candidate;
mod component_discriminators;
mod elr0_calculator;
mod elr0_capability;
mod elr0_recursive_axiom;
mod elr1_conflict;
mod elr1_json;
mod elr1_provenance;
mod elr1_source;
mod lexer;
mod lexer_generated;
mod lowering;
mod oracle;
mod parser;
mod publish;
mod relations;
mod resolve;
mod source_pilot;
mod whole_net_oracle;
