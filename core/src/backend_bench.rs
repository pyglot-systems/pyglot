//! Experimental parser-backend benchmark access.
//!
//! This feature is intentionally separate from the stable parser API. It makes
//! prebuilt internal artifacts measurable without exposing backend coordinates or
//! adding a production backend selector.

use crate::grammar_source::{LoweredGrammar, lower, parse_and_resolve};
use crate::graph::grammar::BasicGrammar;
use crate::lexer::vec_token_source::VecTokenSource;
use crate::oracle::defaulted::DefaultedLr1;
use crate::oracle::dense::DenseLr1;
use crate::oracle::direct_compact::DirectCompactElr1;
use crate::oracle::displaced::DisplacedLr1;
use crate::oracle::ielr::Ielr1;
use crate::oracle::lr1::{self, Lr1};
use crate::oracle::packed::PackedLr1;
use crate::oracle::right_linear::right_linearize;
use crate::pilot::elr1::dispatch::DenseCandidateFlow;
use crate::pilot::elr1::driver::{recognize_elr1, recognize_elr1_interpreted};
use crate::pilot::elr1::pilot::{CompiledElr1Artifact, ConflictFreeElr1Pilot, Elr1Build};
use crate::pilot::token::TerminalSymbol;
use std::collections::BTreeMap;

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");
const RECURSIVE_GRAMMAR: &str = "axiom E\n\nE = T*\nT = \"a\" | \"(\" E \")\"\n";
// Public, synthetic expression grammar: precedence-shaped call/return and
// repeated tails without JSON's object/member vocabulary.
const EXPRESSION_GRAMMAR: &str = "axiom Expr\n\nExpr = Term ((\"+\" | \"-\") Term)*\nTerm = Factor ((\"*\" | \"/\") Factor)*\nFactor = \"n\" | \"(\" Expr \")\"\n";

/// Prebuilt direct-ELR JSON workload for steady-state backend measurements.
pub struct ElrBenchmarkPlan {
	grammar: LoweredGrammar,
	pilot: ConflictFreeElr1Pilot,
	compact: DirectCompactElr1,
	dense_flow: DenseCandidateFlow,
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
	use super::{
		ElrBenchmarkPlan, JSON_GRAMMAR, build_elr_canonical_json, build_elr_compact_json,
		build_lr_canonical_json, build_lr_derived_json,
	};
	use crate::grammar_source::{lower, parse_and_resolve};
	use crate::lexer::vec_token_source::VecTokenSource;
	use crate::pilot::elr1::driver::{recognize_elr1, recognize_elr1_interpreted_with_observer};
	use crate::pilot::elr1::pilot::Elr1Build;
	use crate::pilot::token::TerminalSymbol;
	use crate::pilot::types::{ParseEvent, ParseObserver};

	struct Events(Vec<String>);
	impl ParseObserver for Events {
		fn on_event(&mut self, event: ParseEvent<'_>) { self.0.push(format!("{event:?}")); }
	}

	#[test]
	fn compiled_and_interpreted_json_have_matching_acceptance_matrix() {
		let plan = ElrBenchmarkPlan::json();
		for input in [
			vec!["true"],
			vec!["[", "]"],
			vec!["[", "true", ",", "false", "]"],
			vec!["{", "STRING", ":", "[", "NUMBER", ",", "true", "]", "}"],
			vec!["[", "true", ","],
			vec!["UNKNOWN"],
		] {
			assert_eq!(plan.recognizes(&input, false), plan.recognizes(&input, true), "input {input:?}");
		}
	}

	#[test]
	fn construction_phase_helpers_keep_canonical_and_derived_work_distinct() {
		assert!(!build_lr_canonical_json().states.is_empty());
		assert!(build_lr_derived_json() > 0);
		assert!(!build_elr_canonical_json().inner().states.is_empty());
		assert!(build_elr_compact_json() > 0);
	}

