//! Runtime-only calculator consumer for a separately produced parser artifact.

use pyglot::recognizer::scanner::{ScannerArtifact, ScannerArtifactError};
use pyglot::recognizer::{
	ArtifactError, NoTokenCause, ParseError, RuntimeEvent, RuntimeObserver, RuntimeTokenSource,
	TargetSpan, ValidatedPlan, parse_runtime_plan,
};
use std::collections::HashMap;

/// Span-keyed numeric payloads, the same coordinate the fold already keys on.
type Values = HashMap<(usize, usize), i64>;
use std::error::Error;
use std::fmt;

/// Errors surfaced by the artifact loader, pretokenized input contract, parser,
/// and calculator fold. Parser failures retain their target-input spans.
#[derive(Debug)]
pub enum EvaluationError {
	/// The versioned runtime artifact failed decoding or structural validation.
	Artifact(ArtifactError),
	/// A scanner artifact failed decoding, or its terminal vocabulary does not cover the
	/// terminals the decoded parser plan may ask for.
	Scanner(ScannerArtifactError),
	/// The comma-separated input or a numeric payload violated the CLI contract.
	TokenSpec(String),
	/// The decoded plan lacks the expected calculator vocabulary.
	IncompatibleArtifact(String),
	/// Parsing failed; the nested error retains the token-list target span.
	Parse(ParseError),
	/// Accepted parser events could not be folded into one checked integer result.
	Semantic(String),
}

impl fmt::Display for EvaluationError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Artifact(error) => write!(f, "invalid runtime artifact: {error}"),
			Self::Scanner(error) => write!(f, "invalid scanner artifact: {error}"),
			Self::TokenSpec(message) => write!(f, "invalid --tokens input: {message}"),
			Self::IncompatibleArtifact(message) => {
				write!(f, "incompatible calculator artifact: {message}")
			}
			Self::Parse(error) => {
				write!(f, "parse failed: {:?} at {:?}", error.kind, error.span)
			}
			Self::Semantic(message) => write!(f, "calculator fold failed: {message}"),
		}
	}
}
impl Error for EvaluationError {}

#[derive(Clone, Debug)]
struct InputToken {
	terminal: String,
	span: TargetSpan,
}

/// A pretokenized source whose byte spans point into the comma-separated CLI
/// payload. `LEXERR` is a source-failure marker, not a parser terminal.
struct TokenInput {
	tokens: Vec<InputToken>,
	at: usize,
	eof: TargetSpan,
	lexical_failure: Option<TargetSpan>,
}

impl RuntimeTokenSource for TokenInput {
	fn peek(&mut self) -> Option<&str> {
		self.tokens.get(self.at).map(|token| token.terminal.as_str())
	}

	fn bump(&mut self) {
		if self.at < self.tokens.len() {
			self.at += 1;
		}
	}

	fn token_span(&self) -> Option<TargetSpan> { self.tokens.get(self.at).map(|token| token.span) }

	fn eof_location(&self) -> Option<TargetSpan> {
		self.lexical_failure.is_none().then_some(self.eof)
	}

	fn no_token_cause(&self) -> NoTokenCause {
		if self.at == self.tokens.len() {
			if let Some(span) = self.lexical_failure {
				return NoTokenCause::LexicalFailure(Some(span));
			}
		}
		NoTokenCause::EndOfInput
	}
}

fn token_input(spec: &str) -> Result<(TokenInput, Values), EvaluationError> {
	let eof = TargetSpan { start: spec.len(), end: spec.len() };
	let mut tokens = Vec::new();
	let mut values_by_span = HashMap::new();
	let mut lexical_failure = None;
	if !spec.is_empty() {
		let parts: Vec<_> = spec.split(',').collect();
		let mut start = 0;
		for (index, part) in parts.iter().enumerate() {
			let end = start + part.len();
			let span = TargetSpan { start, end };
			if part.is_empty() {
				return Err(EvaluationError::TokenSpec(format!("empty token field at byte {start}")));
			}
			if *part == "LEXERR" {
				if index + 1 != parts.len() {
					return Err(EvaluationError::TokenSpec("LEXERR must be the final field".into()));
				}
				// The marker models a tokenizer that cannot produce the next token;
				// the runtime must not collapse this into genuine end-of-input.
				lexical_failure = Some(span);
			} else if let Some(value) = part.strip_prefix("NUMBER:") {
				if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
					return Err(EvaluationError::TokenSpec(format!(
						"NUMBER payload at byte {start} must contain decimal digits"
					)));
				}
				let value = value.parse::<i64>().map_err(|error| {
					EvaluationError::TokenSpec(format!(
						"NUMBER payload at byte {start} is out of range: {error}"
					))
				})?;
				values_by_span.insert((start, end), value);
				tokens.push(InputToken { terminal: "NUMBER".into(), span });
			} else {
				tokens.push(InputToken { terminal: (*part).to_owned(), span });
			}
			start = end + 1;
		}
	}
	Ok((TokenInput { tokens, at: 0, eof, lexical_failure }, values_by_span))
}

