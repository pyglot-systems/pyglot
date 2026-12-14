//! Produces a standalone runtime artifact from the core calculator workload.

use pyglot::lexer::{GlobalScannerPlan, LexicalSpec, LexicalSpecBuilder};
use pyglot::parser::ParserPlan;
use pyglot::recognizer::scanner::ScannerArtifact;
use pyglot::recognizer::{RuntimeTokenSource, ValidatedPlan, parse_runtime_plan};
use std::error::Error;
use std::io;
use std::path::PathBuf;
use std::time::Instant;

const CALCULATOR_GRAMMAR: &str = include_str!("../calculator.pyglot");
const SAMPLE_TOKENS: &[&str] = &["(", "(", "NUMBER", "+", "NUMBER", ")", "*", "NUMBER", ")"];
const EXECUTE_ITERATIONS: usize = 1_000;
const USAGE: &str = "usage: runtime-artifact-producer --artifact <path> [--report <json-path>]\n\
  --scanner-artifact <path>  also author this workload's scanner tables, paired with\n\
                             the parser artifact by terminal name before either is written";

/// The calculator's lexical specification, authored programmatically.
///
/// The authored lexer-source form cannot express this particular language: a `-> TERMINAL`
/// disposition takes an identifier, while this grammar's literal alternatives contribute
/// terminals spelled `(`, `+`, `/`. The builder is the same semantic authority that frontend
/// lowers into — same rules, patterns and dispositions — so the emitted identities match the
/// grammar above; the producer still *checks* the pairing below instead of assuming it.
///
/// Whitespace is the only skip rule: a calculator source with no trivia between tokens is
/// legal here, and the scanner admits exactly the four characters named, not a general
/// Unicode whitespace class.
fn calculator_lexer() -> LexicalSpec {
	let mut spec = LexicalSpecBuilder::new();
	spec.emit_regex("[0-9]+", "NUMBER");
	spec.emit_literal("(", "(");
	spec.emit_literal(")", ")");
	spec.emit_literal("+", "+");
	spec.emit_literal("-", "-");
	spec.emit_literal("*", "*");
	spec.emit_literal("/", "/");
	spec.skip_regex("[ \\t\\r\\n]+");
	spec.build()
}

/// Tokenizes one calculator expression with the *decoded* scanner tables and returns the
/// terminal names in order. This is the producer-side smoke test: the bytes it is about to
/// publish must already tokenize the sample the parser below executes.
fn tokenize(artifact: &ScannerArtifact, source: &str) -> Result<Vec<String>, Box<dyn Error>> {
	use pyglot::recognizer::RuntimeTokenSource;
	let mut scanner = artifact.scanner(source);
	let mut names = Vec::new();
	while let Some(name) = scanner.peek() {
		names.push(name.to_owned());
		scanner.bump();
	}
	Ok(names)
}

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

/// Where this run writes its documents. `--scanner-artifact` is optional because a scanner
/// table is a second document, not a section of the parser artifact: a producer that only
/// deploys recognition keeps its original command line and its original bytes.
struct Options {
	artifact: PathBuf,
	report: Option<PathBuf>,
	scanner_artifact: Option<PathBuf>,
}

