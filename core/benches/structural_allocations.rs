//! One-shot allocation and retained-storage diagnostics for structural paths.
//! Allocator counters are intentionally absent from any Criterion timing
//! target (same convention as `parser_allocations`).
//!
//! Reported retained storage counts live `Vec` lengths, not capacities; the
//! accounting boundary is stated with each figure.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::parser::{ParserPlan, SourceParseObserver};
use pyglot::structural::{StructuralDocument, StructuralNode, StructuralPlan, StructuralRole};

struct CountingSystem;

static ALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingSystem {
	unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
		ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
		ALLOCATED_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
		unsafe { System.alloc(layout) }
	}

	unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
		unsafe { System.dealloc(pointer, layout) }
	}

	unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
		ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
		ALLOCATED_BYTES.fetch_add(new_size, Ordering::Relaxed);
		unsafe { System.realloc(pointer, layout, new_size) }
	}
}

#[global_allocator]
static ALLOCATOR: CountingSystem = CountingSystem;

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");

fn measure(name: &str, action: impl FnOnce()) {
	// Zero the counters, run exactly one measured action, then read the
	// delta directly; swapping first makes the second swap the difference.
	let _ = ALLOC_CALLS.swap(0, Ordering::Relaxed);
	let _ = ALLOCATED_BYTES.swap(0, Ordering::Relaxed);
	action();
	let calls = ALLOC_CALLS.swap(0, Ordering::Relaxed);
	let bytes = ALLOCATED_BYTES.swap(0, Ordering::Relaxed);
	println!("{name}: alloc_calls={calls}, allocated_bytes={bytes}");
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

fn json_scanner_plan() -> GlobalScannerPlan {
	let mut spec = LexicalSpec::builder();
	for literal in ["[", "]", ",", "true"] {
		spec.emit_literal(literal, literal);
	}
	GlobalScannerPlan::build_default(&spec.build()).expect("list scanner plan must build")
}

struct DiscardingObserver;
impl SourceParseObserver for DiscardingObserver {}

fn main() {
	let parser = ParserPlan::build(JSON_GRAMMAR).expect("JSON parser plan must build");
	let scanner_plan = json_scanner_plan();

	// Generation costs: schema preparation and query compilation, once per
	// plan, reused by every document and execution.
	measure("structural-plan-prepare", || {
		std::hint::black_box(StructuralPlan::new(&parser));
	});
	let structural = StructuralPlan::new(&parser);
	measure("role-plan-prepare", || {
		std::hint::black_box(
			StructuralPlan::with_roles(
				&parser,
				[
					StructuralRole::new("Member", "key", "STRING", true, 0, false),
					StructuralRole::new("Member", "value", "Value", false, 2, false),
				],
			)
			.unwrap(),
		);
	});
	measure("query-compile", || {
		std::hint::black_box(
			structural.compile_query("(component:Value (terminal:true) @leaf)").unwrap(),
		);
	});
	let prepared =
		structural.compile_query("(component:Value (terminal:true) @leaf)").expect("compiles");

	for items in [128usize, 512, 2048] {
		let text = json_list_text(items);
		measure(&format!("ordinary-recognition-{items}"), || {
			let mut scanner = GlobalScanner::new(&text, &scanner_plan);
			assert!(parser.parse(&mut scanner).is_ok());
		});
		measure(&format!("observed-parse-discarding-{items}"), || {
			let mut scanner = GlobalScanner::new(&text, &scanner_plan);
			assert!(parser.parse_observed(&mut scanner, &mut DiscardingObserver).is_ok());
		});
		measure(&format!("structural-tree-build-{items}"), || {
			let mut scanner = GlobalScanner::new(&text, &scanner_plan);
			let tree = pyglot::structural::StructuralTree::parse(&structural, &mut scanner, text.len())
				.expect("list parses");
			std::hint::black_box(tree.root());
		});
		measure(&format!("structural-document-{items}"), || {
			std::hint::black_box(
				StructuralDocument::parse(&structural, &scanner_plan, text.as_str()).unwrap(),
			);
		});
		let doc = StructuralDocument::parse(&structural, &scanner_plan, text.as_str()).unwrap();
		measure(&format!("query-execute-{items}"), || {
			std::hint::black_box(pyglot::structural::query(doc.tree(), &prepared).unwrap().len());
		});
	}

	// Retained storage after one document at the largest size. Live lengths;
	// Vec capacities may round upward and are excluded from this boundary.
	let text = json_list_text(2048);
	let doc = StructuralDocument::parse(&structural, &scanner_plan, text.clone()).unwrap();
	let nodes = doc.tree().nodes().len();
	// Component-collapsed trees give every non-root node exactly one parent
	// edge, so the edge arena holds nodes - 1 ids.
	let edges = nodes.saturating_sub(1);
	let kinds = doc.schema().kind_count();
	println!(
		"retained-2048: nodes={nodes}, node_bytes={}, edge_ids={edges}, edge_bytes={}, schema_kinds={kinds}, source_bytes={}",
		nodes * std::mem::size_of::<StructuralNode>(),
		edges * std::mem::size_of::<usize>(),
		text.len(),
	);

	// Reuse across documents pays only per-document tree cost; the schema Arc
	// clone is pointer-sized, so preparation stays amortized.
	let before_calls = ALLOC_CALLS.load(Ordering::Relaxed);
	let before_bytes = ALLOCATED_BYTES.load(Ordering::Relaxed);
	for _ in 0..16 {
		let doc = StructuralDocument::parse(&structural, &scanner_plan, text.clone()).unwrap();
		std::hint::black_box(pyglot::structural::query(doc.tree(), &prepared).unwrap().len());
	}
	println!(
		"prepared-reuse-per-document: alloc_calls={}/16, allocated_bytes={}/16",
		(ALLOC_CALLS.load(Ordering::Relaxed) - before_calls) / 16,
		(ALLOCATED_BYTES.load(Ordering::Relaxed) - before_bytes) / 16,
	);
}
