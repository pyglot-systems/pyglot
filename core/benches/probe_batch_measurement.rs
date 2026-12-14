//! One-shot measurement of batch consumability probing against the repeated
//! single-atom route, on the corpus the probe's integration test pins.
//!
//! Run with:
//!
//! ```text
//! cargo bench --bench probe_batch_measurement --features pyglot/backend-bench
//! ```
//!
//! Two routes are timed over the *same* boundaries, with the *same* validated plan
//! handle, so plan build, artifact encoding, decode and structural validation are
//! preparation for both and outside every timed region:
//!
//! - **single**: one `probe_consumability` call per atom of the plan's vocabulary —
//!   what a caller does today to enumerate the atoms consumable at a boundary.
//! - **batch**: one `probe_batch_consumability` call, which replays the consumed
//!   prefix once, forks the exact executor state at that closed prefix boundary, and
//!   runs one candidate branch per atom.
//!
//! Both the deterministic charge counters and the wall time are reported, because
//! they measure different things and only the first is reproducible across machines:
//!
//! - *Charge units* count control actions (one per recognition step at the executor
//!   loop top, plus one per closure activation). The batch's per-atom branch charge
//!   equals the reference's charge above its own prefix replay — asserted here and in
//!   `core/tests/probe_consumability.rs` — so the charge saving is exactly
//!   `(atoms − 1) × prefix_charged`: the prefix replay, minus one copy of it.
//! - *Wall time* additionally carries what charge units deliberately do not count:
//!   the per-atom fork itself (one clone of the boundary's frame stack and digest
//!   chain per atom, sharing each frame's candidate vector by reference count).
//!   Candidate-specific work — the reductions an atom triggers, the shift or shift
//!   closure it produces — is charged and paid per atom on both routes: nothing about
//!   batching removes it.
//!
//! The corpus is five small generated pilots with prefixes up to three tokens, plus
//! two six-token prefixes taken from a longest accepting input of two of them (these
//! pilots accept only short inputs, so longer replayable prefixes do not exist here).
//! Short prefixes are where the saving is smallest and the fork overhead is most
//! visible; the long cases show the direction the ratio moves as prefixes grow. A
//! favourable ratio on this corpus is a property of the corpus, not a general claim:
//! the ratio is `(n − 1) × prefix_charged` of saved control actions against `n`
//! stack clones, so it grows with prefix length and with atom count, and it is worst
//! at the empty prefix where the prefix replay is a single seed-closure charge.
//!
//! Wall times are medians of [`REPETITIONS`] samples per boundary per route, then
//! summarised as a distribution across the boundaries in each group; single samples
//! are not reported because they are noise-dominated.

use std::hint::black_box;
use std::time::Instant;

use pyglot::parser::ParserPlan;
use pyglot::recognizer::probe::probe_consumability_measured;
use pyglot::recognizer::{
	LoadedArtifact, ProbeOutcome, RuntimeLookahead, RuntimeTokenSource, parse_runtime_plan,
	probe_batch_consumability,
};

/// Timing samples taken per boundary per route. Medians over this many samples are
/// what the summary reports; the count is chosen so the whole bench stays a couple of
/// seconds in release while a per-boundary route (a handful of replays) is still
/// several times longer than the clock's resolution.
const REPETITIONS: usize = 15;

/// The corpus `core/tests/probe_consumability.rs` pins, duplicated rather than shared:
/// a benchmark must not depend on a test target's private items, and the two copies
/// are kept honest by the boundary-count assertion below (the same 258 failing
/// boundaries are what both files must see).
const CORPORA: [&str; 5] = [
	"axiom Start;\nterminal A;\nterminal B;\nStart = A B;\n",
	"axiom Start;\nterminal A;\nterminal B;\nterminal C;\nStart = Item B | C;\nItem = A;\n",
	"axiom List\nterminal L\nterminal X\nterminal S\nterminal R\nList = L X (S X)* R\n",
	"axiom List;\nterminal NUMBER;\nList = \"[\" Item (\",\" Item)* \"]\";\nItem = NUMBER;\n",
	"axiom S;\nterminal A;\nterminal B;\nterminal X;\nS = A T | B;\nT = X;\n",
];

/// Long replayable prefixes, as `(corpus index, tokens)`: six consumed tokens taken
/// from a longest accepting input of each corpus (`L X S X S X R` and
/// `[ NUMBER , NUMBER , NUMBER , NUMBER ]`). These pilots have no longer accepting
/// inputs, so the measurement says nothing about prefixes of tens of tokens; the
/// direction of the ratio is what these cases are for.
const LONG_PREFIXES: [(usize, &[&str], &[&str]); 2] = [
	(2, &["L", "X", "S", "X", "S", "X"], &["L", "X", "S", "X", "S", "X", "R"]),
	(
		3,
		&["[", "NUMBER", ",", "NUMBER", ",", "NUMBER"],
		&["[", "NUMBER", ",", "NUMBER", ",", "NUMBER", ",", "NUMBER", "]"],
	),
];

