use std::time::{Duration, Instant};

use criterion::{
	BenchmarkGroup, Criterion, black_box, criterion_group, criterion_main, measurement::WallTime,
};
use pyglot::{
	backend_bench::DenseLrBenchmarkPlan, lexer::vec_token_source::VecTokenSource, parser::ParserPlan,
	pilot::token::TerminalSymbol,
};
use pyglot_runtime::{RuntimeProfile, RuntimeTokenSource, Terminal};

mod metadata;

const JSON_GRAMMAR: &str = include_str!("../tests/fixtures/json/json.pyglot");
const JSON_SMALL: &[&str] =
	&["{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", "]", "}"];
const JSON_LONG: &[&str] = &[
	"{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", ",", "NUMBER", ",", "true", ",",
	"false", ",", "NUMBER", ",", "true", "]", "}",
];
const JSON_NESTED: &[&str] =
	&["[", "[", "[", "true", "]", ",", "{", "STRING", ":", "[", "false", "]", "}", "]", "]"];

fn large_json_list(items: usize) -> Vec<&'static str> {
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

struct RuntimeTokens(Vec<Terminal>, usize);
impl RuntimeTokenSource for RuntimeTokens {
	fn peek(&mut self) -> Option<&str> { self.0.get(self.1).map(Terminal::name) }
	fn bump(&mut self) { self.1 += 1; }
}

/// Diagnostic adapter over a preallocated token-ID slice. IDs must have been
/// mapped for the same validated plan vocabulary passed in `vocabulary`.
struct RuntimeIdTokens<'a> {
	ids: &'a [u32],
	vocabulary: &'a [String],
	index: usize,
}
impl RuntimeTokenSource for RuntimeIdTokens<'_> {
	fn peek(&mut self) -> Option<&str> {
		let id = *self.ids.get(self.index)? as usize;
		Some(self.vocabulary.get(id).map_or("<unknown-terminal-id>", String::as_str))
	}
	fn peek_terminal_id(&mut self, vocabulary: &[String]) -> Option<Option<u32>> {
		self.ids.get(self.index).map(|id| ((*id as usize) < vocabulary.len()).then_some(*id))
	}
	fn precomputed_terminal_ids(&self) -> bool { true }
	fn bump(&mut self) { self.index += 1; }
}

fn runtime_tokens(names: &[&str]) -> RuntimeTokens {
	RuntimeTokens(names.iter().map(|name| Terminal::new(*name)).collect(), 0)
}

fn runtime_ids(vocabulary: &[String], names: &[&str]) -> Vec<u32> {
	names
		.iter()
		.map(|name| {
			vocabulary.binary_search_by(|candidate| candidate.as_str().cmp(name)).unwrap() as u32
		})
		.collect()
}

fn print_runtime_profile(name: &str, tokens: usize, profile: RuntimeProfile) {
	let candidate_avg = profile.candidate_cardinality_total as f64
		/ profile.candidate_cardinality_samples.max(1) as f64;
	let rho_avg =
		profile.rho_cardinality_total as f64 / profile.rho_cardinality_samples.max(1) as f64;
	println!(
		"runtime-profile,{name},tokens={tokens},steps={},actions={},gotos={},shifts={},reductions={},accepted={},closure_activations={},closure_visits={},closure_recipe_lookups={},closure_steps={},flow_lookups={},flow_rows={},candidate_insertions={},candidate_filter_checks={},candidate_matches={},rho_builds={},rho_unions={},rho_union_atoms_added={},rho_union_input_atoms={},rho_membership_tests={},rho_clone_ops={},rho_clone_atoms={},candidate_cardinality_avg={candidate_avg:.3},candidate_cardinality_max={},rho_cardinality_avg={rho_avg:.3},rho_cardinality_max={},origin_restorations={},origin_candidates_restored={},origin_stack_entries_discarded={},snapshots={},snapshot_frames={},snapshot_bytes={},nonterminal_map_builds={},nonterminal_map_entries={},stack_digest_updates={},frame_hashes={},terminal_id_probes={},token_name_resolutions={},closure_terminal_name_resolutions={},terminal_name_clones={},component_name_clones={},observer_events={}",
		profile.steps,
		profile.action_lookups,
		profile.goto_lookups,
		profile.shifts,
		profile.reductions,
		profile.accepted,
		profile.closure_activations,
		profile.closure_candidate_visits,
		profile.closure_recipe_lookups,
		profile.closure_steps,
		profile.candidate_flow_lookups,
		profile.candidate_flow_rows,
		profile.candidate_insertions,
		profile.candidate_filter_checks,
		profile.candidate_matches,
		profile.rho_set_builds,
		profile.rho_union_ops,
		profile.rho_union_atoms_added,
		profile.rho_union_input_atoms,
		profile.rho_membership_tests,
		profile.rho_clone_ops,
		profile.rho_clone_atoms,
		profile.candidate_cardinality_max,
		profile.rho_cardinality_max,
		profile.origin_restorations,
		profile.origin_candidates_restored,
		profile.origin_stack_entries_discarded,
		profile.no_progress_snapshot_count,
		profile.no_progress_snapshot_entries,
		profile.no_progress_snapshot_bytes,
		profile.nonterminal_map_builds,
		profile.nonterminal_map_entries,
		profile.stack_digest_updates,
		profile.frame_hashes,
		profile.terminal_id_probes,
		profile.token_name_resolutions,
		profile.closure_terminal_name_resolutions,
		profile.terminal_name_clones,
		profile.component_name_clones,
		profile.observer_events,
	);
}

