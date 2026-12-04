use criterion::{Criterion, black_box, criterion_group, criterion_main};
use pyglot::backend_bench::{
	DenseLrBenchmarkPlan, ElrBenchmarkPlan, LrBenchmarkPlan, build_elr_artifact_json,
	build_elr_canonical_json, build_elr_compact_json, build_lr_canonical_json, build_lr_derived_json,
};
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::parser::ParserPlan;
use pyglot::pilot::elr1::driver::{RuntimeProfile, RuntimeStackSnapshotMode};
use pyglot::pilot::token::TerminalSymbol;

mod metadata;

// This direct-ELR stream exercises object/list boundaries and repeated element
// flow without putting lexing or input allocation in the measured loop.
const JSON_INPUT: &[&str] =
	&["{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", "]", "}"];
const JSON_INPUT_LONG: &[&str] = &[
	"{", "STRING", ":", "[", "NUMBER", ",", "true", ",", "false", ",", "NUMBER", ",", "true", ",",
	"false", ",", "NUMBER", ",", "true", "]", "}",
];
const JSON_INPUT_NESTED: &[&str] =
	&["[", "[", "[", "true", "]", ",", "{", "STRING", ":", "[", "false", "]", "}", "]", "]"];
const RECURSIVE_INPUT: &[&str] = &["(", "(", "a", ")", "a", ")", "a"];
const EXPRESSION_INPUT: &[&str] = &["(", "n", "+", "n", ")", "*", "n", "+", "n"];
const REGULAR_RIGHT_PART_GRAMMAR: &str = "axiom Run\n\nRun = \"a\"*\n";
const RIGHT_RECURSIVE_GRAMMAR: &str = "axiom Chain\n\nChain = \"a\" Chain | \"b\"\n";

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

fn deeply_nested_expression(depth: usize) -> Vec<&'static str> {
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

fn print_profile(name: &str, profile: RuntimeProfile) {
	println!(
		"profile,{name},iterations={},closure_visits={},candidate_insertions={},filter_checks={},candidate_matches={},shifts={},reductions={},guard_inserts={},bucket_probes={},stack_eq_tests={},stack_entry_eqs={},cycle_hits={},buckets_created={},bucket_growths={},clears={},depth_sum={},snapshot_count={},snapshot_entries={},snapshot_bytes={},arc_handles={},root_pushes={},root_nodes={},root_reuses={},root_record_bytes={},root_eq_checks={}",
		profile.iterations,
		profile.closure_visits,
		profile.candidate_insertions,
		profile.candidate_filter_checks,
		profile.candidate_matches,
		profile.shifts,
		profile.reductions,
		profile.no_progress_insertions,
		profile.no_progress_bucket_probes,
		profile.no_progress_stack_equality_tests,
		profile.no_progress_stack_entry_comparisons,
		profile.no_progress_duplicate_hits,
		profile.no_progress_buckets_created,
		profile.no_progress_bucket_capacity_grows,
		profile.no_progress_clears,
		profile.no_progress_insert_stack_depth_sum,
		profile.no_progress_unique_snapshots,
		profile.no_progress_snapshot_entries,
		profile.no_progress_snapshot_payload_bytes,
		profile.no_progress_snapshot_candidate_handles,
		profile.no_progress_root_pushes,
		profile.no_progress_root_nodes,
		profile.no_progress_root_reuses,
		profile.no_progress_root_payload_bytes,
		profile.no_progress_root_equality_checks,
	);
	println!(
		"profile-ops,{name},action_lookups={},goto_lookups={},closure_activations={},closure_steps={},flow_lookups={},rho_union_ops={},rho_union_atoms_added={},rho_union_input_atoms={},rho_membership_tests={},rho_clone_ops={},rho_clone_atoms={},candidate_cardinality_samples={},candidate_cardinality_avg={:.3},candidate_cardinality_max={},rho_cardinality_samples={},rho_cardinality_avg={:.3},rho_cardinality_max={},origin_restorations={},origin_candidates_restored={},origin_stack_entries_discarded={}",
		profile.action_lookups,
		profile.goto_lookups,
		profile.closure_activations,
		profile.closure_steps,
		profile.candidate_flow_lookups,
		profile.rho_union_ops,
		profile.rho_union_atoms_added,
		profile.rho_union_input_atoms,
		profile.rho_membership_tests,
		profile.rho_clone_ops,
		profile.rho_clone_atoms,
		profile.candidate_cardinality_samples,
		profile.candidate_cardinality_total as f64
			/ profile.candidate_cardinality_samples.max(1) as f64,
		profile.candidate_cardinality_max,
		profile.rho_cardinality_samples,
		profile.rho_cardinality_total as f64 / profile.rho_cardinality_samples.max(1) as f64,
		profile.rho_cardinality_max,
		profile.origin_restorations,
		profile.origin_candidates_restored,
		profile.origin_stack_entries_discarded,
	);
}

