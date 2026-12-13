//! Produces a standalone runtime artifact from the core calculator workload.

use pyglot::parser::ParserPlan;
use pyglot::runtime::{RuntimeTokenSource, ValidatedPlan, parse_runtime_plan};
use std::error::Error;
use std::io;
use std::path::PathBuf;
use std::time::Instant;

const CALCULATOR_GRAMMAR: &str = include_str!("../calculator.pyglot");
const SAMPLE_TOKENS: &[&str] = &["(", "(", "NUMBER", "+", "NUMBER", ")", "*", "NUMBER", ")"];
const EXECUTE_ITERATIONS: usize = 1_000;
const USAGE: &str = "usage: runtime-artifact-producer --artifact <path> [--report <json-path>]";

/// The producer deliberately supplies terminal identities, not source text: scanner
/// policy is a separate artifact and is not required to generate or execute this parser.
#[derive(Default)]
struct PretokenizedInput {
	at: usize,
}

impl RuntimeTokenSource for PretokenizedInput {
	fn peek(&mut self) -> Option<&str> { SAMPLE_TOKENS.get(self.at).copied() }

	fn bump(&mut self) { self.at += 1; }
}

fn argument_error(message: impl Into<String>) -> io::Error {
	io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn options() -> Result<Option<(PathBuf, Option<PathBuf>)>, io::Error> {
	let mut args = std::env::args_os().skip(1);
	let mut artifact = None;
	let mut report = None;
	while let Some(argument) = args.next() {
		match argument.to_str() {
			Some("--artifact") => {
				artifact = Some(PathBuf::from(
					args.next().ok_or_else(|| argument_error("--artifact requires an output path"))?,
				));
			}
			Some("--report") => {
				report = Some(PathBuf::from(
					args.next().ok_or_else(|| argument_error("--report requires a JSON output path"))?,
				));
			}
			Some("-h" | "--help") => return Ok(None),
			_ => {
				return Err(argument_error(format!(
					"unknown argument {:?}; {USAGE}",
					argument.to_string_lossy()
				)));
			}
		}
	}
	let artifact =
		artifact.ok_or_else(|| argument_error(format!("missing --artifact output path; {USAGE}")))?;
	if report.as_ref() == Some(&artifact) {
		return Err(argument_error("--report must not overwrite the runtime artifact"));
	}
	Ok(Some((artifact, report)))
}

fn main() -> Result<(), Box<dyn Error>> {
	let Some((artifact_path, report_path)) = options()? else {
		println!("{USAGE}");
		return Ok(());
	};

	// Preparation is the generator-side cost: parse the authored workload and build
	// its immutable parser plan before any consumer process is involved.
	let started = Instant::now();
	let parser = ParserPlan::build(CALCULATOR_GRAMMAR).map_err(|error| {
		io::Error::new(io::ErrorKind::Other, format!("parser preparation failed: {error:?}"))
	})?;
	let prepare_ns = started.elapsed().as_nanos();

	let started = Instant::now();
	let artifact_bytes = parser.runtime_artifact_bytes().map_err(|error| {
		io::Error::new(io::ErrorKind::Other, format!("runtime artifact encoding failed: {error:?}"))
	})?;
	let encode_ns = started.elapsed().as_nanos();
	// Decode through the generator-independent `runtime` module — what
	// `pyglot` compiles with `default-features = false` — then execute that decoded handle. This
	// measures the exact path the separate consumer will use.
	let started = Instant::now();
	let decoded = ValidatedPlan::from_bytes(&artifact_bytes)?;
	let decode_ns = started.elapsed().as_nanos();
	let estimated_retained_bytes = decoded.as_plan().estimated_retained_bytes();

	let started = Instant::now();
	for _ in 0..EXECUTE_ITERATIONS {
		parse_runtime_plan(&decoded, &mut PretokenizedInput::default(), None)?;
	}
	let execute_ns = started.elapsed().as_nanos();
	let execute_ns_per_parse = execute_ns / EXECUTE_ITERATIONS as u128;

	// Do not publish bytes until the runtime-only decode and execution smoke test pass.
	// The artifact is a generated output and never a tracked file; callers may point it
	// at any ignored location, so create that directory before the single write.
	if let Some(parent) = artifact_path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
		std::fs::create_dir_all(parent)?;
	}
	std::fs::write(&artifact_path, &artifact_bytes)?;

	let report = format!(
		concat!(
			"{{\n",
			"  \"workload\": \"fully-parenthesized calculator\",\n",
			"  \"source_grammar_bytes\": {},\n",
			"  \"sample_token_count\": {},\n",
			"  \"artifact_bytes\": {},\n",
			"  \"prepare_ns\": {},\n",
			"  \"encode_ns\": {},\n",
			"  \"decode_ns\": {},\n",
			"  \"execute_iterations\": {},\n",
			"  \"execute_ns\": {},\n",
			"  \"execute_ns_per_parse\": {},\n",
			"  \"estimated_retained_bytes\": {},\n",
			"  \"execution\": \"accepted\"\n",
			"}}\n"
		),
		CALCULATOR_GRAMMAR.len(),
		SAMPLE_TOKENS.len(),
		artifact_bytes.len(),
		prepare_ns,
		encode_ns,
		decode_ns,
		EXECUTE_ITERATIONS,
		execute_ns,
		execute_ns_per_parse,
		estimated_retained_bytes,
	);
	if let Some(path) = report_path {
		std::fs::write(path, &report)?;
	}
	print!("{report}");
	Ok(())
}
