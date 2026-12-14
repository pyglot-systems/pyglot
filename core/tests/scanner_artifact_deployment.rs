//! Scanner tables produced by the generator and executed as deployed data.
//!
//! This target is the differential half of scanner deployment: the same authored language
//! is scanned twice, once by the in-process production scanner over its generated plan and
//! once by a [`DeployedScanner`] over the *decoded artifact bytes* of that same plan, and the
//! two token streams are compared as data. Agreement is the whole point of the artifact
//! format — a host that recompiles nothing must tokenize exactly like a host that does — so
//! the corpus below is chosen to reach every part of the deployed walk: maximal munch,
//! one-rule-per-endpoint acceptance, an acceptance recognized only by the end-of-input
//! column, skip dispositions crossed inside a lookahead, dominance arbitration at a tied
//! endpoint, multi-byte scalars, and inputs that end in a lexical failure.
//!
//! It also pins what the format promises about itself: production is deterministic, the
//! canonical re-encode is byte-identical, and a deployed table pairs with a decoded parser
//! plan by terminal *name*, which is the only correspondence the two independently produced
//! artifacts can actually claim.

use pyglot::lexer::GlobalScanner;
use pyglot::parser::{ParseFailure, ParseFailureKind};
use pyglot::pilot::types::{NoTokenCause as PilotCause, TokenSource};
use pyglot::recognizer::scanner::{ScannerArtifact, ScannerArtifactError, ScannerPolicy};
use pyglot::recognizer::{
	NoTokenCause, ParseError, ParseErrorKind, RuntimeLanguage, RuntimeLookahead, ValidatedPlan,
};
use pyglot::syntax::environment::TextLanguage;

/// One authored language exercising the parts of the scanner chain that have to survive
/// serialization: fragments, two rules emitting one terminal, dominance at a tied endpoint,
/// skip rules, and a grammar that consumes a subset of what the lexer emits.
const LANGUAGE: &str = "lexer\n\
	fragment ALPHA = [A-Za-z_]\n\
	fragment ALNUM = [A-Za-z0-9_]\n\
	IDENT = ALPHA ALNUM*\n\
	KEYWORD = \"value\"\n\
	KEYWORD > IDENT\n\
	DECIMAL = [0-9]+ -> NUMBER\n\
	HEX = \"0x\" [0-9a-fA-F]+ -> NUMBER\n\
	COMMENT = \"#\" [^\\n]* -> skip\n\
	WS = [\" \" \\t \\r \\n]+ -> skip\n\
	parser\n\
	axiom Pair\n\
	Pair = IDENT NUMBER\n";

/// A second language, self-consistent on its own, whose parser asks for one terminal more
/// than the language above can produce. It is the negative half of the pairing check: the
/// two artifacts are each valid, and only their combination is unsound.
const LANGUAGE_NEEDING_MORE: &str = "lexer\n\
	IDENT = [A-Za-z_]+\n\
	NUMBER = [0-9]+\n\
	STRING = \"\\\"\" [^\\n]* \"\\\"\"\n\
	parser\n\
	axiom Pair\n\
	Pair = IDENT NUMBER STRING\n";

fn language(source: &str) -> TextLanguage {
	TextLanguage::build(source).expect("the fixture language compiles")
}

/// How one cursor answered one step, in a form both cursors can produce.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Step {
	/// The selected terminal spelling, or why there is none.
	token: Option<String>,
	span: Option<(usize, usize)>,
	/// Committed byte offset at the moment of the answer.
	cursor: usize,
	cause: String,
	eof: Option<usize>,
}

fn pilot_cause(cause: PilotCause) -> String {
	match cause {
		PilotCause::EndOfInput => "end-of-input".to_owned(),
		PilotCause::LexicalFailure { span: Some(span) } => {
			format!("lexical-failure {}..{}", span.start, span.end)
		}
		PilotCause::LexicalFailure { span: None } => "lexical-failure".to_owned(),
	}
}

fn runtime_cause(cause: NoTokenCause) -> String {
	match cause {
		NoTokenCause::EndOfInput => "end-of-input".to_owned(),
		NoTokenCause::LexicalFailure(Some(span)) => {
			format!("lexical-failure {}..{}", span.start, span.end)
		}
		NoTokenCause::LexicalFailure(None) => "lexical-failure".to_owned(),
	}
}

