use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::pilot::vec_token_source::VecTokenSource;
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::TerminalSymbol;

struct CountingSystem;

static ALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static REALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static DEALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);
static DEALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);

// This binary is a one-shot diagnostic; allocator counters are intentionally
// absent from the Criterion timing target.
unsafe impl GlobalAlloc for CountingSystem {
	unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
		ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
		ALLOCATED_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
		unsafe { System.alloc(layout) }
	}

	unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
		DEALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
		DEALLOCATED_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
		unsafe { System.dealloc(pointer, layout) }
	}

	unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
		REALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
		ALLOCATED_BYTES.fetch_add(new_size, Ordering::Relaxed);
		DEALLOCATED_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
		unsafe { System.realloc(pointer, layout, new_size) }
	}
}

#[global_allocator]
static ALLOCATOR: CountingSystem = CountingSystem;

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");
const EXPRESSION_GRAMMAR: &str = "axiom Expr\n\nExpr = Term ((\"+\" | \"-\") Term)*\nTerm = Factor ((\"*\" | \"/\") Factor)*\nFactor = \"n\" | \"(\" Expr \")\"\n";
const REGULAR_RIGHT_PART_GRAMMAR: &str = "axiom Run\n\nRun = \"a\"*\n";
const RIGHT_RECURSIVE_GRAMMAR: &str = "axiom Chain\n\nChain = \"a\" Chain | \"b\"\n";

fn measure_allocations(name: &str, action: impl FnOnce()) {
	let before = snapshot();
	action();
	let after = snapshot();
	println!(
		"{name}: alloc_calls={}, realloc_calls={}, dealloc_calls={}, allocated_bytes={}, deallocated_bytes={}",
		after[0] - before[0],
		after[1] - before[1],
		after[2] - before[2],
		after[3] - before[3],
		after[4] - before[4],
	);
}

fn measure_parse(name: &str, plan: &ParserPlan, spellings: &[&str]) {
	let tokens = spellings.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
	let mut source = VecTokenSource::new(tokens);
	measure_allocations(name, || {
		assert!(plan.parse(&mut source).is_ok(), "{name} must be accepted");
	});
}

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

fn snapshot() -> [usize; 5] {
	[
		ALLOC_CALLS.load(Ordering::Relaxed),
		REALLOC_CALLS.load(Ordering::Relaxed),
		DEALLOC_CALLS.load(Ordering::Relaxed),
		ALLOCATED_BYTES.load(Ordering::Relaxed),
		DEALLOCATED_BYTES.load(Ordering::Relaxed),
	]
}

fn main() {
	let json = ParserPlan::build(JSON_GRAMMAR).expect("JSON parser plan must build");
	let expression =
		ParserPlan::build(EXPRESSION_GRAMMAR).expect("expression parser plan must build");
	let regular_right_part =
		ParserPlan::build(REGULAR_RIGHT_PART_GRAMMAR).expect("regular right-part plan must build");
	let right_recursive =
		ParserPlan::build(RIGHT_RECURSIVE_GRAMMAR).expect("right-recursive plan must build");
	let scanner_plan = json_list_scanner_plan();

	let small = ["{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", "]", "}"];
	measure_parse("json-small", &json, &small);
	for items in [16, 32, 64, 128, 256, 512, 1024, 2048] {
		let tokens = json_list_tokens(items);
		measure_parse(&format!("json-list-{items}"), &json, &tokens);
	}
	for depth in [16, 32, 64, 128, 256, 512] {
		let tokens = nested_expression(depth);
		measure_parse(&format!("nested-expression-{depth}"), &expression, &tokens);
	}
	for depth in [16, 32, 64, 128, 256, 512] {
		let tokens = right_recursive_chain(depth);
		measure_parse(&format!("right-recursive-unwind-{depth}"), &right_recursive, &tokens);
	}
	for length in [32, 64, 128, 256, 512, 1024] {
		let tokens = vec!["a"; length];
		measure_parse(&format!("regular-right-part-{length}"), &regular_right_part, &tokens);
	}

	for items in [32, 128, 512, 2048] {
		let tokens = json_list_tokens(items);
		measure_allocations(&format!("token-source-construction-{items}"), || {
			let input =
				VecTokenSource::new(tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect());
			std::hint::black_box(input);
		});
		measure_allocations(&format!("text-construction-{items}"), || {
			std::hint::black_box(json_list_text(items));
		});
		let text = json_list_text(items);
		measure_allocations(&format!("scanner-plus-parser-{items}"), || {
			let mut scanner = GlobalScanner::new(&text, &scanner_plan);
			assert!(json.parse(&mut scanner).is_ok());
		});
		measure_allocations(&format!("text-build-scanner-parser-{items}"), || {
			let text = json_list_text(items);
			let mut scanner = GlobalScanner::new(&text, &scanner_plan);
			assert!(json.parse(&mut scanner).is_ok());
		});
	}
}
