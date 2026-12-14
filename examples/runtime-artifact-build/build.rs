//! Host-side generation step: this build script is compiled for the build machine with
//! the `generator` capability of the same `pyglot` package (see `[build-dependencies]`
//! in `Cargo.toml`) and is the only place in this application where generator code and
//! the generator-only dependencies exist.
//!
//! It authors the calculator parser and writes the standalone runtime artifact into
//! `OUT_DIR`. The compiled target then consumes those bytes through
//! `pyglot::recognizer` only, so the host/target separation is enforced by the dependency
//! graph rather than by convention.

use std::path::Path;

/// The workload is shared with `examples/runtime-artifact` so both witnesses exercise the
/// same authored grammar instead of maintaining a second grammar to drift.
const CALCULATOR_GRAMMAR: &str = include_str!("../runtime-artifact/calculator.pyglot");

fn main() -> Result<(), String> {
	let out_dir = std::env::var("OUT_DIR").map_err(|error| format!("OUT_DIR unavailable: {error}"))?;
	// Rebuild when the authored workload changes: the artifact is derived data.
	println!("cargo:rerun-if-changed=../runtime-artifact/calculator.pyglot");

	let plan = pyglot::parser::ParserPlan::build(CALCULATOR_GRAMMAR)
		.map_err(|error| format!("parser preparation failed: {error:?}"))?;
	let artifact = plan
		.runtime_artifact_bytes()
		.map_err(|error| format!("runtime artifact encoding failed: {error:?}"))?;

	let path = Path::new(&out_dir).join("calculator.plan");
	std::fs::write(&path, &artifact).map_err(|error| format!("cannot write {path:?}: {error}"))?;
	println!("cargo:warning=authored {} artifact bytes for the target to execute", artifact.len());
	Ok(())
}
