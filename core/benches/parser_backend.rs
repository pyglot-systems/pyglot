use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use pyglot::backend_bench::{ElrBenchmarkPlan, LrBenchmarkPlan};

// This direct-ELR stream exercises object/list boundaries and repeated element
// flow without putting lexing or input allocation in the measured loop.
const JSON_INPUT: &[&str] =
	&["{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", "]", "}"];

fn parser_backend(c: &mut Criterion) {
	let lr = LrBenchmarkPlan::json();
	let elr = ElrBenchmarkPlan::json();
	let mut group = c.benchmark_group("parser-backend");
	// Keep construction separate from steady-state execution measurements.
	group.bench_function("build/lr-json", |b| {
		b.iter_batched(LrBenchmarkPlan::json, black_box, BatchSize::SmallInput)
	});
	group.bench_function("build/elr-json", |b| {
		b.iter_batched(ElrBenchmarkPlan::json, black_box, BatchSize::SmallInput)
	});
	for (name, dense) in [("map", false), ("dense", true)] {
		group.bench_function(format!("execute/lr-{name}"), |b| {
			b.iter(|| black_box(lr.recognizes(black_box(lr.sample()), dense)))
		});
	}
	// Both modes share one prebuilt Pilot; only compiled edge/flow lookup differs.
	for (name, compiled) in [("interpreted", false), ("compiled", true)] {
		group.bench_function(format!("execute/elr-{name}"), |b| {
			b.iter(|| black_box(elr.recognizes(black_box(JSON_INPUT), compiled)))
		});
	}
	group.finish();
	println!(
		"LR counts (states, action slots, populated actions, goto slots): {:?}",
		lr.artifact_counts()
	);
	println!(
		"ELR counts (states, logical actions, transitions, flow edges, grammar nodes): {:?}",
		elr.artifact_counts()
	);
}

criterion_group!(benches, parser_backend);
criterion_main!(benches);