/// Drives the production scanner over its generated plan.
fn production_stream(source: &str, plan: &pyglot::lexer::GlobalScannerPlan) -> Vec<Step> {
	let mut scanner = GlobalScanner::new(source, plan);
	let mut steps = Vec::new();
	loop {
		let token = scanner.peek().map(|symbol| symbol.name().to_owned());
		let span = scanner.token_span().map(|span| (span.start, span.end));
		steps.push(Step {
			token: token.clone(),
			span,
			cursor: scanner.offset(),
			cause: pilot_cause(scanner.no_token_cause()),
			eof: scanner.eof_location().map(|span| span.start),
		});
		if token.is_none() {
			break;
		}
		scanner.bump();
	}
	steps
}

/// Drives a deployed cursor over the decoded artifact of the same plan.
fn deployed_stream(source: &str, artifact: &ScannerArtifact) -> Vec<Step> {
	use pyglot::recognizer::RuntimeTokenSource;
	let mut scanner = artifact.scanner(source);
	let mut steps = Vec::new();
	loop {
		let token = scanner.peek().map(str::to_owned);
		let span = scanner.token_span().map(|span| (span.start, span.end));
		steps.push(Step {
			token: token.clone(),
			span,
			cursor: scanner.offset(),
			cause: runtime_cause(scanner.no_token_cause()),
			eof: scanner.eof_location().map(|span| span.start),
		});
		if token.is_none() {
			break;
		}
		scanner.bump();
	}
	steps
}

/// Inputs chosen so every branch of the deployed walk is reached somewhere in the corpus.
const CORPUS: &[&str] = &[
	"",
	" ",
	"\n\t ",
	"value",
	"values",
	"value x1 42 0x1f # trailing note",
	"12 34",
	"0x",
	"0xzz",
	"#",
	"#comment",
	"# c\n42",
	"42 43 44",
	"aé",
	"4é2",
	"0x1F_",
	"_a b_c#",
	"\u{e9}abc",
	"a",
	"a b",
];

#[test]
fn a_deployed_table_tokenizes_exactly_like_the_generated_scanner() {
	let plan = language(LANGUAGE);
	let scanner_plan = plan.scanner_plan();
	let artifact = scanner_plan.runtime_artifact().expect("the plan is deployable as scanner tables");
	for source in CORPUS {
		let production = production_stream(source, scanner_plan);
		let deployed = deployed_stream(source, &artifact);
		assert_eq!(deployed, production, "stream mismatch for {source:?}");
		// The corpus must actually reach the cases it claims to reach: an empty stream would
		// make the comparison above vacuous.
		assert!(!production.is_empty(), "no steps recorded for {source:?}");
	}
}

#[test]
fn the_deployed_stream_of_a_real_language_is_pinned() {
	let plan = language(LANGUAGE);
	let artifact = plan.scanner_plan().runtime_artifact().expect("deployable");
	let mut stream = deployed_stream("value x1 42 0x1f # trailing note", &artifact);
	stream.pop();
	let tokens: Vec<(String, usize, usize)> = stream
		.into_iter()
		.map(|step| {
			let (start, end) = step.span.expect("a selected token has a span");
			(step.token.expect("token"), start, end)
		})
		.collect();
	// `value` is KEYWORD and not IDENT because the shipped dominance pair decides the tie at
	// the five-byte endpoint; `0x1f` is NUMBER through the `HEX` rule, whose emitted terminal
	// is shared with `DECIMAL`; the comment and the spaces produce nothing at all.
	assert_eq!(
		tokens,
		vec![
			("KEYWORD".to_owned(), 0, 5),
			("IDENT".to_owned(), 6, 8),
			("NUMBER".to_owned(), 9, 11),
			("NUMBER".to_owned(), 12, 16),
		]
	);
}

