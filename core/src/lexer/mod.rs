pub mod vec_token_source;

// Consumed by tests now and by the B4/B5/B6 calculator path as the independent
// handwritten baseline; as-yet-unwired inherent items are dead in the non-test
// lib build until a later step references them.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod calculator;