fn profile_tokens(name: &str, plan: &ElrBenchmarkPlan, tokens: &[&str], compiled: bool) {
	let tokens = tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
	let mut source = VecTokenSource::new(tokens);
	print_profile(name, plan.profile_source(&mut source, compiled));
}

fn profile_snapshot_mode(
	name: &str,
	plan: &ElrBenchmarkPlan,
	tokens: &[&str],
	mode: RuntimeStackSnapshotMode,
) {
	let tokens = tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
	let mut source = VecTokenSource::new(tokens);
	print_profile(name, plan.profile_source_snapshot_mode(&mut source, mode));
}

fn profile_custom_persistent_arena(name: &str, grammar: &str, tokens: &[&str]) {
	let plan = ElrBenchmarkPlan::from_grammar_source(grammar);
	profile_snapshot_mode(name, &plan, tokens, RuntimeStackSnapshotMode::PersistentArena);
}

fn profile_dense_lr(name: &str, plan: &DenseLrBenchmarkPlan, tokens: &[&str]) {
	let tokens = plan.tokens(tokens);
	let (accepted, profile) = plan.profile(&tokens);
	assert!(accepted, "dense-LR profile fixture {name} must be accepted");
	println!(
		"dense-profile,{name},tokens={},steps={},action_lookups={},goto_lookups={},shifts={},reductions={},accepted={},popped_states={},pushed_states={},max_stack={}",
		tokens.len(),
		profile.steps,
		profile.action_lookups,
		profile.goto_lookups,
		profile.shifts,
		profile.reductions,
		profile.accepted,
		profile.popped_states,
		profile.pushed_states,
		profile.maximum_stack_depth,
	);
}

// Each witness targets a different runtime condition: nullable root, repeated
// returns, sibling calls, deep nesting, and incomplete/overrun EOF handling.
const RECURSIVE_WITNESSES: &[(&str, &[&str])] = &[
	("nullable-root", &[]),
	("repeated-returns", &["a", "a", "a"]),
	("sibling-calls", &["(", "a", ")", "(", "a", ")"]),
	("deep-call-return", &["(", "(", "(", "a", ")", ")", ")"]),
	("early-eof", &["(", "a"]),
	("trailing-token", &["a", ")"]),
];