#[derive(Clone, Copy, Debug)]
enum SemanticValue {
	Number(i64),
	Operator(char),
}

struct CalculatorFold {
	stack: Vec<SemanticValue>,
	values_by_span: HashMap<(usize, usize), i64>,
	node_components: Vec<String>,
	accepted: bool,
	failure: Option<String>,
}

impl CalculatorFold {
	fn new(values_by_span: HashMap<(usize, usize), i64>, plan: &ValidatedPlan) -> Self {
		let runtime = plan.as_plan();
		let node_components = runtime
			.grammar
			.nodes
			.iter()
			.map(|node| runtime.grammar.rules[node.rule as usize].name.clone())
			.collect();
		Self { stack: Vec::new(), values_by_span, node_components, accepted: false, failure: None }
	}

	fn fail(&mut self, message: impl Into<String>) {
		if self.failure.is_none() {
			self.failure = Some(message.into());
		}
	}

	fn reduce_binary(&mut self) -> Result<(), String> {
		let pop_number = |stack: &mut Vec<SemanticValue>, label: &str| match stack.pop() {
			Some(SemanticValue::Number(value)) => Ok(value),
			_ => Err(format!("expected {label} on the semantic stack")),
		};
		let right = pop_number(&mut self.stack, "right operand")?;
		let operator = match self.stack.pop() {
			Some(SemanticValue::Operator(operator)) => operator,
			_ => return Err("expected an operator between operands".into()),
		};
		let left = pop_number(&mut self.stack, "left operand")?;
		let value = match operator {
			'+' => left.checked_add(right),
			'-' => left.checked_sub(right),
			'*' => left.checked_mul(right),
			'/' => left.checked_div(right),
			_ => return Err(format!("unsupported calculator operator {operator:?}")),
		}
		.ok_or_else(|| format!("arithmetic failed for {left} {operator} {right}"))?;
		self.stack.push(SemanticValue::Number(value));
		Ok(())
	}

	fn finish(self) -> Result<i64, EvaluationError> {
		if let Some(message) = self.failure {
			return Err(EvaluationError::Semantic(message));
		}
		if !self.accepted {
			return Err(EvaluationError::Semantic("runtime accepted event was absent".into()));
		}
		if !self.values_by_span.is_empty() {
			return Err(EvaluationError::Semantic("one or more NUMBER lexemes were not observed".into()));
		}
		match self.stack.as_slice() {
			[SemanticValue::Number(value)] => Ok(*value),
			_ => Err(EvaluationError::Semantic(format!(
				"accepted parse left an unexpected semantic stack: {:?}",
				self.stack
			))),
		}
	}
}

impl RuntimeObserver for CalculatorFold {
	fn on_event(&mut self, event: RuntimeEvent) {
		if self.failure.is_some() {
			return;
		}
		match event {
			RuntimeEvent::TerminalRead { terminal, span } => match terminal.as_str() {
				"NUMBER" => {
					let Some(span) = span else {
						self.fail("NUMBER terminal had no target span");
						return;
					};
					let Some(value) = self.values_by_span.remove(&(span.start, span.end)) else {
						self.fail(format!(
							"NUMBER terminal span {}..{} has no numeric payload",
							span.start, span.end
						));
						return;
					};
					self.stack.push(SemanticValue::Number(value));
				}
				"+" => self.stack.push(SemanticValue::Operator('+')),
				"-" => self.stack.push(SemanticValue::Operator('-')),
				"*" => self.stack.push(SemanticValue::Operator('*')),
				"/" => self.stack.push(SemanticValue::Operator('/')),
				_ => {}
			},
			RuntimeEvent::ProductionReduced { final_node, arity } => {
				let Some(component) = self.node_components.get(final_node as usize) else {
					self.fail(format!("runtime reduction referenced unknown plan node {final_node}"));
					return;
				};
				match (component.as_str(), arity) {
					// Leaves already contributed their value when their terminal was read.
					("E", 1) | ("Op", 1) => {}
					// The five grammar children include two parentheses, which carry no
					// calculator value; the semantic stack contains left/operator/right.
					("E", 5) => {
						if let Err(message) = self.reduce_binary() {
							self.fail(message);
						}
					}
					(other, count) => self.fail(format!("unexpected reduction {other:?} with arity {count}")),
				}
			}
			RuntimeEvent::Accepted => self.accepted = true,
			RuntimeEvent::Failed { kind } => self.fail(format!("runtime reported {kind:?}")),
		}
	}
}

