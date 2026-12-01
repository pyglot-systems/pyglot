use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use pyglot::lex::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::TerminalSymbol;

struct CountingSystem;

static ALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static REALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static DEALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);
static DEALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);

// Counts requested allocation traffic, not RSS, allocator-resident capacity, or
// peak live memory. Calls and bytes include allocations plus realloc requests.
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

fn make_token_source(tokens: &[&str]) -> VecTokenSource {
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

fn snapshot() -> [usize; 5] {
	[
		ALLOC_CALLS.load(Ordering::Relaxed),
		REALLOC_CALLS.load(Ordering::Relaxed),
		DEALLOC_CALLS.load(Ordering::Relaxed),
		ALLOCATED_BYTES.load(Ordering::Relaxed),
		DEALLOCATED_BYTES.load(Ordering::Relaxed),
	]
}

fn print_delta(name: &str, before: [usize; 5], after: [usize; 5]) {
	println!(
		"{name}: alloc_calls={}, realloc_calls={}, dealloc_calls={}, allocated_bytes={}, deallocated_bytes={}",
		after[0] - before[0],
		after[1] - before[1],
		after[2] - before[2],
		after[3] - before[3],
		after[4] - before[4],
	);
}

fn measure_pretokenized<const ROOT_MODE: u8, F: Fn() -> Vec<&'static str>>(
	name: &str,
	plan: &ParserPlan,
	build_tokens: &F,
) {
	let token_spellings = build_tokens();
	let mut tokens = make_token_source(&token_spellings);
	let before = snapshot();
	let accepted = plan.parse_with_snapshot_root_mode::<ROOT_MODE>(&mut tokens).is_ok();
	let after = snapshot();
	assert!(accepted, "{name} must be accepted");
	print_delta(name, before, after);
}

fn measure_prebuilt_text<const ROOT_MODE: u8, F: Fn() -> String>(
	name: &str,
	plan: &ParserPlan,
	lexical: &GlobalScannerPlan,
	build_text: &F,
) {
	let text = build_text();
	let before = snapshot();
	let accepted = parse_text::<ROOT_MODE>(plan, lexical, &text);
	let after = snapshot();
	assert!(accepted, "{name} must be accepted");
	print_delta(name, before, after);
}

fn measure_text_build<const ROOT_MODE: u8, F: Fn() -> String>(
	name: &str,
	plan: &ParserPlan,
	lexical: &GlobalScannerPlan,
	build_text: &F,
) {
	let before = snapshot();
	let text = build_text();
	let accepted = parse_text::<ROOT_MODE>(plan, lexical, &text);
	drop(text);
	let after = snapshot();
	assert!(accepted, "{name} must be accepted");
	print_delta(name, before, after);
}

fn measure_modes<F, G>(
	case: &str,
	plan: &ParserPlan,
	lexical: &GlobalScannerPlan,
	build_text: F,
	build_tokens: G,
) where
	F: Fn() -> String,
	G: Fn() -> Vec<&'static str>,
{
	measure_pretokenized::<0, _>(&format!("pretokenized-parser-{case}-vector"), plan, &build_tokens);
	measure_prebuilt_text::<0, _>(
		&format!("scanner-plus-parser-{case}-vector"),
		plan,
		lexical,
		&build_text,
	);
	measure_text_build::<0, _>(
		&format!("text-build-scanner-parser-{case}-vector"),
		plan,
		lexical,
		&build_text,
	);
	measure_pretokenized::<1, _>(
		&format!("pretokenized-parser-{case}-persistent-arena"),
		plan,
		&build_tokens,
	);
	measure_prebuilt_text::<1, _>(
		&format!("scanner-plus-parser-{case}-persistent-arena"),
		plan,
		lexical,
		&build_text,
	);
	measure_text_build::<1, _>(
		&format!("text-build-scanner-parser-{case}-persistent-arena"),
		plan,
		lexical,
		&build_text,
	);
	measure_pretokenized::<2, _>(
		&format!("pretokenized-parser-{case}-hash-consed-ids"),
		plan,
		&build_tokens,
	);
	measure_prebuilt_text::<2, _>(
		&format!("scanner-plus-parser-{case}-hash-consed-ids"),
		plan,
		lexical,
		&build_text,
	);
	measure_text_build::<2, _>(
		&format!("text-build-scanner-parser-{case}-hash-consed-ids"),
		plan,
		lexical,
		&build_text,
	);
}

fn main() {
	let json = ParserPlan::build(JSON_GRAMMAR).expect("JSON parser plan must build");
	let expression = ParserPlan::build(EXPRESSION_GRAMMAR).expect("expression plan must build");
	let right_recursive =
		ParserPlan::build(RIGHT_RECURSIVE_GRAMMAR).expect("right-recursive plan must build");
	let regular = ParserPlan::build(REGULAR_RIGHT_PART_GRAMMAR).expect("regular plan must build");
	let json_scanner = scanner_plan(&["[", "]", ",", "true"]);
	let expression_scanner = scanner_plan(&["(", ")", "+", "-", "*", "/", "n"]);
	let right_scanner = scanner_plan(&["a", "b"]);
	let regular_scanner = scanner_plan(&["a"]);

	for items in [512, 1_024] {
		measure_modes(
			&format!("json-list-{items}"),
			&json,
			&json_scanner,
			move || json_list_text(items),
			move || json_list_tokens(items),
		);
	}
	measure_modes(
		"nested-expression-128",
		&expression,
		&expression_scanner,
		|| nested_expression_text(128),
		|| nested_expression_tokens(128),
	);
	measure_modes(
		"right-recursive-unwind-512",
		&right_recursive,
		&right_scanner,
		|| right_recursive_text(512),
		|| right_recursive_tokens(512),
	);
	measure_modes(
		"regular-right-part-1024",
		&regular,
		&regular_scanner,
		|| regular_text(1_024),
		|| regular_tokens(1_024),
	);
}
