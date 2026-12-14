//! Shared measurement machinery for the repository's preparation- and
//! dispatch-cost instrumentation tools. Compiled into each host tool by
//! `#[path]` inclusion (`core/tools/measure/dispatch_shape_metrics.rs`,
//! `core/tools/measure/plan_metrics.rs`) and into the pinning test
//! (`core/tests/dispatch_shape_measurement.rs`), so the pinned numbers and the
//! reported numbers come from one implementation without adding a public API
//! surface to the library.
//!
//! # What this module may and may not do
//!
//! It *measures*, it never re-decides: every function here reads facts that the
//! runtime already published (`pyglot::recognizer` public fields and the codec's own
//! canonical encoder) and reduces them to counts, histograms and byte totals. It
//! contains no engine, no dispatch alternative and no mode switch, and nothing it
//! computes can influence recognition — a measurement that changed a parse result
//! would be a defect of the worst kind, because the whole point of these numbers
//! is to describe the deployed runtime as it actually is.
//!
//! # Byte-exactness classes
//!
//! Reported byte totals belong to two classes and the tools label them as such:
//!
//! * **Codec-exact** — obtained by asking the codec itself to serialize
//!   ([`RuntimePlan::to_bytes`]), so the number is the byte count the deployment
//!   route would carry, not an inference.
//! * **Externally derived** — obtained by arithmetic on codec-exact totals (for
//!   example the sidecar section size as `total − recognition section`). The
//!   derivation is only trustworthy when the input is canonical, so
//!   [`frame_split`] checks that the decoded plan re-serializes to a prefix of
//!   the bytes it came from and says so when it does not.
//!
//! Deliberately absent: per-*group* byte sizes inside the PLAN payload. The
//! payload is one flat field sequence with no group tags, and reproducing its
//! byte layout outside the codec would duplicate wire knowledge the codec owns
//! (and that would drift silently). Group costs are therefore reported as item
//! counts, plus the exact `u32` array payload bytes of the three dense dispatch
//! tables, which follow from the fixed-width little-endian encoding the module
//! documents and need no layout reslicing.

// Each host tool uses a subset of these helpers; a helper unused by one host is
// not dead code in the shared module, and the pinning test deliberately uses
// only the parts it pins.
#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

use pyglot::recognizer::{RuntimePlan, RuntimeSymbol};

/// Dense-row occupancy bucket width used by every recorded sweep.
///
/// Four cells per bucket keeps a single-terminal row (`0` or `1` occupied)
/// distinguishable from a couple of actions while keeping the printed histogram
/// short enough to record verbatim. The bucket boundaries are printed in the tool
/// header because a histogram without its boundaries is not reproducible.
pub const OCCUPANCY_BUCKET_WIDTH: usize = 4;

/// Plan-level shape facts of a decoded runtime plan: the dimensions a dispatch
/// table is built over, plus the payload-group item counts that explain where the
/// deployed bytes go.
///
/// Every field is a count of something already public on [`RuntimePlan`]; the
/// struct exists so the tools and the pinning test agree on *which* counts are
/// the plan shape instead of each re-deriving a different subset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanShape {
	pub states: usize,
	pub grammar_rules: usize,
	pub grammar_nodes: usize,
	pub grammar_edges: usize,
	/// Authored terminals in the dispatch vocabulary (the action/goto column
	/// domain). The end-of-input column is separate and never borrows one of
	/// these coordinates.
	pub dispatch_terminals: usize,
	/// Nonterminal (rule-id) goto columns.
	pub dispatch_nonterminals: usize,
	pub reductions: usize,
	pub pilot_transitions: usize,
	/// Sum of per-state static candidate (pi) entries.
	pub state_candidates: usize,
	/// Sum of per-state lookahead atoms over those candidates.
	pub candidate_lookahead_atoms: usize,
	/// Sum of per-state shifted base nodes.
	pub state_base_nodes: usize,
	/// Largest single-state candidate count: the row height the executor's
	/// per-state candidate context reaches at its widest.
	pub max_state_candidates: usize,
	pub initial_sets: usize,
	pub candidate_flows: usize,
	pub closure_recipes: usize,
	pub closure_steps: usize,
}

