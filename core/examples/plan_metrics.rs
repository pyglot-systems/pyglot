//! Deployment metrics of real and synthetic grammars against the runtime codec's
//! deployability bounds — the question "can what we actually ship be deployed,
//! and by what margin" behind [`pyglot_runtime::PlanValidationError::Unencodable`].
//!
//! ```text
//! cargo run -p pyglot --example plan_metrics -- <grammar-file>...
//! cargo run -p pyglot --example plan_metrics -- --chain 1000 --chain 1024
//! ```
//!
//! Each grammar is compiled with the production route ([`ParserPlan::build`]) and
//! measured on its compiled `RuntimePlan`: the dense dispatch tables (whose
//! lengths validity pins to states x symbols products) against
//! [`pyglot_runtime::MAX_PLAN_SECTION_ITEMS`], and the framed artifact against
//! [`pyglot_runtime::MAX_PLAN_ARTIFACT_BYTES`]. The `--chain N` synthetic family
//! (right-chain grammars `N0 = N1; ... ; Nk = X`) is the calibration shape: its
//! tables grow quadratically by construction, and the deployability boundary test
//! (`chain_family_deployability_boundary_is_pinned_at_1000_rules`) pins where it
//! crosses. The authored rows are the reachability record; what they imply for
//! the representation (the bound as a synthetic-shape limit versus a bound real
//! language growth approaches) is a documented judgment, not this tool's output.
//!
//! A grammar that fails to build (lexical conflicts, unsupported shapes) prints
//! its refusal reason instead of metrics; that is a different failure family and
//! is reported as such rather than hidden.

use pyglot::parser::ParserPlan;
use pyglot_runtime::{MAX_PLAN_ARTIFACT_BYTES, MAX_PLAN_SECTION_ITEMS, RuntimePlan};

fn chain(rule_count: usize) -> String {
	let mut grammar = String::from("axiom N0\nterminal X\n");
	for index in 0..rule_count {
		let next = if index + 1 == rule_count { "X".to_owned() } else { format!("N{}", index + 1) };
		grammar.push_str(&format!("N{index} = {next}\n"));
	}
	grammar
}

fn report(name: &str, label: &str, grammar: &str) {
	let started = std::time::Instant::now();
	let plan = match ParserPlan::build(grammar) {
		Ok(plan) => plan,
		Err(error) => {
			println!("{name}: build refused: {error:?}");
			return;
		}
	};
	let build = started.elapsed();
	// The artifact route double-encodes nothing: the bytes are exactly what a
	// deployment would carry, and decoding back to the plan reads the same tables
	// the executor dispatches from.
	let metrics: Result<(RuntimePlan, usize), String> =
		plan.runtime_artifact_bytes().map_err(|error| format!("{error:?}")).and_then(|bytes| {
			RuntimePlan::from_bytes(&bytes)
				.map_err(|error| format!("{error}"))
				.map(|plan| (plan, bytes.len()))
		});
	let (runtime, artifact_bytes) = match metrics {
		Ok(metrics) => metrics,
		Err(error) => {
			println!("{name}: artifact route refused: {error}");
			return;
		}
	};

	let dense = [
		("action_codes", runtime.dispatch.action_codes.len()),
		("terminal_targets", runtime.dispatch.terminal_targets.len()),
		("nonterminal_targets", runtime.dispatch.nonterminal_targets.len()),
	];
	let (dense_name, dense_len) = dense.iter().max_by_key(|(_, len)| *len).copied().unwrap();
	let item_margin = MAX_PLAN_SECTION_ITEMS as f64 / dense_len.max(1) as f64;
	let byte_margin = MAX_PLAN_ARTIFACT_BYTES as f64 / artifact_bytes.max(1) as f64;
	println!(
		"{name} [{label}]: states={} terminals={} nonterminals={} {}={} flows={} rules={} artifact_bytes={artifact_bytes} build={build:?} | dense table {dense_name} = {dense_len} entries = {:.1}% of the {MAX_PLAN_SECTION_ITEMS}-item bound ({item_margin:.0}x margin) | artifact = {:.3}% of the {MAX_PLAN_ARTIFACT_BYTES}-byte bound ({byte_margin:.0}x margin)",
		runtime.states.len(),
		runtime.dispatch.terminals.len(),
		runtime.dispatch.nonterminals.len(),
		dense_name,
		dense_len,
		runtime.candidate_flows.len(),
		runtime.grammar.rules.len(),
		dense_len as f64 * 100.0 / MAX_PLAN_SECTION_ITEMS as f64,
		artifact_bytes as f64 * 100.0 / MAX_PLAN_ARTIFACT_BYTES as f64,
	);
}

fn main() {
	let mut args = std::env::args().skip(1).peekable();
	if args.peek().is_none() {
		eprintln!("usage: plan_metrics [--chain N] [--label NAME] <grammar-file>...");
		std::process::exit(2);
	}
	let mut label = String::new();
	while let Some(arg) = args.next() {
		if arg == "--chain" {
			let count: usize =
				args.next().expect("--chain needs a rule count").parse().expect("--chain takes a number");
			report(&format!("chain-{count}"), "synthetic right-chain family", &chain(count));
		} else if arg == "--label" {
			label = format!("{}: ", args.next().expect("--label needs a name"));
		} else {
			let grammar = std::fs::read_to_string(&arg).expect("grammar file must be readable");
			report(&label, &arg, &grammar);
			label.clear();
		}
	}
}
