use std::time::Duration;

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use pyglot::lex::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::TerminalSymbol;

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");
const EXPRESSION_GRAMMAR: &str = "axiom Expr\n\nExpr = Term ((\"+\" | \"-\") Term)*\nTerm = Factor ((\"*\" | \"/\") Factor)*\nFactor = \"n\" | \"(\" Expr \")\"\n";
const RIGHT_RECURSIVE_GRAMMAR: &str = "axiom Chain\n\nChain = \"a\" Chain | \"b\"\n";
const REGULAR_RIGHT_PART_GRAMMAR: &str = "axiom Run\n\nRun = \"a\"*\n";

fn scanner_plan(literals: &[&str]) -> GlobalScannerPlan {
	let mut spec = LexicalSpec::builder();
	for literal in literals {
		spec.emit_literal(*literal, *literal);
	}
	GlobalScannerPlan::build_default(&spec.build()).expect("benchmark scanner plan must build")
}

fn json_list_text(items: usize) -> String {
	let mut text = String::with_capacity(items.saturating_mul(5).saturating_add(2));
	text.push('[');
	for index in 0..items {
		if index != 0 {
			text.push(',');
		}
		text.push_str("true");
	}
	text.push(']');
	text
}

fn nested_expression_text(depth: usize) -> String {
	let mut text = String::with_capacity(depth * 2 + 1);
	text.extend(std::iter::repeat_n('(', depth));
	text.push('n');
	text.extend(std::iter::repeat_n(')', depth));
	text
}

fn right_recursive_text(depth: usize) -> String {
	let mut text = String::with_capacity(depth + 1);
	text.extend(std::iter::repeat_n('a', depth));
	text.push('b');
	text
}

fn regular_text(length: usize) -> String { "a".repeat(length) }

fn json_list_tokens(items: usize) -> Vec<&'static str> {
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

fn nested_expression_tokens(depth: usize) -> Vec<&'static str> {
	let mut tokens = Vec::with_capacity(depth * 2 + 1);
	tokens.extend(std::iter::repeat_n("(", depth));
	tokens.push("n");
	tokens.extend(std::iter::repeat_n(")", depth));
	tokens
}

fn right_recursive_tokens(depth: usize) -> Vec<&'static str> {
	let mut tokens = Vec::with_capacity(depth + 1);
	tokens.extend(std::iter::repeat_n("a", depth));
	tokens.push("b");
	tokens
}

fn regular_tokens(length: usize) -> Vec<&'static str> { vec!["a"; length] }

fn token_source(tokens: &[&str]) -> VecTokenSource {
	VecTokenSource::new(tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect())
}

fn parse_text<const ROOT_MODE: u8>(
	plan: &ParserPlan,
	lexical: &GlobalScannerPlan,
	text: &str,
) -> bool {
	let mut scanner = GlobalScanner::new(text, lexical);
	plan.parse_with_snapshot_root_mode::<ROOT_MODE>(&mut scanner).is_ok()
}

fn add_case<const ROOT_MODE: u8, F, G>(
	group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
	case: &str,
	mode: &str,
	plan: &ParserPlan,
	lexical: &GlobalScannerPlan,
	build_text: F,
	build_tokens: G,
) where
	F: Fn() -> String + Copy,
	G: Fn() -> Vec<&'static str> + Copy,
{
	let text = build_text();
	assert!(
		parse_text::<ROOT_MODE>(plan, lexical, &text),
		"{case} must scan and parse in {mode} mode"
	);
	let token_spellings = build_tokens();
	let mut tokens = token_source(&token_spellings);
	assert!(
		plan.parse_with_snapshot_root_mode::<ROOT_MODE>(&mut tokens).is_ok(),
		"{case} pretokenized input must parse in {mode} mode"
	);
	group.bench_function(format!("pretokenized-parser/{case}-{mode}"), |b| {
		b.iter(|| {
			tokens.reset();
			black_box(plan.parse_with_snapshot_root_mode::<ROOT_MODE>(&mut tokens).is_ok())
		})
	});
	group.bench_function(format!("scanner-plus-parser/{case}-{mode}"), |b| {
		b.iter(|| black_box(parse_text::<ROOT_MODE>(plan, lexical, black_box(&text))))
	});
	group.bench_function(format!("text-build-scanner-parser/{case}-{mode}"), |b| {
		b.iter(|| {
			let text = black_box(build_text());
			black_box(parse_text::<ROOT_MODE>(plan, lexical, black_box(&text)))
		})
	});
}

macro_rules! add_modes {
	($group:ident, $case:expr, $plan:ident, $lexical:ident, $build_text:expr, $build_tokens:expr) => {{
		let case = $case;
		let build_text = $build_text;
		let build_tokens = $build_tokens;
		add_case::<0, _, _>(&mut $group, &case, "vector", &$plan, &$lexical, build_text, build_tokens);
		add_case::<1, _, _>(
			&mut $group,
			&case,
			"persistent-arena",
			&$plan,
			&$lexical,
			build_text,
			build_tokens,
		);
		add_case::<2, _, _>(
			&mut $group,
			&case,
			"hash-consed-ids",
			&$plan,
			&$lexical,
			build_text,
			build_tokens,
		);
	}};
}

fn parser_snapshot_e2e(c: &mut Criterion) {
	let json = ParserPlan::build(JSON_GRAMMAR).expect("JSON parser plan must build");
	let expression = ParserPlan::build(EXPRESSION_GRAMMAR).expect("expression plan must build");
	let right_recursive =
		ParserPlan::build(RIGHT_RECURSIVE_GRAMMAR).expect("right-recursive plan must build");
	let regular = ParserPlan::build(REGULAR_RIGHT_PART_GRAMMAR).expect("regular plan must build");
	let json_scanner = scanner_plan(&["[", "]", ",", "true"]);
	let expression_scanner = scanner_plan(&["(", ")", "+", "-", "*", "/", "n"]);
	let right_scanner = scanner_plan(&["a", "b"]);
	let regular_scanner = scanner_plan(&["a"]);

	let mut group = c.benchmark_group("parser-snapshot-e2e-unprofiled");
	group.sample_size(30);
	group.warm_up_time(Duration::from_millis(200));
	group.measurement_time(Duration::from_secs(1));

	for items in [32, 128, 512, 2_048] {
		add_modes!(
			group,
			format!("json-list-{items}"),
			json,
			json_scanner,
			move || json_list_text(items),
			move || json_list_tokens(items)
		);
	}
	for depth in [32, 128, 512] {
		add_modes!(
			group,
			format!("nested-expression-{depth}"),
			expression,
			expression_scanner,
			move || nested_expression_text(depth),
			move || nested_expression_tokens(depth)
		);
	}
	for depth in [128, 512, 1_024] {
		add_modes!(
			group,
			format!("right-recursive-unwind-{depth}"),
			right_recursive,
			right_scanner,
			move || right_recursive_text(depth),
			move || right_recursive_tokens(depth)
		);
	}
	for length in [512, 1_024] {
		add_modes!(
			group,
			format!("regular-right-part-{length}"),
			regular,
			regular_scanner,
			move || regular_text(length),
			move || regular_tokens(length)
		);
	}
	group.finish();
}

criterion_group!(benches, parser_snapshot_e2e);
criterion_main!(benches);