impl PlanShape {
	/// Reads the shape of an already-decoded plan. Pure observation: it validates
	/// nothing and re-derives no topology.
	pub fn of_plan(plan: &RuntimePlan) -> Self {
		let state_candidates: usize = plan.states.iter().map(|state| state.candidates.len()).sum();
		let candidate_lookahead_atoms: usize = plan
			.states
			.iter()
			.flat_map(|state| state.candidates.iter().map(|candidate| candidate.lookahead.len()))
			.sum();
		let state_base_nodes: usize = plan.states.iter().map(|state| state.base_nodes.len()).sum();
		let max_state_candidates =
			plan.states.iter().map(|state| state.candidates.len()).max().unwrap_or(0);
		let closure_steps: usize = plan.closure_recipes.iter().map(|recipe| recipe.steps.len()).sum();
		Self {
			states: plan.states.len(),
			grammar_rules: plan.grammar.rules.len(),
			grammar_nodes: plan.grammar.nodes.len(),
			grammar_edges: plan.grammar.edges.len(),
			dispatch_terminals: plan.dispatch.terminals.len(),
			dispatch_nonterminals: plan.dispatch.nonterminals.len(),
			reductions: plan.dispatch.reductions.len(),
			pilot_transitions: plan.transitions.len(),
			state_candidates,
			candidate_lookahead_atoms,
			state_base_nodes,
			max_state_candidates,
			initial_sets: plan.initial_terminals.len(),
			candidate_flows: plan.candidate_flows.len(),
			closure_recipes: plan.closure_recipes.len(),
			closure_steps,
		}
	}
}

/// One of the three dense dispatch tables a decoded plan deploys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchTable {
	/// `states x (terminals + 1)` action codes; the trailing column is genuine
	/// end-of-input. The driver reads this table for every decision.
	Action,
	/// `states x terminals` terminal goto targets (state id plus one). Decoded and
	/// validated like the others, but never consulted by the ELR(0) driver: a
	/// shift's destination is the action code itself (`code − 1`), so these entries
	/// are carried-and-validated bytes on the recognition path. The occupancy
	/// reported for this table is therefore a representation cost, not an
	/// actionability fact — recorded as such because a dispatch-layout decision has
	/// to know that this table is currently unread at run time.
	TerminalGoto,
	/// `states x nonterminals` nonterminal goto targets (state id plus one), indexed
	/// after a reduction by `state * nonterminals + lhs_column`: the one goto table
	/// the driver consults.
	NonterminalGoto,
}

impl DispatchTable {
	/// Stable machine-readable name used in every recorded report.
	pub fn label(self) -> &'static str {
		match self {
			Self::Action => "action",
			Self::TerminalGoto => "terminal_goto",
			Self::NonterminalGoto => "nonterminal_goto",
		}
	}
}

/// Bucketed per-row occupancy of one dense dispatch table.
///
/// Bucket `i` covers rows whose occupied-cell count is in
/// `i * bucket_width .. (i + 1) * bucket_width`, so bucket `0` counts the rows
/// with **no** occupied cell at all — the fully empty rows a compact layout would
/// not address. `row_count` is always the plan's state count, so the empty-row
/// number is never implicit in a truncated histogram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OccupancyHistogram {
	pub bucket_width: usize,
	/// Row counts per bucket; the vector is sized so the widest observed row fits.
	pub buckets: Vec<u64>,
	pub row_count: usize,
	pub max_observed: usize,
}

impl OccupancyHistogram {
	/// Buckets `occupied` into a histogram of width `bucket_width`, sized for at
	/// most `row_capacity` occupied cells per row. A value above the capacity
	/// widens the histogram rather than saturating, so an unexpected shape shows
	/// up as an extra bucket instead of hiding inside the last one.
	pub fn from_row_occupancy(occupied_per_row: &[usize], bucket_width: usize) -> Self {
		let bucket_width = bucket_width.max(1);
		let max_observed = occupied_per_row.iter().copied().max().unwrap_or(0);
		let bucket_count = max_observed / bucket_width + 1;
		let mut buckets = vec![0u64; bucket_count];
		for &occupied in occupied_per_row {
			buckets[occupied / bucket_width] += 1;
		}
		Self { bucket_width, buckets, row_count: occupied_per_row.len(), max_observed }
	}

	/// Half-open occupied-cell range a bucket index covers, for the printed label.
	pub fn bucket_range(&self, index: usize) -> std::ops::Range<usize> {
		index * self.bucket_width..(index + 1) * self.bucket_width
	}

	/// Rows whose row is completely unoccupied (bucket `0`'s lower edge only: a
	/// row with zero occupied cells, not every row in bucket `0`).
	pub fn empty_rows(&self, occupied_per_row: &[usize]) -> usize {
		occupied_per_row.iter().filter(|&&occupied| occupied == 0).count()
	}
}

