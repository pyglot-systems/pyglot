//! Criterion measurements for the generated lexical subsystem.
//!
//! These measure plan construction time and steady-state scanning throughput
//! across representative lexical grammars (many keywords/operators,
//! Unicode-heavy identifiers, overlap-heavy rules, and the real JSON language).
//! Timings from this harness are local-run evidence, not canonical Pyglot
//! performance numbers.
//!
//! The contextual inactive-prefix workload pairs the global fast path and the
//! explicit-context request/commit path on the same input in alternating order
//! within each Criterion sample, and adds a memoized request-path variant that
//! reuses negative suffix facts across restarts. The memo's public diagnostic
//! counters are asserted after each timed unit, never inside the timed region.
//! Separate cases isolate plan build, public context-handle lookup, and
//! one-token request/commit cost. A unit-test-only recognizer seam reports
//! transition bytes and restart counts; those counters are diagnostic evidence,
//! not part of timed release builds.

use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use pyglot::lexer::plan::GlobalScannerPlan;
use pyglot::lexer::spec::LexicalSpec;
use pyglot::lexer::{
	ContextHandle, ContextualRequest, ContextualScanner, ContextualScannerPlan, GlobalScanner,
	LexicalRuleId,
};
use pyglot::pilot::types::{NoTokenCause, TokenSource};

/// A short, CI-friendly Criterion configuration.
fn config() -> Criterion {
	Criterion::default()
		.sample_size(10)
		.warm_up_time(Duration::from_millis(200))
		.measurement_time(Duration::from_secs(1))
}

/// A small programming-language-like scanner: keywords, identifiers, numbers,
/// operators, whitespace and comments.
fn language_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	b.skip_regex(r"[ \t\r\n]+");
	b.skip_regex(r"//[^\n]*");
	b.skip_regex(r"/\*[^*]*\*+(?:[^*/][^*]*\*+)*/");
	let mut kw_ids = Vec::new();
	for kw in [
		"if", "else", "while", "for", "return", "fn", "let", "mut", "struct", "enum", "impl", "match",
		"trait", "use", "mod", "pub", "type", "const",
	] {
		kw_ids.push(b.emit_literal(kw, "KW"));
	}
	let ident_id = b.emit_regex(r"[a-zA-Z_][a-zA-Z0-9_]*", "IDENT");
	// Keywords share equal endpoints with IDENT; explicit dominance resolves it.
	for kw in kw_ids {
		b.dominates(kw, ident_id);
	}
	b.emit_regex(r"0[xX][0-9a-fA-F]+|0[bB][01]+|[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?", "NUMBER");
	for op in [
		"+", "-", "*", "/", "%", "=", "==", "!=", "<", "<=", ">", ">=", "&&", "||", "!", "&", "|", "^",
		"~", "<<", ">>", "(", ")", "{", "}", "[", "]", ";", ",", ".", "->", "=>", "::", ":",
	] {
		b.emit_literal(op, "OP");
	}
	b.build()
}

/// A Unicode-heavy identifier grammar.
fn unicode_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	b.skip_regex(r"\s+");
	b.emit_regex(r"\p{L}[\p{L}\p{N}_]*", "WORD");
	b.emit_regex(r"[0-9]+", "NUMBER");
	b.emit_literal("+", "+");
	b.build()
}

/// An overlap-heavy grammar (keywords vs identifiers with equal-endpoint ties
/// resolved by dominance).
fn overlap_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	b.skip_regex(r"\s+");
	let mut ids = Vec::new();
	for kw in ["if", "in", "is", "it", "on", "of", "or", "as", "at", "to"] {
		let id = b.emit_literal(kw, "KW");
		ids.push(id);
	}
	let ident = b.emit_regex(r"[a-z]+", "IDENT");
	for id in ids {
		b.dominates(id, ident);
	}
	b.build()
}

/// A grammar shaped to exercise the maximal-munch **backing-up** path: a longer
/// candidate (`a+!`) remains live across each `a` (never hitting a dead state)
/// but fails only at EOF, so every token falls back to the short `a` and the
/// next token re-walks the remaining suffix.
///
/// The asymptotic (quadratic-worst-case) behavior of this corpus is an
/// *algorithmic argument*, not a conclusion from any single measurement:
/// dead-state early exit does not help here because the longer candidate keeps
/// the DFA state alive. This corpus keeps that pathological shape observable
/// and guarded against accidental regression. Timings from this harness are
/// local evidence only and are not canonical Pyglot performance numbers.
fn backing_up_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	b.emit_regex("a", "A");
	b.emit_regex("a+!", "B");
	b.build()
}

