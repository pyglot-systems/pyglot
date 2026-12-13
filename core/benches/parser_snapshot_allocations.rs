use pyglot::backend_bench::{DenseLrBenchmarkPlan, ElrBenchmarkPlan};
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::parser::ParserPlan;
use pyglot::pilot::elr1::driver::RuntimeStackSnapshotMode;
use pyglot::pilot::token::TerminalSymbol;
use pyglot::runtime::{RuntimeTokenSource, Terminal};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

mod metadata;

struct CountingSystem;

static ALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static REALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static DEALLOC_CALLS: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);
static DEALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);

// This single-threaded diagnostic counts requested bytes, not RSS, allocator-
// resident capacity, or peak live memory. `alloc_calls` excludes realloc calls;
// allocated bytes sum alloc sizes and realloc new sizes, while deallocated bytes
// sum dealloc sizes and the old layout size for each realloc.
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
const JSON_SMALL: &[&str] =
	&["{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", "]", "}"];
const JSON_LONG: &[&str] = &[
	"{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", ",", "NUMBER", ",", "true", ",",
	"false", ",", "NUMBER", ",", "true", "]", "}",
];
const JSON_NESTED: &[&str] =
	&["[", "[", "[", "true", "]", ",", "{", "STRING", ":", "[", "false", "]", "}", "]", "]"];
const RIGHT_RECURSIVE_GRAMMAR: &str = "axiom Chain\n\nChain = \"a\" Chain | \"b\"\n";
const REGULAR_RIGHT_PART_GRAMMAR: &str = "axiom Run\n\nRun = \"a\"*\n";

fn snapshot() -> [usize; 5] {
	[
		ALLOC_CALLS.load(Ordering::Relaxed),
		REALLOC_CALLS.load(Ordering::Relaxed),
		DEALLOC_CALLS.load(Ordering::Relaxed),
		ALLOCATED_BYTES.load(Ordering::Relaxed),
		DEALLOCATED_BYTES.load(Ordering::Relaxed),
	]
}

fn source(tokens: &[&str]) -> VecTokenSource {
	VecTokenSource::new(tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect())
}

struct RuntimeNames(Vec<Terminal>, usize);
impl RuntimeTokenSource for RuntimeNames {
	fn peek(&mut self) -> Option<&str> { self.0.get(self.1).map(Terminal::name) }
	fn bump(&mut self) { self.1 += 1; }
}

/// Allocation probe over a preallocated ID slice from the same plan vocabulary.
struct RuntimeIds<'a> {
	ids: &'a [u32],
	vocabulary: &'a [String],
	index: usize,
}
impl RuntimeTokenSource for RuntimeIds<'_> {
	fn peek(&mut self) -> Option<&str> {
		self.ids.get(self.index).and_then(|id| self.vocabulary.get(*id as usize)).map(String::as_str)
	}
	fn peek_terminal_id(&mut self, vocabulary: &[String]) -> Option<Option<u32>> {
		self.ids.get(self.index).map(|id| ((*id as usize) < vocabulary.len()).then_some(*id))
	}
	fn precomputed_terminal_ids(&self) -> bool { true }
	fn bump(&mut self) { self.index += 1; }
}

fn runtime_ids(vocabulary: &[String], spellings: &[&str]) -> Vec<u32> {
	spellings
		.iter()
		.map(|name| {
			vocabulary.binary_search_by(|candidate| candidate.as_str().cmp(name)).unwrap() as u32
		})
		.collect()
}

fn measure_path(name: &str, token_count: usize, action: impl FnOnce() -> bool) {
	let before = snapshot();
	let accepted = std::hint::black_box(action());
	let after = snapshot();
	assert!(accepted, "{name} must be accepted");
	let allocated_bytes = after[3] - before[3];
	let bytes_per_token = if token_count == 0 {
		"n/a".into()
	} else {
		format!("{:.3}", allocated_bytes as f64 / token_count as f64)
	};
	println!(
		"allocation,{name},tokens={token_count},alloc_calls={},realloc_calls={},dealloc_calls={},allocated_bytes={allocated_bytes},allocated_bytes_per_token={bytes_per_token},deallocated_bytes={}",
		after[0] - before[0],
		after[1] - before[1],
		after[2] - before[2],
		after[4] - before[4],
	);
}