fn validate_calculator_contract(plan: &ValidatedPlan) -> Result<(), EvaluationError> {
	let runtime = plan.as_plan();
	let grammar = &runtime.grammar;
	let axiom = grammar.rules.get(grammar.axiom_rule as usize).map(|rule| rule.name.as_str());
	if axiom != Some("E") || !grammar.rules.iter().any(|rule| rule.name == "Op") {
		return Err(EvaluationError::IncompatibleArtifact("expected axiom E and component Op".into()));
	}
	for terminal in ["NUMBER", "(", ")", "+", "-", "*", "/"] {
		if !runtime.dispatch.terminals.iter().any(|name| name == terminal) {
			return Err(EvaluationError::IncompatibleArtifact(format!(
				"terminal {terminal:?} is absent"
			)));
		}
	}
	Ok(())
}

/// Evaluates the repository's fully-parenthesized calculator grammar from a
/// versioned runtime artifact. The token-list byte spans are the semantic lookup
/// keys for numeric payloads; they are not spans into original calculator source.
///
/// `NUMBER:<digits>` supplies a numeric token, punctuation/operators are literal
/// terminal names, and a final `LEXERR` field simulates a source that fails before
/// it can produce its next token.
///
/// # Errors
///
/// Returns [`EvaluationError::Artifact`] for malformed artifacts,
/// [`EvaluationError::IncompatibleArtifact`] for a plan without the calculator
/// vocabulary, [`EvaluationError::TokenSpec`] for invalid pretokenized input,
/// [`EvaluationError::Parse`] with a target span for rejected input, or
/// [`EvaluationError::Semantic`] when accepted reductions cannot produce a
/// checked integer result.
pub fn evaluate_calculator(artifact: &[u8], token_spec: &str) -> Result<i64, EvaluationError> {
	let plan = ValidatedPlan::from_bytes(artifact).map_err(EvaluationError::Artifact)?;
	validate_calculator_contract(&plan)?;
	let (mut tokens, values_by_span) = token_input(token_spec)?;
	let mut fold = CalculatorFold::new(values_by_span, &plan);
	parse_runtime_plan(&plan, &mut tokens, Some(&mut fold)).map_err(EvaluationError::Parse)?;
	fold.finish()
}

/// Decodes the decimal value of every `NUMBER` lexeme in `source`, using a cursor over the
/// deployed scanner tables.
///
/// Value semantics belong to the application: the deployed cursor hands out terminal names and
/// target spans, and this calculator decides that a `NUMBER` lexeme's bytes are a decimal
/// `i64`. The decode happens on its own cursor so the map is complete before the fold asks for
/// it — one artifact serving two independent cursors is ordinary, not a workaround.
fn number_values(artifact: &ScannerArtifact, source: &str) -> Result<Values, EvaluationError> {
	let mut scanner = artifact.scanner(source);
	let mut values = Values::new();
	while let Some(name) = scanner.peek() {
		if name == "NUMBER" {
			let span = scanner.token_span().expect("a selected token has a span");
			let lexeme = &source[span.start..span.end];
			let value = lexeme.parse::<i64>().map_err(|error| {
				EvaluationError::Semantic(format!(
					"NUMBER lexeme {lexeme:?} at byte {} is not a 64-bit signed integer: {error}",
					span.start
				))
			})?;
			values.insert((span.start, span.end), value);
		}
		scanner.bump();
	}
	Ok(values)
}