	#[test]
	fn direct_compact_relation_exposes_coarse_reuse_before_refinement() {
		for plan in [ElrBenchmarkPlan::json(), ElrBenchmarkPlan::recursive()] {
			let canonical_states = plan.artifact_counts().0;
			let (coarse_groups, initially_merged_states) = plan.compact_coarse_counts();
			let refined_groups = plan.artifact_counts().5;
			assert!(coarse_groups < canonical_states, "fixture must expose a coarse reuse opportunity");
			assert!(initially_merged_states > 0, "coarse relation must actually merge states");
			assert_eq!(refined_groups, canonical_states, "current logical refinement is conservative");
		}
	}

	#[test]
	fn compiled_and_interpreted_valid_json_emit_matching_events() {
		let source = parse_and_resolve(JSON_GRAMMAR).unwrap();
		let grammar = lower(&source).unwrap();
		let pilot = match crate::grammar_source::build_source_elr_1(&grammar) {
			Ok(Elr1Build::Ready(pilot)) => pilot,
			_ => panic!("JSON must be conflict-free ELR(1)"),
		};
		let input = ["{", "STRING", ":", "[", "NUMBER", ",", "true", "]", "}"];
		let tokens = || input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut compiled_source = VecTokenSource::new(tokens());
		let mut interpreted_source = VecTokenSource::new(tokens());
		let mut compiled = Events(Vec::new());
		let mut interpreted = Events(Vec::new());
		assert!(
			recognize_elr1(&pilot, &grammar.grammar, &mut compiled_source, Some(&mut compiled)).is_ok()
		);
		assert!(
			recognize_elr1_interpreted_with_observer(
				&pilot,
				&grammar.grammar,
				&mut interpreted_source,
				Some(&mut interpreted),
			)
			.is_ok()
		);
		assert_eq!(compiled.0, interpreted.0);
	}

	#[test]
	fn compact_direct_reference_matches_compiled_execution() {
		for (plan, inputs) in [
			(ElrBenchmarkPlan::json(), vec![vec!["true"], vec!["[", "true", "]"], vec!["UNKNOWN"]]),
			(ElrBenchmarkPlan::recursive(), vec![vec![], vec!["a"], vec!["(", "a", ")"], vec!["(", "a"]]),
		] {
			for input in inputs {
				assert_eq!(
					plan.recognizes(&input, true),
					plan.recognizes_compact_reference(&input),
					"compact reference differs for {input:?}"
				);
			}
		}
	}

	#[test]
	fn compact_direct_reference_matches_compiled_recursive_bounded_language() {
		let plan = ElrBenchmarkPlan::recursive();
		fn visit(plan: &ElrBenchmarkPlan, prefix: &mut Vec<&str>, depth: usize) {
			assert_eq!(
				plan.recognizes(prefix, true),
				plan.recognizes_compact_reference(prefix),
				"compact reference differs for {prefix:?}"
			);
			if depth == 4 {
				return;
			}
			for token in ["a", "(", ")"] {
				prefix.push(token);
				visit(plan, prefix, depth + 1);
				prefix.pop();
			}
		}
		visit(&plan, &mut Vec::new(), 0);
	}

	#[test]
	fn compiled_and_interpreted_agree_on_bounded_token_enumeration() {
		let plan = ElrBenchmarkPlan::json();
		let alphabet = ["true", "false", "[", "]"];
		fn visit<'a>(
			plan: &ElrBenchmarkPlan,
			alphabet: &[&'a str],
			prefix: &mut Vec<&'a str>,
			depth: usize,
		) {
			assert_eq!(plan.recognizes(prefix, false), plan.recognizes(prefix, true), "input {prefix:?}");
			if depth == 4 {
				return;
			}
			for token in alphabet {
				prefix.push(token);
				visit(plan, alphabet, prefix, depth + 1);
				prefix.pop();
			}
		}
		visit(&plan, &alphabet, &mut Vec::new(), 0);
	}

	#[test]
	fn compiled_and_interpreted_cover_distinct_call_return_witnesses() {
		let plan = ElrBenchmarkPlan::recursive();
		for input in [
			vec![],
			vec!["a", "a", "a"],
			vec!["(", "a", ")", "(", "a", ")"],
			vec!["(", "(", "(", "a", ")", ")", ")"],
			vec!["(", "a"],
			vec!["a", ")"],
		] {
			assert_eq!(
				plan.recognizes(&input, false),
				plan.recognizes(&input, true),
				"call/return witness differs for {input:?}"
			);
		}
	}

