//! Paired benchmark for the retired product-BFS and the current shared-state
//! contextual validators.
//!
//! Both sides build the same [`ContextualScannerPlan`] through the same
//! recognizer compilation and context canonicalization; they differ only in the
//! validator that proves each context deterministic. The product reference is
//! feature-gated (`contextual-bench-reference`) and is a benchmark reference
//! only: the normal library build and every production contextual plan use the
//! shared traversal. The synthetic fixture gives each of 12 contexts a long
//! shared `a{1,48}` prefix, so the product traversal re-explores that prefix per
//! logical state/context pair while the shared traversal visits each physical
//! DFA state once.
//!
//! This is a synthetic plan-build comparison, not a general speedup claim and
//! not a DFA-scanning result.

use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::{Criterion, criterion_group, criterion_main};
use pyglot::lexer::contextual_bench_reference::build_product_reference;
use pyglot::lexer::{
	ContextualPlanLimits, ContextualScannerPlan, LexicalRuleId, LexicalSpec, Limits,
};

/// Twelve contexts that share a long `a{1,48}` prefix and diverge only in their
/// final byte, so validation work is dominated by the repeated prefix.
fn long_shared_prefix_workload() -> (LexicalSpec, Vec<Vec<LexicalRuleId>>) {
	let suffixes = ["x", "y", "z", "u", "v", "w", "p", "q", "r", "s", "t", "m"];
	let mut builder = LexicalSpec::builder();
	let contexts = suffixes
		.iter()
		.map(|suffix| {
			let rule = builder.emit_regex(format!("a{{1,48}}{suffix}"), format!("R_{suffix}"));
			vec![rule]
		})
		.collect();
	(builder.build(), contexts)
}

#[derive(Clone, Copy)]
enum Validator {
	ProductReference,
	Shared,
}

fn build(
	validator: Validator,
	spec: &LexicalSpec,
	contexts: &[Vec<LexicalRuleId>],
	limits: &ContextualPlanLimits,
) {
	match validator {
		Validator::ProductReference => {
			black_box(build_product_reference(spec, contexts, &Limits::default(), limits).unwrap());
		}
		Validator::Shared => {
			black_box(
				ContextualScannerPlan::build_with_limits(spec, contexts, &Limits::default(), limits)
					.unwrap(),
			);
		}
	}
}

/// Time both variants in alternating order and return only the selected variant's
/// accumulated construction time. This retains Criterion's per-operation estimate
/// while reducing sensitivity to sequential host-load drift.
fn paired_build_time(
	iterations: u64,
	selected: Validator,
	spec: &LexicalSpec,
	contexts: &[Vec<LexicalRuleId>],
	limits: &ContextualPlanLimits,
) -> Duration {
	let mut product_time = Duration::ZERO;
	let mut shared_time = Duration::ZERO;
	for iteration in 0..iterations {
		let first = if iteration % 2 == 0 { Validator::ProductReference } else { Validator::Shared };
		for validator in [
			first,
			if matches!(first, Validator::Shared) {
				Validator::ProductReference
			} else {
				Validator::Shared
			},
		] {
			let start = Instant::now();
			build(validator, spec, contexts, limits);
			match validator {
				Validator::ProductReference => product_time += start.elapsed(),
				Validator::Shared => shared_time += start.elapsed(),
			}
		}
	}
	match selected {
		Validator::ProductReference => product_time,
		Validator::Shared => shared_time,
	}
}

fn bench_contextual_validation(c: &mut Criterion) {
	let (spec, contexts) = long_shared_prefix_workload();
	let limits = ContextualPlanLimits::default();
	let product = build_product_reference(&spec, &contexts, &Limits::default(), &limits).unwrap();
	let shared =
		ContextualScannerPlan::build_with_limits(&spec, &contexts, &Limits::default(), &limits)
			.unwrap();
	// The two validators must agree on the validation report; the benchmark only
	// measures their cost, and agreement is pinned by the lib differential test.
	assert_eq!(format!("{:?}", product.validation()), format!("{:?}", shared.validation()));
	assert_eq!(shared.validation().aggregate.context_count, 12);
	assert_eq!(shared.validation().contexts[0].reachable_dfa_states, 73);
	assert!(shared.validation().contexts.iter().all(|report| report.reachable_dfa_states == 73));
	assert_eq!(shared.validation().aggregate.reachable_state_context_pairs, 876);

	let mut group = c.benchmark_group("contextual-validation/long-shared-prefix");
	group.bench_function("product-reference-plan-build", |bencher| {
		bencher.iter_custom(|iterations| {
			paired_build_time(iterations, Validator::ProductReference, &spec, &contexts, &limits)
		});
	});
	group.bench_function("shared-plan-build", |bencher| {
		bencher.iter_custom(|iterations| {
			paired_build_time(iterations, Validator::Shared, &spec, &contexts, &limits)
		});
	});
	group.finish();
}

fn config() -> Criterion {
	Criterion::default()
		.sample_size(10)
		.warm_up_time(Duration::from_millis(200))
		.measurement_time(Duration::from_secs(1))
}

criterion_group! { name = contextual_validation; config = config(); targets = bench_contextual_validation }
criterion_main!(contextual_validation);
