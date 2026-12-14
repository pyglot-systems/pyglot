//! Deployment metrics of real and synthetic grammars against the runtime codec's
//! deployability bounds — the question "can what we actually ship be deployed,
//! and by what margin" behind [`pyglot::recognizer::PlanValidationError::Unencodable`].
//!
//! ```text
//! cargo run -p pyglot --example plan_metrics -- <grammar-file>...
//! cargo run -p pyglot --example plan_metrics -- --chain 1000 --chain 1024
//! ```
//!
//! Inputs are grammar-source `.pyglot` files, not `.lex` lexer sources: the
//! production build route takes the whole-language description, so a lexer source
//! is refused as a malformed grammar source rather than measured.
//!
//! Each grammar is compiled with the production route ([`ParserPlan::build`]) and
//! measured on its compiled `RuntimePlan`: the dense dispatch tables (whose
//! lengths validity pins to states x symbols products) against
//! [`pyglot::recognizer::MAX_PLAN_SECTION_ITEMS`], and the framed artifact against
//! [`pyglot::recognizer::MAX_PLAN_ARTIFACT_BYTES`]. The `--chain N` synthetic family
//! (right-chain grammars `N0 = N1; ... ; Nk = X`) is the calibration shape: its
//! tables grow quadratically by construction, and the deployability boundary test
//! (`chain_family_deployability_boundary_follows_the_published_item_bound`) pins where it
//! crosses. The authored rows are the reachability record; what they imply for
//! the representation (the bound as a synthetic-shape limit versus a bound real
//! language growth approaches) is a documented judgment, not this tool's output.
//!
//! A grammar that fails to build (lexical conflicts, unsupported shapes) or whose
//! artifact route is refused prints its refusal reason instead of metrics. That is
//! a different failure family, reported as such rather than hidden — and it makes
//! the process fail, because a reachability check that always exits 0 cannot be
//! scripted: the exit status is 1 when any input was refused, and 2 for a bad
//! command line. Percentages are shown to four decimals so a table one entry
//! below the bound does not render as if it were exactly at it.
//!
//! ## Generator-side preparation cost (`--prepare-cost`)
//!
//! With `--prepare-cost` each accepted grammar additionally gets the preparation
//! accounting of the phases that produce and reload a deployable artifact:
//! `plan_build` (`ParserPlan::build`), `artifact_encode`
//! (`ParserPlan::runtime_artifact_bytes`) and `artifact_decode`
//! (`RuntimePlan::from_bytes` on those bytes, the deployed route run in-process
//! against what the generator just wrote). This is the counterpart of the
//! file-based measurement in `core/tools/measure/dispatch_shape_metrics.rs`, which
//! instruments a stored artifact alone; both tools include the same measurement
//! support module by `#[path]`, so one accounting mechanism produces both sets of
//! numbers, and neither tool measures recognition or proposes a representation.
//!
//! Allocation calls and requested bytes are exact per phase. `peak_live_bytes` and
//! the `/proc/self/status` resident-set numbers are process high-water marks: they
//! are phase-scoped only in a process that ran one phase. This tool runs several
//! phases, and often several grammars, in one process, so its peaks are that run's
//! high-water and must be read that way; `dispatch_shape_metrics` is the host that
//! can report a phase-scoped peak.
//!
//! ```text
//! cargo run -p pyglot --example plan_metrics -- --prepare-cost --label calculator \
//!     examples/runtime-artifact/calculator.pyglot
//! ```
//!
//! ## Recognition bytes versus diagnostic sidecar bytes (`--with-diagnostics`)
//!
//! `--with-diagnostics` adds one line per accepted grammar: the artifact bytes of
//! the same grammar built with `ParserPlan::build_with_diagnostics`, encoded once
//! without the diagnostic projection and once with it. Both numbers are the codec's
//! own output for one and the same plan, so their difference is exactly the appended
//! sidecar section (header plus payload), and the appended-prefix check says whether
//! the recognition envelope stayed byte-identical in front of it. This second build
//! is extra work performed only in this mode: the default route never compiles
//! diagnostic evidence. It distinguishes which deployed bytes belong to recognition
//! and which to optional diagnostic evidence; it recommends nothing about either.
//!
//! ```text
//! cargo run -p pyglot --example plan_metrics -- --with-diagnostics --label json \
//!     core/tests/fixtures/json/json.pyglot
//! ```
//!
//! ## Dense dispatch shape (`--dense-shape`)
//!
//! `--dense-shape` prints, per accepted grammar, the same shape-and-occupancy report
//! the deployed-artifact host prints — per-state payload totals, the three dense
//! tables' addressable versus occupied cells with per-row histograms, and the cell
//! totals under both framings — computed from the plan this tool just decoded. It is
//! the way to read those numbers for a grammar that has no stored artifact (a
//! synthetic `--chain N` family, for instance) and it is the same shared code path,
//! so a recorded line from either host means the same thing. The report uses the
//! default bucket width; `dispatch_shape_metrics` is the host that exposes
//! `--bucket-width`.
//!
//! ```text
//! cargo run -p pyglot --example plan_metrics -- --dense-shape --chain 512
//! ```
//!
//! ## Persisting an artifact for the deployed-artifact host (`--write-artifact`)
//!
//! `--write-artifact PATH` writes the recognition-envelope bytes of the measured
//! grammar — the same bytes the metrics line counts — so that
//! `dispatch_shape_metrics` can be pointed at a stored artifact that a tracked
//! command produced. It takes exactly one input per run (a second grammar would
//! overwrite the first artifact, which is the opposite of a witness) and refuses
//! the run with exit 2 otherwise; a refused grammar writes nothing and exits 1.
//!
//! ```text
//! cargo run -p pyglot --example plan_metrics -- --write-artifact chain512.plan --chain 512
//! cargo run -p pyglot --example dispatch_shape_metrics -- --label chain-512 chain512.plan
//! ```