fn timed_batch_ns(run: &mut impl FnMut() -> bool, batch: usize) -> u128 {
	let start = Instant::now();
	for _ in 0..batch {
		black_box(run());
	}
	start.elapsed().as_nanos()
}

fn per_op(samples: &[u128], batch: usize) -> Vec<f64> {
	samples.iter().map(|sample| *sample as f64 / batch as f64).collect()
}

fn median(mut samples: Vec<f64>) -> f64 {
	samples.sort_by(f64::total_cmp);
	samples[samples.len() / 2]
}

/// Measures alternating independent batches so competing paths share one
/// campaign and nearby thermal/load conditions; retains every raw batch sample.
fn interleaved_pair(
	case: &str,
	left_name: &str,
	right_name: &str,
	batch: usize,
	rounds: usize,
	mut left: impl FnMut() -> bool,
	mut right: impl FnMut() -> bool,
) {
	let mut left_ns = Vec::with_capacity(rounds);
	let mut right_ns = Vec::with_capacity(rounds);
	for round in 0..rounds {
		if round % 2 == 0 {
			left_ns.push(timed_batch_ns(&mut left, batch));
			right_ns.push(timed_batch_ns(&mut right, batch));
		} else {
			right_ns.push(timed_batch_ns(&mut right, batch));
			left_ns.push(timed_batch_ns(&mut left, batch));
		}
	}
	let left_per_op = per_op(&left_ns, batch);
	let right_per_op = per_op(&right_ns, batch);
	let class = std::env::var("PYGLOT_BENCH_CAMPAIGN_CLASS")
		.unwrap_or_else(|_| "exploratory-under-load".into());
	println!(
		"interleaved-pair,{case},class={class:?},rounds={rounds},batch={batch},order=alternating,left={left_name},left_ns_per_op={left_per_op:?},left_median_ns_per_op={:.2},right={right_name},right_ns_per_op={right_per_op:?},right_median_ns_per_op={:.2}",
		median(left_per_op.clone()),
		median(right_per_op.clone()),
	);
}

