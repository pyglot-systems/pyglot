//! # ELR(0)
//!
//! ELR(0) builds a **Macro-State Graph** from the **Grammar Graph**
//! **without** lookahead sets relying purely on graph connectivity
//!
//! ## Input / Output
//! - **Input:** Grammar Graph
//! - **Output:** Macro-State Graph
//!
//! ## Guarantees
//! - Operates on regular right grammar graph without flattening
//! - Deterministic construction given deterministic Grammar Graph iteration.
//! - No lookahead sets
//! - Uses only Grammar Graph connectivity.

pub mod adapter;
pub mod adapter_impl_basicgrammar;



pub mod pilot_graph;

pub mod builder;