use pyglot::parser::ParserPlan;
use pyglot::recognizer::{MAX_PLAN_ARTIFACT_BYTES, MAX_PLAN_SECTION_ITEMS, RuntimePlan};

#[path = "support/measure_support.rs"]
mod measure_support;

use measure_support::{
	CountingAlloc, OCCUPANCY_BUCKET_WIDTH, allocation_counts, print_dense_shape,
	print_preparation_block, print_reading_key, process_memory,
};

/// Counting allocator for the `--prepare-cost` accounting. Measurement
/// instrumentation, installed in this measurement binary only — never in the
/// library, where it would tax every consumer's allocations.
#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

fn chain(rule_count: usize) -> String {
	let mut grammar = String::from("axiom N0\nterminal X\n");
	for index in 0..rule_count {
		let next = if index + 1 == rule_count { "X".to_owned() } else { format!("N{}", index + 1) };
		grammar.push_str(&format!("N{index} = {next}\n"));
	}
	grammar
}

/// What to report for one input. Every option is off by default, so the default
/// output stays the deployability-margin line this tool has always produced; the
/// measurement modes are additive reporting, never a different build.
#[derive(Clone, Copy, Default)]
struct Options {
	prepare_cost: bool,
	with_diagnostics: bool,
	dense_shape: bool,
}

/// Where `--write-artifact` puts the recognition bytes, if anywhere. Kept apart
/// from [`Options`] because it is a side effect on the filesystem rather than a
/// reporting choice, and it is legal for exactly one input per run.
#[derive(Default)]
struct Output {
	artifact_path: Option<std::path::PathBuf>,
}