	#[test]
	fn expression_workload_covers_nested_precedence_tails() {
		let plan = ElrBenchmarkPlan::expression();
		for (input, expected) in [
			(vec!["n"], true),
			(vec!["n", "+", "n", "*", "n"], true),
			(vec!["(", "n", "+", "n", ")", "/", "n"], true),
			(vec!["n", "+"], false),
			(vec!["(", "n", ")", ")"], false),
		] {
			assert_eq!(plan.recognizes(&input, false), expected, "interpreted input {input:?}");
			assert_eq!(plan.recognizes(&input, true), expected, "compiled input {input:?}");
		}
	}

	#[test]
	fn expression_workload_keeps_compiled_event_trace_independent() {
		let plan = ElrBenchmarkPlan::expression();
		let input = ["(", "n", "+", "n", ")", "*", "n"];
		let tokens = || input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut compiled_source = VecTokenSource::new(tokens());
		let mut interpreted_source = VecTokenSource::new(tokens());
		let mut compiled = Events(Vec::new());
		let mut interpreted = Events(Vec::new());
		assert!(
			recognize_elr1(
				&plan.pilot,
				&plan.grammar.grammar,
				&mut compiled_source,
				Some(&mut compiled),
			)
				.is_ok()
		);
		assert!(
			recognize_elr1_interpreted_with_observer(
				&plan.pilot,
				&plan.grammar.grammar,
				&mut interpreted_source,
				Some(&mut interpreted),
			)
			.is_ok()
		);
		assert_eq!(compiled.0, interpreted.0);
	}

	#[test]
	fn expression_workload_has_bounded_compiled_interpreted_compact_agreement() {
		let plan = ElrBenchmarkPlan::expression();
		let alphabet = ["n", "+", "*", "(", ")"];
		fn visit<'a>(
			plan: &ElrBenchmarkPlan,
			alphabet: &[&'a str],
			prefix: &mut Vec<&'a str>,
			depth: usize,
		) {
			let interpreted = plan.recognizes(prefix, false);
			assert_eq!(interpreted, plan.recognizes(prefix, true), "compiled input {prefix:?}");
			assert_eq!(
				interpreted,
				plan.recognizes_compact_reference(prefix),
				"compact input {prefix:?}"
			);
			if depth == 4 {
				return;
			}
			for token in alphabet {
				prefix.push(token);
				visit(plan, alphabet, prefix, depth + 1);
				prefix.pop();
			}
		}
		visit(&plan, &alphabet, &mut Vec::new(), 0);
	}

	#[test]
	fn dense_candidate_flow_preserves_packed_targets() {
		for plan in [ElrBenchmarkPlan::json(), ElrBenchmarkPlan::recursive()] {
			assert_eq!(
				plan.candidate_flow_lookup_checksum(false),
				plan.candidate_flow_lookup_checksum(true)
			);
			let (packed, dense) = plan.candidate_flow_layout_bytes();
			assert!(dense > packed, "dense comparator must expose its slot cost");
		}
	}

	#[test]
	fn compiled_profile_preserves_control_work_for_recursive_input() {
		let plan = ElrBenchmarkPlan::recursive();
		let input = ["(", "a", ")", "(", "a", ")", "a"];
		let tokens = || input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut compiled_source = VecTokenSource::new(tokens());
		let mut interpreted_source = VecTokenSource::new(tokens());
		let compiled = plan.profile_source(&mut compiled_source, true);
		let interpreted = plan.profile_source(&mut interpreted_source, false);
		assert_eq!(compiled.shifts, interpreted.shifts);
		assert_eq!(compiled.reductions, interpreted.reductions);
		assert_eq!(compiled.closure_visits, interpreted.closure_visits);
		// Physical candidate filtering is intentionally not asserted equal: the
		// compiled action projection may retain more convergent origins before
		// runtime rho selection, while the logical control trace remains identical.
		assert!(compiled.candidate_matches >= compiled.shifts);
		// The hybrid boundary is exercised in both directions: singleton ordinary
		// shifts and convergent multi-candidate exact fallback are both observed.
		assert!(compiled.ordinary_shifts > 0);
		assert!(compiled.fallback_shifts > 0);
	}
}

impl ElrBenchmarkPlan {
	/// Builds the checked-in nontrivial EBNF JSON workload.
	pub fn json() -> Self { Self::from_source(JSON_GRAMMAR) }

