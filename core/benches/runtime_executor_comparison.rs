use criterion::{Criterion, black_box, criterion_group, criterion_main};
use pyglot::lexer::vec_token_source::VecTokenSource;
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::TerminalSymbol;

const GRAMMAR: &str = "axiom Run\nterminal A\nRun = A*\n";
const TOKEN_COUNT: usize = 128;

struct RuntimeTokens(Vec<pyglot::runtime::Terminal>, usize);
impl pyglot::runtime::RuntimeTokenSource for RuntimeTokens {
	fn peek(&mut self) -> Option<&str> { self.0.get(self.1).map(pyglot::runtime::Terminal::name) }
	fn bump(&mut self) { self.1 += 1; }
}

fn tokens() -> VecTokenSource {
	VecTokenSource::new((0..TOKEN_COUNT).map(|_| TerminalSymbol::terminal("A")).collect())
}

fn runtime_executor_comparison(c: &mut Criterion) {
	let parser = ParserPlan::build(GRAMMAR).expect("benchmark grammar must build");
	let bytes = parser.runtime_artifact_bytes().expect("runtime artifact must encode");
	let decoded =
		pyglot::runtime::RuntimePlan::from_bytes(&bytes).expect("runtime artifact must load");
	let mut source = tokens();
	let mut baseline = tokens();
	let mut decoded_source =
		RuntimeTokens((0..TOKEN_COUNT).map(|_| pyglot::runtime::Terminal::new("A")).collect(), 0);
	let mut group = c.benchmark_group("runtime-executor-comparison");
	group.bench_function("warm/shared-runtime-plan", |b| {
		b.iter(|| {
			source.reset();
			black_box(parser.parse(&mut source).expect("runtime accepts repeated A"));
		})
	});
	group.bench_function("warm/decoded-runtime-plan", |b| {
		b.iter(|| {
			decoded_source.1 = 0;
			black_box(
				decoded.parse(&mut decoded_source, None).expect("decoded runtime accepts repeated A"),
			);
		})
	});
	group.bench_function("warm/pre-migration-compiled-driver", |b| {
		b.iter(|| {
			baseline.reset();
			black_box(
				parser
					.parse_with_snapshot_root_mode::<0>(&mut baseline)
					.expect("baseline accepts repeated a"),
			);
		})
	});
	group.bench_function("preparation/parser-build", |b| {
		b.iter(|| black_box(ParserPlan::build(GRAMMAR).expect("benchmark grammar must build")))
	});
	group.bench_function("encoding/runtime-artifact", |b| {
		b.iter(|| black_box(parser.runtime_artifact_bytes().expect("runtime artifact must encode")))
	});
	group.bench_function("load/decode-and-validate", |b| {
		b.iter(|| {
			black_box(
				pyglot::runtime::RuntimePlan::from_bytes(black_box(&bytes)).expect("artifact must load"),
			)
		})
	});
	group.finish();
	println!(
		"runtime artifact bytes: {}; decoded-plan estimated retained heap: {} bytes",
		bytes.len(),
		decoded.estimated_retained_bytes(),
	);
}

criterion_group!(benches, runtime_executor_comparison);
criterion_main!(benches);
