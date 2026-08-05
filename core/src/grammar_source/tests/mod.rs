//! Contract and regression tests for the grammar-source frontend.
//!
//! Exact spans, snapshot-local identities, diagnostic precedence, and
//! resolution targets are asserted because they are part of source
//! correspondence rather than incidental implementation details.

mod lexer;
mod parser;
mod resolve;