	/// Builds a recursive nullable/call-return workload independent of JSON's
	/// object and array vocabulary.
	pub fn recursive() -> Self { Self::from_source(RECURSIVE_GRAMMAR) }

	/// Builds a precedence-shaped expression workload with nested calls and
	/// repeated nullable tails. It is synthetic and selected for parser
	/// semantics, not application resemblance.
	pub fn expression() -> Self { Self::from_source(EXPRESSION_GRAMMAR) }

	fn from_source(source_text: &str) -> Self {
		// This is a complete benchmark-plan build, not the cost of one parser
		// generator: lowering is followed by canonical ELR construction, compact
		// relation construction, and retention of both artifacts for later
		// comparisons. The separate LR plan below likewise builds several storage
		// representations from one canonical map so their runtime costs can be
		// compared without rebuilding the grammar per sample.
		let (grammar, pilot) = build_elr_canonical(source_text);
		let compact = DirectCompactElr1::build(pilot.inner());
		let dense_flow = DenseCandidateFlow::build(&pilot.inner().candidate_flow);
		Self { grammar, pilot, compact, dense_flow }
	}

	/// Runs one pretokenized input through either interpreted or compiled ELR.
	pub fn recognizes(&self, tokens: &[&str], compiled: bool) -> bool {
		let input = tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(input);
		self.recognizes_source(&mut source, compiled)
	}

	/// Runs the complete canonical direct runtime retained as the compact
	/// artifact's physical adequacy reference.
	pub fn recognizes_compact_reference(&self, tokens: &[&str]) -> bool {
		let input = tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		self.compact.recognizes_reference(&self.pilot, &self.grammar.grammar, input)
	}

	/// Runs one parse using caller-owned reusable token-source storage.
	pub fn recognizes_source(&self, source: &mut VecTokenSource, compiled: bool) -> bool {
		source.reset();
		let result = if compiled {
			recognize_elr1(&self.pilot, &self.grammar.grammar, source, None)
		} else {
			recognize_elr1_interpreted(&self.pilot, &self.grammar.grammar, source)
		};
		result.is_ok()
	}

	/// Collects bounded phase counters for one pretokenized execution. Counters
	/// are benchmark-only and intentionally not part of the parser API.
	pub fn profile_source(
		&self,
		source: &mut VecTokenSource,
		compiled: bool,
	) -> crate::pilot::elr1::driver::RuntimeProfile {
		crate::pilot::elr1::driver::reset_runtime_profile();
		let _ = self.recognizes_source(source, compiled);
		crate::pilot::elr1::driver::runtime_profile()
	}

	/// Artifact-local counts useful for interpreting benchmark results.
	///
	/// The final two direct-ELR fields are the compact relation's refined group
	/// count and split-witness count; they are logical research evidence, not a
	/// claim that the production runtime executes a physical quotient.
	pub fn artifact_counts(&self) -> (usize, usize, usize, usize, usize, usize, usize) {
		let transitions = self.pilot.inner().transitions.len();
		let flow_edges = self.pilot.inner().candidate_flow.edge_count();
		(
			self.pilot.inner().states.len(),
			self.pilot.inner().dispatch.action_count(),
			transitions,
			flow_edges,
			self.grammar.grammar.node_keys().count(),
			self.compact.compact_state_count(),
			self.compact.split_witnesses.len(),
		)
	}

