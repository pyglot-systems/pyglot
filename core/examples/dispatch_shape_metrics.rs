//! Dispatch-shape and preparation-cost instrumentation for an already-authored
//! runtime artifact. This is measurement, not a behavior change: nothing here
//! re-decides a dispatch action, selects a layout or gates a parse.
//!
//! ```text
//! cargo run -p pyglot --example dispatch_shape_metrics -- <artifact-file>...
//! cargo run -p pyglot --example dispatch_shape_metrics -- --bucket-width 8 plan.bin
//! ```
//!
//! The input is a deployed artifact — the bytes a consumer loads, for example the
//! one `examples/runtime-artifact` produces — and the tool loads it through the
//! generator-independent route ([`LoadedArtifact::from_bytes`]), so it compiles and
//! runs in the generator-free build as well:
//!
//! ```text
//! cargo run -p pyglot --no-default-features --example dispatch_shape_metrics -- plan.bin
//! ```
//!
//! # What is reported
//!
//! * **Artifact section bytes** — the recognition envelope size taken from the
//!   codec's own re-encode of the decoded plan, and the diagnostic sidecar size as
//!   the arithmetic remainder, next to the load's own `projection=` classification.
//!   The two classes are labelled on every line: the recognition figure is
//!   codec-exact, the sidecar figure is derived and only meaningful when the
//!   canonical-prefix check holds.
//! * **Plan shape and dense-table occupancy** — the report shared with the
//!   generator-side host ([`plan_metrics`](../../examples/plan_metrics.rs), same
//!   `examples/support/measure_support.rs` included by `#[path]`): per-state payload
//!   totals, and for each of the three deployed tables the addressable versus
//!   occupied cells plus a per-row histogram, with the action table's shift, reduce
//!   and error split. Occupied means a cell that carries an action or a target
//!   rather than an empty slot: an action code that is neither the empty code `0`
//!   nor the conflict/error sentinel `u32::MAX`, or a goto target whose stored
//!   `state id + 1` is non-zero. Two of the three tables are read at run time — the
//!   action table for every decision, `nonterminal_goto` after a reduction — while
//!   `terminal_goto` is decoded, validated and carried but never consulted, because
//!   a shift's destination is the action code itself. The tool reports its density
//!   anyway and labels it as such: for a layout decision, bytes that are carried and
//!   validated yet unread are exactly the kind of mass worth counting.
//! * **Preparation cost** of loading those bytes — decode the PLAN section, validate
//!   the plan, classify a diagnostic section if one is attached: allocation requests
//!   counted by the tool's own counting allocator, plus the `/proc/self/status`
//!   resident-set numbers. This process runs exactly one preparation phase, so its
//!   high-water numbers are that phase's, not a mixture of generator and deployed
//!   work.
//!
//! Not reported: byte sizes of the individual field groups inside the PLAN payload.
//! That payload is one untagged field sequence, and reproducing its layout outside
//! the codec would duplicate wire knowledge and drift silently — so groups are
//! reported as item counts, plus the exact `u32` payload bytes of the three dense
//! arrays, which follow from the fixed-width encoding without reslicing.
//!
//! # Reproducibility
//!
//! Counts, histograms and byte totals are deterministic for a given artifact and
//! build, and so are the phase's allocation calls and requested bytes — this process
//! runs one preparation phase, so repeating the command line reproduces all four
//! figures exactly. The live-bytes peak, the resident-set numbers and wall-clock are
//! secondary: the peak is the high-water of the *whole command line* (one more flag or
//! a longer input path moves it, as recorded in `BENCHMARKS.md`), and the other two
//! are environment-sensitive.
//! Percentages are printed to four decimals so a small share never renders as zero.
//!
//! An artifact that cannot be decoded and validated is reported with its refusal
//! reason and makes the process exit 1, because a measurement tool that always
//! exits 0 cannot be scripted. A bad command line exits 2.

use std::process::ExitCode;
use std::time::Instant;

use pyglot::runtime::{LoadedArtifact, ProjectionCapability};

#[path = "support/measure_support.rs"]
mod measure_support;

use measure_support::{
	CountingAlloc, allocation_counts, frame_split, print_dense_shape, print_preparation_block,
	print_reading_key, process_memory,
};