/// Occupancy of one dense table: what is addressable, what is actually used, and
/// how the used cells are distributed over rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableOccupancy {
	pub table: DispatchTable,
	/// Dense rows = plan states; validity pins each table to `states x width`.
	pub rows: usize,
	/// Addressable cells per row.
	pub row_width: usize,
	/// `rows x row_width`: cells the deployed representation allocates.
	pub addressable_cells: usize,
	/// Cells that carry an action or a goto target rather than an empty slot. For
	/// the action table a cell counts as occupied when its code is neither the empty
	/// code `0` nor the conflict/error sentinel `u32::MAX` — the executor's own
	/// actionable test, the one it also applies when it derives a state's expected
	/// atoms — so the action table's occupancy is an actionability fact. For a goto
	/// table a cell counts as occupied when its stored `state id + 1` target is
	/// non-zero; that is actionability for `nonterminal_goto`, which the driver
	/// indexes after a reduction, and carried-but-unread density for
	/// `terminal_goto`, which the driver never reads because a shift target is the
	/// action code minus one.
	pub occupied_cells: usize,
	/// Action-table cells holding the conflict/error sentinel. Reported apart
	/// from `occupied_cells` because they are addressable, decode to *no* action,
	/// and are therefore bytes a compact layout still could not drop. Zero for
	/// the goto tables.
	pub error_cells: usize,
	/// `addressable_cells − occupied_cells − error_cells`.
	pub empty_cells: usize,
	pub histogram: OccupancyHistogram,
	/// Rows with no occupied and no error cell.
	pub empty_rows: usize,
	pub max_row_occupancy: usize,
}

/// Occupancy of the action table, split by action family.
///
/// A shift cell and a reduce cell are both occupied, but they are different
/// mechanisms: a shift selects a state, a reduce selects an interned reduction
/// descriptor. A dispatch layout discussion needs to know how many of the
/// occupied cells are which, so both the aggregate and the per-row distribution
/// are recorded separately from the combined row occupancy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionOccupancy {
	pub base: TableOccupancy,
	pub shift_cells: usize,
	pub reduce_cells: usize,
	/// Per-row shift counts (column domain: terminals plus end-of-input).
	pub shift_histogram: OccupancyHistogram,
	/// Per-row reduce counts over the same columns.
	pub reduce_histogram: OccupancyHistogram,
}

/// The three dense tables of a decoded plan, measured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanOccupancy {
	pub action: ActionOccupancy,
	pub terminal_goto: TableOccupancy,
	pub nonterminal_goto: TableOccupancy,
}

impl PlanOccupancy {
	/// The tables in the order every recorded report prints them.
	pub fn tables(&self) -> [&TableOccupancy; 3] {
		[&self.action.base, &self.terminal_goto, &self.nonterminal_goto]
	}
}

/// Measures the three dense tables of a decoded plan.
pub fn plan_occupancy(plan: &RuntimePlan, bucket_width: usize) -> PlanOccupancy {
	let states = plan.states.len();
	let terminals = plan.dispatch.terminals.len();
	let nonterminals = plan.dispatch.nonterminals.len();
	PlanOccupancy {
		action: action_occupancy(plan, states, terminals + 1, bucket_width),
		terminal_goto: goto_occupancy(
			DispatchTable::TerminalGoto,
			&plan.dispatch.terminal_targets,
			states,
			terminals,
			bucket_width,
		),
		nonterminal_goto: goto_occupancy(
			DispatchTable::NonterminalGoto,
			&plan.dispatch.nonterminal_targets,
			states,
			nonterminals,
			bucket_width,
		),
	}
}

fn action_occupancy(
	plan: &RuntimePlan,
	rows: usize,
	row_width: usize,
	bucket_width: usize,
) -> ActionOccupancy {
	let codes = &plan.dispatch.action_codes;
	// Action-code domain, as the generator's dispatch encoder defines it: `0` is
	// empty, `u32::MAX` is the conflict/error sentinel, `1..=states` are shifts to
	// state `code - 1`, and anything above that is `states + 1 + reduction_id`.
	let state_count = plan.states.len() as u32;
	let mut per_row = vec![0usize; rows];
	let mut per_row_shift = vec![0usize; rows];
	let mut per_row_reduce = vec![0usize; rows];
	let mut per_row_error = vec![0usize; rows];
	for (index, &code) in codes.iter().enumerate() {
		let row = index / row_width.max(1);
		if row >= rows {
			// A decoded plan cannot reach this (`validate` pins the length to
			// `states x width`), but a hand-built plan handed straight to the
			// measurement must not panic: the row is simply not attributed.
			break;
		}
		if code == u32::MAX {
			per_row_error[row] += 1;
		} else if code == 0 {
			continue;
		} else {
			per_row[row] += 1;
			if code <= state_count {
				per_row_shift[row] += 1;
			} else {
				per_row_reduce[row] += 1;
			}
		}
	}
	let occupied = per_row.iter().sum();
	let error_cells = per_row_error.iter().sum();
	let base = build_occupancy(
		DispatchTable::Action,
		rows,
		row_width,
		occupied,
		error_cells,
		&per_row,
		bucket_width,
	);
	ActionOccupancy {
		base,
		shift_cells: per_row_shift.iter().sum(),
		reduce_cells: per_row_reduce.iter().sum(),
		shift_histogram: OccupancyHistogram::from_row_occupancy(&per_row_shift, bucket_width),
		reduce_histogram: OccupancyHistogram::from_row_occupancy(&per_row_reduce, bucket_width),
	}
}