/// Evaluates the calculator from *source text*, tokenizing with deployed scanner tables.
///
/// This is the complete generator-free deployment path: two independently authored artifacts
/// are decoded, their terminal vocabularies are paired by name, the input is tokenized by the
/// decoded scanner tables, and the decoded parser plan parses that token stream. No grammar,
/// no lexical specification and no generator code is involved.
///
/// # Errors
///
/// Returns [`EvaluationError::Artifact`] for a malformed parser artifact,
/// [`EvaluationError::Scanner`] for a malformed scanner artifact or a vocabulary that does not
/// cover the plan, [`EvaluationError::IncompatibleArtifact`] for a plan without the calculator
/// vocabulary, and the same parse and fold errors as [`evaluate_calculator`]. A lexical failure
/// in `source` surfaces through the parser as an unresolvable input position, and a `NUMBER`
/// lexeme too large for `i64` as [`EvaluationError::Semantic`].
pub fn evaluate_calculator_source(
	plan_bytes: &[u8],
	scanner_bytes: &[u8],
	source: &str,
) -> Result<i64, EvaluationError> {
	let plan = ValidatedPlan::from_bytes(plan_bytes).map_err(EvaluationError::Artifact)?;
	validate_calculator_contract(&plan)?;
	let artifact = ScannerArtifact::from_bytes(scanner_bytes).map_err(EvaluationError::Scanner)?;
	artifact.matches_parser_vocabulary(&plan).map_err(EvaluationError::Scanner)?;
	let values = number_values(&artifact, source)?;
	let mut scanner = artifact.scanner(source);
	let mut fold = CalculatorFold::new(values, &plan);
	parse_runtime_plan(&plan, &mut scanner, Some(&mut fold)).map_err(EvaluationError::Parse)?;
	fold.finish()
}

#[cfg(test)]
mod tests {
	use super::*;
	use pyglot::recognizer::{ParseErrorKind, RuntimePlan};

	const CALCULATOR_ARTIFACT: &[u8] = include_bytes!("../../runtime-artifact/generated.plan");
	// The scanner tables this workspace deploys, produced by the generator-side producer from
	// the same workload. Both inputs are generated outputs, never tracked files.
	const CALCULATOR_SCANNER: &[u8] = include_bytes!("../../runtime-artifact/generated.scan");

	fn parse_failure(spec: &str) -> ParseError {
		match evaluate_calculator(CALCULATOR_ARTIFACT, spec).unwrap_err() {
			EvaluationError::Parse(error) => error,
			other => panic!("expected a parser error, got {other:?}"),
		}
	}

	#[test]
	fn source_text_tokenizes_and_parses_from_two_artifacts() {
		for (source, expected) in [
			("((2 + 3) * 4)", 20),
			("(8 - 2)", 6),
			("(8 / 2)", 4),
			// Trivia is crossed inside the lookahead and commits nothing, and `(12 + 34)` keeps
			// two distinct lexemes: maximal munch cannot merge digits across an operator.
			(" (12 + 34) ", 46),
			// This grammar is fully parenthesized, so `2 + (3 * 4)` is a sentence and `2 + 3 * 4`
			// is not; the fold result also shows the deployed spans drove the value lookup.
			("(2+(3*4))", 14),
		] {
			assert_eq!(
				evaluate_calculator_source(CALCULATOR_ARTIFACT, CALCULATOR_SCANNER, source).unwrap(),
				expected,
				"source {source:?}"
			);
		}
	}

	#[test]
	fn source_that_the_deployed_scanner_cannot_tokenize_is_rejected() {
		// `?` is in no rule, so the cursor reports a lexical failure at its byte and the parser
		// rejects the input rather than skipping a character to carry on.
		let error =
			evaluate_calculator_source(CALCULATOR_ARTIFACT, CALCULATOR_SCANNER, "(2 + ?)").unwrap_err();
		assert!(matches!(error, EvaluationError::Parse(_)), "got {error:?}");
		// A lexeme the application cannot turn into a value is a typed fold error, not a
		// silently widened integer.
		let overflow = evaluate_calculator_source(
			CALCULATOR_ARTIFACT,
			CALCULATOR_SCANNER,
			"(99999999999999999999 + 1)",
		)
		.unwrap_err();
		assert!(matches!(overflow, EvaluationError::Semantic(_)), "got {overflow:?}");
	}

	#[test]
	fn generated_calculator_artifact_folds_numeric_tokens_by_their_spans() {
		assert_eq!(
			evaluate_calculator(CALCULATOR_ARTIFACT, "(,(,NUMBER:2,+,NUMBER:3,),*,NUMBER:4,)").unwrap(),
			20
		);
	}

