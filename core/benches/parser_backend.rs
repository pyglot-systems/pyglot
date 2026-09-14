use criterion::{Criterion, black_box, criterion_group, criterion_main};
use pyglot::backend_bench::{
	ElrBenchmarkPlan, LrBenchmarkPlan, build_elr_artifact_json, build_elr_canonical_json,
	build_elr_compact_json, build_lr_canonical_json, build_lr_derived_json,
};
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::TerminalSymbol;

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
	let lr = LrBenchmarkPlan::json();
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
		// This is deliberately named reference: the compact relation currently
		// supplies logical evidence while physical rho/origin/restoration still
		// execute through the canonical direct runtime.
		group.bench_function(format!("execute/direct-compact-reference-{workload}"), |b| {
			b.iter(|| assert!(black_box(elr.recognizes_compact_reference(black_box(input)))))
		});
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
	let mut profile_source = VecTokenSource::new(
		JSON_INPUT_LONG.iter().map(|token| TerminalSymbol::terminal(*token)).collect(),
	);
	println!(
		"ELR profile long (interpreted, compiled): {:?}, {:?}",
		elr.profile_source(&mut profile_source, false),
		elr.profile_source(&mut profile_source, true)
	);
	println!("Recursive ELR counts: {:?}", recursive.artifact_counts());
	println!("Recursive ELR bytes: {:?}", recursive.artifact_bytes());
	println!(
		"Recursive ELR full production artifact payload bytes: {}",
		recursive.full_artifact_bytes()
	);
	println!(
		"Recursive ELR profile (interpreted, compiled): {:?}, {:?}",
		recursive.profile_source(&mut recursive_source, false),
		recursive.profile_source(&mut recursive_source, true)
	);
	println!("Expression ELR counts: {:?}", expression.artifact_counts());
	println!(
		"Expression ELR profile (interpreted, compiled): {:?}, {:?}",
		expression.profile_source(&mut expression_source, false),
		expression.profile_source(&mut expression_source, true)
	);
}

criterion_group!(benches, parser_backend);
criterion_main!(benches);