fn parser_backend(c: &mut Criterion) {
	metadata::print();
	let lr = LrBenchmarkPlan::json();
	let dense_lr = DenseLrBenchmarkPlan::json();
	let elr = ElrBenchmarkPlan::json();
	let parser_plan = ParserPlan::build(include_str!("../tests/fixtures/json/json.pyglot"))
		.expect("JSON parser plan must build");
	let mut group = c.benchmark_group("parser-backend");
	// Keep construction separate from steady-state execution measurements.
	// Construction is split into canonical and derived phases so a growing plan
	// cannot make a historical "build" number silently measure extra artifacts.
	group
		.bench_function("build/lr-json/canonical", |b| b.iter(|| black_box(build_lr_canonical_json())));
	group.bench_function("build/lr-json/derived", |b| b.iter(|| black_box(build_lr_derived_json())));
	group.bench_function("build/elr-json/canonical", |b| {
		b.iter(|| black_box(build_elr_canonical_json()))
	});
	group.bench_function("build/elr-json/compiled-artifact", |b| {
		b.iter(|| black_box(build_elr_artifact_json()))
	});
	group.bench_function("artifact/elr-json/canonical-export", |b| {
		b.iter(|| black_box(elr.canonical_grammar_bytes()))
	});
	group.bench_function("artifact/elr-json/canonical-import", |b| {
		b.iter(|| black_box(elr.import_canonical_grammar()))
	});
	group.bench_function("artifact/parser-plan/json-export", |b| {
		b.iter(|| black_box(parser_plan.artifact_bytes()))
	});
	let parser_artifact = parser_plan.artifact_bytes();
	group.bench_function("artifact/parser-plan/json-import", |b| {
		b.iter(|| {
			black_box(ParserPlan::from_artifact_bytes(&parser_artifact).expect("artifact imports"))
		})
	});
	// Public steady-state evidence: construction and artifact regeneration stay
	// outside this loop. Resetting the pre-tokenized source isolates parser
	// execution, while retaining the real ParserPlan facade rather than the
	// backend comparison helper.
	for (workload, input) in
		[("small", JSON_INPUT), ("long", JSON_INPUT_LONG), ("nested", JSON_INPUT_NESTED)]
	{
		let tokens = input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(tokens);
		group.bench_function(format!("execute/parser-plan-json-{workload}"), |b| {
			b.iter(|| {
				source.reset();
				assert!(
					black_box(parser_plan.parse(&mut source).is_ok()),
					"JSON benchmark input must be accepted"
				)
			})
		});
	}
	// The small checked-in cases underrepresent candidate propagation and stack
	// growth. Keep large tokens preallocated so these rows still measure parsing.
	let large_list = large_json_list(512);
	let tokens = large_list.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
	let mut source = VecTokenSource::new(tokens);
	group.bench_function("execute/parser-plan-json-list-512", |b| {
		b.iter(|| {
			source.reset();
			assert!(black_box(parser_plan.parse(&mut source).is_ok()), "large JSON list must be accepted")
		})
	});
	group
		.bench_function("build/elr-json/compact", |b| b.iter(|| black_box(build_elr_compact_json())));
	group
		.bench_function("build/lr-json/full-plan", |b| b.iter(|| black_box(LrBenchmarkPlan::json())));
	group
		.bench_function("build/elr-json/full-plan", |b| b.iter(|| black_box(ElrBenchmarkPlan::json())));
	group.bench_function("build+execute/elr-json/first-parse", |b| {
		b.iter(|| {
			let plan = ElrBenchmarkPlan::json();
			let tokens = JSON_INPUT.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
			let mut source = VecTokenSource::new(tokens);
			assert!(black_box(plan.recognizes_source(&mut source, true)))
		})
	});
	for (name, dense) in [("packed", false), ("dense-indexed", true)] {
		group.bench_function(format!("lookup/elr-json-flow-{name}"), |b| {
			b.iter(|| black_box(elr.candidate_flow_lookup_checksum(dense)))
		});
	}
	for (workload, input) in
		[("small", JSON_INPUT), ("long", JSON_INPUT_LONG), ("nested", JSON_INPUT_NESTED)]
	{
		let lr_input = lr.tokens(input);
		for (name, dense) in [("map", false), ("dense", true)] {
			group.bench_function(format!("execute/lr-{workload}-{name}"), |b| {
				b.iter(|| assert!(black_box(lr.recognizes(black_box(&lr_input), dense))))
			});
		}
		group.bench_function(format!("execute/lr-{workload}-packed"), |b| {
			b.iter(|| assert!(black_box(lr.recognizes_packed(black_box(&lr_input)))))
		});
		group.bench_function(format!("execute/lr-{workload}-displaced"), |b| {
			b.iter(|| assert!(black_box(lr.recognizes_displaced(black_box(&lr_input)))))
		});
		group.bench_function(format!("execute/lr-{workload}-defaulted"), |b| {
			b.iter(|| assert!(black_box(lr.recognizes_defaulted(black_box(&lr_input)))))
		});
	}
	let recursive = ElrBenchmarkPlan::recursive();
	let expression = ElrBenchmarkPlan::expression();
	let regular_right_part = ElrBenchmarkPlan::from_grammar_source(REGULAR_RIGHT_PART_GRAMMAR);
	let right_recursive = ElrBenchmarkPlan::from_grammar_source(RIGHT_RECURSIVE_GRAMMAR);
	let mut large_json_source =
		VecTokenSource::new(large_list.iter().map(|token| TerminalSymbol::terminal(*token)).collect());
	for (name, compiled) in [("interpreted", false), ("compiled", true)] {
		group.bench_function(format!("execute/elr-json-list-512-{name}"), |b| {
			b.iter(|| assert!(black_box(elr.recognizes_source(&mut large_json_source, compiled))))
		});
	}
	let deep_tokens =
		deeply_nested_expression(128).iter().map(|token| TerminalSymbol::terminal(*token)).collect();
	let mut deep_source = VecTokenSource::new(deep_tokens);
	for (name, compiled) in [("interpreted", false), ("compiled", true)] {
		group.bench_function(format!("execute/elr-expression-depth-128-{name}"), |b| {
			b.iter(|| assert!(black_box(expression.recognizes_source(&mut deep_source, compiled))))
		});
	}
	for depth in [16, 32, 64, 128, 256, 512] {
		let tokens = deeply_nested_expression(depth)
			.iter()
			.map(|token| TerminalSymbol::terminal(*token))
			.collect();
		let mut source = VecTokenSource::new(tokens);
		for (name, compiled) in [("interpreted", false), ("compiled", true)] {
			group.bench_function(format!("execute/elr-nested-expression-{depth}-{name}"), |b| {
				b.iter(|| assert!(black_box(expression.recognizes_source(&mut source, compiled))))
			});
		}
	}
	for length in [16, 32, 64, 128, 256, 512, 1024] {
		let tokens = vec!["a"; length].iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(tokens);
		for (name, compiled) in [("interpreted", false), ("compiled", true)] {
			group.bench_function(format!("execute/elr-regular-right-part-{length}-{name}"), |b| {
				b.iter(|| assert!(black_box(regular_right_part.recognizes_source(&mut source, compiled))))
			});
		}

		let tokens =
			right_recursive_chain(length).iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(tokens);
		for (name, compiled) in [("interpreted", false), ("compiled", true)] {
			group.bench_function(format!("execute/elr-right-recursive-unwind-{length}-{name}"), |b| {
				b.iter(|| assert!(black_box(right_recursive.recognizes_source(&mut source, compiled))))
			});
		}
	}
	let root_modes = [
		("vector", RuntimeStackSnapshotMode::Vector),
		("persistent-arena", RuntimeStackSnapshotMode::PersistentArena),
		("hash-consed-ids", RuntimeStackSnapshotMode::HashConsedIds),
	];
	for items in [128, 512, 1024] {
		let tokens = large_json_list(items);
		let terminal_tokens = tokens.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(terminal_tokens);
		for (name, mode) in root_modes {
			group.bench_function(format!("execute/elr-json-list-{items}-{name}"), |b| {
				b.iter(|| assert!(black_box(elr.recognizes_source_snapshot_mode(&mut source, mode))))
			});
		}
	}
	for length in [128, 512, 1024] {
		let tokens =
			right_recursive_chain(length).iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(tokens);
		for (name, mode) in root_modes {
			group.bench_function(format!("execute/elr-right-chain-{length}-{name}"), |b| {
				b.iter(|| {
					assert!(black_box(right_recursive.recognizes_source_snapshot_mode(&mut source, mode)))
				})
			});
		}
	}
	for length in [512, 1024] {
		let tokens = vec!["a"; length].iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(tokens);
		for (name, mode) in root_modes {
			group.bench_function(format!("execute/elr-regular-{length}-{name}"), |b| {
				b.iter(|| {
					assert!(black_box(regular_right_part.recognizes_source_snapshot_mode(&mut source, mode)))
				})
			});
		}
	}
	let recursive_tokens =
		RECURSIVE_INPUT.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
	let mut recursive_source = VecTokenSource::new(recursive_tokens);
	for (name, compiled) in [("interpreted", false), ("compiled", true)] {
		group.bench_function(format!("execute/elr-recursive-{name}"), |b| {
			b.iter(|| {
				recursive_source.reset();
				assert!(black_box(recursive.recognizes_source(&mut recursive_source, compiled)))
			})
		});
	}
	let expression_tokens =
		EXPRESSION_INPUT.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
	let mut expression_source = VecTokenSource::new(expression_tokens);
	for (name, compiled) in [("interpreted", false), ("compiled", true)] {
		group.bench_function(format!("execute/elr-expression-{name}"), |b| {
			b.iter(|| {
				expression_source.reset();
				black_box(expression.recognizes_source(&mut expression_source, compiled))
			})
		});
	}
	for &(workload, input) in RECURSIVE_WITNESSES {
		let tokens = input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(tokens);
		for (name, compiled) in [("interpreted", false), ("compiled", true)] {
			group.bench_function(format!("execute/elr-recursive-{workload}-{name}"), |b| {
				b.iter(|| {
					source.reset();
					black_box(recursive.recognizes_source(&mut source, compiled))
				})
			});
		}
	}
	// Both modes share one prebuilt Pilot; only compiled edge/flow lookup differs.
	for (workload, input) in
		[("small", JSON_INPUT), ("long", JSON_INPUT_LONG), ("nested", JSON_INPUT_NESTED)]
	{
		let tokens = input.iter().map(|token| TerminalSymbol::terminal(*token)).collect();
		let mut source = VecTokenSource::new(tokens);
		for (name, compiled) in [("interpreted", false), ("compiled", true)] {
			group.bench_function(format!("execute/elr-{workload}-{name}"), |b| {
				b.iter(|| {
					source.reset();
					assert!(black_box(elr.recognizes_source(&mut source, compiled)))
				})
			});
		}
		// This is canonical parser execution only; it does not run the compact relation.
		group.bench_function(format!("execute/direct-elr-canonical-reference-{workload}"), |b| {
			b.iter(|| assert!(black_box(elr.recognizes_canonical_reference(black_box(input)))))
		});
	}
	let libtest = ElrBenchmarkPlan::libtest();
	for (workload, input) in [
		("empty-harness", &["RUNNING", "RESULT"][..]),
		(
			"repeated-harness",
			&["RUNNING", "TEST_OK", "RESULT", "RUNNING", "TEST_IGNORED", "RESULT"][..],
		),
		(
			"failure-section",
			&["RUNNING", "TEST_FAILED", "FAILURES", "BLOCK", "FAILURES", "BODY", "RESULT"][..],
		),
	] {
		for (name, compiled) in [("interpreted", false), ("compiled", true)] {
			assert!(libtest.recognizes(input, compiled));
			let mut source =
				VecTokenSource::new(input.iter().map(|token| TerminalSymbol::terminal(*token)).collect());
			group.bench_function(format!("execute/elr-libtest-{workload}-{name}"), |b| {
				b.iter(|| black_box(libtest.recognizes_source(&mut source, compiled)))
			});
		}
	}
	group.finish();
	println!(
		"LR counts (states, action slots, populated actions, goto slots): {:?}",
		lr.artifact_counts()
	);
	println!("LR packed retained payload bytes: {}", lr.packed_bytes());
	println!("LR displaced retained payload bytes: {}", lr.displaced_bytes());
	println!("LR defaulted retained payload bytes: {}", lr.defaulted_bytes());
	println!(
		"ELR counts (canonical states, logical actions, transitions, flow edges, grammar nodes, compact states, split witnesses): {:?}",
		elr.artifact_counts()
	);
	println!(
		"Direct compact coarse counts (groups, initially merged states): {:?}",
		elr.compact_coarse_counts()
	);
	println!(
		"LR logical counts (canonical states, IELR groups, split witnesses): {:?}",
		lr.ielr_counts()
	);
	println!(
		"ELR compiled payload (action bytes, flow bytes, closure bytes, action slots): {:?}",
		elr.artifact_bytes()
	);
	println!("ELR full production artifact payload bytes: {}", elr.full_artifact_bytes());
	println!("ELR canonical grammar artifact bytes: {}", elr.canonical_grammar_bytes().len());
	println!("Parser-plan JSON artifact bytes: {}", parser_artifact.len());
	println!(
		"ELR target slots (compact; additive u32-slot estimate): {}, {}",
		elr.dispatch_target_slots(),
		elr.full_artifact_bytes() + elr.dispatch_target_slots() * 4
	);
	println!(
		"ELR candidate-flow payload (packed, dense-indexed): {:?}",
		elr.candidate_flow_layout_bytes()
	);
	profile_dense_lr("json-small", &dense_lr, JSON_INPUT);
	profile_dense_lr("json-long", &dense_lr, JSON_INPUT_LONG);
	profile_dense_lr("json-nested", &dense_lr, JSON_INPUT_NESTED);
	profile_dense_lr("json-list-512", &dense_lr, &large_list);
	for (workload, tokens) in [
		("json-small", JSON_INPUT),
		("json-long", JSON_INPUT_LONG),
		("json-nested", JSON_INPUT_NESTED),
		("json-list-512", &large_list),
	] {
		for (mode_name, mode) in root_modes {
			profile_snapshot_mode(&format!("{workload}-{mode_name}"), &elr, tokens, mode);
		}
	}
	profile_tokens("json-long-interpreted", &elr, JSON_INPUT_LONG, false);
	profile_tokens("json-long-compiled", &elr, JSON_INPUT_LONG, true);
	profile_tokens("json-list-512-interpreted", &elr, &large_list, false);
	profile_tokens("json-list-512-compiled", &elr, &large_list, true);
	let deep_tokens = deeply_nested_expression(128);
	profile_tokens("nested-expression-128-interpreted", &expression, &deep_tokens, false);
	profile_tokens("nested-expression-128-compiled", &expression, &deep_tokens, true);
	for items in [16, 32, 64, 128, 256, 512, 1024, 2048] {
		let tokens = large_json_list(items);
		profile_tokens(&format!("json-list-{items}-compiled"), &elr, &tokens, true);
	}
	for depth in [16, 32, 64, 128, 256, 512] {
		let tokens = deeply_nested_expression(depth);
		profile_tokens(&format!("nested-expression-{depth}-compiled"), &expression, &tokens, true);
	}
	for length in [16, 32, 64, 128, 256, 512, 1024] {
		let tokens = vec!["a"; length];
		profile_tokens(
			&format!("regular-right-part-{length}-compiled"),
			&regular_right_part,
			&tokens,
			true,
		);
		let tokens = right_recursive_chain(length);
		profile_tokens(
			&format!("right-recursive-unwind-{length}-compiled"),
			&right_recursive,
			&tokens,
			true,
		);
	}
	for (items, plan) in [(512, &elr)] {
		let tokens = large_json_list(items);
		for (name, mode) in root_modes {
			profile_snapshot_mode(&format!("json-list-{items}-{name}"), plan, &tokens, mode);
		}
	}
	let chain_tokens = right_recursive_chain(512);
	for (name, mode) in root_modes {
		profile_snapshot_mode(
			&format!("right-recursive-unwind-512-{name}"),
			&right_recursive,
			&chain_tokens,
			mode,
		);
	}
	let regular_tokens = vec!["a"; 1024];
	for (name, mode) in root_modes {
		profile_snapshot_mode(
			&format!("regular-right-part-1024-{name}"),
			&regular_right_part,
			&regular_tokens,
			mode,
		);
	}
	let repetition = vec!["a"; 128];
	profile_custom_persistent_arena("repetition-128", REGULAR_RIGHT_PART_GRAMMAR, &repetition);
	let mut recursive_128 = vec!["a"; 127];
	recursive_128.push("b");
	profile_custom_persistent_arena("right-recursion-128", RIGHT_RECURSIVE_GRAMMAR, &recursive_128);
	let nullable = r#"axiom Start

Start = "a"? "b"?
"#;
	profile_custom_persistent_arena("nullable-empty", nullable, &[]);
	profile_custom_persistent_arena("nullable-prefix", nullable, &["a"]);
	let mut reduction_chain = String::from("axiom R0\n\n");
	for rule in 0..8 {
		reduction_chain.push_str(&format!("R{rule} = R{}\n", rule + 1));
	}
	reduction_chain.push_str(
		r#"R8 = "a"
"#,
	);
	profile_custom_persistent_arena("reduction-chain-8", &reduction_chain, &["a"]);
	let terminals: Vec<String> = (0..128).map(|id| format!("T{id}")).collect();
	let mut wide = String::from("axiom Start\n\nStart = ");
	wide.push_str(
		&terminals.iter().map(|terminal| format!(r#""{terminal}""#)).collect::<Vec<_>>().join(" | "),
	);
	wide.push('\n');
	profile_custom_persistent_arena(
		"large-vocabulary-128",
		&wide,
		&[terminals.last().unwrap().as_str()],
	);
	println!("Recursive ELR counts: {:?}", recursive.artifact_counts());
	println!("Recursive ELR bytes: {:?}", recursive.artifact_bytes());
	println!(
		"Recursive ELR full production artifact payload bytes: {}",
		recursive.full_artifact_bytes()
	);
	print_profile("recursive-interpreted", recursive.profile_source(&mut recursive_source, false));
	print_profile("recursive-compiled", recursive.profile_source(&mut recursive_source, true));
	println!("Expression ELR counts: {:?}", expression.artifact_counts());
	print_profile("expression-interpreted", expression.profile_source(&mut expression_source, false));
	print_profile("expression-compiled", expression.profile_source(&mut expression_source, true));
}

criterion_group!(benches, parser_backend);
criterion_main!(benches);