fn goto_occupancy(
	table: DispatchTable,
	targets: &[u32],
	rows: usize,
	row_width: usize,
	bucket_width: usize,
) -> TableOccupancy {
	let mut per_row = vec![0usize; rows];
	for (index, &target) in targets.iter().enumerate() {
		let row = index / row_width.max(1);
		if row >= rows {
			break;
		}
		if target != 0 {
			per_row[row] += 1;
		}
	}
	let occupied = per_row.iter().sum();
	build_occupancy(table, rows, row_width, occupied, 0, &per_row, bucket_width)
}

fn build_occupancy(
	table: DispatchTable,
	rows: usize,
	row_width: usize,
	occupied_cells: usize,
	error_cells: usize,
	per_row: &[usize],
	bucket_width: usize,
) -> TableOccupancy {
	let addressable_cells = rows.saturating_mul(row_width);
	TableOccupancy {
		table,
		rows,
		row_width,
		addressable_cells,
		occupied_cells,
		error_cells,
		empty_cells: addressable_cells.saturating_sub(occupied_cells).saturating_sub(error_cells),
		max_row_occupancy: per_row.iter().copied().max().unwrap_or(0),
		empty_rows: per_row.iter().filter(|&&occupied| occupied == 0).count(),
		histogram: OccupancyHistogram::from_row_occupancy(per_row, bucket_width),
	}
}

/// Cell totals over the three deployed tables plus the merged dense reference
/// framing a compact layout would address instead.
///
/// The deployed representation keeps actions and gotos in **separate** arrays, so
/// its addressable total is `states x (2 terminals + 1 + nonterminals)`. The
/// merged reference framing — the classic single table whose columns are the
/// terminals plus end-of-input plus the nonterminals — addresses
/// `states x (terminals + 1 + nonterminals)` cells. Both are reported: the first
/// is what today's artifact actually carries, the second is the frame of
/// comparison a dispatch-layout discussion needs. Neither is a claim that either
/// framing is better; only the cell counts are measured here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellTotals {
	pub deployed_addressable_cells: usize,
	/// Wire bytes the three dense `u32` arrays carry, excluding their four-byte
	/// count prefixes (fixed-width little-endian encoding: four bytes per entry).
	pub deployed_dense_payload_bytes: usize,
	pub merged_dense_reference_cells: usize,
	pub occupied_cells: usize,
	pub error_cells: usize,
	pub empty_cells: usize,
}

pub fn cell_totals(plan: &RuntimePlan, occupancy: &PlanOccupancy) -> CellTotals {
	let shape = PlanShape::of_plan(plan);
	let tables = occupancy.tables();
	let sum = |field: fn(&TableOccupancy) -> usize| tables.iter().map(|table| field(table)).sum();
	let deployed_addressable_cells = sum(|table| table.addressable_cells);
	let dense_entries = plan
		.dispatch
		.action_codes
		.len()
		.saturating_add(plan.dispatch.terminal_targets.len())
		.saturating_add(plan.dispatch.nonterminal_targets.len());
	let merged_dense_reference_cells =
		shape.states.saturating_mul(shape.dispatch_terminals + 1 + shape.dispatch_nonterminals);
	let occupied_cells = sum(|table| table.occupied_cells);
	let error_cells = sum(|table| table.error_cells);
	CellTotals {
		deployed_addressable_cells,
		deployed_dense_payload_bytes: dense_entries.saturating_mul(4),
		merged_dense_reference_cells,
		occupied_cells,
		error_cells,
		empty_cells: sum(|table| table.empty_cells),
	}
}

/// Exact recognition-side artifact size plus the derived size of everything after
/// it, classified through the codec's own canonical re-encode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSplit {
	/// Bytes of the artifact handed to the tool.
	pub total_bytes: usize,
	/// **Codec-exact** size of the recognition envelope: the byte length the codec
	/// produces for the decoded plan ([`RuntimePlan::to_bytes`] writes the fixed
	/// preamble and the `PLAN` section only, never a sidecar).
	pub recognition_section_bytes: usize,
	/// **Externally derived**: `total_bytes − recognition_section_bytes`, i.e. the
	/// bytes of the optional diagnostic sidecar section (its four-byte identity
	/// and four-byte declared length included) when one is present.
	pub sidecar_section_bytes: usize,
	/// Whether the input bytes start with exactly the bytes the codec re-encodes.
	/// A `false` here means the artifact is not the codec's canonical output, so
	/// the derived sidecar size describes a non-canonical envelope.
	pub canonical_prefix: bool,
}

