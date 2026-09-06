//! Experimental parser-backend benchmark access.
//!
//! This feature is intentionally separate from the stable parser API. It makes
//! prebuilt internal artifacts measurable without exposing backend coordinates or
//! adding a production backend selector.

use crate::grammar_source::{LoweredGrammar, lower, parse_and_resolve};
use crate::lexer::vec_token_source::VecTokenSource;
use crate::oracle::defaulted::DefaultedLr1;
use crate::oracle::dense::DenseLr1;
use crate::oracle::direct_compact::DirectCompactElr1;
use crate::oracle::displaced::DisplacedLr1;
use crate::oracle::ielr::Ielr1;
use crate::oracle::lr1::{self, Lr1};
use crate::oracle::packed::PackedLr1;
use crate::oracle::right_linear::right_linearize;
use crate::pilot::elr1::driver::{recognize_elr1, recognize_elr1_interpreted};
use crate::pilot::elr1::pilot::{ConflictFreeElr1Pilot, Elr1Build};
use crate::pilot::token::TerminalSymbol;
use std::collections::BTreeMap;

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");
const RECURSIVE_GRAMMAR: &str = "axiom E\n\nE = T*\nT = \"a\" | \"(\" E \")\"\n";

/// Prebuilt direct-ELR JSON workload for steady-state backend measurements.
pub struct ElrBenchmarkPlan {
	grammar: LoweredGrammar,
	pilot: ConflictFreeElr1Pilot,
	compact: DirectCompactElr1,
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
	use super::{ElrBenchmarkPlan, JSON_GRAMMAR};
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
}

impl ElrBenchmarkPlan {
	/// Builds the checked-in nontrivial EBNF JSON workload.
	pub fn json() -> Self { Self::from_source(JSON_GRAMMAR) }

	/// Builds a recursive nullable/call-return workload independent of JSON's
	/// object and array vocabulary.
	pub fn recursive() -> Self { Self::from_source(RECURSIVE_GRAMMAR) }

	fn from_source(source_text: &str) -> Self {
		// This is a complete benchmark-plan build, not the cost of one parser
		// generator: lowering is followed by canonical ELR construction, compact
		// relation construction, and retention of both artifacts for later
		// comparisons. The separate LR plan below likewise builds several storage
		// representations from one canonical map so their runtime costs can be
		// compared without rebuilding the grammar per sample.
		let source = parse_and_resolve(source_text).expect("benchmark grammar resolves");
		let grammar = lower(&source).expect("benchmark grammar lowers");
		let pilot = match crate::grammar_source::build_source_elr_1(&grammar) {
			Ok(Elr1Build::Ready(pilot)) => pilot,
			_ => panic!("benchmark grammar must build a conflict-free ELR(1) pilot"),
		};
		let compact = DirectCompactElr1::build(pilot.inner());
		Self { grammar, pilot, compact }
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

	/// Approximate payload bytes for the compiled dispatch and candidate flow.
	pub fn artifact_bytes(&self) -> (usize, usize, usize, usize) {
		(
			self.pilot.inner().dispatch.retained_bytes(),
			self.pilot.inner().candidate_flow.retained_bytes(),
			self.pilot.inner().closure_flow.retained_bytes(),
			self.pilot.inner().dispatch.action_slots(),
		)
	}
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