fn measure_matched_paths(
	name: &str,
	parser: &ParserPlan,
	lr: &DenseLrBenchmarkPlan,
	token_names: &[&str],
) {
	let bytes = parser.runtime_artifact_bytes().unwrap();
	let decoded = pyglot::runtime::RuntimePlan::from_bytes(&bytes).unwrap();
	let validated = pyglot::runtime::ValidatedPlan::new(decoded.clone()).unwrap();
	let vocabulary = &validated.as_plan().dispatch.terminals;
	let dense_ids = lr.tokens(token_names);
	let mut dense_name_ids = Vec::with_capacity(token_names.len());
	let runtime_token_ids = runtime_ids(vocabulary, token_names);
	let mut public_source = source(token_names);
	let mut old_source = source(token_names);
	let mut raw_names =
		RuntimeNames(token_names.iter().map(|name| Terminal::new(*name)).collect(), 0);
	let mut validated_names =
		RuntimeNames(token_names.iter().map(|name| Terminal::new(*name)).collect(), 0);
	let mut id_source = RuntimeIds { ids: &runtime_token_ids, vocabulary, index: 0 };

	measure_path(&format!("{name}/dense-preallocated-ids"), token_names.len(), || {
		lr.recognizes(&dense_ids)
	});
	measure_path(&format!("{name}/dense-name-adaptation"), token_names.len(), || {
		lr.recognizes_names(token_names, &mut dense_name_ids)
	});
	measure_path(&format!("{name}/persistent-arena-mode1"), token_names.len(), || {
		old_source.reset();
		parser.parse_with_snapshot_root_mode::<1>(&mut old_source).is_ok()
	});
	measure_path(&format!("{name}/shared-runtime-public"), token_names.len(), || {
		public_source.reset();
		parser.parse(&mut public_source).is_ok()
	});
	measure_path(&format!("{name}/decoded-runtime-raw"), token_names.len(), || {
		raw_names.1 = 0;
		decoded.parse(&mut raw_names, None).is_ok()
	});
	measure_path(&format!("{name}/decoded-runtime-validated-name"), token_names.len(), || {
		validated_names.1 = 0;
		pyglot::runtime::parse_runtime_plan(&validated, &mut validated_names, None).is_ok()
	});
	measure_path(&format!("{name}/decoded-runtime-validated-id"), token_names.len(), || {
		id_source.index = 0;
		pyglot::runtime::parse_runtime_plan(&validated, &mut id_source, None).is_ok()
	});
}

fn json_list(items: usize) -> Vec<&'static str> {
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

fn measure(
	name: &str,
	plan: &ElrBenchmarkPlan,
	spellings: &[&str],
	mode: RuntimeStackSnapshotMode,
) {
	let mut source = source(spellings);
	let before = snapshot();
	assert!(plan.recognizes_source_snapshot_mode(&mut source, mode), "{name} must be accepted");
	let after = snapshot();
	let tokens = spellings.len();
	let allocated_bytes = after[3] - before[3];
	println!(
		"allocation,{name},tokens={tokens},alloc_calls={},realloc_calls={},dealloc_calls={},allocated_bytes={allocated_bytes},allocated_bytes_per_token={:.3},deallocated_bytes={}",
		after[0] - before[0],
		after[1] - before[1],
		after[2] - before[2],
		allocated_bytes as f64 / tokens.max(1) as f64,
		after[4] - before[4],
	);
	#[cfg(not(feature = "backend-bench-unprofiled"))]
	{
		// This separate second parse emits operation counters; it is outside the
		// allocator snapshot above and must not be mixed into its byte totals.
		let profile = plan.profile_source_snapshot_mode(&mut source, mode);
		println!(
			"{name}-profile: guard_inserts={}, bucket_probes={}, duplicate_hits={}, depth_sum={}, snapshots={}, snapshot_bytes={}, root_pushes={}, root_nodes={}, root_reuses={}, root_record_bytes={}, root_eq_checks={}",
			profile.no_progress_insertions,
			profile.no_progress_bucket_probes,
			profile.no_progress_duplicate_hits,
			profile.no_progress_insert_stack_depth_sum,
			profile.no_progress_unique_snapshots,
			profile.no_progress_snapshot_payload_bytes,
			profile.no_progress_root_pushes,
			profile.no_progress_root_nodes,
			profile.no_progress_root_reuses,
			profile.no_progress_root_payload_bytes,
			profile.no_progress_root_equality_checks,
		);
	}
	#[cfg(feature = "backend-bench-unprofiled")]
	println!("{name}-profile: disabled by backend-bench-unprofiled");
}

