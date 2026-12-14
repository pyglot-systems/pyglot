//! Isolates the cost of each structural capability path so optional work is
//! measured separately from ordinary recognition:
//!
//! ```text
//! plan generation      -> structural plan/schema preparation
//! ordinary recognition -> observed parse (discarding) -> tree build -> document
//! query compile        -> query execution over a fixed tree
//! ```
//!
//! A consumer that never builds a `StructuralPlan` pays only the first group.

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::parser::{ParserPlan, SourceParseEvent, SourceParseObserver};
use pyglot::structural::{StructuralDocument, StructuralPlan, StructuralRole, StructuralTree};

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");
const LIST_ITEMS: usize = 512;
const LINEAR_QUERY: &str = "(component:Value (terminal:true) @leaf)";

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

/// A no-op observer isolates pure event-projection overhead: unlike the tree
/// fold it stores nothing, so the difference from ordinary parsing is the
/// observation channel itself, not structural construction.
struct DiscardingObserver;
impl SourceParseObserver for DiscardingObserver {
	fn on_event(&mut self, event: SourceParseEvent<'_>) { black_box(std::mem::discriminant(&event)); }
}

fn structural_paths(c: &mut Criterion) {
	let mut group = c.benchmark_group("structural-paths");
	let list = json_list_text(LIST_ITEMS);
	let scanner_plan = json_scanner_plan();

	// Recognition baseline and plan generation stay on the ordinary path.
	group.bench_function("parser-plan-generation", |b| {
		b.iter(|| black_box(ParserPlan::build(JSON_GRAMMAR).unwrap()));
	});
	let parser = ParserPlan::build(JSON_GRAMMAR).expect("JSON parser plan must build");
	group.bench_function("ordinary-recognition", |b| {
		b.iter(|| {
			let mut scanner = GlobalScanner::new(&list, &scanner_plan);
			assert!(black_box(parser.parse(&mut scanner)).is_ok());
		});
	});

	// Optional structural preparation: schema construction is once per plan,
	// independent of any document.
	group.bench_function("structural-plan-prepare", |b| {
		b.iter(|| black_box(StructuralPlan::new(&parser)));
	});
	let structural = StructuralPlan::new(&parser);
	group.bench_function("role-plan-prepare", |b| {
		b.iter(|| {
			black_box(
				StructuralPlan::with_roles(
					&parser,
					[
						StructuralRole::new("Member", "key", "STRING", true, 0, false),
						StructuralRole::new("Member", "value", "Value", false, 2, false),
					],
				)
				.unwrap(),
			)
		});
	});

	// The observation channel without any retained structure.
	group.bench_function("observed-parse-discarding", |b| {
		b.iter(|| {
			let mut scanner = GlobalScanner::new(&list, &scanner_plan);
			let mut observer = DiscardingObserver;
			assert!(black_box(parser.parse_observed(&mut scanner, &mut observer)).is_ok());
		});
	});

	// Structural materialization for one document snapshot.
	group.bench_function("structural-tree-build", |b| {
		b.iter(|| {
			let mut scanner = GlobalScanner::new(&list, &scanner_plan);
			let tree = StructuralTree::parse(&structural, &mut scanner, list.len()).expect("list parses");
			black_box(tree.root());
		});
	});
	group.bench_function("structural-document", |b| {
		b.iter(|| {
			black_box(StructuralDocument::parse(&structural, &scanner_plan, list.clone()).unwrap());
		});
	});

	// Query lifecycle: compile once per grammar/query pair, execute per tree.
	group.bench_function("query-compile", |b| {
		b.iter(|| black_box(structural.compile_query(LINEAR_QUERY).unwrap()));
	});
	let prepared = structural.compile_query(LINEAR_QUERY).expect("query compiles");
	let mut scanner = GlobalScanner::new(&list, &scanner_plan);
	let tree = StructuralTree::parse(&structural, &mut scanner, list.len()).expect("list parses");
	group.bench_function("query-execute-linear", |b| {
		b.iter(|| {
			let matches = pyglot::structural::query(&tree, &prepared).unwrap();
			black_box(matches.len());
		});
	});
	// Schema/query artifacts are shared across documents by Arc, so repeated
	// documents reuse the prepared generation cost.
	group.bench_function("document-reuses-prepared-plan", |b| {
		b.iter(|| {
			let doc = StructuralDocument::parse(&structural, &scanner_plan, list.clone()).unwrap();
			let matches = pyglot::structural::query(doc.tree(), &prepared).unwrap();
			black_box(matches.len());
		});
	});
	group.finish();
}

criterion_group!(benches, structural_paths);
criterion_main!(benches);