fn options() -> Result<Option<Options>, io::Error> {
	let mut args = std::env::args_os().skip(1);
	let mut artifact = None;
	let mut report = None;
	let mut scanner_artifact = None;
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
			Some("--scanner-artifact") => {
				scanner_artifact = Some(PathBuf::from(
					args
						.next()
						.ok_or_else(|| argument_error("--scanner-artifact requires an output path"))?,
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
	if scanner_artifact.as_ref() == Some(&artifact) {
		return Err(argument_error(
			"--scanner-artifact must not overwrite the runtime artifact: they are two documents",
		));
	}
	Ok(Some(Options { artifact, report, scanner_artifact }))
}

fn main() -> Result<(), Box<dyn Error>> {
	let Some(Options {
		artifact: artifact_path,
		report: report_path,
		scanner_artifact: scanner_path,
	}) = options()?
	else {
		println!("{USAGE}");
		return Ok(());
	};

	// Preparation is the generator-side cost: parse the authored workload and build
	// its immutable parser plan before any consumer process is involved.
	let started = Instant::now();
	let parser = ParserPlan::build(CALCULATOR_GRAMMAR)
		.map_err(|error| io::Error::other(format!("parser preparation failed: {error:?}")))?;
	let prepare_ns = started.elapsed().as_nanos();

	let started = Instant::now();
	let artifact_bytes = parser
		.runtime_artifact_bytes()
		.map_err(|error| io::Error::other(format!("runtime artifact encoding failed: {error:?}")))?;
	let encode_ns = started.elapsed().as_nanos();
	// Decode through the generator-independent `runtime` module — what
	// `pyglot` compiles with `default-features = false` — then execute that decoded handle. This
	// measures the exact path the separate consumer will use.
	let started = Instant::now();
	let decoded = ValidatedPlan::from_bytes(&artifact_bytes)?;
	let decode_ns = started.elapsed().as_nanos();
	let estimated_retained_bytes = decoded.as_plan().estimated_retained_bytes();

	// Scanner deployment, when asked for. The two artifacts stay independently authored
	// documents — the grammar file carries no lexer section and the lexer carries no grammar —
	// and the only claim that binds them is the terminal *name* correspondence, which is
	// checked here rather than assumed and is re-checked by every consumer that pairs them.
	let mut scanner_fields: Vec<String> = Vec::new();
	if let Some(path) = scanner_path {
		let scanner_plan = GlobalScannerPlan::build_default(&calculator_lexer())
			.map_err(|error| io::Error::other(format!("scanner: {error:?}")))?;
		let scanner_bytes = scanner_plan
			.runtime_artifact_bytes()
			.map_err(|error| io::Error::other(format!("scanner artifact encoding: {error}")))?;
		let scanner = ScannerArtifact::from_bytes(&scanner_bytes)?;
		scanner
			.matches_parser_vocabulary(&decoded)
			.map_err(|error| io::Error::other(format!("scanner/parser pairing: {error}")))?;
		let tokens = tokenize(&scanner, "(2+3)*4")?;
		if tokens != ["(", "NUMBER", "+", "NUMBER", ")", "*", "NUMBER"] {
			return Err(
				io::Error::other(format!("deployed scanner tokenized the sample as {tokens:?}")).into(),
			);
		}
		if path.parent().filter(|parent| !parent.as_os_str().is_empty()).is_some() {
			std::fs::create_dir_all(path.parent().expect("checked parent"))?;
		}
		std::fs::write(&path, &scanner_bytes)?;
		let shape = scanner.shape();
		scanner_fields = vec![
			format!("  \"scanner_artifact_bytes\": {}", scanner_bytes.len()),
			format!("  \"scanner_rule_count\": {}", shape.rule_count),
			format!("  \"scanner_state_count\": {}", shape.state_count),
			format!("  \"scanner_byte_class_count\": {}", shape.byte_class_count),
			format!("  \"scanner_transition_cells\": {}", shape.transition_cells),
		];
	}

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

	// One field per line, joined with the separator, so an optional section is a Vec
	// extension rather than a second copy of the whole template. The parser-only field names and
	// their order are unchanged; the scanner fields appear only when `--scanner-artifact` was
	// requested, because a scanner artifact is an optional second document, not a new section of
	// the parser artifact.
	let mut fields = vec![
		"  \"workload\": \"fully-parenthesized calculator\"".to_owned(),
		format!("  \"source_grammar_bytes\": {}", CALCULATOR_GRAMMAR.len()),
		format!("  \"sample_token_count\": {}", SAMPLE_TOKENS.len()),
		format!("  \"artifact_bytes\": {}", artifact_bytes.len()),
		format!("  \"prepare_ns\": {prepare_ns}"),
		format!("  \"encode_ns\": {encode_ns}"),
		format!("  \"decode_ns\": {decode_ns}"),
		format!("  \"execute_iterations\": {EXECUTE_ITERATIONS}"),
		format!("  \"execute_ns\": {execute_ns}"),
		format!("  \"execute_ns_per_parse\": {execute_ns_per_parse}"),
		format!("  \"estimated_retained_bytes\": {estimated_retained_bytes}"),
	];
	fields.extend(scanner_fields);
	fields.push("  \"execution\": \"accepted\"".to_owned());
	let report = format!("{{\n{}\n}}\n", fields.join(",\n"));
	if let Some(path) = report_path {
		std::fs::write(path, &report)?;
	}
	print!("{report}");
	Ok(())
}