/// Measure one grammar, or print why it was refused. The return value says whether
/// metrics were produced, which is what the caller needs to keep the exit status
/// honest: a refusal is a result the operator asked for, not a success.
///
/// `prepare_cost` prints the preparation accounting for the phases named in the
/// module documentation. It changes nothing about what is built: the same calls in
/// the same order, with snapshots taken around them.
fn report(name: &str, label: &str, grammar: &str, options: Options, output: &Output) -> bool {
	let prepare_cost = options.prepare_cost;
	let started = std::time::Instant::now();
	let before_build = allocation_counts();
	let plan = match ParserPlan::build(grammar) {
		Ok(plan) => plan,
		Err(error) => {
			println!("{name} [{label}]: build refused: {error:?}");
			return false;
		}
	};
	let build = started.elapsed();
	if prepare_cost {
		let memory = process_memory();
		print_preparation_block("plan_build", name, build, &before_build, &memory);
	}
	// The artifact route double-encodes nothing: the bytes are exactly what a
	// deployment would carry, and decoding back to the plan reads the same tables
	// the executor dispatches from. The encode is timed and counted as its own
	// phase, before the decode below (which belongs to the deployed side).
	let encode_started = std::time::Instant::now();
	let before_encode = allocation_counts();
	let encoded = plan.runtime_artifact_bytes();
	if prepare_cost {
		let elapsed = encode_started.elapsed();
		let memory = process_memory();
		print_preparation_block("artifact_encode", name, elapsed, &before_encode, &memory);
	}
	let bytes = match encoded {
		Ok(bytes) => bytes,
		Err(error) => {
			println!("{name} [{label}]: artifact route refused: {error:?}");
			return false;
		}
	};
	// The deployed side of the same bytes, measured in the same process: decoding and
	// validating an artifact the generator just wrote. The allocation counters are
	// exact for this phase; the peak is the process high-water, which this process
	// reached during the build above, so the deployed-side tool is the host whose peak
	// reading is phase-scoped.
	let decode_started = std::time::Instant::now();
	let before_decode = allocation_counts();
	let decoded = RuntimePlan::from_bytes(&bytes);
	if prepare_cost {
		let elapsed = decode_started.elapsed();
		let memory = process_memory();
		print_preparation_block("artifact_decode", name, elapsed, &before_decode, &memory);
	}
	let runtime = match decoded {
		Ok(runtime) => runtime,
		Err(error) => {
			println!("{name} [{label}]: artifact route refused: {error}");
			return false;
		}
	};
	let artifact_bytes = bytes.len();

	let dense = [
		("action_codes", runtime.dispatch.action_codes.len()),
		("terminal_targets", runtime.dispatch.terminal_targets.len()),
		("nonterminal_targets", runtime.dispatch.nonterminal_targets.len()),
	];
	let (dense_name, dense_len) = dense.iter().max_by_key(|(_, len)| *len).copied().unwrap();
	let item_margin = MAX_PLAN_SECTION_ITEMS as f64 / dense_len.max(1) as f64;
	let byte_margin = MAX_PLAN_ARTIFACT_BYTES as f64 / artifact_bytes.max(1) as f64;
	println!(
		"{name} [{label}]: states={} terminals={} nonterminals={} {}={dense_len} flows={} rules={} artifact_bytes={artifact_bytes} build={build:?} | dense table {dense_name} = {dense_len} entries = {:.4}% of the {MAX_PLAN_SECTION_ITEMS}-item bound ({item_margin:.2}x margin) | artifact = {:.3}% of the {MAX_PLAN_ARTIFACT_BYTES}-byte bound ({byte_margin:.2}x margin)",
		runtime.states.len(),
		runtime.dispatch.terminals.len(),
		runtime.dispatch.nonterminals.len(),
		dense_name,
		runtime.candidate_flows.len(),
		runtime.grammar.rules.len(),
		dense_len as f64 * 100.0 / MAX_PLAN_SECTION_ITEMS as f64,
		artifact_bytes as f64 * 100.0 / MAX_PLAN_ARTIFACT_BYTES as f64,
	);
	if let Some(path) = &output.artifact_path {
		// The bytes written here are the same `runtime_artifact_bytes` output the
		// metrics line just counted, so this is the tracked route for putting a
		// grammar's artifact under the deployed-artifact host.
		match std::fs::write(path, &bytes) {
			Ok(()) => println!(
				"  artifact written name={name} path={} bytes={} (recognition envelope only)",
				path.display(),
				bytes.len()
			),
			Err(error) => {
				eprintln!("plan_metrics: cannot write artifact to {}: {error}", path.display());
				return false;
			}
		}
	}
	if options.with_diagnostics {
		report_sidecar_share(name, grammar);
	}
	if options.dense_shape {
		print_dense_shape(name, &runtime, OCCUPANCY_BUCKET_WIDTH);
	}
	true
}

/// Report how the deployed bytes split between the recognition artifact and the
/// optional diagnostic projection sidecar, for one grammar built twice through the
/// same route with and without the diagnostics build option.
///
/// The two byte vectors are both the codec's canonical output for the *same* plan,
/// so the subtraction is exact rather than an estimate of a section layout: the
/// recognition number is what a generator-free consumer loads, and the difference is
/// the appended section. A refusal is reported as a measurement that did not happen.
fn report_sidecar_share(name: &str, grammar: &str) {
	let plan = match ParserPlan::build_with_diagnostics(grammar) {
		Ok(plan) => plan,
		Err(error) => {
			println!("  sidecar name={name}: diagnostics build refused: {error:?}");
			return;
		}
	};
	let (Ok(recognition), Ok(two_section)) =
		(plan.runtime_artifact_bytes(), plan.runtime_artifact_bytes_with_diagnostics())
	else {
		println!("  sidecar name={name}: artifact route refused, no byte split recorded");
		return;
	};
	let appended_prefix = two_section.starts_with(&recognition);
	let sidecar = two_section.len().saturating_sub(recognition.len());
	println!(
		"  sidecar name={name} recognition_bytes={} two_section_bytes={} sidecar_bytes={sidecar} appended_prefix={appended_prefix}",
		recognition.len(),
		two_section.len()
	);
}

/// Report one `.pyglot` grammar file, naming it by `--label` when one was given.
fn report_file(name: &str, path: &str, options: Options, output: &Output) -> bool {
	match std::fs::read_to_string(path) {
		Ok(grammar) => report(name, "authored grammar source", &grammar, options, output),
		Err(error) => {
			eprintln!("plan_metrics: cannot read {path}: {error}");
			false
		}
	}
}