fn add_case(
	group: &mut BenchmarkGroup<'_, WallTime>,
	lr: &DenseLrBenchmarkPlan,
	elr: &ParserPlan,
	decoded: &pyglot_runtime::RuntimePlan,
	validated: &pyglot_runtime::ValidatedPlan,
	name: &str,
	token_names: &[&str],
) {
	let lr_tokens = lr.tokens(token_names);
	let runtime_vocabulary = &validated.as_plan().dispatch.terminals;
	let runtime_token_ids = runtime_ids(runtime_vocabulary, token_names);
	let terminal_tokens = token_names.iter().map(|name| TerminalSymbol::terminal(*name)).collect();
	let mut source = VecTokenSource::new(terminal_tokens);
	let mut shared_source =
		VecTokenSource::new(token_names.iter().map(|name| TerminalSymbol::terminal(*name)).collect());
	assert!(lr.recognizes(&lr_tokens), "dense LR fixture {name} must be accepted");
	assert!(
		elr.parse_with_snapshot_root_mode::<1>(&mut source).is_ok(),
		"persistent-arena ELR fixture {name} must be accepted",
	);
	shared_source.reset();
	assert!(elr.parse(&mut shared_source).is_ok(), "shared runtime fixture {name} must be accepted");
	let mut raw_source = runtime_tokens(token_names);
	assert!(
		decoded.parse(&mut raw_source, None).is_ok(),
		"raw runtime fixture {name} must be accepted"
	);
	let mut validated_source = runtime_tokens(token_names);
	assert!(
		pyglot_runtime::parse_runtime_plan(validated, &mut validated_source, None).is_ok(),
		"validated runtime fixture {name} must be accepted",
	);
	let mut id_source =
		RuntimeIdTokens { ids: &runtime_token_ids, vocabulary: runtime_vocabulary, index: 0 };
	assert!(
		pyglot_runtime::parse_runtime_plan(validated, &mut id_source, None).is_ok(),
		"plan-local ID runtime fixture {name} must be accepted",
	);

	let (dense_accepted, dense_profile) = lr.profile(&lr_tokens);
	assert!(dense_accepted);
	println!(
		"dense-profile,{name},tokens={},steps={},actions={},gotos={},shifts={},reductions={},popped_states={},pushed_states={},max_stack={}",
		lr_tokens.len(),
		dense_profile.steps,
		dense_profile.action_lookups,
		dense_profile.goto_lookups,
		dense_profile.shifts,
		dense_profile.reductions,
		dense_profile.popped_states,
		dense_profile.pushed_states,
		dense_profile.maximum_stack_depth,
	);
	let mut profile_source =
		VecTokenSource::new(token_names.iter().map(|name| TerminalSymbol::terminal(*name)).collect());
	let (result, profile) = elr.parse_profiled(&mut profile_source);
	assert!(result.is_ok());
	print_runtime_profile(&format!("shared-public/{name}"), token_names.len(), profile);
	let mut profile_source = runtime_tokens(token_names);
	let (result, profile) =
		pyglot_runtime::parse_runtime_plan_profiled(decoded, &mut profile_source, None);
	assert!(result.is_ok());
	print_runtime_profile(&format!("decoded-raw/{name}"), token_names.len(), profile);
	let mut profile_source = runtime_tokens(token_names);
	let (result, profile) =
		pyglot_runtime::parse_runtime_plan_profiled(validated, &mut profile_source, None);
	assert!(result.is_ok());
	print_runtime_profile(&format!("decoded-validated-name/{name}"), token_names.len(), profile);
	let mut profile_source =
		RuntimeIdTokens { ids: &runtime_token_ids, vocabulary: runtime_vocabulary, index: 0 };
	let (result, profile) =
		pyglot_runtime::parse_runtime_plan_profiled(validated, &mut profile_source, None);
	assert!(result.is_ok());
	print_runtime_profile(&format!("decoded-validated-id/{name}"), token_names.len(), profile);
	let mut dense_name_scratch = Vec::with_capacity(token_names.len());
	group.bench_function(format!("dense-lr/preallocated-ids/{name}"), |b| {
		b.iter(|| black_box(lr.recognizes(black_box(&lr_tokens))))
	});
	group.bench_function(format!("dense-lr/name-adaptation/{name}"), |b| {
		b.iter(|| black_box(lr.recognizes_names(black_box(token_names), &mut dense_name_scratch)))
	});
	group.bench_function(format!("persistent-arena-elr/{name}"), |b| {
		b.iter(|| {
			source.reset();
			black_box(elr.parse_with_snapshot_root_mode::<1>(&mut source).is_ok())
		})
	});
	group.bench_function(format!("shared-runtime/public-token-source/{name}"), |b| {
		b.iter(|| {
			shared_source.reset();
			black_box(elr.parse(&mut shared_source).is_ok())
		})
	});
	let mut raw_bench_source = runtime_tokens(token_names);
	group.bench_function(format!("decoded-runtime/raw-plan/{name}"), |b| {
		b.iter(|| {
			raw_bench_source.1 = 0;
			black_box(decoded.parse(&mut raw_bench_source, None).is_ok())
		})
	});
	let mut validated_bench_source = runtime_tokens(token_names);
	group.bench_function(format!("decoded-runtime/validated-plan/{name}"), |b| {
		b.iter(|| {
			validated_bench_source.1 = 0;
			black_box(
				pyglot_runtime::parse_runtime_plan(validated, &mut validated_bench_source, None).is_ok(),
			)
		})
	});
	let mut id_bench_source =
		RuntimeIdTokens { ids: &runtime_token_ids, vocabulary: runtime_vocabulary, index: 0 };
	group.bench_function(format!("decoded-runtime/preallocated-ids/{name}"), |b| {
		b.iter(|| {
			id_bench_source.index = 0;
			black_box(pyglot_runtime::parse_runtime_plan(validated, &mut id_bench_source, None).is_ok())
		})
	});

	let batch = if token_names.len() <= 100 { 1024 } else { 64 };
	let mut paired_persistent_source =
		VecTokenSource::new(token_names.iter().map(|name| TerminalSymbol::terminal(*name)).collect());
	interleaved_pair(
		name,
		"dense-preallocated-ids",
		"persistent-arena-public-source",
		batch,
		15,
		|| lr.recognizes(&lr_tokens),
		|| {
			paired_persistent_source.reset();
			elr.parse_with_snapshot_root_mode::<1>(&mut paired_persistent_source).is_ok()
		},
	);
	let mut paired_dense_names = Vec::with_capacity(token_names.len());
	let mut paired_public_source =
		VecTokenSource::new(token_names.iter().map(|name| TerminalSymbol::terminal(*name)).collect());
	interleaved_pair(
		name,
		"dense-name-adaptation",
		"shared-runtime-public-source",
		batch,
		15,
		|| lr.recognizes_names(token_names, &mut paired_dense_names),
		|| {
			paired_public_source.reset();
			elr.parse(&mut paired_public_source).is_ok()
		},
	);
	let mut paired_runtime_ids =
		RuntimeIdTokens { ids: &runtime_token_ids, vocabulary: runtime_vocabulary, index: 0 };
	interleaved_pair(
		name,
		"dense-preallocated-ids",
		"validated-runtime-preallocated-ids",
		batch,
		15,
		|| lr.recognizes(&lr_tokens),
		|| {
			paired_runtime_ids.index = 0;
			pyglot_runtime::parse_runtime_plan(validated, &mut paired_runtime_ids, None).is_ok()
		},
	);
}

