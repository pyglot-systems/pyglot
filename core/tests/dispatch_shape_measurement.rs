//! Pins the deterministic facts the deployment-cost instrumentation reports, on a
//! hand-authored plan that needs no generator.
//!
//! # Why pinning these numbers guards the measurement
//!
//! The instrumentation tools (`core/tools/measure/dispatch_shape_metrics.rs` and the
//! `--prepare-cost` mode of `core/tools/measure/plan_metrics.rs`) are read by a future
//! dispatch-layout decision, and they compute their numbers from a measurement
//! support module shared with this test by `#[path]` inclusion. An untested
//! measurement is a number nobody can rely on years later: if the occupancy rule
//! silently stopped counting end-of-input cells, or the histogram shifted its
//! bucket boundary by one, every recorded sweep would describe a table the deployed
//! runtime does not carry — while all recognition tests stayed green, because the
//! measurement reads the tables and never feeds them back. Pinning the counts for a
//! plan whose cells are known by construction is what makes the recorded numbers
//! mean what they say.
//!
//! Byte totals are pinned for the same reason: the tool's section split is derived
//! from the codec's canonical re-encode, so a framing change moves these numbers and
//! the derivation must be re-examined rather than silently re-recorded.
//!
//! This target declares no `required-features` because everything it pins — the
//! decoded plan, the dense tables, the codec's re-encode — is available in the
//! generator-free build, which is exactly the build the deployed-side tool runs in.

#[path = "../tools/measure/support/measure_support.rs"]
mod measure_support;

use measure_support::{
	OCCUPANCY_BUCKET_WIDTH, OccupancyHistogram, PlanShape, cell_totals, frame_split, plan_occupancy,
};
use pyglot::recognizer::{
	ArtifactDigest, ArtifactError, CoordinateFrame, DiagnosticProjection, LoadedArtifact,
	PROJECTION_FORMAT_VERSION, ProjectionCapability, RuntimeCandidate, RuntimeCandidateFlow,
	RuntimeClosureRecipe, RuntimeClosureStep, RuntimeDispatch, RuntimeEdge, RuntimeGrammar,
	RuntimeInitialSet, RuntimeLookahead, RuntimeNode, RuntimePlan, RuntimeReduction, RuntimeRule,
	RuntimeState, RuntimeSymbol, RuntimeTransition, ValidatedPlan, content_digest, encode_artifact,
	plan_digest,
};

/// A three-state plan written in plan-local wire coordinates, small enough that
/// every measured cell can be checked by hand against the construction below.
///
/// Terminals are `X < Y`, so the action width is three (`X`, `Y`, end-of-input)
/// and the goto width is one (rule `S`). Action codes follow the generator's
/// dispatch encoding: `0` empty, `u32::MAX` conflict/error, `1..=states` a shift to
/// state `code - 1`, `states + 1 + id` a reduction. A shift cell names its own
/// destination, so there is no terminal goto column to fill in: the fixture's only
/// goto payload is the nonterminal column.
///
/// * state 0: shift on `X` to state 1, goto on rule `S` to state 1.
/// * state 1: reduce descriptor 0 on `Y`, conflict sentinel on end-of-input.
/// * state 2: reduce descriptor 1 on end-of-input.
fn fixture_plan() -> RuntimePlan {
	let plan = RuntimePlan {
		grammar: RuntimeGrammar {
			rules: vec![
				RuntimeRule { name: "S".to_owned(), entry_node: 0 },
				RuntimeRule { name: "A".to_owned(), entry_node: 2 },
			],
			nodes: vec![
				RuntimeNode { rule: 0, reducible: true },
				RuntimeNode { rule: 1, reducible: true },
				RuntimeNode { rule: 1, reducible: true },
			],
			edges: vec![
				RuntimeEdge { from: 0, symbol: RuntimeSymbol::Terminal("X".to_owned()), to: 1 },
				RuntimeEdge { from: 1, symbol: RuntimeSymbol::Terminal("Y".to_owned()), to: 2 },
			],
			axiom_rule: 0,
		},
		start_state: 0,
		states: vec![
			RuntimeState {
				id: 0,
				candidates: vec![RuntimeCandidate {
					node: 0,
					lookahead: vec![RuntimeLookahead::Terminal("X".to_owned())],
				}],
				base_nodes: vec![],
			},
			RuntimeState {
				id: 1,
				candidates: vec![
					RuntimeCandidate { node: 1, lookahead: vec![RuntimeLookahead::Terminal("Y".to_owned())] },
					RuntimeCandidate { node: 2, lookahead: vec![RuntimeLookahead::EndOfInput] },
				],
				base_nodes: vec![1],
			},
			RuntimeState {
				id: 2,
				candidates: vec![RuntimeCandidate {
					node: 2,
					lookahead: vec![RuntimeLookahead::EndOfInput],
				}],
				base_nodes: vec![2],
			},
		],
		transitions: vec![
			RuntimeTransition { from: 0, to: 1, symbol: RuntimeSymbol::Terminal("X".to_owned()) },
			RuntimeTransition { from: 0, to: 1, symbol: RuntimeSymbol::Nonterminal(0) },
		],
		dispatch: RuntimeDispatch {
			terminals: vec!["X".to_owned(), "Y".to_owned()],
			nonterminals: vec![0],
			// Row-major, three columns per row: `X`, `Y`, end-of-input.
			action_codes: vec![
				2,
				0,
				0, // state 0: shift to state 1 on `X`.
				0,
				4,
				u32::MAX, // state 1: reduce 0 on `Y`, conflict on end-of-input.
				0,
				0,
				5, // state 2: reduce 1 on end-of-input.
			],
			nonterminal_targets: vec![2, 0, 0],
			reductions: vec![
				RuntimeReduction { node: 0, initial: true, lhs_rule: 0, dispatch_id: None, flow_id: None },
				RuntimeReduction { node: 1, initial: false, lhs_rule: 1, dispatch_id: None, flow_id: None },
			],
		},
		initial_terminals: vec![RuntimeInitialSet {
			node: 0,
			terminals: vec!["X".to_owned()],
			nullable: false,
		}],
		candidate_flows: vec![RuntimeCandidateFlow {
			state: 1,
			symbol: RuntimeSymbol::Terminal("Y".to_owned()),
			source_node: 1,
			target_node: 2,
		}],
		closure_recipes: vec![RuntimeClosureRecipe {
			state: 1,
			source_node: 1,
			steps: vec![RuntimeClosureStep {
				callee_entry: 2,
				initial_terminals: vec!["Y".to_owned()],
				nullable: false,
			}],
		}],
	};
	plan.validate().expect("the fixture is a structurally valid runtime plan");
	plan
}