/// Counting allocator: every allocation the preparation phase makes is counted
/// rather than estimated. Measurement instrumentation, installed in this
/// measurement binary only — never in the library.
#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

const USAGE: &str =
	"usage: dispatch_shape_metrics [--bucket-width N] [--label NAME] <artifact-file>...";

fn main() -> ExitCode {
	print_reading_key();
	println!(
		"# section bytes: recognition_section is the codec's canonical re-encode of the decoded plan; sidecar_section is the derived remainder"
	);
	let mut args = std::env::args().skip(1).peekable();
	if args.peek().is_none() {
		eprintln!("{USAGE}");
		return ExitCode::from(2);
	}
	let mut bucket_width = measure_support::OCCUPANCY_BUCKET_WIDTH;
	let mut label: Option<String> = None;
	let mut refused = false;
	while let Some(arg) = args.next() {
		if arg == "--bucket-width" {
			let Some(value) = args.next() else {
				eprintln!("dispatch_shape_metrics: --bucket-width needs a positive integer\n{USAGE}");
				return ExitCode::from(2);
			};
			let Ok(width) = value.parse::<usize>() else {
				eprintln!(
					"dispatch_shape_metrics: --bucket-width takes a positive integer, got {value:?}\n{USAGE}"
				);
				return ExitCode::from(2);
			};
			if width == 0 {
				eprintln!("dispatch_shape_metrics: --bucket-width must be at least 1");
				return ExitCode::from(2);
			}
			bucket_width = width;
		} else if arg == "--label" {
			let Some(name) = args.next() else {
				eprintln!("dispatch_shape_metrics: --label needs a name\n{USAGE}");
				return ExitCode::from(2);
			};
			label = Some(name);
		} else if arg == "--help" || arg == "-h" {
			eprintln!("{USAGE}");
			return ExitCode::SUCCESS;
		} else {
			let name = label.take().unwrap_or_else(|| arg.clone());
			refused |= !measure_artifact(&name, &arg, bucket_width);
		}
	}
	if refused { ExitCode::from(1) } else { ExitCode::SUCCESS }
}

/// Measures one artifact file. The return value says whether it was measured; a
/// refusal is a result the operator asked for, not a success.
fn measure_artifact(name: &str, path: &str, bucket_width: usize) -> bool {
	// The measured preparation phase of this process: read the bytes, then decode,
	// validate and classify them. `LoadedArtifact::from_bytes` is the route that does
	// all three; the stricter `ValidatedPlan::from_bytes` refuses a two-section
	// envelope outright, so measuring only that route would report nothing for every
	// artifact that carries diagnostic evidence. The file read is inside the phase
	// because a deployment pays it.
	let before = allocation_counts();
	let started = Instant::now();
	let bytes = match std::fs::read(path) {
		Ok(bytes) => bytes,
		Err(error) => {
			eprintln!("dispatch_shape_metrics: cannot read {path}: {error}");
			return false;
		}
	};
	let loaded = LoadedArtifact::from_bytes(&bytes);
	let elapsed = started.elapsed();
	let memory = process_memory();
	print_preparation_block("artifact_load", path, elapsed, &before, &memory);
	let loaded = match loaded {
		Ok(loaded) => loaded,
		Err(error) => {
			println!("artifact name={name} input={path}: refused: {error}");
			return false;
		}
	};

	let plan = loaded.plan().as_plan();
	let capability = match loaded.projection() {
		ProjectionCapability::Absent => "absent",
		ProjectionCapability::Available(_) => "available",
		ProjectionCapability::Invalid(_) => "invalid",
	};
	println!("artifact name={name} input={path} projection={capability}");
	match frame_split(plan, &bytes) {
		Some(frame) => println!(
			"  bytes: total={} recognition_section={} sidecar_section={} canonical_prefix={}",
			frame.total_bytes,
			frame.recognition_section_bytes,
			frame.sidecar_section_bytes,
			frame.canonical_prefix
		),
		None => println!(
			"  bytes: total={}, but the codec refused to re-encode the decoded plan, so no section-byte split is reported",
			bytes.len()
		),
	}
	print_dense_shape(name, plan, bucket_width);
	true
}
