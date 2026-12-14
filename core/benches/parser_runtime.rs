use criterion::{Criterion, black_box, criterion_group, criterion_main};
use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::pilot::vec_token_source::VecTokenSource;
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::TerminalSymbol;

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");
const EXPRESSION_GRAMMAR: &str = "axiom Expr\n\nExpr = Term ((\"+\" | \"-\") Term)*\nTerm = Factor ((\"*\" | \"/\") Factor)*\nFactor = \"n\" | \"(\" Expr \")\"\n";
const REGULAR_RIGHT_PART_GRAMMAR: &str = "axiom Run\n\nRun = \"a\"*\n";
const RIGHT_RECURSIVE_GRAMMAR: &str = "axiom Chain\n\nChain = \"a\" Chain | \"b\"\n";
const JSON_SMALL: &[&str] =
	&["{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", "]", "}"];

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

fn nested_expression(depth: usize) -> Vec<&'static str> {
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

fn json_list_scanner_plan() -> GlobalScannerPlan {
	let mut spec = LexicalSpec::builder();
	for literal in ["[", "]", ",", "true"] {
		spec.emit_literal(literal, literal);
	}
	GlobalScannerPlan::build_default(&spec.build()).expect("list scanner plan must build")
}

fn source(tokens: &[&str]) -> VecTokenSource {
	VecTokenSource::new(tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect())
}

fn parser_runtime(c: &mut Criterion) {
	let json = ParserPlan::build(JSON_GRAMMAR).expect("JSON parser plan must build");
	let expression =
		ParserPlan::build(EXPRESSION_GRAMMAR).expect("expression parser plan must build");
	let regular_right_part =
		ParserPlan::build(REGULAR_RIGHT_PART_GRAMMAR).expect("regular right-part plan must build");
	let right_recursive =
		ParserPlan::build(RIGHT_RECURSIVE_GRAMMAR).expect("right-recursive plan must build");
	let scanner_plan = json_list_scanner_plan();
	let large_list = json_list_tokens(512);
	let deep_expression = nested_expression(128);
	let cases: [(&str, &ParserPlan, &[&str]); 3] = [
		("json-small", &json, JSON_SMALL),
		("json-list-512", &json, large_list.as_slice()),
		("expression-depth-128", &expression, deep_expression.as_slice()),
	];
	let mut group = c.benchmark_group("parser-runtime-uninstrumented");
	for (name, plan, tokens) in cases {
		let mut source = source(tokens);
		group.bench_function(name, |b| {
			b.iter(|| {
				source.reset();
				assert!(black_box(plan.parse(&mut source).is_ok()), "runtime input must be accepted");
			})
		});
	}

	for items in [16, 32, 64, 128, 256, 1024, 2048] {
		let tokens = json_list_tokens(items);
		let mut input = source(&tokens);
		group.bench_function(format!("json-list-scale-{items}"), |b| {
			b.iter(|| {
				input.reset();
				assert!(black_box(json.parse(&mut input).is_ok()));
			})
		});
	}
	for depth in [16, 32, 64, 256, 512] {
		let tokens = nested_expression(depth);
		let mut input = source(&tokens);
		group.bench_function(format!("nested-expression-scale-{depth}"), |b| {
			b.iter(|| {
				input.reset();
				assert!(black_box(expression.parse(&mut input).is_ok()));
			})
		});
	}
	for length in [16, 32, 64, 128, 256, 512, 1024] {
		let tokens = vec!["a"; length];
		let mut input = source(&tokens);
		group.bench_function(format!("regular-right-part-{length}"), |b| {
			b.iter(|| {
				input.reset();
				assert!(black_box(regular_right_part.parse(&mut input).is_ok()));
			})
		});

		let tokens = right_recursive_chain(length);
		let mut input = source(&tokens);
		group.bench_function(format!("right-recursive-unwind-{length}"), |b| {
			b.iter(|| {
				input.reset();
				assert!(black_box(right_recursive.parse(&mut input).is_ok()));
			})
		});
	}

	// Keep source text, scanner-plan construction, and steady-state parser execution
	// as separate phases; the final row deliberately includes text construction.
	for items in [32, 128, 512, 2048] {
		let text = json_list_text(items);
		let tokens = json_list_tokens(items);
		group.bench_function(format!("token-source-construction-{items}"), |b| {
			b.iter(|| black_box(source(black_box(&tokens))))
		});
		group.bench_function(format!("text-construction-{items}"), |b| {
			b.iter(|| black_box(json_list_text(items)))
		});
		group.bench_function(format!("scanner-plus-parser-{items}"), |b| {
			b.iter(|| {
				let mut scanner = GlobalScanner::new(black_box(&text), &scanner_plan);
				assert!(black_box(json.parse(&mut scanner).is_ok()));
			})
		});
		group.bench_function(format!("text-build-scanner-parser-{items}"), |b| {
			b.iter(|| {
				let text = json_list_text(items);
				let mut scanner = GlobalScanner::new(black_box(&text), &scanner_plan);
				assert!(black_box(json.parse(&mut scanner).is_ok()));
			})
		});
	}
	group.finish();
}

criterion_group!(benches, parser_runtime);
criterion_main!(benches);