	/// Returns `(coarse groups, states in initially merged groups)` for the
	/// direct-ELR relation before contribution refinement.
	pub fn compact_coarse_counts(&self) -> (usize, usize) { self.compact.coarse_counts() }

	/// Approximate payload bytes for the compiled dispatch and candidate flow.
	pub fn artifact_bytes(&self) -> (usize, usize, usize, usize) {
		(
			self.pilot.inner().dispatch.retained_bytes(),
			self.pilot.inner().candidate_flow.retained_bytes(),
			self.pilot.inner().closure_flow.retained_bytes(),
			self.pilot.inner().dispatch.action_slots(),
		)
	}

	/// Logical retained payload for the complete production ELR artifact,
	/// including canonical control data still read by dynamic rho/origin/runtime
	/// selection. This is not an allocator/RSS measurement.
	pub fn full_artifact_bytes(&self) -> usize {
		self.grammar.grammar.retained_bytes() + self.pilot.inner().retained_bytes()
	}

	/// Number of retained target cells used to derive the `Option<u32>` ABI
	/// counterfactual for the compactness experiment.
	pub fn dispatch_target_slots(&self) -> usize { self.pilot.inner().dispatch.target_slots() }

	/// Deterministic canonical grammar artifact size for persistence measurements.
	pub fn canonical_grammar_bytes(&self) -> Vec<u8> { self.grammar.grammar.to_bytes() }

	/// Imports the canonical grammar artifact and returns its content fingerprint.
	pub fn import_canonical_grammar(&self) -> u64 {
		let grammar =
			BasicGrammar::from_bytes(&self.canonical_grammar_bytes()).expect("grammar imports");
		std::hint::black_box(grammar.content_fingerprint())
	}

	/// Returns `(packed, dense-indexed)` candidate-flow payload estimates.
	pub fn candidate_flow_layout_bytes(&self) -> (usize, usize) {
		(self.pilot.inner().candidate_flow.retained_bytes(), self.dense_flow.retained_bytes())
	}

	/// Exercises every compiled flow row through the selected physical layout.
	/// This is a lookup benchmark, not a parser execution mode.
	pub fn candidate_flow_lookup_checksum(&self, dense: bool) -> usize {
		let flow = &self.pilot.inner().candidate_flow;
		flow.lookup_checksum(&self.dense_flow, dense)
	}
}

fn build_elr_canonical(source_text: &str) -> (LoweredGrammar, ConflictFreeElr1Pilot) {
	let source = parse_and_resolve(source_text).expect("benchmark grammar resolves");
	let grammar = lower(&source).expect("benchmark grammar lowers");
	let pilot = match crate::grammar_source::build_source_elr_1(&grammar) {
		Ok(Elr1Build::Ready(pilot)) => pilot,
		_ => panic!("benchmark grammar must build a conflict-free ELR(1) pilot"),
	};
	(grammar, pilot)
}

/// Builds only the canonical direct-ELR pilot for construction benchmarks.
pub fn build_elr_canonical_json() -> ConflictFreeElr1Pilot { build_elr_canonical(JSON_GRAMMAR).1 }

/// Measures construction of the immutable compiled-artifact boundary after
/// canonical pilot generation, including its one-time validation/fingerprint.
pub fn build_elr_artifact_json() -> usize {
	let (grammar, pilot) = build_elr_canonical(JSON_GRAMMAR);
	let artifact =
		CompiledElr1Artifact::new(grammar.grammar, pilot).expect("canonical artifact must validate");
	let bytes = artifact.grammar().retained_bytes() + artifact.pilot().inner().retained_bytes();
	std::hint::black_box(artifact);
	bytes
}

/// Builds and retains all derived LR artifacts after canonical construction.
pub fn build_lr_derived_json() -> usize {
	let canonical = build_lr_canonical_json();
	let derived = (
		DenseLr1::build(&canonical),
		PackedLr1::build(&canonical),
		DisplacedLr1::build(&canonical),
		DefaultedLr1::build(&canonical),
		Ielr1::build(&canonical),
	);
	let count = canonical.states.len();
	std::hint::black_box(derived);
	count
}

/// Builds and retains the direct compact relation after canonical construction.
pub fn build_elr_compact_json() -> usize {
	let (_, pilot) = build_elr_canonical(JSON_GRAMMAR);
	let compact = DirectCompactElr1::build(pilot.inner());
	let count = compact.compact_state_count();
	std::hint::black_box(compact);
	count
}

/// Prebuilt canonical LR artifacts for map-vs-dense execution measurements.
pub struct LrBenchmarkPlan {
	map: Lr1,
	dense: DenseLr1,
	packed: PackedLr1,
	displaced: DisplacedLr1,
	defaulted: DefaultedLr1,
	ielr: Ielr1,
	term_ids: BTreeMap<String, u32>,
	sample: Vec<u32>,
}

impl LrBenchmarkPlan {
	/// Builds the right-linearized JSON LR(1) reference and dense artifact.
	pub fn json() -> Self {
		// The LR benchmark intentionally constructs the right-linear reference
		// once, then derives dense, packed, displaced, defaulted, and IELR views
		// from that same canonical map. These are competing measurement artifacts,
		// not six independent parser-generator workloads or production backend
		// selections.
		let source = parse_and_resolve(JSON_GRAMMAR).expect("benchmark grammar resolves");
		let grammar = lower(&source).expect("benchmark grammar lowers");
		let right_linear = right_linearize(&grammar.grammar);
		let map = lr1::build(&right_linear.cfg);
		let dense = DenseLr1::build(&map);
		let packed = PackedLr1::build(&map);
		let displaced = DisplacedLr1::build(&map);
		let defaulted = DefaultedLr1::build(&map);
		let ielr = Ielr1::build(&map);
		let sample = vec![*right_linear.term_id.get("true").expect("JSON true terminal")];
		let term_ids = right_linear.term_id.into_iter().collect();
		Self { map, dense, packed, displaced, defaulted, ielr, term_ids, sample }
	}