struct Names(Vec<String>);

impl RuntimeTokenSource for Names {
	fn peek(&mut self) -> Option<&str> { self.0.first().map(String::as_str) }
	fn bump(&mut self) { self.0.remove(0); }
}

fn deploy(source: &str) -> LoadedArtifact {
	let parser = ParserPlan::build(source).expect("corpus grammar compiles");
	let bytes = parser.runtime_artifact_bytes().expect("artifact encodes");
	LoadedArtifact::from_bytes(&bytes).expect("artifact decodes and verifies")
}

fn parse(loaded: &LoadedArtifact, tokens: &[&str]) -> bool {
	let mut source = Names(tokens.iter().map(|token| (*token).to_string()).collect());
	parse_runtime_plan(loaded.plan(), &mut source, None).is_ok()
}

/// Tokens consumed by a failing execution: the boundary a consumer would probe at.
fn consumed_prefix(loaded: &LoadedArtifact, tokens: &[&str]) -> Option<Vec<String>> {
	let mut source = Names(tokens.iter().map(|token| (*token).to_string()).collect());
	if parse_runtime_plan(loaded.plan(), &mut source, None).is_ok() {
		return None;
	}
	Some(tokens[..tokens.len() - source.0.len()].iter().map(|token| (*token).to_string()).collect())
}

fn sequences(alphabet: &[String], max_len: usize) -> Vec<Vec<String>> {
	let mut all = vec![Vec::new()];
	for len in 1..=max_len {
		let mut current = vec![Vec::new()];
		for _ in 0..len {
			let mut next = Vec::new();
			for prefix in &current {
				for symbol in alphabet {
					let mut extended = prefix.clone();
					extended.push(symbol.clone());
					next.push(extended);
				}
			}
			current = next;
		}
		all.extend(current);
	}
	all
}

/// One measured boundary: both routes' charges and their per-route wall medians.
#[derive(Clone, Copy)]
struct Sample {
	prefix_len: usize,
	atoms: usize,
	prefix_charged: usize,
	branch_charged: usize,
	single_charged: usize,
	single_micros: f64,
	batch_micros: f64,
}

impl Sample {
	fn ratio(&self) -> f64 { self.batch_micros / self.single_micros }
}

/// Times `body` `REPETITIONS` times and returns the median microseconds. The result
/// of every call is consumed through `black_box` so neither route can be optimised
/// away; the plan handle and prefix are shared, so the loop measures only the route.
fn median_micros(body: impl Fn() -> Vec<ProbeOutcome>) -> f64 {
	let mut samples = Vec::with_capacity(REPETITIONS);
	for _ in 0..REPETITIONS {
		let start = Instant::now();
		let outcomes = body();
		let elapsed = start.elapsed();
		black_box(outcomes.len());
		samples.push(elapsed.as_secs_f64() * 1.0e6);
	}
	median(&mut samples)
}

fn median(values: &mut [f64]) -> f64 {
	values.sort_by(|a, b| a.partial_cmp(b).expect("timings are finite"));
	let middle = values.len() / 2;
	if values.len() % 2 == 1 { values[middle] } else { (values[middle - 1] + values[middle]) / 2.0 }
}

/// Runs both routes at one boundary, asserts they agree atom for atom (a measurement
/// that measured different answers would be worthless), and collects the numbers.
fn measure_boundary(loaded: &LoadedArtifact, prefix: &[&str]) -> Sample {
	let plan = loaded.plan();
	let atoms: Vec<RuntimeLookahead> = plan
		.as_plan()
		.dispatch
		.terminals
		.iter()
		.map(|name| RuntimeLookahead::Terminal(name.clone()))
		.chain([RuntimeLookahead::EndOfInput])
		.collect();

	// Deterministic charges, taken outside the timed loops.
	let mut single_charged = 0usize;
	let reference: Vec<ProbeOutcome> = atoms
		.iter()
		.map(|atom| {
			let (outcome, charged) = probe_consumability_measured(plan, prefix, atom.clone());
			single_charged += charged;
			outcome
		})
		.collect();
	let batch = probe_batch_consumability(plan, prefix).expect("validated plan");
	assert_eq!(
		batch.candidates.iter().map(|entry| entry.outcome.clone()).collect::<Vec<_>>(),
		reference,
		"batch and single routes disagree at {prefix:?}"
	);

	let single_micros = median_micros(|| {
		atoms.iter().map(|atom| probe_consumability_measured(plan, prefix, atom.clone()).0).collect()
	});
	let batch_micros = median_micros(|| {
		probe_batch_consumability(plan, prefix)
			.expect("validated plan")
			.candidates
			.iter()
			.map(|entry| entry.outcome.clone())
			.collect()
	});

	Sample {
		prefix_len: prefix.len(),
		atoms: atoms.len(),
		prefix_charged: batch.work.prefix_charged,
		branch_charged: batch.work.branch_charged,
		single_charged,
		single_micros,
		batch_micros,
	}
}

