//! Complete-JSON grammar readiness witness.
//!
//! This deliberately stops before target-language lexing/runtime execution. It
//! proves that the checked-in complete JSON syntactic grammar can traverse the
//! current authored-source -> direct-lowering -> canonical ELR(1) build path.

use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::source_pilot::build_source_elr_1;
use crate::graph::symbol::Symbol;
use crate::pilot::elr1::pilot::Elr1Build;
use std::collections::BTreeSet;

const JSON_GRAMMAR: &str = include_str!("../../../tests/fixtures/json/json.pyglot");

#[test]
fn complete_json_syntax_builds_ready_elr1() {
	let source = parse_and_resolve(JSON_GRAMMAR).expect("complete JSON grammar source must validate");
	let lowered = lower(&source).expect("complete JSON grammar must lower to a machine net");
	let build = build_source_elr_1(&lowered).expect("complete JSON machine net must satisfy build preconditions");

	let ready = match build {
		Elr1Build::Ready(ready) => ready,
		Elr1Build::Conflict(conflicted) => {
			panic!(
				"complete JSON syntax must be conflict-free ELR(1); conflicts: {:?}",
				conflicted.conflicts
			)
		},
	};

	let pilot = ready.inner();
	assert!(pilot.states.len() > 1, "JSON must build a nontrivial pilot");
	assert!(!pilot.transitions.is_empty(), "JSON must build pilot transitions");

	let first: BTreeSet<String> = pilot
		.terminal_edges(pilot.start_state)
		.map(|transition| transition.symbol.name().to_owned())
		.collect();
	let expected: BTreeSet<String> =
		["{", "[", "STRING", "NUMBER", "true", "false", "null"]
			.into_iter()
			.map(str::to_owned)
			.collect();

	assert_eq!(
		first, expected,
		"the axiom closure must expose every complete-JSON value starter"
	);
}
