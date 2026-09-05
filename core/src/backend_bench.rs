//! Experimental parser-backend benchmark access.
//!
//! This feature is intentionally separate from the stable parser API. It makes
//! prebuilt internal artifacts measurable without exposing backend coordinates or
//! adding a production backend selector.

use crate::grammar_source::{LoweredGrammar, lower, parse_and_resolve};
use crate::lexer::vec_token_source::VecTokenSource;
use crate::oracle::dense::DenseLr1;
use crate::oracle::lr1::{self, Lr1};
use crate::oracle::right_linear::right_linearize;
use crate::pilot::elr1::driver::{recognize_elr1, recognize_elr1_interpreted};
use crate::pilot::elr1::pilot::{ConflictFreeElr1Pilot, Elr1Build};
use crate::pilot::token::TerminalSymbol;

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");

/// Prebuilt direct-ELR JSON workload for steady-state backend measurements.
pub struct ElrBenchmarkPlan {
	grammar: LoweredGrammar,
	pilot: ConflictFreeElr1Pilot,
}

impl ElrBenchmarkPlan {
	/// Builds the checked-in nontrivial EBNF JSON workload.
	pub fn json() -> Self {
		let source = parse_and_resolve(JSON_GRAMMAR).expect("benchmark grammar resolves");
		let grammar = lower(&source).expect("benchmark grammar lowers");
		let pilot = match crate::grammar_source::build_source_elr_1(&grammar) {
			Ok(Elr1Build::Ready(pilot)) => pilot,
			_ => panic!("benchmark grammar must build a conflict-free ELR(1) pilot"),
		};
		Self { grammar, pilot }
	}

	/// Runs one pretokenized input through either interpreted or compiled ELR.
	pub fn recognizes(&self, tokens: &[&str], compiled: bool) -> bool {
		let input = tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(input);
		let result = if compiled {
			recognize_elr1(&self.pilot, &self.grammar.grammar, &mut source, None)
		} else {
			recognize_elr1_interpreted(&self.pilot, &self.grammar.grammar, &mut source)
		};
		result.is_ok()
	}

	/// Artifact-local counts useful for interpreting benchmark results.
	pub fn artifact_counts(&self) -> (usize, usize, usize, usize, usize) {
		let transitions = self.pilot.inner().transitions.len();
		let flow_edges = self.pilot.inner().candidate_flow.edge_count();
		(
			self.pilot.inner().states.len(),
			self.pilot.inner().dispatch.action_count(),
			transitions,
			flow_edges,
			self.grammar.grammar.node_keys().count(),
		)
	}
}

/// Prebuilt canonical LR artifacts for map-vs-dense execution measurements.
pub struct LrBenchmarkPlan {
	map: Lr1,
	dense: DenseLr1,
	sample: Vec<u32>,
}

impl LrBenchmarkPlan {
	/// Builds the right-linearized JSON LR(1) reference and dense artifact.
	pub fn json() -> Self {
		let source = parse_and_resolve(JSON_GRAMMAR).expect("benchmark grammar resolves");
		let grammar = lower(&source).expect("benchmark grammar lowers");
		let right_linear = right_linearize(&grammar.grammar);
		let map = lr1::build(&right_linear.cfg);
		let dense = DenseLr1::build(&map);
		let sample = vec![*right_linear.term_id.get("true").expect("JSON true terminal")];
		Self { map, dense, sample }
	}

	/// Runs one terminal-id stream through the selected LR representation.
	pub fn recognizes(&self, tokens: &[u32], dense: bool) -> bool {
		if dense {
			self.dense.recognizes(tokens)
		} else {
			crate::oracle::runtime::recognizes(&self.map, tokens)
		}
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