#[test]
fn pinned_plan_shape_counts_match_the_constructed_fixture() {
	let shape = PlanShape::of_plan(&fixture_plan());
	assert_eq!(shape.states, 3);
	assert_eq!(shape.grammar_rules, 2);
	assert_eq!(shape.grammar_nodes, 3);
	assert_eq!(shape.grammar_edges, 2);
	assert_eq!(shape.dispatch_terminals, 2);
	assert_eq!(shape.dispatch_nonterminals, 1);
	assert_eq!(shape.reductions, 2);
	assert_eq!(shape.pilot_transitions, 2);
	// Per-state payload totals: one candidate in state 0, two in state 1, one in
	// state 2; one lookahead atom each, plus one base node in states 1 and 2.
	assert_eq!(shape.state_candidates, 4);
	assert_eq!(shape.candidate_lookahead_atoms, 4);
	assert_eq!(shape.state_base_nodes, 2);
	assert_eq!(shape.max_state_candidates, 2);
	assert_eq!(shape.initial_sets, 1);
	assert_eq!(shape.candidate_flows, 1);
	assert_eq!(shape.closure_recipes, 1);
	assert_eq!(shape.closure_steps, 1);
}

#[test]
fn pinned_dense_occupancy_counts_every_addressable_row_including_the_empty_ones() {
	let plan = fixture_plan();
	let occupancy = plan_occupancy(&plan, OCCUPANCY_BUCKET_WIDTH);
	let totals = cell_totals(&plan, &occupancy);

	// Action table: 3 rows x (2 terminals + end-of-input) = 9 addressable cells,
	// three of which select an action, one holds the conflict sentinel and five are
	// empty. The sentinel is *not* counted as occupied because the executor reads it
	// as no action; it is reported separately because a compact layout still cannot
	// drop the column it occupies.
	assert_eq!(occupancy.action.base.row_width, 3);
	assert_eq!(occupancy.action.base.addressable_cells, 9);
	assert_eq!(occupancy.action.base.occupied_cells, 3);
	assert_eq!(occupancy.action.base.error_cells, 1);
	assert_eq!(occupancy.action.base.empty_cells, 5);
	assert_eq!(occupancy.action.base.empty_rows, 0);
	assert_eq!(occupancy.action.shift_cells, 1);
	assert_eq!(occupancy.action.reduce_cells, 2);

	// Goto tables: the empty rows are explicit, not implicit in a short histogram.
	// The terminal goto table is gone from the payload, so the nonterminal column is
	// the only goto table there is, and its numbers are exactly what they were when
	// the other column still existed.
	assert_eq!(occupancy.nonterminal_goto.addressable_cells, 3);
	assert_eq!(occupancy.nonterminal_goto.occupied_cells, 1);
	assert_eq!(occupancy.nonterminal_goto.empty_rows, 2);

	// Both framings: what the deployed dense arrays address, and what one merged
	// dense table over the same column domains would address. They are now equal by
	// construction — the frame of comparison was one merged table *minus* the terminal
	// goto column, and the payload dropped exactly that column — and the equality is
	// pinned so a future re-added column has to be stated here rather than slip in.
	assert_eq!(totals.deployed_addressable_cells, 12);
	assert_eq!(totals.merged_dense_reference_cells, totals.deployed_addressable_cells);
	assert_eq!(totals.occupied_cells, 4);
	assert_eq!(totals.error_cells, 1);
	assert_eq!(totals.empty_cells, 7);
	// Two u32 arrays of 9 and 3 entries, four bytes per entry.
	assert_eq!(totals.deployed_dense_payload_bytes, 48);
}