	#[test]
	fn all_calculator_operators_fold_checked_integer_results() {
		assert_eq!(evaluate_calculator(CALCULATOR_ARTIFACT, "(,NUMBER:9,-,NUMBER:2,)").unwrap(), 7);
		assert_eq!(evaluate_calculator(CALCULATOR_ARTIFACT, "(,NUMBER:8,/,NUMBER:2,)").unwrap(), 4);
		assert!(matches!(
			evaluate_calculator(CALCULATOR_ARTIFACT, "(,NUMBER:8,/,NUMBER:0,)"),
			Err(EvaluationError::Semantic(_))
		));
	}

	#[test]
	fn invalid_input_and_true_eof_retain_precise_target_locations() {
		let invalid = "(,NUMBER:2,+,+,NUMBER:3,)";
		let error = parse_failure(invalid);
		assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
		let invalid_plus = invalid.rfind('+').unwrap();
		assert_eq!(error.span, Some(TargetSpan { start: invalid_plus, end: invalid_plus + 1 }));

		let truncated = "(,NUMBER:2,+,NUMBER:3";
		let error = parse_failure(truncated);
		assert_eq!(error.kind, ParseErrorKind::EarlyEof);
		assert_eq!(error.span, Some(TargetSpan { start: truncated.len(), end: truncated.len() }));
	}

	#[test]
	fn lexical_failure_is_not_collapsed_into_eof() {
		let input = "(,NUMBER:2,+,NUMBER:3,LEXERR";
		let error = parse_failure(input);
		assert_eq!(error.kind, ParseErrorKind::LexicalFailure);
		let start = input.rfind("LEXERR").unwrap();
		assert_eq!(error.span, Some(TargetSpan { start, end: start + "LEXERR".len() }));
	}

	#[derive(Default)]
	struct Events(Vec<RuntimeEvent>);
	impl RuntimeObserver for Events {
		fn on_event(&mut self, event: RuntimeEvent) { self.0.push(event); }
	}

	struct EmptyInput;
	impl RuntimeTokenSource for EmptyInput {
		fn peek(&mut self) -> Option<&str> { None }
		fn bump(&mut self) {}
	}

	fn hand_authored_nullable_plan() -> RuntimePlan {
		use pyglot::recognizer::{
			RuntimeCandidate, RuntimeDispatch, RuntimeGrammar, RuntimeInitialSet, RuntimeLookahead,
			RuntimeNode, RuntimeReduction, RuntimeRule, RuntimeState,
		};

		RuntimePlan {
			grammar: RuntimeGrammar {
				rules: vec![RuntimeRule { name: "Start".into(), entry_node: 0 }],
				nodes: vec![RuntimeNode { rule: 0, reducible: true }],
				edges: vec![],
				axiom_rule: 0,
			},
			start_state: 0,
			states: vec![RuntimeState {
				id: 0,
				candidates: vec![RuntimeCandidate {
					node: 0,
					lookahead: vec![RuntimeLookahead::EndOfInput],
				}],
				base_nodes: vec![],
			}],
			transitions: vec![],
			dispatch: RuntimeDispatch {
				terminals: vec![],
				nonterminals: vec![],
				action_codes: vec![2],
				terminal_targets: vec![],
				nonterminal_targets: vec![],
				reductions: vec![RuntimeReduction {
					node: 0,
					initial: true,
					lhs_rule: 0,
					dispatch_id: None,
					flow_id: None,
				}],
			},
			initial_terminals: vec![RuntimeInitialSet { node: 0, terminals: vec![], nullable: true }],
			candidate_flows: vec![],
			closure_recipes: vec![],
		}
	}

	#[test]
	fn hand_authored_nullable_artifact_still_runs_without_the_generator() {
		let bytes = hand_authored_nullable_plan().to_bytes().unwrap();
		let plan = ValidatedPlan::from_bytes(&bytes).unwrap();
		let mut input = EmptyInput;
		let mut events = Events::default();
		parse_runtime_plan(&plan, &mut input, Some(&mut events)).unwrap();
		assert_eq!(
			events.0,
			vec![RuntimeEvent::ProductionReduced { final_node: 0, arity: 0 }, RuntimeEvent::Accepted,]
		);
	}
}