fn report(group: &str, samples: &[Sample]) {
	if samples.is_empty() {
		println!("{group}: no boundaries");
		return;
	}
	let mut singles: Vec<f64> = samples.iter().map(|sample| sample.single_micros).collect();
	let mut batches: Vec<f64> = samples.iter().map(|sample| sample.batch_micros).collect();
	let mut ratios: Vec<f64> = samples.iter().map(Sample::ratio).collect();
	let prefix_charged: usize = samples.iter().map(|sample| sample.prefix_charged).sum();
	let branch_charged: usize = samples.iter().map(|sample| sample.branch_charged).sum();
	let single_charged: usize = samples.iter().map(|sample| sample.single_charged).sum();
	let atoms: usize = samples.iter().map(|sample| sample.atoms).sum();
	println!(
		"{group}: boundaries={} atoms={atoms} charge_single={single_charged} \
		 charge_batch={} charge_saved={} \
		 wall_single_us(min/med/max)={:.1}/{:.1}/{:.1} \
		 wall_batch_us(min/med/max)={:.1}/{:.1}/{:.1} \
		 ratio(med)={:.2} ratio(min/max)={:.2}/{:.2}",
		samples.len(),
		prefix_charged + branch_charged,
		single_charged.saturating_sub(prefix_charged + branch_charged),
		min(&singles),
		median(&mut singles),
		max(&singles),
		min(&batches),
		median(&mut batches),
		max(&batches),
		median(&mut ratios),
		min(&ratios),
		max(&ratios),
	);
	// Per-boundary prefix-charge detail is the honest statement of *why* the ratio is
	// what it is: `charge_saved = (atoms - 1) * prefix_charged`, summed.
	let mut expected_saved = 0usize;
	for sample in samples {
		expected_saved += (sample.atoms - 1) * sample.prefix_charged;
	}
	assert_eq!(
		expected_saved,
		single_charged - (prefix_charged + branch_charged),
		"{group}: the charge saving is not the repeated prefix replay"
	);
}

fn min(values: &[f64]) -> f64 { values.iter().cloned().fold(f64::INFINITY, f64::min) }
fn max(values: &[f64]) -> f64 { values.iter().cloned().fold(f64::NEG_INFINITY, f64::max) }

fn main() {
	println!(
		"probe_batch_measurement: repetitions={REPETITIONS} timing=median-of-repetitions \
		 host={} arch={}",
		std::env::consts::OS,
		std::env::consts::ARCH,
	);

	let mut total_boundaries = 0usize;
	let mut groups: Vec<(String, Vec<Sample>)> = Vec::new();

	for (index, source) in CORPORA.iter().enumerate() {
		let loaded = deploy(source);
		let terminals = &loaded.plan().as_plan().dispatch.terminals;
		let mut by_len: Vec<Sample> = Vec::new();
		for tokens in sequences(terminals, 3) {
			let token_refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
			let Some(consumed) = consumed_prefix(&loaded, &token_refs) else { continue };
			let consumed_refs: Vec<&str> = consumed.iter().map(String::as_str).collect();
			by_len.push(measure_boundary(&loaded, &consumed_refs));
		}
		total_boundaries += by_len.len();
		for prefix_len in 0..=3 {
			let group: Vec<Sample> =
				by_len.iter().filter(|sample| sample.prefix_len == prefix_len).cloned().collect();
			report(&format!("grammar{index}-prefix{prefix_len}"), &group);
		}
		// Grammar-level aggregate: the ratio's movement with prefix length is the
		// measurement's actual content for a corpus this small.
		groups.push((format!("grammar{index}-all"), by_len));
	}
	for (group, samples) in &groups {
		report(group, samples);
	}

	println!("boundaries total={total_boundaries} (the probe corpus pins 258)");
	assert_eq!(total_boundaries, 258, "the measured corpus must be the pinned corpus");

	for (index, prefix, accepting_continuation) in LONG_PREFIXES {
		let loaded = deploy(CORPORA[index]);
		assert!(
			parse(&loaded, accepting_continuation),
			"{accepting_continuation:?} must accept, so {prefix:?} is a consumed prefix of an accepting input"
		);
		assert!(
			probe_batch_consumability(loaded.plan(), prefix)
				.expect("validated plan")
				.candidates
				.iter()
				.all(|entry| !matches!(
					entry.outcome,
					ProbeOutcome::Unknown(pyglot::recognizer::ProbeUnknown::PrefixRejected)
				)),
			"the long prefix {prefix:?} must be a replayable boundary"
		);
		let sample = measure_boundary(&loaded, prefix);
		println!(
			"grammar{index}-prefix{}: atoms={} charge_single={} charge_batch={} charge_saved={} \
			 wall_single_us={:.1} wall_batch_us={:.1} ratio={:.2}",
			sample.prefix_len,
			sample.atoms,
			sample.single_charged,
			sample.prefix_charged + sample.branch_charged,
			sample.single_charged - (sample.prefix_charged + sample.branch_charged),
			sample.single_micros,
			sample.batch_micros,
			sample.ratio(),
		);
	}
}