#[test]
fn pinned_recognition_and_sidecar_sections_are_distinguished() {
	let plan = fixture_plan();
	let recognition_only = plan.to_bytes().expect("the fixture encodes");
	let split = frame_split(&plan, &recognition_only).expect("the fixture re-encodes canonically");
	assert!(split.canonical_prefix);
	assert_eq!(split.total_bytes, 399);
	assert_eq!(split.recognition_section_bytes, 399);
	assert_eq!(split.sidecar_section_bytes, 0);

	// The same plan with a diagnostic sidecar attached: the recognition section is
	// byte-identical (the sidecar is additive), and everything beyond it is reported
	// as the derived sidecar section.
	let projection = DiagnosticProjection {
		format_version: PROJECTION_FORMAT_VERSION,
		plan_digest: plan_digest(&plan).expect("the fixture has a payload identity"),
		source_digest: content_digest(b"pinned source"),
		coordinates: CoordinateFrame::of_plan(&plan),
		entries: vec![],
	};
	let with_sidecar =
		encode_artifact(&plan, Some(&projection)).expect("a digest-matched sidecar encodes");
	let split = frame_split(&plan, &with_sidecar).expect("the plan still re-encodes canonically");
	assert!(split.canonical_prefix, "the sidecar is appended, never interleaved");
	assert_eq!(split.recognition_section_bytes, 399);
	assert_eq!(split.total_bytes, with_sidecar.len());
	assert_eq!(split.sidecar_section_bytes, with_sidecar.len() - 399);
	assert!(split.sidecar_section_bytes > 8, "an attached sidecar is its header plus a payload");
	// Load routing, pinned because the measurement tool must choose it correctly:
	// the strict recognition-only route refuses a two-section envelope, and the
	// loaded-artifact route is the one that decodes the plan *and* classifies the
	// sidecar. Measuring only the first route would report nothing at all for every
	// artifact that carries diagnostic evidence.
	let strict = ValidatedPlan::from_bytes(&with_sidecar);
	assert!(matches!(strict, Err(ArtifactError::TrailingBytes)));
	let loaded = LoadedArtifact::from_bytes(&with_sidecar).expect("the two-section envelope loads");
	assert!(matches!(loaded.projection(), ProjectionCapability::Available(_)));
	assert_eq!(loaded.plan_digest(), plan_digest(&fixture_plan()).expect("digest of the same plan"));
	let _: ArtifactDigest = loaded.plan().payload_digest();
	let recognition_only = LoadedArtifact::from_bytes(&recognition_only).expect("one section loads");
	assert!(matches!(recognition_only.projection(), ProjectionCapability::Absent));
}

#[test]
fn occupancy_buckets_keep_their_documented_boundaries() {
	// Bucket `i` covers `[i * width, (i + 1) * width)`, so a row with exactly the
	// bucket width in occupied cells lands in the *next* bucket, and a row with
	// nothing occupied is counted as an empty row rather than omitted.
	// The default bucket width is printed on every recorded histogram line and
	// quoted in the recorded-results document, so it is a pinned fact and not a
	// default a reader has to re-derive from tool output.
	assert_eq!(OCCUPANCY_BUCKET_WIDTH, 4);

	// Rows 0, 1 and 3 share bucket 0, row `width` opens bucket 1, and row 8 sits in
	// bucket 2. The set discriminates the width itself: width 3 would give
	// [2, 2, 1] and width 5 [4, 1], so changing the bucket size fails here instead
	// of only desynchronising the prose that describes the recorded tables.
	let rows = [0, 1, 3, 4, 8];
	let histogram = OccupancyHistogram::from_row_occupancy(&rows, OCCUPANCY_BUCKET_WIDTH);
	assert_eq!(histogram.bucket_width, 4);
	assert_eq!(histogram.buckets, vec![3, 1, 1]);
	assert_eq!(histogram.row_count, 5);
	assert_eq!(histogram.max_observed, 8);
	assert_eq!(histogram.bucket_range(1), 4..8);
	assert_eq!(histogram.empty_rows(&rows), 1);

	// A widest row beyond the initially printed buckets widens the histogram
	// instead of saturating the last bucket, so an unexpected shape stays visible.
	let wide = OccupancyHistogram::from_row_occupancy(&[0, 17], OCCUPANCY_BUCKET_WIDTH);
	assert_eq!(wide.buckets.len(), 5);
	assert_eq!(*wide.buckets.last().expect("the widest bucket"), 1);
}
