use std::time::Duration;

use criterion::{
	BenchmarkGroup, Criterion, black_box, criterion_group, criterion_main, measurement::WallTime,
};
use pyglot::{
	backend_bench::DenseLrBenchmarkPlan, lexer::vec_token_source::VecTokenSource, parser::ParserPlan,
	pilot::token::TerminalSymbol,
};

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");
const JSON_SMALL: &[&str] =
	&["{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", "]", "}"];
const JSON_LONG: &[&str] = &[
	"{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", ",", "NUMBER", ",", "true", ",",
	"false", ",", "NUMBER", ",", "true", "]", "}",
];
const JSON_NESTED: &[&str] =
	&["[", "[", "[", "true", "]", ",", "{", "STRING", ":", "[", "false", "]", "}", "]", "]"];

fn large_json_list(items: usize) -> Vec<&'static str> {
	let mut tokens = Vec::with_capacity(items.saturating_mul(2).saturating_add(2));
	tokens.push("[");
	for index in 0..items {
		if index != 0 {
			tokens.push(",");
		}
		tokens.push("true");
	}
	tokens.push("]");
	tokens
}

fn add_case(
	group: &mut BenchmarkGroup<'_, WallTime>,
	lr: &DenseLrBenchmarkPlan,
	elr: &ParserPlan,
	name: &str,
	token_names: &[&str],
) {
	let lr_tokens = lr.tokens(token_names);
	let terminal_tokens = token_names.iter().map(|name| TerminalSymbol::terminal(*name)).collect();
	let mut source = VecTokenSource::new(terminal_tokens);
	assert!(lr.recognizes(&lr_tokens), "dense LR fixture {name} must be accepted");
	assert!(
		elr.parse_with_snapshot_root_mode::<1>(&mut source).is_ok(),
		"persistent-arena ELR fixture {name} must be accepted",
	);

	group.bench_function(format!("dense-lr/{name}"), |b| {
		b.iter(|| black_box(lr.recognizes(black_box(&lr_tokens))))
	});
	group.bench_function(format!("persistent-arena-elr/{name}"), |b| {
		b.iter(|| {
			source.reset();
			black_box(elr.parse_with_snapshot_root_mode::<1>(&mut source).is_ok())
		})
	});
}

fn approved_parser_paths(c: &mut Criterion) {
	let lr = DenseLrBenchmarkPlan::json();
	let elr = ParserPlan::build(JSON_GRAMMAR).expect("benchmark JSON parser plan builds");
	let mut group = c.benchmark_group("approved-parser-paths");
	group.sample_size(30);
	group.warm_up_time(Duration::from_millis(500));
	group.measurement_time(Duration::from_secs(2));

	add_case(&mut group, &lr, &elr, "json-small", JSON_SMALL);
	add_case(&mut group, &lr, &elr, "json-long", JSON_LONG);
	add_case(&mut group, &lr, &elr, "json-nested", JSON_NESTED);
	let large = large_json_list(512);
	add_case(&mut group, &lr, &elr, "json-list-512", &large);
	group.finish();
}

criterion_group!(benches, approved_parser_paths);
criterion_main!(benches);