#[test]
fn production_is_deterministic_and_the_canonical_form_round_trips() {
	let plan = language(LANGUAGE);
	let first = plan.scanner_plan().runtime_artifact_bytes().expect("encodable");
	let second = plan.scanner_plan().runtime_artifact_bytes().expect("encodable");
	assert_eq!(first, second, "the same plan must encode to the same bytes");

	let artifact = ScannerArtifact::from_bytes(&first).expect("the producer ships a valid table");
	assert_eq!(artifact.policy(), ScannerPolicy::Global);
	assert_eq!(artifact.to_bytes().expect("re-encodable"), first);
	let again = ScannerArtifact::from_bytes(&first).expect("valid");
	assert_eq!(artifact.payload_digest(), again.payload_digest());

	let shape = artifact.shape();
	// Six rules: fragments are reusable names, not tokens.
	assert_eq!(shape.rule_count, 6);
	assert_eq!(shape.emitted_rule_count, 4);
	assert_eq!(shape.skip_rule_count, 2);
	// Two rules share one terminal, so the terminal domain is smaller than the rule domain.
	let vocabulary: Vec<&str> = artifact.terminal_vocabulary().iter().map(String::as_str).collect();
	assert_eq!(vocabulary, ["IDENT", "KEYWORD", "NUMBER"]);
	assert_eq!(shape.dominance_pair_count, 1);
	// Occupancy has a denominator: the dense row layout addresses states × (classes + 1), and
	// the dead state is synthesized exactly once because the walk relies on its closure.
	assert_eq!(shape.addressable_cells, shape.state_count * shape.alphabet_width);
	assert_eq!(shape.transition_cells, shape.addressable_cells);
	assert_eq!(shape.alphabet_width, shape.byte_class_count + 1);
	assert_eq!(shape.dead_state_count, 1);
	assert_eq!(shape.match_state_count, shape.accepting_state_count);
	assert!(shape.accepting_state_count >= 2, "one accepting state per distinct endpoint rule");
	assert!(shape.candidate_cells >= shape.accepting_state_count);
}

#[test]
fn a_deployed_table_pairs_with_a_decoded_parser_plan_by_name() {
	let plan = language(LANGUAGE);
	let artifact = plan.scanner_plan().runtime_artifact().expect("deployable");
	let parser_bytes = plan.parser().runtime_artifact_bytes().expect("parser artifact");
	let parser_plan = ValidatedPlan::from_bytes(&parser_bytes).expect("parser artifact decodes");
	// The pairing claim a deployment needs: everything the plan may ask for is producible.
	artifact.matches_parser_vocabulary(&parser_plan).expect("scanner and parser agree by name");

	// A plan that asks for a terminal this scanner cannot produce is refused with the names
	// that are missing, not accepted because two tables have similar shapes.
	let hungrier = language(LANGUAGE_NEEDING_MORE);
	let hungrier_bytes = hungrier.parser().runtime_artifact_bytes().expect("parser artifact");
	let hungrier_plan = ValidatedPlan::from_bytes(&hungrier_bytes).expect("parser artifact decodes");
	assert_eq!(
		artifact.matches_parser_vocabulary(&hungrier_plan),
		Err(ScannerArtifactError::UnmatchedTerminals(vec!["STRING".to_owned()]))
	);
}

#[test]
fn a_lexical_failure_is_reported_from_the_deployed_table_with_a_valid_span() {
	let plan = language(LANGUAGE);
	let artifact = plan.scanner_plan().runtime_artifact().expect("deployable");
	use pyglot::recognizer::RuntimeTokenSource;
	// `é` is not in any rule: the failure names its full two-byte scalar range and the
	// production scanner reports the same span.
	let mut scanner = artifact.scanner("42é7");
	let mut tokens = Vec::new();
	while scanner.peek().is_some() {
		let span = scanner.token_span().expect("span");
		tokens.push((scanner.peek().expect("token").to_owned(), span.start, span.end));
		scanner.bump();
	}
	assert_eq!(tokens, vec![("NUMBER".to_owned(), 0, 2)]);
	assert_eq!(
		scanner.no_token_cause(),
		NoTokenCause::LexicalFailure(Some(pyglot::recognizer::TargetSpan { start: 2, end: 4 }))
	);
	let production = production_stream("42é7", plan.scanner_plan());
	assert_eq!(production.last().expect("final step").cause, "lexical-failure 2..4");
}

/// One whole-document recognition answer, in the form both owners of a text language state.
///
/// The generator's [`ParseFailure`] and the runtime's [`ParseError`] are distinct public types on
/// purpose: the first hides backend state ids, the second knows nothing of an authored plan. The
/// generator's own public boundary already projects a runtime error onto the first, collapsing the
/// runtime's conflict family into the backend-independent `Conflict`; this repeats that projection
/// locally so the two answers are compared on everything the deployment actually promises — failure
/// class, the offending target span, the expected terminal spellings and the complete typed
/// next-atom expectation. Artifact-local state ids are deliberately *not* compared: they are
/// coordinates of different documents and mean nothing across them.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
	Accepted,
	Refused {
		kind: &'static str,
		span: Option<(usize, usize)>,
		expected: Vec<String>,
		atoms: Vec<RuntimeLookahead>,
	},
}