/// Splits an artifact's bytes into recognition section and sidecar section.
///
/// The recognition side is measured by re-encoding the decoded plan, which is the
/// codec's own answer rather than a reslicing of private framing offsets; the
/// sidecar side is the arithmetic remainder and is labelled derived wherever the
/// tools print it.
pub fn frame_split(plan: &RuntimePlan, bytes: &[u8]) -> Option<FrameSplit> {
	let recognition = plan.to_bytes().ok()?;
	Some(FrameSplit {
		total_bytes: bytes.len(),
		recognition_section_bytes: recognition.len(),
		sidecar_section_bytes: bytes.len().saturating_sub(recognition.len()),
		canonical_prefix: bytes.starts_with(&recognition),
	})
}

/// Whether a runtime symbol is an authored terminal (column-domain fact used when
/// grouping edges by symbol kind).
pub fn symbol_is_terminal(symbol: &RuntimeSymbol) -> bool {
	matches!(symbol, RuntimeSymbol::Terminal(_))
}

// ---------------------------------------------------------------------------
// Preparation-cost accounting
// ---------------------------------------------------------------------------
//
// One mechanism, shared verbatim by both tools so their numbers are comparable:
//
// * a counting global allocator that every host tool installs, so allocation
//   requests made by preparation are counted rather than inferred;
// * `/proc/self/status` `VmHWM`/`VmRSS`, the operating system's own resident-set
//   numbers, for the case where allocator-requested bytes and touched pages
//   diverge (allocator metadata, fragmentation, lazily faulted pages).
//
// Both are **process-scoped high-water or cumulative** quantities, so a phase's
// peak is only its own when the process performed exactly that phase. The tools
// therefore measure one preparation phase per process and say so in their output.
// A high-water is also a function of the *command line*, not only of the phase: an
// extra flag or input argument changes the allocator's early requests, so a peak
// repeats exactly only across runs of the same command line. Recorded spreads for the
// same phase under different command lines are in `BENCHMARKS.md`.
// `/usr/bin/time -v` is not used because it is not installed on the reference
// host; the counters below are also machine-independent for the deterministic
// request sequence, which RSS is not.

static ALLOCATION_CALLS: AtomicU64 = AtomicU64::new(0);
static ALLOCATION_BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static PEAK_LIVE_BYTES: AtomicU64 = AtomicU64::new(0);

/// Pass-through allocator that records every request routed through it.
///
/// Install it in a *measurement binary* only: it adds two atomic updates per
/// request and keeps a process-wide peak, so it is instrumentation, not a
/// production allocator. `System` does the actual work, and `realloc` is
/// overridden so an in-place shrink is still accounted as the size change it is.
pub struct CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
	unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
		let pointer = unsafe { System.alloc(layout) };
		if !pointer.is_null() {
			record_allocated(layout.size() as u64);
		}
		pointer
	}

	unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
		let pointer = unsafe { System.alloc_zeroed(layout) };
		if !pointer.is_null() {
			record_allocated(layout.size() as u64);
		}
		pointer
	}

	unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
		let new_pointer = unsafe { System.realloc(pointer, layout, new_size) };
		if !new_pointer.is_null() {
			record_released(layout.size() as u64);
			record_allocated(new_size as u64);
		}
		new_pointer
	}

	unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
		unsafe { System.dealloc(pointer, layout) };
		record_released(layout.size() as u64);
	}
}

fn record_allocated(bytes: u64) {
	ALLOCATION_CALLS.fetch_add(1, Ordering::Relaxed);
	ALLOCATION_BYTES.fetch_add(bytes, Ordering::Relaxed);
	let live = LIVE_BYTES.fetch_add(bytes, Ordering::Relaxed).saturating_add(bytes);
	// Compare-and-swap rather than a plain store: the peak is shared across
	// threads, and a stale larger value must never overwrite a newer smaller one.
	loop {
		let peak = PEAK_LIVE_BYTES.load(Ordering::Relaxed);
		if peak >= live
			|| PEAK_LIVE_BYTES.compare_exchange(peak, live, Ordering::Relaxed, Ordering::Relaxed).is_ok()
		{
			break;
		}
	}
}

fn record_released(bytes: u64) { LIVE_BYTES.fetch_sub(bytes, Ordering::Relaxed); }

