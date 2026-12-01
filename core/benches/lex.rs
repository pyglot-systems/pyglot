//! Criterion measurements for the generated lexical subsystem.
//!
//! These measure plan construction time and steady-state scanning throughput
//! across representative lexical grammars (many keywords/operators,
//! Unicode-heavy identifiers, overlap-heavy rules, and the real JSON language).
//! Timings from this harness are local-run evidence, not canonical Pyglot
//! performance numbers.

use std::time::Duration;

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use pyglot::lex::GlobalScanner;
use pyglot::lex::plan::GlobalScannerPlan;
use pyglot::lex::spec::LexicalSpec;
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

criterion_group!(name = lex; config = crate::config(); targets = bench);
criterion_main!(lex);
