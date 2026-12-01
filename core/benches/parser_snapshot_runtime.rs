use std::time::Duration;

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use pyglot::backend_bench::ElrBenchmarkPlan;
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::pilot::token::TerminalSymbol;

const REGULAR_RIGHT_PART_GRAMMAR: &str = "axiom Run\n\nRun = \"a\"*\n";
const RIGHT_RECURSIVE_GRAMMAR: &str = "axiom Chain\n\nChain = \"a\" Chain | \"b\"\n";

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

fn deeply_nested_expression(depth: usize) -> Vec<&'static str> {
	let mut tokens = Vec::with_capacity(depth * 2 + 1);
	tokens.extend(std::iter::repeat_n("(", depth));
	tokens.push("n");
	tokens.extend(std::iter::repeat_n(")", depth));
	tokens
}

fn right_recursive_chain(depth: usize) -> Vec<&'static str> {
	let mut tokens = Vec::with_capacity(depth + 1);
	tokens.extend(std::iter::repeat_n("a", depth));
	tokens.push("b");
	tokens
}

fn add_case(
	group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
	case: &str,
	plan: &ElrBenchmarkPlan,
	tokens: &[&str],
) {
	let case = case.to_owned();
	macro_rules! register {
		($mode:literal, $label:literal) => {{
			let case = case.clone();
			let mut source =
				VecTokenSource::new(tokens.iter().copied().map(TerminalSymbol::terminal).collect());
			assert!(
				plan.recognizes_source_snapshot_root_mode::<$mode>(&mut source),
				"benchmark fixture {case} must be accepted in {} mode",
				$label,
			);
			group.bench_function(format!("execute/{case}-{}", $label), |b| {
				b.iter(|| black_box(plan.recognizes_source_snapshot_root_mode::<$mode>(&mut source)))
			});
		}};
	}
	register!(0, "vector");
	register!(1, "persistent-arena");
	register!(2, "hash-consed-ids");
}

fn parser_snapshot_runtime(c: &mut Criterion) {
	let mut group = c.benchmark_group("parser-snapshot-unprofiled");
	group.sample_size(30);
	group.warm_up_time(Duration::from_millis(200));
	group.measurement_time(Duration::from_secs(1));

	let json = ElrBenchmarkPlan::json();
	for items in [128, 512, 1_024] {
		let tokens = large_json_list(items);
		add_case(&mut group, &format!("json-list-{items}"), &json, &tokens);
	}

	let expression = ElrBenchmarkPlan::expression();
	let nested = deeply_nested_expression(128);
	add_case(&mut group, "nested-expression-128", &expression, &nested);

	let right_recursive = ElrBenchmarkPlan::from_grammar_source(RIGHT_RECURSIVE_GRAMMAR);
	for depth in [128, 512, 1_024] {
		let tokens = right_recursive_chain(depth);
		add_case(&mut group, &format!("right-recursive-unwind-{depth}"), &right_recursive, &tokens);
	}

	let regular = ElrBenchmarkPlan::from_grammar_source(REGULAR_RIGHT_PART_GRAMMAR);
	for length in [512, 1_024] {
		let tokens = vec!["a"; length];
		add_case(&mut group, &format!("regular-right-part-{length}"), &regular, &tokens);
	}
	group.finish();
}

criterion_group!(benches, parser_snapshot_runtime);
criterion_main!(benches);