	/// Runs one terminal-id stream through the selected LR representation.
	pub fn recognizes(&self, tokens: &[u32], dense: bool) -> bool {
		if dense {
			self.dense.recognizes(tokens)
		} else {
			crate::oracle::runtime::recognizes(&self.map, tokens)
		}
	}

	pub fn recognizes_packed(&self, tokens: &[u32]) -> bool { self.packed.recognizes(tokens) }

	pub fn recognizes_displaced(&self, tokens: &[u32]) -> bool { self.displaced.recognizes(tokens) }

	pub fn recognizes_defaulted(&self, tokens: &[u32]) -> bool { self.defaulted.recognizes(tokens) }

	/// Converts the shared named-token workload into this LR artifact's IDs.
	pub fn tokens(&self, names: &[&str]) -> Vec<u32> {
		names.iter().map(|name| self.term_ids[*name]).collect()
	}

	pub fn packed_bytes(&self) -> usize { self.packed.retained_bytes() }

	pub fn displaced_bytes(&self) -> usize { self.displaced.retained_bytes() }

	pub fn defaulted_bytes(&self) -> usize { self.defaulted.retained_bytes() }

	pub fn ielr_counts(&self) -> (usize, usize, usize) {
		(self.map.states.len(), self.ielr.groups.len(), self.ielr.split_witnesses.len())
	}

	/// A small accepted stream used to keep execution benchmarks meaningful.
	pub fn sample(&self) -> &[u32] { &self.sample }

	/// Returns `(states, action slots, populated actions, goto slots)`.
	pub fn artifact_counts(&self) -> (usize, usize, usize, usize) {
		(
			self.map.states.len(),
			self.dense.action_slots(),
			self.map.action.len(),
			self.dense.goto_slots(),
		)
	}
}

/// Builds only canonical right-linear LR(1) state/action data for benchmarks.
pub fn build_lr_canonical_json() -> Lr1 {
	let source = parse_and_resolve(JSON_GRAMMAR).expect("benchmark grammar resolves");
	let grammar = lower(&source).expect("benchmark grammar lowers");
	let right_linear = right_linearize(&grammar.grammar);
	lr1::build(&right_linear.cfg)
}