fn authored_answer(outcome: Result<(), ParseFailure>) -> Answer {
	match outcome {
		Ok(()) => Answer::Accepted,
		Err(failure) => Answer::Refused {
			kind: match failure.kind {
				ParseFailureKind::UnexpectedToken => "unexpected-token",
				ParseFailureKind::EarlyEof => "early-eof",
				ParseFailureKind::LexicalFailure => "lexical-failure",
				ParseFailureKind::Conflict => "conflict",
				ParseFailureKind::Internal(_) => "internal",
			},
			span: failure.span.map(|span| (span.start, span.end)),
			expected: failure.expected,
			atoms: failure.expected_atoms,
		},
	}
}

fn deployed_answer(outcome: Result<(), ParseError>) -> Answer {
	match outcome {
		Ok(()) => Answer::Accepted,
		Err(error) => Answer::Refused {
			kind: match error.kind {
				ParseErrorKind::UnexpectedToken => "unexpected-token",
				ParseErrorKind::EarlyEof => "early-eof",
				ParseErrorKind::LexicalFailure => "lexical-failure",
				ParseErrorKind::ShiftReduceConflict
				| ParseErrorKind::ReduceReduceConflict
				| ParseErrorKind::AmbiguousReduction => "conflict",
				ParseErrorKind::UnsupportedMapping | ParseErrorKind::NullableReductionCycle => {
					"runtime-invariant"
				}
				ParseErrorKind::Internal(_) => "internal",
			},
			span: error.span.map(|span| (span.start, span.end)),
			expected: error.expected,
			atoms: error.expected_atoms,
		},
	}
}

/// The end-to-end half of scanner deployment: a compiled text language written out as its two
/// documents, reloaded by the generator-free composition, and asked about the same documents the
/// authored product is asked about.
///
/// The corpus is the tokenizer corpus above plus inputs chosen so that some are *accepted* — an
/// all-refusal comparison would prove nothing about the accepted side of the boundary. Agreement is
/// required on acceptance, failure class, offending span and the full typed expectation. Both sides
/// reach the same executor; the only difference is where the lexical table came from, so any
/// divergence here is a deployment defect rather than a representation choice.
#[test]
fn a_deployed_text_language_recognizes_exactly_what_the_authored_one_does() {
	let authored = language(LANGUAGE);
	let (plan_bytes, scanner_bytes) = authored.runtime_artifact_pair().expect("deployable pair");
	assert_eq!(
		authored.runtime_artifact_pair().expect("stable pair"),
		(plan_bytes.clone(), scanner_bytes.clone()),
		"the pair a compilation writes is deterministic"
	);
	let deployed =
		RuntimeLanguage::load(&plan_bytes, &scanner_bytes).expect("the two halves of one compile pair");

	let accepted = ["a 42", "a 42 ", "a 0x1f", "  _a 42 # note"];
	let rejected = ["", " ", "a", "a 42 b", "42 a", "value 42", "0x", "4é2", "a \u{e9}"];
	for input in CORPUS.iter().chain(accepted.iter()).chain(rejected.iter()) {
		assert_eq!(
			authored_answer(authored.recognize(input)),
			deployed_answer(deployed.recognize(input)),
			"input {input:?}"
		);
	}

	// Two pinned answers keep the loop above from being satisfiable by a degenerate projection:
	// one acceptance through both documents, and one refusal whose expectation both sides state.
	assert_eq!(deployed_answer(deployed.recognize("a 42")), Answer::Accepted);
	assert_eq!(
		deployed_answer(deployed.recognize("a")),
		Answer::Refused {
			// The locator is the physical end of input, one byte past the accepted `IDENT`,
			// which both routes report identically: the token stream ran out, the grammar did
			// not, and the expectation is the terminal column the parser was sitting in.
			kind: "early-eof",
			span: Some((1, 1)),
			expected: vec!["NUMBER".to_owned()],
			atoms: vec![RuntimeLookahead::Terminal("NUMBER".to_owned())],
		}
	);
}
