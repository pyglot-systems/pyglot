use criterion::{Criterion, black_box, criterion_group, criterion_main};
use pyglot::backend_bench::{ElrBenchmarkPlan, LrBenchmarkPlan};
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::pilot::token::TerminalSymbol;

// This direct-ELR stream exercises object/list boundaries and repeated element
// flow without putting lexing or input allocation in the measured loop.
const JSON_INPUT: &[&str] =
	&["{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", "]", "}"];
const JSON_INPUT_LONG: &[&str] = &[
	"{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", ",", "NUMBER", ",", "true", ",",
	"false", ",", "NUMBER", ",", "true", "]", "}",
];
const JSON_INPUT_NESTED: &[&str] =
	&["[", "[", "[", "true", "]", ",", "{", "STRING", ":", "[", "false", "]", "}", "]", "]"];
const RECURSIVE_INPUT: &[&str] = &["(", "(", "a", ")", "a", ")", "a"];

fn parser_backend(c: &mut Criterion) {
	let lr = LrBenchmarkPlan::json();
	let elr = ElrBenchmarkPlan::json();
	let mut group = c.benchmark_group("parser-backend");
	// Keep construction separate from steady-state execution measurements.
	group.bench_function("build/lr-json", |b| b.iter(|| black_box(LrBenchmarkPlan::json())));
	group.bench_function("build/elr-json", |b| b.iter(|| black_box(ElrBenchmarkPlan::json())));
	for (workload, input) in
		[("small", JSON_INPUT), ("long", JSON_INPUT_LONG), ("nested", JSON_INPUT_NESTED)]
	{
		let lr_input = lr.tokens(input);
		for (name, dense) in [("map", false), ("dense", true)] {
			group.bench_function(format!("execute/lr-{workload}-{name}"), |b| {
				b.iter(|| black_box(lr.recognizes(black_box(&lr_input), dense)))
			});
		}
		group.bench_function(format!("execute/lr-{workload}-packed"), |b| {
			b.iter(|| black_box(lr.recognizes_packed(black_box(&lr_input))))
		});
		group.bench_function(format!("execute/lr-{workload}-displaced"), |b| {
			b.iter(|| black_box(lr.recognizes_displaced(black_box(&lr_input))))
		});
		group.bench_function(format!("execute/lr-{workload}-defaulted"), |b| {
			b.iter(|| black_box(lr.recognizes_defaulted(black_box(&lr_input))))
		});
	}
	let recursive = ElrBenchmarkPlan::recursive();
	let recursive_tokens =
		RECURSIVE_INPUT.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
	let mut recursive_source = VecTokenSource::new(recursive_tokens);
	for (name, compiled) in [("interpreted", false), ("compiled", true)] {
		group.bench_function(format!("execute/elr-recursive-{name}"), |b| {
			b.iter(|| black_box(recursive.recognizes_source(&mut recursive_source, compiled)))
		});
	}
	// Both modes share one prebuilt Pilot; only compiled edge/flow lookup differs.
	for (workload, input) in
		[("small", JSON_INPUT), ("long", JSON_INPUT_LONG), ("nested", JSON_INPUT_NESTED)]
	{
		let tokens = input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(tokens);
		for (name, compiled) in [("interpreted", false), ("compiled", true)] {
			group.bench_function(format!("execute/elr-{workload}-{name}"), |b| {
				b.iter(|| black_box(elr.recognizes_source(&mut source, compiled)))
			});
		}
	}
	group.finish();
	println!(
		"LR counts (states, action slots, populated actions, goto slots): {:?}",
		lr.artifact_counts()
	);
	println!("LR packed retained payload bytes: {}", lr.packed_bytes());
	println!("LR displaced retained payload bytes: {}", lr.displaced_bytes());
	println!("LR defaulted retained payload bytes: {}", lr.defaulted_bytes());
	println!(
		"ELR counts (canonical states, logical actions, transitions, flow edges, grammar nodes, compact states, split witnesses): {:?}",
		elr.artifact_counts()
	);
	println!(
		"LR logical counts (canonical states, IELR groups, split witnesses): {:?}",
		lr.ielr_counts()
	);
	println!(
		"ELR compiled payload (action bytes, flow bytes, closure bytes, action slots): {:?}",
		elr.artifact_bytes()
	);
	let mut profile_source = VecTokenSource::new(
		JSON_INPUT_LONG.iter().map(|token| TerminalSymbol::terminal(*token)).collect(),
	);
	println!(
		"ELR profile long (interpreted, compiled): {:?}, {:?}",
		elr.profile_source(&mut profile_source, false),
		elr.profile_source(&mut profile_source, true)
	);
	println!("Recursive ELR counts: {:?}", recursive.artifact_counts());
	println!("Recursive ELR bytes: {:?}", recursive.artifact_bytes());
	println!(
		"Recursive ELR profile (interpreted, compiled): {:?}, {:?}",
		recursive.profile_source(&mut recursive_source, false),
		recursive.profile_source(&mut recursive_source, true)
	);
}

criterion_group!(benches, parser_backend);
criterion_main!(benches);