/// Snapshot of the counting allocator's cumulative state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocationCounts {
	/// Allocation requests that succeeded (deallocations and `realloc` are not
	/// counted as calls; a `realloc` counts as one release plus one allocation).
	pub calls: u64,
	/// Sum of the requested sizes over all successful allocations.
	pub bytes: u64,
	/// Requested bytes currently live (sum of live request sizes, allocator
	/// metadata excluded).
	pub live_bytes: u64,
	/// High-water of `live_bytes` since process start.
	pub peak_live_bytes: u64,
}

/// Reads the counting allocator's current state.
pub fn allocation_counts() -> AllocationCounts {
	AllocationCounts {
		calls: ALLOCATION_CALLS.load(Ordering::Relaxed),
		bytes: ALLOCATION_BYTES.load(Ordering::Relaxed),
		live_bytes: LIVE_BYTES.load(Ordering::Relaxed),
		peak_live_bytes: PEAK_LIVE_BYTES.load(Ordering::Relaxed),
	}
}

/// What one phase charged the allocator, plus the process peak alongside it.
///
/// `calls` and `bytes` are exact for the phase between the two snapshots and
/// reproduce byte-for-byte across runs of one build and input.
/// `process_peak_live_bytes` is deliberately *absolute* — the counter's high-water
/// since process start, not the difference of two high-waters — and it is a
/// secondary reading: it reproduces exactly only for a *repeated* command line,
/// because it is the high-water of the whole process, so running the same phase with
/// one more flag, one more input or a differently spelled path moves it while `calls`
/// and `bytes` stay identical (the recorded pairs, keyed to their command forms, are
/// in `BENCHMARKS.md`). A peak never
/// decreases, so subtracting snapshots would print `0` for every phase that did not
/// raise it, and `0` reads as "this phase allocated nothing live". A high-water
/// belongs to one phase only when the process ran that one phase, which is why the
/// deployed-side tool (one preparation phase per process) is the host whose peak
/// number is phase-scoped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocationDelta {
	pub calls: u64,
	pub bytes: u64,
	pub process_peak_live_bytes: u64,
}

impl AllocationDelta {
	pub fn between(before: &AllocationCounts, after: &AllocationCounts) -> Self {
		Self {
			calls: after.calls.saturating_sub(before.calls),
			bytes: after.bytes.saturating_sub(before.bytes),
			process_peak_live_bytes: after.peak_live_bytes,
		}
	}
}

/// Resident-set memory read from `/proc/self/status`, in KiB.
///
/// `None` fields mean the file or the field was unavailable (a non-Linux host),
/// never zero: a zero peak would be read as a measurement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessMemory {
	/// `VmHWM`: peak resident set since process start.
	pub peak_resident_kib: Option<u64>,
	/// `VmRSS`: current resident set.
	pub resident_kib: Option<u64>,
}

/// Reads the process's own memory statistics, without adding a dependency.
pub fn process_memory() -> ProcessMemory {
	let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
		return ProcessMemory::default();
	};
	let mut memory = ProcessMemory::default();
	for line in status.lines() {
		let mut fields = line.split_whitespace();
		let (Some(key), Some(value)) = (fields.next(), fields.next()) else { continue };
		let Ok(kib) = value.parse::<u64>() else { continue };
		match key {
			"VmHWM:" => memory.peak_resident_kib = Some(kib),
			"VmRSS:" => memory.resident_kib = Some(kib),
			_ => {}
		}
	}
	memory
}

/// Prints one preparation-cost block in the single agreed format.
///
/// `phase` names what the measured process did — always exactly one thing, so
/// the high-water numbers stay phase-scoped. The primary readings are `calls` and
/// `requested_bytes`, deterministic for a given build and input. The live-bytes peak,
/// the resident-set numbers and wall-clock are labelled secondary in the printed
/// output: the first depends on the process's whole command line, the others on the
/// machine and load.
pub fn print_preparation_block(
	phase: &str,
	input: &str,
	elapsed: std::time::Duration,
	before: &AllocationCounts,
	memory: &ProcessMemory,
) {
	let delta = AllocationDelta::between(before, &allocation_counts());
	println!("preparation[{phase}] input={input}");
	println!(
		"  allocations: calls={} requested_bytes={} peak_live_bytes={} (high-water since process start)",
		delta.calls, delta.bytes, delta.process_peak_live_bytes
	);
	match (memory.peak_resident_kib, memory.resident_kib) {
		(Some(peak), Some(current)) => println!(
			"  resident_set_kib: peak={peak} current_after={current} (process high-water; /proc/self/status)"
		),
		_ => println!("  resident_set_kib: unavailable on this host (/proc/self/status)"),
	}
	println!(
		"  wall_clock_ms: {:.3} (secondary, environment-sensitive)",
		elapsed.as_secs_f64() * 1e3
	);
}

