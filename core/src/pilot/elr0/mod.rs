//! ELR(0) pilot construction — graph-native.
//! See `builder.rs` for the algorithm; `adapter.rs` is a tiny read-only view
//! over your grammar as machine-nets.

pub mod adapter;
pub mod adapter_impl_basicgrammar;
pub mod adapter_view;
pub mod builder;
pub mod pilot_graph;
