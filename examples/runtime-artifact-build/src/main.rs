//! Target-side execution step: this binary is compiled for the deployment target with
//! `pyglot` at `default-features = false`, so the only Pyglot code linked into it is the
//! generator-independent `runtime` module. It executes the artifact its build script
//! authored; there is nothing here that could re-derive a parser.

use pyglot::recognizer::{RuntimeTokenSource, ValidatedPlan, parse_runtime_plan};
use std::error::Error;

/// Bytes produced by `build.rs` in this package's build directory.
const ARTIFACT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/calculator.plan"));
/// Terminal identities, not source text: scanner policy is a separate artifact and is not
/// needed to execute this parser.
const SAMPLE_TOKENS: &[&str] = &["(", "(", "NUMBER", "+", "NUMBER", ")", "*", "NUMBER", ")"];

#[derive(Default)]
struct PretokenizedInput {
	at: usize,
}

impl RuntimeTokenSource for PretokenizedInput {
	fn peek(&mut self) -> Option<&str> { SAMPLE_TOKENS.get(self.at).copied() }

	fn bump(&mut self) { self.at += 1; }
}

fn main() -> Result<(), Box<dyn Error>> {
	let plan = ValidatedPlan::from_bytes(ARTIFACT)?;
	parse_runtime_plan(&plan, &mut PretokenizedInput::default(), None)?;
	println!(
		"executed {} artifact bytes built by this package's build script: accepted",
		ARTIFACT.len()
	);
	Ok(())
}