/// The reading key every host prints before its first measurement, so a recorded
/// transcript is self-documenting: a histogram without its bucket boundaries and a
/// cell count without its definition are not reproducible.
pub fn print_reading_key() {
	println!(
		"# occupancy buckets: bucket i covers rows whose occupied-cell count is in \
		 [i*width, (i+1)*width); rows with no occupied cell are counted explicitly as \
		 empty_rows; past {MAX_PRINTED_BUCKETS} buckets the tail is aggregated into a labelled \
		 [lower*,upper)=total bucket"
	);
	println!(
		"# occupied cell: an action code that is neither 0 (empty) nor u32::MAX \
		 (conflict/error sentinel), or a goto target whose stored state id + 1 is non-zero"
	);
	println!(
		"# run-time consultation: action is read for every decision and nonterminal_goto \
		 after a reduction; terminal_goto is decoded and validated but never read by the \
		 driver (a shift target is the action code minus one), so its occupancy is \
		 carried representation, not actionability"
	);
	println!(
		"# deployed_addressable_cells = states*(terminals+1) + states*terminals + \
		 states*nonterminals (the three separate dense arrays the artifact actually carries)"
	);
	println!(
		"# merged_dense_reference_cells = states*(terminals+1+nonterminals) (one merged dense \
		 table over the same column domains, reported only as a frame of comparison)"
	);
}

/// Upper bound on printed buckets. A widest row far beyond the others (a right-chain
/// state with one goto per nonterminal, for instance) would otherwise print hundreds
/// of empty buckets in a single line; the tail is aggregated and labelled instead,
/// while `max_row_occupied` on the same line keeps the exact widest row visible. The
/// deployed-side host exposes `--bucket-width` for operators who want other
/// granularity.
pub const MAX_PRINTED_BUCKETS: usize = 16;

/// Prints the deployed scanner table's shape and dense-row occupancy.
///
/// Same vocabulary as [`print_dense_shape`], because the two documents are deployed together
/// and an operator comparing them should not have to translate: addressable versus occupied
/// cells, the same bucketed per-row histogram, and the same bucket-width knob. The occupancy
/// predicate is the scanner's own — a cell counts as occupied when its transition target is not
/// a dead state — and it is defined next to the accessor this prints, not here.
pub fn print_scanner_shape(
	name: &str,
	artifact: &pyglot::recognizer::scanner::ScannerArtifact,
	artifact_bytes: usize,
	bucket_width: usize,
) {
	let shape = artifact.shape();
	let rows: Vec<usize> =
		(0..shape.state_count as u32).map(|state| artifact.row_occupied(state)).collect();
	let occupied = artifact.occupied_transition_cells();
	let empty_rows = rows.iter().filter(|&&count| count == 0).count();
	println!("scanner shape name={name}");
	println!(
		"  rules={} skip_rules={} emitted_rules={} terminals={} byte_classes={} alphabet_width={} states={} accepting_states={} match_states={} dead_states={} candidate_cells={} dominance_pairs={}",
		shape.rule_count,
		shape.skip_rule_count,
		shape.emitted_rule_count,
		artifact.terminal_vocabulary().len(),
		shape.byte_class_count,
		shape.alphabet_width,
		shape.state_count,
		shape.accepting_state_count,
		shape.match_state_count,
		shape.dead_state_count,
		shape.candidate_cells,
		shape.dominance_pair_count
	);
	let occupied_share = share(occupied, shape.addressable_cells);
	println!(
		"  table[scanner_transition] name={name} rows={} row_width={} addressable_cells={} occupied_cells={} ({occupied_share:.4}%) empty_cells={} empty_rows={} max_row_occupancy={}",
		shape.state_count,
		shape.alphabet_width,
		shape.addressable_cells,
		occupied,
		shape.addressable_cells - occupied,
		empty_rows,
		*rows.iter().max().unwrap_or(&0)
	);
	print_histogram(
		name,
		"scanner_transition",
		&OccupancyHistogram::from_row_occupancy(&rows, bucket_width),
	);
	println!(
		"  bytes: artifact_bytes={} estimated_retained_bytes={}",
		artifact_bytes,
		artifact.estimated_retained_bytes()
	);
}