/// Value of `flag` if it appears in `arguments` (its value is taken from the
/// argument following it). Flags may appear anywhere on the command line.
fn argument_value(
	arguments: &mut impl Iterator<Item = String>,
	flag: &str,
) -> Option<std::path::PathBuf> {
	while let Some(argument) = arguments.next() {
		if argument == flag {
			return arguments.next().map(std::path::PathBuf::from);
		}
	}
	None
}

/// Counts the inputs a run measures: every argument that is neither a flag nor a
/// flag's value. `--chain N` counts as the one input it synthesizes.
fn counted_inputs(arguments: &mut impl Iterator<Item = String>) -> usize {
	let mut inputs = 0;
	while let Some(argument) = arguments.next() {
		match argument.as_str() {
			"--chain" => {
				// The rule count is this input's value, and the synthesized grammar
				// is the input itself.
				arguments.next();
				inputs += 1;
			}
			"--label" | "--write-artifact" => {
				arguments.next();
			}
			"--prepare-cost" | "--with-diagnostics" | "--dense-shape" | "--help" | "-h" => {}
			_ => inputs += 1,
		}
	}
	inputs
}

fn main() {
	let mut args = std::env::args().skip(1).peekable();
	// concat! rather than a line continuation: a continuation's leading whitespace
	// ends up inside the string, and this line is printed verbatim on stderr.
	let usage = concat!(
		"usage: plan_metrics [--chain N] [--label NAME] [--prepare-cost] ",
		"[--with-diagnostics] [--dense-shape] [--write-artifact PATH] <grammar-file>..."
	);
	if args.peek().is_none() {
		eprintln!("{usage}");
		std::process::exit(2);
	}
	let mut label: Option<String> = None;
	// Scanned over the whole command line rather than tracked in the loop, so the
	// flag applies to every grammar regardless of where it appears: preparation
	// accounting is a reporting option, not a positional one.
	let prepare_cost = std::env::args().any(|argument| argument == "--prepare-cost");
	let with_diagnostics = std::env::args().any(|argument| argument == "--with-diagnostics");
	let dense_shape = std::env::args().any(|argument| argument == "--dense-shape");
	let options = Options { prepare_cost, with_diagnostics, dense_shape };
	if dense_shape {
		print_reading_key();
	}
	// `--write-artifact` is parsed here (flag order stays free) and one output file
	// needs exactly one input: a second grammar would otherwise silently overwrite
	// the artifact the first one wrote, which is the opposite of a witness.
	let requested_artifact = std::env::args().any(|argument| argument == "--write-artifact");
	let artifact_path = argument_value(&mut std::env::args().skip(1), "--write-artifact");
	if requested_artifact && artifact_path.is_none() {
		// Checked before any grammar is compiled: a run asked to persist an artifact
		// and named nowhere to put it, so doing the work first would be wasted.
		eprintln!("plan_metrics: --write-artifact needs an output path\n{usage}");
		std::process::exit(2);
	}
	let inputs = counted_inputs(&mut std::env::args().skip(1));
	if artifact_path.is_some() && inputs != 1 {
		eprintln!(
			"plan_metrics: --write-artifact takes exactly one input grammar, saw {inputs}\n{usage}"
		);
		std::process::exit(2);
	}
	let output = Output { artifact_path };
	// `measured` counts refusals separately from a bad command line: an unreadable
	// file is reported like a refused build (it produced no metrics) while a
	// malformed argument stops the run before anything is compiled.
	let mut refused = false;
	while let Some(arg) = args.next() {
		if arg == "--chain" {
			let Some(count) = args.next() else {
				eprintln!("plan_metrics: --chain needs a rule count\n{usage}");
				std::process::exit(2);
			};
			let Ok(count) = count.parse::<usize>() else {
				eprintln!("plan_metrics: --chain takes a non-negative integer, got {count:?}\n{usage}");
				std::process::exit(2);
			};
			refused |= !report(
				&format!("chain-{count}"),
				"synthetic right-chain family",
				&chain(count),
				options,
				&output,
			);
		} else if arg == "--prepare-cost" || arg == "--with-diagnostics" || arg == "--dense-shape" {
			// Reporting options, already accounted for by the scans above.
		} else if arg == "--write-artifact" {
			// The path itself was read and validated by `argument_value` above;
			// consume it here so it is not mistaken for an input grammar.
			args.next();
		} else if arg == "--label" {
			let Some(name) = args.next() else {
				eprintln!("plan_metrics: --label needs a name\n{usage}");
				std::process::exit(2);
			};
			label = Some(name);
		} else if arg == "--help" || arg == "-h" {
			eprintln!("{usage}");
			std::process::exit(0);
		} else {
			let name = label.take().unwrap_or_else(|| arg.clone());
			refused |= !report_file(&name, &arg, options, &output);
		}
	}
	if refused {
		std::process::exit(1);
	}
}