fn measure_grammar_allocations(name: &str, grammar: &str, token_names: &[&str]) {
	let parser = ParserPlan::build(grammar).expect("benchmark parser plan builds");
	let lr = DenseLrBenchmarkPlan::from_grammar_source(grammar);
	measure_matched_paths(name, &parser, &lr, token_names);
}

fn main() {
	metadata::print();
	let json = ElrBenchmarkPlan::json();
	let expression = ElrBenchmarkPlan::expression();
	let right_recursive = ElrBenchmarkPlan::from_grammar_source(RIGHT_RECURSIVE_GRAMMAR);
	let regular_right_part = ElrBenchmarkPlan::from_grammar_source(REGULAR_RIGHT_PART_GRAMMAR);
	let modes = [
		("vector", RuntimeStackSnapshotMode::Vector),
		("persistent-arena", RuntimeStackSnapshotMode::PersistentArena),
		("hash-consed-ids", RuntimeStackSnapshotMode::HashConsedIds),
	];
	let json_parser = ParserPlan::build(JSON_GRAMMAR).expect("benchmark JSON parser plan builds");
	let dense_json = DenseLrBenchmarkPlan::json();
	measure_matched_paths("json-small", &json_parser, &dense_json, JSON_SMALL);
	measure_matched_paths("json-long", &json_parser, &dense_json, JSON_LONG);
	measure_matched_paths("json-nested", &json_parser, &dense_json, JSON_NESTED);
	let json_512 = json_list(512);
	measure_matched_paths("json-list-512", &json_parser, &dense_json, &json_512);

	let repeat_a = vec!["a"; 128];
	measure_grammar_allocations("repetition-128", REGULAR_RIGHT_PART_GRAMMAR, &repeat_a);
	let recursive_grammar = RIGHT_RECURSIVE_GRAMMAR;
	let recursive_tokens = right_recursive_chain(128);
	measure_grammar_allocations("right-recursion-128", recursive_grammar, &recursive_tokens);
	let nullable_grammar = "axiom Start\n\nStart = \"a\"? \"b\"?\n";
	measure_grammar_allocations("nullable-empty", nullable_grammar, &[]);
	measure_grammar_allocations("nullable-prefix", nullable_grammar, &["a"]);
	let mut reductions = String::from("axiom R0\n\n");
	for rule in 0..8 {
		reductions.push_str(&format!("R{rule} = R{}\n", rule + 1));
	}
	reductions.push_str("R8 = \"a\"\n");
	measure_grammar_allocations("reduction-chain-8", &reductions, &["a"]);
	let wide_terminals: Vec<String> = (0..128).map(|id| format!("T{id}")).collect();
	let mut wide_grammar = String::from("axiom Start\n\nStart = ");
	wide_grammar.push_str(
		&wide_terminals
			.iter()
			.map(|terminal| format!("\"{terminal}\""))
			.collect::<Vec<_>>()
			.join(" | "),
	);
	wide_grammar.push('\n');
	measure_grammar_allocations(
		"large-vocabulary-128",
		&wide_grammar,
		&[wide_terminals.last().unwrap().as_str()],
	);

	for (items, plan) in [(512, &json), (1024, &json)] {
		let tokens = json_list(items);
		for (name, mode) in modes {
			measure(&format!("json-list-{items}-{name}"), plan, &tokens, mode);
		}
	}
	let tokens = nested_expression(128);
	for (name, mode) in modes {
		measure(&format!("nested-expression-128-{name}"), &expression, &tokens, mode);
	}
	let tokens = right_recursive_chain(512);
	for (name, mode) in modes {
		measure(&format!("right-recursive-unwind-512-{name}"), &right_recursive, &tokens, mode);
	}
	let tokens = vec!["a"; 1024];
	for (name, mode) in modes {
		measure(&format!("regular-right-part-1024-{name}"), &regular_right_part, &tokens, mode);
	}
}