fn add_grammar_case(
	group: &mut BenchmarkGroup<'_, WallTime>,
	name: &str,
	grammar: &str,
	token_names: &[&str],
) {
	let lr = DenseLrBenchmarkPlan::from_grammar_source(grammar);
	let elr = ParserPlan::build(grammar).expect("benchmark parser plan builds");
	let runtime_bytes = elr.runtime_artifact_bytes().expect("runtime plan encodes");
	let decoded =
		pyglot_runtime::RuntimePlan::from_bytes(&runtime_bytes).expect("runtime plan decodes");
	let validated =
		pyglot_runtime::ValidatedPlan::new(decoded.clone()).expect("decoded plan validates");
	add_case(group, &lr, &elr, &decoded, &validated, name, token_names);
}

fn approved_parser_paths(c: &mut Criterion) {
	metadata::print();
	let lr = DenseLrBenchmarkPlan::json();
	let elr = ParserPlan::build(JSON_GRAMMAR).expect("benchmark JSON parser plan builds");
	let runtime_bytes = elr.runtime_artifact_bytes().expect("runtime plan encodes");
	let decoded =
		pyglot_runtime::RuntimePlan::from_bytes(&runtime_bytes).expect("runtime plan decodes");
	let validated =
		pyglot_runtime::ValidatedPlan::new(decoded.clone()).expect("decoded plan validates");
	let mut group = c.benchmark_group("approved-parser-paths");
	group.sample_size(30);
	group.warm_up_time(Duration::from_millis(250));
	group.measurement_time(Duration::from_secs(1));

	add_case(&mut group, &lr, &elr, &decoded, &validated, "json-small", JSON_SMALL);
	add_case(&mut group, &lr, &elr, &decoded, &validated, "json-long", JSON_LONG);
	add_case(&mut group, &lr, &elr, &decoded, &validated, "json-nested", JSON_NESTED);
	let large = large_json_list(512);
	add_case(&mut group, &lr, &elr, &decoded, &validated, "json-list-512", &large);

	let repetition = "axiom Run\n\nRun = \"a\"*\n";
	let repeated_a = vec!["a"; 128];
	add_grammar_case(&mut group, "repetition-128", repetition, &repeated_a);

	let recursive = "axiom Chain\n\nChain = \"a\" Chain | \"b\"\n";
	let mut recursive_input = vec!["a"; 127];
	recursive_input.push("b");
	add_grammar_case(&mut group, "right-recursion-128", recursive, &recursive_input);

	let nullable = "axiom Start\n\nStart = \"a\"? \"b\"?\n";
	add_grammar_case(&mut group, "nullable-empty", nullable, &[]);
	add_grammar_case(&mut group, "nullable-prefix", nullable, &["a"]);

	let mut reductions = String::from("axiom R0\n\n");
	for rule in 0..8 {
		reductions.push_str(&format!("R{rule} = R{}\n", rule + 1));
	}
	reductions.push_str("R8 = \"a\"\n");
	add_grammar_case(&mut group, "reduction-chain-8", &reductions, &["a"]);

	let terminals: Vec<String> = (0..128).map(|id| format!("T{id}")).collect();
	let mut wide = String::from("axiom Start\n\nStart = ");
	wide.push_str(
		&terminals.iter().map(|terminal| format!("\"{terminal}\"")).collect::<Vec<_>>().join(" | "),
	);
	wide.push('\n');
	let wide_input = [terminals.last().unwrap().as_str()];
	add_grammar_case(&mut group, "large-vocabulary-128", &wide, &wide_input);
	group.finish();
}

criterion_group!(benches, approved_parser_paths);
criterion_main!(benches);
