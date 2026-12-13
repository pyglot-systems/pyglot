//! Deployment metrics of real and synthetic grammars against the runtime codec's
//! deployability bounds — the question "can what we actually ship be deployed,
//! and by what margin" behind [`pyglot::runtime::PlanValidationError::Unencodable`].
//!
//! ```text
//! cargo run -p pyglot --example plan_metrics -- <grammar-file>...
//! cargo run -p pyglot --example plan_metrics -- --chain 1000 --chain 1024
//! ```
//!
//! Inputs are grammar-source `.pyglot` files, not `.lex` lexer sources: the
//! production build route takes the whole-language description, so a lexer source
//! is refused as a malformed grammar source rather than measured.
//!
//! Each grammar is compiled with the production route ([`ParserPlan::build`]) and
//! measured on its compiled `RuntimePlan`: the dense dispatch tables (whose
//! lengths validity pins to states x symbols products) against
//! [`pyglot::runtime::MAX_PLAN_SECTION_ITEMS`], and the framed artifact against
//! [`pyglot::runtime::MAX_PLAN_ARTIFACT_BYTES`]. The `--chain N` synthetic family
//! (right-chain grammars `N0 = N1; ... ; Nk = X`) is the calibration shape: its
//! tables grow quadratically by construction, and the deployability boundary test
//! (`chain_family_deployability_boundary_follows_the_published_item_bound`) pins where it
//! crosses. The authored rows are the reachability record; what they imply for
//! the representation (the bound as a synthetic-shape limit versus a bound real
//! language growth approaches) is a documented judgment, not this tool's output.
//!
//! A grammar that fails to build (lexical conflicts, unsupported shapes) or whose
//! artifact route is refused prints its refusal reason instead of metrics. That is
//! a different failure family, reported as such rather than hidden — and it makes
//! the process fail, because a reachability check that always exits 0 cannot be
//! scripted: the exit status is 1 when any input was refused, and 2 for a bad
//! command line. Percentages are shown to four decimals so a table one entry
//! below the bound does not render as if it were exactly at it.

use pyglot::parser::ParserPlan;
use pyglot::runtime::{MAX_PLAN_ARTIFACT_BYTES, MAX_PLAN_SECTION_ITEMS, RuntimePlan};

fn chain(rule_count: usize) -> String {
	let mut grammar = String::from("axiom N0\nterminal X\n");
	for index in 0..rule_count {
		let next = if index + 1 == rule_count { "X".to_owned() } else { format!("N{}", index + 1) };
		grammar.push_str(&format!("N{index} = {next}\n"));
	}
	grammar
}

/// Measure one grammar, or print why it was refused. The return value says whether
/// metrics were produced, which is what the caller needs to keep the exit status
/// honest: a refusal is a result the operator asked for, not a success.
fn report(name: &str, label: &str, grammar: &str) -> bool {
	let started = std::time::Instant::now();
	let plan = match ParserPlan::build(grammar) {
		Ok(plan) => plan,
		Err(error) => {
			println!("{name} [{label}]: build refused: {error:?}");
			return false;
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
			println!("{name} [{label}]: artifact route refused: {error}");
			return false;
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
		"{name} [{label}]: states={} terminals={} nonterminals={} {}={dense_len} flows={} rules={} artifact_bytes={artifact_bytes} build={build:?} | dense table {dense_name} = {dense_len} entries = {:.4}% of the {MAX_PLAN_SECTION_ITEMS}-item bound ({item_margin:.2}x margin) | artifact = {:.3}% of the {MAX_PLAN_ARTIFACT_BYTES}-byte bound ({byte_margin:.2}x margin)",
		runtime.states.len(),
		runtime.dispatch.terminals.len(),
		runtime.dispatch.nonterminals.len(),
		dense_name,
		runtime.candidate_flows.len(),
		runtime.grammar.rules.len(),
		dense_len as f64 * 100.0 / MAX_PLAN_SECTION_ITEMS as f64,
		artifact_bytes as f64 * 100.0 / MAX_PLAN_ARTIFACT_BYTES as f64,
	);
	true
}

/// Report one `.pyglot` grammar file, naming it by `--label` when one was given.
fn report_file(name: &str, path: &str) -> bool {
	match std::fs::read_to_string(path) {
		Ok(grammar) => report(name, "authored grammar source", &grammar),
		Err(error) => {
			eprintln!("plan_metrics: cannot read {path}: {error}");
			false
		}
	}
}

fn main() {
	let mut args = std::env::args().skip(1).peekable();
	let usage = "usage: plan_metrics [--chain N] [--label NAME] <grammar-file>...";
	if args.peek().is_none() {
		eprintln!("{usage}");
		std::process::exit(2);
	}
	let mut label: Option<String> = None;
	// `measured` counts refusals separately from a bad command line: an unreadable
	// file is reported like a refused build (it produced no metrics) while a
	// malformed argument stops the run before anything is compiled.
	let mut refused = false;
	while let Some(arg) = args.next() {
		if arg == "--chain" {
			let Some(count) = args.next() else {
				eprintln!("plan_metrics: --chain needs a rule count\n{usage}");
				std::process::exit(2);
			};
			let Ok(count) = count.parse::<usize>() else {
				eprintln!("plan_metrics: --chain takes a non-negative integer, got {count:?}\n{usage}");
				std::process::exit(2);
			};
			refused |= !report(&format!("chain-{count}"), "synthetic right-chain family", &chain(count));
		} else if arg == "--label" {
			let Some(name) = args.next() else {
				eprintln!("plan_metrics: --label needs a name\n{usage}");
				std::process::exit(2);
			};
			label = Some(name);
		} else if arg == "--help" || arg == "-h" {
			eprintln!("{usage}");
			std::process::exit(0);
		} else {
			let name = label.take().unwrap_or_else(|| arg.clone());
			refused |= !report_file(&name, &arg);
		}
	}
	if refused {
		std::process::exit(1);
	}
}