/// Prints the plan-shape, dense-occupancy and cell-total report for one decoded
/// plan. Shared by the deployed-artifact host and the generator-side host so both
/// describe the same tables in the same words; neither host expresses a preference
/// about the framings it reports.
pub fn print_dense_shape(name: &str, plan: &RuntimePlan, bucket_width: usize) {
	let shape = PlanShape::of_plan(plan);
	let occupancy = plan_occupancy(plan, bucket_width);
	let totals = cell_totals(plan, &occupancy);
	println!("plan shape name={name}");
	println!(
		"  states={} grammar_rules={} grammar_nodes={} grammar_edges={} dispatch_terminals={} dispatch_nonterminals={} reductions={} pilot_transitions={}",
		shape.states,
		shape.grammar_rules,
		shape.grammar_nodes,
		shape.grammar_edges,
		shape.dispatch_terminals,
		shape.dispatch_nonterminals,
		shape.reductions,
		shape.pilot_transitions
	);
	println!(
		"  per_state_totals: candidates={} lookahead_atoms={} base_nodes={} widest_state_candidates={} initial_sets={} candidate_flows={} closure_recipes={} closure_steps={}",
		shape.state_candidates,
		shape.candidate_lookahead_atoms,
		shape.state_base_nodes,
		shape.max_state_candidates,
		shape.initial_sets,
		shape.candidate_flows,
		shape.closure_recipes,
		shape.closure_steps
	);
	println!("dense dispatch name={name}");
	print_table(name, &occupancy.action.base);
	println!(
		"  action_family name={name} shift_cells={} reduce_cells={} error_cells={}",
		occupancy.action.shift_cells, occupancy.action.reduce_cells, occupancy.action.base.error_cells
	);
	print_histogram(name, "action_shift", &occupancy.action.shift_histogram);
	print_histogram(name, "action_reduce", &occupancy.action.reduce_histogram);
	print_table(name, &occupancy.terminal_goto);
	print_table(name, &occupancy.nonterminal_goto);
	print_cell_totals(name, &totals);
}

/// One dense table's addressable/occupied/empty accounting plus its histogram.
fn print_table(name: &str, table: &TableOccupancy) {
	let label = table.table.label();
	let occupied_share = share(table.occupied_cells, table.addressable_cells);
	let error_share = share(table.error_cells, table.addressable_cells);
	println!(
		"  table[{label}] name={name} rows={} row_width={} addressable_cells={} occupied_cells={} ({occupied_share:.4}%) error_cells={} ({error_share:.4}%) empty_cells={} empty_rows={} max_row_occupancy={}",
		table.rows,
		table.row_width,
		table.addressable_cells,
		table.occupied_cells,
		table.error_cells,
		table.empty_cells,
		table.empty_rows,
		table.max_row_occupancy
	);
	print_histogram(name, label, &table.histogram);
}

/// Prints one per-row histogram with its bucket boundaries spelled out, so a
/// recorded line can be re-read without the tool that produced it.
fn print_histogram(name: &str, table: &str, histogram: &OccupancyHistogram) {
	let mut line = format!(
		"  histogram[{table}] name={name} bucket_width={} rows={} max_row_occupied={} :",
		histogram.bucket_width, histogram.row_count, histogram.max_observed
	);
	let printed = histogram.buckets.len().min(MAX_PRINTED_BUCKETS);
	for index in 0..printed {
		let range = histogram.bucket_range(index);
		line.push_str(&format!(" [{},{})={}", range.start, range.end, histogram.buckets[index]));
	}
	let tail = &histogram.buckets[printed..];
	if !tail.is_empty() {
		let lower = histogram.bucket_range(printed).start;
		let upper = lower + tail.len() * histogram.bucket_width;
		line.push_str(&format!(" [{lower}*,{upper})={}", tail.iter().sum::<u64>()));
	}
	println!("{line}");
}

/// Cell totals under both framings. No preference is expressed: these are counts of
/// what the deployed three-array representation addresses and of what one merged
/// dense table over the same column domains would address.
fn print_cell_totals(name: &str, totals: &CellTotals) {
	let occupied_share = share(totals.occupied_cells, totals.deployed_addressable_cells);
	println!("dense cell totals name={name}");
	println!(
		"  deployed_addressable_cells={} occupied_cells={} ({occupied_share:.4}%) error_cells={} empty_cells={}",
		totals.deployed_addressable_cells,
		totals.occupied_cells,
		totals.error_cells,
		totals.empty_cells
	);
	println!(
		"  merged_dense_reference_cells={} deployed_dense_payload_bytes={} (4 bytes per u32 entry across the three arrays, count prefixes excluded)",
		totals.merged_dense_reference_cells, totals.deployed_dense_payload_bytes
	);
}

/// Percentage helper, four decimals so a small share never renders as zero.
fn share(part: usize, whole: usize) -> f64 {
	if whole == 0 { 0.0 } else { part as f64 * 100.0 / whole as f64 }
}
