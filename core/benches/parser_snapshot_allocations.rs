use pyglot::backend_bench::ElrBenchmarkPlan;
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::pilot::elr1::driver::RuntimeStackSnapshotMode;
use pyglot::pilot::token::TerminalSymbol;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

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
	println!(
		"{name}: alloc_calls={}, realloc_calls={}, dealloc_calls={}, allocated_bytes={}, deallocated_bytes={}",
		after[0] - before[0],
		after[1] - before[1],
		after[2] - before[2],
		after[3] - before[3],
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

fn main() {
	let json = ElrBenchmarkPlan::json();
	let expression = ElrBenchmarkPlan::expression();
	let right_recursive = ElrBenchmarkPlan::from_grammar_source(RIGHT_RECURSIVE_GRAMMAR);
	let regular_right_part = ElrBenchmarkPlan::from_grammar_source(REGULAR_RIGHT_PART_GRAMMAR);
	let modes = [
		("vector", RuntimeStackSnapshotMode::Vector),
		("persistent-arena", RuntimeStackSnapshotMode::PersistentArena),
		("hash-consed-ids", RuntimeStackSnapshotMode::HashConsedIds),
	];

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
