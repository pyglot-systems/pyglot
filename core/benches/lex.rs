//! Criterion measurements for the generated lexical subsystem (`LEX-1`).
//!
//! These measure the falsifiable dense-DFA backend hypothesis: plan
//! construction time, NFA/DFA memory, and steady-state scanning throughput
//! across representative lexical grammars (many keywords/operators,
//! Unicode-heavy identifiers, and overlap-heavy rules).

use std::time::Duration;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use pyglot::lex::GlobalScanner;
use pyglot::lex::plan::GlobalScannerPlan;
use pyglot::lex::spec::LexicalSpec;
use pyglot::pilot::types::TokenSource;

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

fn scan_all(plan: &GlobalScannerPlan, source: &str) -> usize {
	let mut scanner = GlobalScanner::new(source, plan);
	let mut count = 0usize;
	while scanner.peek().is_some() {
		count += scanner.token_span().unwrap().end - scanner.token_span().unwrap().start;
		scanner.bump();
	}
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

fn bench(c: &mut Criterion) {
	let language = language_spec();
	let unicode = unicode_spec();
	let overlap = overlap_spec();
	let source = representative_source();
	let unicode_source = "héllo wörld café naïve résumé déjà vu 日本語 中文 한국어".repeat(5000);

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

	c.bench_function("scan/language-representative-text", |bencher| {
		bencher.iter(|| scan_all(&language_plan, &source));
	});
	c.bench_function("scan/unicode-heavy-text", |bencher| {
		bencher.iter(|| scan_all(&unicode_plan, &unicode_source));
	});
	c.bench_function("scan/overlap-heavy-text", |bencher| {
		bencher.iter(|| scan_all(&overlap_plan, &source));
	});

	// Report derived-artifact memory (evidence, not normalized).
	let lang_dfa = language_plan.recognizer().dfa_memory_usage();
	let uni_dfa = unicode_plan.recognizer().dfa_memory_usage();
	let ovl_dfa = overlap_plan.recognizer().dfa_memory_usage();
	c.bench_function("memory/dfa-language-plan", |bencher| bencher.iter(|| lang_dfa));
	c.bench_function("memory/dfa-unicode-plan", |bencher| bencher.iter(|| uni_dfa));
	c.bench_function("memory/dfa-overlap-plan", |bencher| bencher.iter(|| ovl_dfa));
}

criterion_group!(name = lex; config = crate::config(); targets = bench);
criterion_main!(lex);