fn backing_up_source() -> String { "a".repeat(2000) }

/// Benchmark-local JSON lexical workload.
///
/// Correctness and differential JSON evidence are owned by `src/lex/json.rs`.
/// This copy stays local so a Criterion bench, which is a separate crate, does
/// not force a workload/test helper into Pyglot's public API.
fn json_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	for punct in ["{", "}", "[", "]", ",", ":"] {
		b.emit_literal(punct, punct);
	}
	for literal in ["true", "false", "null"] {
		b.emit_literal(literal, literal);
	}
	b.emit_regex(r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?", "NUMBER");
	b.emit_regex(r#""(?:[^"\\\x00-\x1F]|\\["\\/bfnrt]|\\u[0-9A-Fa-f]{4})*""#, "STRING");
	b.skip_regex(r"[ \t\n\r]+");
	b.build()
}

/// A large, valid JSON array of representative objects exercising strings,
/// numbers (with fraction/exponent), arrays, objects, and literals.
fn json_source() -> String {
	let element =
		r#"{"name":"alpha","value":1234.5,"ok":true,"tags":["a","b",null],"nested":{"x":1e-3}}"#;
	let n = 5000;
	let mut s = String::with_capacity(n * element.len() + 2);
	s.push('[');
	for i in 0..n {
		if i > 0 {
			s.push(',');
		}
		s.push_str(element);
	}
	s.push(']');
	s
}

fn scan_all(plan: &GlobalScannerPlan, source: &str) -> usize {
	let mut scanner = GlobalScanner::new(source, plan);
	let mut count = 0usize;
	while scanner.peek().is_some() {
		let span = scanner.token_span().expect("peek returned a token");
		count += span.end - span.start;
		scanner.bump();
	}
	assert!(
		matches!(scanner.no_token_cause(), NoTokenCause::EndOfInput),
		"benchmark corpus must scan to physical EOF, not lexical failure"
	);
	count
}

/// A short global winner can be delayed by an inactive longer prefix in the
/// contextual policy: the DFA stays live for `a+b` through an all-`a` tail. On
/// this workload, context filters candidates, but the plain request path still
/// rescans the tail at every restart. The memoized variant reuses negative
/// suffix facts across restarts: once the tail converges onto its fixed-point
/// DFA state, each restart stops at the first sound certificate instead of
/// walking the remaining tail.
fn inactive_prefix_spec() -> (LexicalSpec, LexicalRuleId) {
	let mut builder = LexicalSpec::builder();
	let active = builder.emit_regex("a", "A");
	builder.emit_regex("a+b", "LONG");
	(builder.build(), active)
}

/// A spec that exceeds the fixed-width participation mask: one rule more than
/// the recognizer's `RULE_MASK_BITS` (128), i.e. 129 literal rules `k0..=k128`.
/// Its contextual suffix memo is unsupported, so the memoized request path
/// delegates directly to ordinary recognition. Used to pin the unsupported-mask
/// fallback's cost at exactly plain-recognition cost. The mask width is
/// `pub(crate)` in the recognizer and not visible from this benchmark crate, so
/// the boundary is spelled out here and kept in sync with `suffix_memo.rs`.
fn unsupported_mask_spec() -> (LexicalSpec, Vec<LexicalRuleId>) {
	let mut builder = LexicalSpec::builder();
	let rules = (0..=128).map(|i| builder.emit_literal(&format!("k{i}"), &format!("K{i}"))).collect();
	(builder.build(), rules)
}

fn timed_global_full_scan(plan: &GlobalScannerPlan, source: &str) -> (Duration, usize) {
	let mut scanner = GlobalScanner::new(source, plan);
	let started = Instant::now();
	let mut tokens = 0;
	while let Some(token) = scanner.peek() {
		black_box(token);
		scanner.bump();
		tokens += 1;
	}
	let elapsed = started.elapsed();
	assert!(matches!(scanner.no_token_cause(), NoTokenCause::EndOfInput));
	black_box(tokens);
	(elapsed, tokens)
}

fn timed_contextual_full_scan(
	plan: &ContextualScannerPlan,
	context: &ContextHandle,
	source: &str,
) -> (Duration, usize) {
	let mut scanner = ContextualScanner::new(source, plan);
	let started = Instant::now();
	let mut tokens = 0;
	loop {
		match scanner.peek(context).expect("benchmark context is validated") {
			ContextualRequest::Token(proposal) => {
				black_box((proposal.rule(), proposal.terminal(), proposal.span()));
				scanner.commit(proposal).expect("fresh proposal commits");
				tokens += 1;
			}
			ContextualRequest::Eof => break,
			ContextualRequest::Failure(failure) => {
				panic!("benchmark input failed at {:?}", failure.span);
			}
		}
	}
	let elapsed = started.elapsed();
	assert_eq!(scanner.offset(), source.len());
	black_box(tokens);
	(elapsed, tokens)
}

/// The memoized counterpart of [`timed_contextual_full_scan`]. A fresh memo
/// per timed unit mirrors the fresh scanner: both policies pay for their own
/// per-scan state, and the memo may only earn back work within this scan's
/// restarts — facts never survive into the next timed unit. The memo's public
/// diagnostic counters are asserted after the timed region, never inside it.
fn timed_contextual_full_scan_memoized(
	plan: &ContextualScannerPlan,
	context: &ContextHandle,
	source: &str,
) -> (Duration, usize) {
	let mut scanner = ContextualScanner::new(source, plan);
	let mut memo = scanner.suffix_memo();
	let started = Instant::now();
	let mut tokens = 0;
	loop {
		match scanner.peek_with(context, &mut memo).expect("benchmark context is validated") {
			ContextualRequest::Token(proposal) => {
				black_box((proposal.rule(), proposal.terminal(), proposal.span()));
				scanner.commit(proposal).expect("fresh proposal commits");
				tokens += 1;
			}
			ContextualRequest::Eof => break,
			ContextualRequest::Failure(failure) => {
				panic!("benchmark input failed at {:?}", failure.span);
			}
		}
	}
	let elapsed = started.elapsed();
	assert_eq!(scanner.offset(), source.len());
	assert!(memo.memo_hits() > 0, "the memoized scan must engage its fact store");
	black_box((tokens, memo.endpoints_inspected(), memo.fact_entries()));
	(elapsed, tokens)
}

/// The memoized counterpart for an **unsupported-mask** plan. The fallback
/// delegates directly to ordinary recognition, so after the timed region the
/// memo must have performed no work at all: no checks, no hits, no stored
/// facts. This is the cost-side companion to the observational-identity
/// differential test; any nonzero counter here would mean the fallback still
/// runs memo bookkeeping instead of plain recognition.
fn timed_contextual_full_scan_memoized_unsupported(
	plan: &ContextualScannerPlan,
	context: &ContextHandle,
	source: &str,
) -> (Duration, usize) {
	let mut scanner = ContextualScanner::new(source, plan);
	let mut memo = scanner.suffix_memo();
	assert!(
		!memo.memoization_supported(),
		"the fallback benchmark must use an unsupported-mask plan"
	);
	let started = Instant::now();
	let mut tokens = 0;
	loop {
		match scanner.peek_with(context, &mut memo).expect("benchmark context is validated") {
			ContextualRequest::Token(proposal) => {
				black_box((proposal.rule(), proposal.terminal(), proposal.span()));
				scanner.commit(proposal).expect("fresh proposal commits");
				tokens += 1;
			}
			ContextualRequest::Eof => break,
			ContextualRequest::Failure(failure) => {
				panic!("benchmark input failed at {:?}", failure.span);
			}
		}
	}
	let elapsed = started.elapsed();
	assert_eq!(scanner.offset(), source.len());
	assert_eq!(memo.memo_checks(), 0, "the unsupported fallback must not consult the memo");
	assert_eq!(memo.memo_hits(), 0, "the unsupported fallback must never hit");
	assert_eq!(memo.fact_entries(), 0, "the unsupported fallback must store no facts");
	black_box(tokens);
	(elapsed, tokens)
}

#[derive(Clone, Copy, PartialEq)]
enum FallbackSide {
	Plain,
	MemoizedUnsupported,
}

/// Plain and unsupported-mask-memoized scans measured together on the shared
/// fallback workload, in alternating order within each sample (the paired-order
/// rule from `BENCHMARKS.md`). Only the selected side's elapsed time
/// accumulates.
const FALLBACK_SIDES: [FallbackSide; 2] = [FallbackSide::Plain, FallbackSide::MemoizedUnsupported];

fn paired_fallback_scan_time(
	iterations: u64,
	side: FallbackSide,
	plan: &ContextualScannerPlan,
	context: &ContextHandle,
	source: &str,
) -> Duration {
	let mut total = Duration::ZERO;
	for round in 0..iterations {
		let start = (round as usize) % FALLBACK_SIDES.len();
		for offset in 0..FALLBACK_SIDES.len() {
			let current = FALLBACK_SIDES[(start + offset) % FALLBACK_SIDES.len()];
			let (elapsed, tokens) = match current {
				FallbackSide::Plain => timed_contextual_full_scan(plan, context, source),
				FallbackSide::MemoizedUnsupported => {
					timed_contextual_full_scan_memoized_unsupported(plan, context, source)
				}
			};
			black_box(tokens);
			if current == side {
				total += elapsed;
			}
		}
	}
	total
}

#[derive(Clone, Copy, PartialEq)]
enum ScanSide {
	Global,
	Contextual,
	ContextualMemoized,
}

/// All scan sides measured together on the shared inactive-prefix workload.
/// Every iteration runs each side once in a rotating order, so drift-sensitive
/// cache and frequency conditions affect all sides equally and any A/B claim
/// comes from samples that contain both variants (per the paired-order rule in
/// `BENCHMARKS.md`). Only the selected side's elapsed time accumulates.
const SCAN_SIDES: [ScanSide; 3] =
	[ScanSide::Global, ScanSide::Contextual, ScanSide::ContextualMemoized];

fn paired_full_scan_time(
	iterations: u64,
	side: ScanSide,
	global: &GlobalScannerPlan,
	contextual: &ContextualScannerPlan,
	context: &ContextHandle,
	source: &str,
) -> Duration {
	let mut total = Duration::ZERO;
	for round in 0..iterations {
		let start = (round as usize) % SCAN_SIDES.len();
		for offset in 0..SCAN_SIDES.len() {
			let current = SCAN_SIDES[(start + offset) % SCAN_SIDES.len()];
			let (elapsed, tokens) = match current {
				ScanSide::Global => timed_global_full_scan(global, source),
				ScanSide::Contextual => timed_contextual_full_scan(contextual, context, source),
				ScanSide::ContextualMemoized => {
					timed_contextual_full_scan_memoized(contextual, context, source)
				}
			};
			assert_eq!(tokens, source.len());
			if current == side {
				total += elapsed;
			}
		}
	}
	total
}

/// A representative source text mixing keywords, identifiers, numbers,
/// operators, whitespace and comments.
fn representative_source() -> String {
	let ident = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi";
	let mut s = String::new();
	for i in 0..2000 {
		s.push_str("fn ");
		s.push_str(&format!("compute_{}", i));
		s.push_str("(x: i32) -> i32 {\n    // a comment\n    let y = x + ");
		s.push_str(&format!("{}", i * 7));
		s.push_str(";\n    if (y > 100) { return y * 2; } else { return y - 1; }\n}\n\n");
		s.push_str(ident);
		s.push('\n');
	}
	s
}

/// Source accepted completely by `overlap_spec`, with both keyword/identifier
/// equal-endpoint competition and ordinary identifiers.
fn overlap_source() -> String {
	"if in is it on of or as at to alpha beta gamma delta epsilon zeta ".repeat(10_000)
}

fn bench(c: &mut Criterion) {
	let language = language_spec();
	let unicode = unicode_spec();
	let overlap = overlap_spec();
	let source = representative_source();
	let unicode_source = "héllo wörld café naïve résumé déjà vu 日本語 中文 한국어".repeat(5000);
	let overlap_source = overlap_source();

	c.bench_function("build/many-keyword-operator-plan", |bencher| {
		bencher.iter_batched(
			|| language.clone(),
			|spec| GlobalScannerPlan::build_default(&spec).unwrap(),
			BatchSize::SmallInput,
		);
	});
	c.bench_function("build/unicode-heavy-plan", |bencher| {
		bencher.iter_batched(
			|| unicode.clone(),
			|spec| GlobalScannerPlan::build_default(&spec).unwrap(),
			BatchSize::SmallInput,
		);
	});
	c.bench_function("build/overlap-heavy-plan", |bencher| {
		bencher.iter_batched(
			|| overlap.clone(),
			|spec| GlobalScannerPlan::build_default(&spec).unwrap(),
			BatchSize::SmallInput,
		);
	});

	let language_plan = GlobalScannerPlan::build_default(&language).unwrap();
	let unicode_plan = GlobalScannerPlan::build_default(&unicode).unwrap();
	let overlap_plan = GlobalScannerPlan::build_default(&overlap).unwrap();
	let backing_up_plan = GlobalScannerPlan::build_default(&backing_up_spec()).unwrap();
	let json_plan = GlobalScannerPlan::build_default(&json_spec()).unwrap();
	// Source allocation is kept outside the measured closures below.
	let backing_up_source = backing_up_source();
	let json_source = json_source();

	let mut scan = c.benchmark_group("scan");
	scan.throughput(Throughput::Bytes(source.len() as u64));
	scan.bench_function("language-representative-text", |bencher| {
		bencher.iter(|| scan_all(&language_plan, &source));
	});
	scan.throughput(Throughput::Bytes(unicode_source.len() as u64));
	scan.bench_function("unicode-heavy-text", |bencher| {
		bencher.iter(|| scan_all(&unicode_plan, &unicode_source));
	});
	scan.throughput(Throughput::Bytes(overlap_source.len() as u64));
	scan.bench_function("overlap-heavy-text", |bencher| {
		bencher.iter(|| scan_all(&overlap_plan, &overlap_source));
	});
	// Backing-up worst case. Kept short: this corpus is quadratic-shaped (an
	// algorithmic property), and the harness should stay CI-friendly rather than
	// rest its claim on a single-size wall-clock number.
	scan.throughput(Throughput::Bytes(backing_up_source.len() as u64));
	scan.bench_function("backing-up-worst-case", |bencher| {
		bencher.iter(|| scan_all(&backing_up_plan, &backing_up_source));
	});
	scan.throughput(Throughput::Bytes(json_source.len() as u64));
	scan.bench_function("json-representative-text", |bencher| {
		bencher.iter(|| scan_all(&json_plan, &json_source));
	});
	scan.finish();

	// Real JSON workload: the programmatic JSON LexicalSpec and representative
	// JSON text provide conventional dispersed-token evidence for the dense DFA.
	c.bench_function("build/json-spec", |bencher| {
		bencher.iter_batched(
			json_spec,
			|spec| GlobalScannerPlan::build_default(&spec).unwrap(),
			BatchSize::SmallInput,
		);
	});
}

fn bench_contextual(c: &mut Criterion) {
	let (spec, active_rule) = inactive_prefix_spec();
	let contexts = [vec![active_rule]];
	let global_plan = GlobalScannerPlan::build_default(&spec).unwrap();
	let contextual_plan = ContextualScannerPlan::build_default(&spec, &contexts).unwrap();
	let context = contextual_plan.context(&[active_rule]).unwrap();
	let source = "a".repeat(1024);
	let token_count = source.len();

	// Both policies emit one A token per byte on this tail. The contextual path
	// excludes LONG from participation; global scanning must still disprove it.
	let (global_elapsed, global_tokens) = timed_global_full_scan(&global_plan, &source);
	let (contextual_elapsed, contextual_tokens) =
		timed_contextual_full_scan(&contextual_plan, &context, &source);
	assert_eq!(global_tokens, token_count);
	assert_eq!(contextual_tokens, token_count);
	assert!(global_elapsed > Duration::ZERO);
	assert!(contextual_elapsed > Duration::ZERO);
	let global_first = GlobalScanner::new(&source, &global_plan);
	assert_eq!(global_first.current_rule(), Some(active_rule));
	assert_eq!(global_first.current_lexeme(), Some("a"));
	let contextual_first = ContextualScanner::new(&source, &contextual_plan);
	let ContextualRequest::Token(proposal) = contextual_first.peek(&context).unwrap() else {
		panic!("the active A rule must produce the first contextual token");
	};
	assert_eq!(proposal.rule(), active_rule);
	assert_eq!(proposal.span().end, 1);

	let mut setup = c.benchmark_group("contextual/setup");
	setup.bench_function("plan-build/global", |bencher| {
		bencher.iter_batched(
			|| spec.clone(),
			|spec| black_box(GlobalScannerPlan::build_default(&spec).unwrap()),
			BatchSize::SmallInput,
		);
	});
	setup.bench_function("plan-build/contextual", |bencher| {
		bencher.iter_batched(
			|| spec.clone(),
			|spec| black_box(ContextualScannerPlan::build_default(&spec, &contexts).unwrap()),
			BatchSize::SmallInput,
		);
	});
	setup.bench_function("context-handle-lookup/prebuilt-plan", |bencher| {
		bencher.iter(|| {
			black_box(contextual_plan.context(black_box(&[active_rule])).unwrap());
		});
	});
	setup.finish();

	let mut scan = c.benchmark_group("contextual/full-scan-inactive-long-prefix");
	scan.throughput(Throughput::Elements(token_count as u64));
	scan.bench_function("global-fast-path", |bencher| {
		bencher.iter_custom(|iterations| {
			paired_full_scan_time(
				iterations,
				ScanSide::Global,
				&global_plan,
				&contextual_plan,
				&context,
				&source,
			)
		});
	});
	scan.bench_function("contextual-prebound", |bencher| {
		bencher.iter_custom(|iterations| {
			paired_full_scan_time(
				iterations,
				ScanSide::Contextual,
				&global_plan,
				&contextual_plan,
				&context,
				&source,
			)
		});
	});
	scan.bench_function("contextual-prebound-memoized", |bencher| {
		bencher.iter_custom(|iterations| {
			paired_full_scan_time(
				iterations,
				ScanSide::ContextualMemoized,
				&global_plan,
				&contextual_plan,
				&context,
				&source,
			)
		});
	});
	scan.finish();

	// Unsupported-mask fallback cost. A 129-rule plan (one past the fixed
	// 128-bit participation mask) cannot memoize, so memoized requests delegate
	// directly to ordinary recognition. The paired sides must measure
	// identically: a visible gap would mean the fallback path still carries memo
	// bookkeeping (trail building, counter updates, covers checks) that the
	// direct-delegation fix removed. The plan build is outside the timed region;
	// the source tokenizes cleanly into 2-byte tokens under the small context.
	let (fallback_spec, fallback_rules) = unsupported_mask_spec();
	let fallback_context_rules = fallback_rules[..4].to_vec();
	let fallback_plan =
		ContextualScannerPlan::build_default(&fallback_spec, &[fallback_context_rules.clone()])
			.unwrap();
	let fallback_context = fallback_plan.context(&fallback_context_rules).unwrap();
	let fallback_source = "k0k1k2k3".repeat(64);
	let fallback_token_count = fallback_source.len() / 2;
	// Confirm the workload is well-formed before timing it.
	let (fallback_warmup_elapsed, fallback_warmup_tokens) =
		timed_contextual_full_scan(&fallback_plan, &fallback_context, &fallback_source);
	assert_eq!(fallback_warmup_tokens, fallback_token_count);
	assert!(fallback_warmup_elapsed > Duration::ZERO);

	let mut fallback = c.benchmark_group("contextual/unsupported-mask-fallback");
	fallback.throughput(Throughput::Elements(fallback_token_count as u64));
	fallback.bench_function("plain-scan", |bencher| {
		bencher.iter_custom(|iterations| {
			paired_fallback_scan_time(
				iterations,
				FallbackSide::Plain,
				&fallback_plan,
				&fallback_context,
				&fallback_source,
			)
		});
	});
	fallback.bench_function("memoized-scan-delegates-to-plain", |bencher| {
		bencher.iter_custom(|iterations| {
			paired_fallback_scan_time(
				iterations,
				FallbackSide::MemoizedUnsupported,
				&fallback_plan,
				&fallback_context,
				&fallback_source,
			)
		});
	});
	fallback.finish();

	let mut transaction = c.benchmark_group("contextual/one-token-costs");
	transaction.throughput(Throughput::Elements(1));
	transaction.bench_function("global-peek+bump", |bencher| {
		bencher.iter_batched(
			|| GlobalScanner::new("a", &global_plan),
			|mut scanner| {
				let token = scanner.peek();
				scanner.bump();
				black_box((token, scanner.offset()))
			},
			BatchSize::SmallInput,
		);
	});
	transaction.bench_function("contextual-request-only", |bencher| {
		bencher.iter_batched(
			|| ContextualScanner::new("a", &contextual_plan),
			|scanner| black_box(scanner.request(&context, 0).unwrap()),
			BatchSize::SmallInput,
		);
	});
	transaction.bench_function("contextual-request+commit", |bencher| {
		bencher.iter_batched(
			|| ContextualScanner::new("a", &contextual_plan),
			|mut scanner| {
				match scanner.peek(&context).unwrap() {
					ContextualRequest::Token(proposal) => {
						black_box((proposal.rule(), proposal.terminal(), proposal.span()));
						scanner.commit(proposal).unwrap();
					}
					other => panic!("expected one token, got {other:?}"),
				}
				black_box(scanner.offset())
			},
			BatchSize::SmallInput,
		);
	});
	transaction.finish();
}

criterion_group!(name = lex; config = crate::config(); targets = bench, bench_contextual);
criterion_main!(lex);
