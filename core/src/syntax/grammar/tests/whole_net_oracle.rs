//! Independent bounded terminal-language reference semantics for complete
//! grammar-source grammars.
//!
//! Unlike the component oracle, this checker recursively expands nonterminal
//! references. Expected languages are interpreted directly from the resolved
//! source EBNF AST; they are not derived from source-position relations,
//! lowering, pilot construction, runtime restoration, or parser events.
//!
//! The bound counts terminal symbols, not bytes or characters in literal
//! spellings. For a bound `N`, membership is exact for every terminal word of
//! length at most `N`: every subtree of a derivation yielding such a word also
//! yields at most `N` terminal symbols, so truncating longer intermediate words
//! loses no in-bound derivation.
//!
//! Named target-terminal references are terminals (a one-symbol word), not
//! nonterminal rule calls, so the checker interprets a `Reference` that names a
//! declared terminal as a literal terminal symbol rather than looking it up as
//! a rule.
//!
//! The checker intentionally shares source parsing/resolution with production.
//! It therefore does not independently validate the frontend itself. Its
//! independent evidence concerns recursive whole-grammar recognition semantics.
//!
//! The reference interpreter covers resolved source EBNF semantics more broadly
//! than the production differential. Production comparisons below are restricted
//! to fixtures that remain in the current ordinary conflict-free ELR(0)
//! accept/reject subset. A conflict or runtime limitation is never reclassified
//! as language rejection.

use super::super::ast::{Expression, ExpressionKind};
use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::resolve::ValidatedGrammarSource;
use super::super::source_pilot::{build_source_elr_0, recognize_source_elr0};
use crate::graph::symbol::SimpleSymbol;
use crate::machine_net::nullability::MachineNetNullability;
use crate::pilot::types::{ParseErrorKind, TokenSource};
use std::collections::{BTreeMap, BTreeSet};

type Word = Vec<String>;
type Language = BTreeSet<Word>;
type RuleLanguages = BTreeMap<String, Language>;

/// Compute the exact axiom terminal language through `bound` terminal symbols.
///
/// The mutually recursive source rules form a monotone system over a finite
/// lattice of bounded terminal languages. Starting at the empty rule-language
/// map and iterating to stability therefore computes its least fixed point.
fn bounded_axiom_language(source: &ValidatedGrammarSource, bound: usize) -> Language {
	let mut languages: RuleLanguages =
		source.rules.iter().map(|rule| (rule.name.clone(), Language::new())).collect();
	let terminals: BTreeSet<String> =
		source.named_terminals.iter().map(|terminal| terminal.name.clone()).collect();

	loop {
		let next: RuleLanguages = source
			.rules
			.iter()
			.map(|rule| {
				(rule.name.clone(), expression_language(&rule.expression, &languages, bound, &terminals))
			})
			.collect();

		if next == languages {
			return next.get(&source.axiom).expect("validated axiom must name a source rule").clone();
		}

		languages = next;
	}
}

/// Interpret one source expression against the current nonterminal-language
/// approximation.
fn expression_language(
	expression: &Expression,
	rules: &RuleLanguages,
	bound: usize,
	terminals: &BTreeSet<String>,
) -> Language {
	match &expression.kind {
		ExpressionKind::Reference { name, .. } => {
			// A name that is a declared named target-terminal is an authored
			// terminal reference (one terminal symbol), not a nonterminal call.
			if terminals.contains(name) {
				if bound == 0 { Language::new() } else { BTreeSet::from([vec![name.clone()]]) }
			} else {
				rules.get(name).expect("validated reference must name a source rule").clone()
			}
		}

		ExpressionKind::Literal(literal) => {
			if bound == 0 {
				Language::new()
			} else {
				BTreeSet::from([vec![literal.clone()]])
			}
		}

		ExpressionKind::Group(inner) => expression_language(inner, rules, bound, terminals),

		ExpressionKind::Sequence(expressions) => {
			let mut language = BTreeSet::from([Word::new()]);
			for expression in expressions {
				let rhs = expression_language(expression, rules, bound, terminals);
				language = bounded_concat(&language, &rhs, bound);
				if language.is_empty() {
					break;
				}
			}
			language
		}

		ExpressionKind::Alternation(expressions) => expressions
			.iter()
			.flat_map(|expression| expression_language(expression, rules, bound, terminals))
			.collect(),

		ExpressionKind::Optional(inner) => {
			let mut language = expression_language(inner, rules, bound, terminals);
			language.insert(Word::new());
			language
		}

		ExpressionKind::ZeroOrMore(inner) => {
			let operand = expression_language(inner, rules, bound, terminals);
			bounded_kleene_star(&operand, bound)
		}

		ExpressionKind::OneOrMore(inner) => {
			let operand = expression_language(inner, rules, bound, terminals);
			let star = bounded_kleene_star(&operand, bound);
			bounded_concat(&operand, &star, bound)
		}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}

/// Bounded language concatenation.
fn bounded_concat(lhs: &Language, rhs: &Language, bound: usize) -> Language {
	let mut result = Language::new();

	for left in lhs {
		for right in rhs {
			if left.len() + right.len() > bound {
				continue;
			}

			let mut word = Vec::with_capacity(left.len() + right.len());
			word.extend(left.iter().cloned());
			word.extend(right.iter().cloned());
			result.insert(word);
		}
	}

	result
}

/// Exact bounded Kleene closure.
///
/// This deliberately does not use a minimum-word-length shortcut: nullable
/// operands are valid reference semantics. The bounded word universe is finite,
/// so the local monotone closure terminates even when the operand contains
/// epsilon.
fn bounded_kleene_star(operand: &Language, bound: usize) -> Language {
	let mut closure = BTreeSet::from([Word::new()]);

	loop {
		let extensions = bounded_concat(&closure, operand, bound);
		let mut next = closure.clone();
		next.extend(extensions);

		if next == closure {
			return closure;
		}

		closure = next;
	}
}

fn terminal_alphabet(source: &ValidatedGrammarSource) -> Vec<String> {
	// Include literals from every authored rule, including unreachable rules.
	// Differential enumeration can then detect accidental leakage from a
	// non-axiom component into accepted whole-grammar language. Declared named
	// target-terminals are added so the differential can exercise them too.
	let mut alphabet = BTreeSet::new();

	for rule in &source.rules {
		collect_literals(&rule.expression, &mut alphabet);
	}

	alphabet.extend(source.named_terminals.iter().map(|terminal| terminal.name.clone()));

	alphabet.into_iter().collect()
}

fn collect_literals(expression: &Expression, alphabet: &mut BTreeSet<String>) {
	match &expression.kind {
		ExpressionKind::Literal(literal) => {
			alphabet.insert(literal.clone());
		}
		ExpressionKind::Group(inner)
		| ExpressionKind::Optional(inner)
		| ExpressionKind::ZeroOrMore(inner)
		| ExpressionKind::OneOrMore(inner) => collect_literals(inner, alphabet),
		ExpressionKind::Sequence(expressions) | ExpressionKind::Alternation(expressions) => {
			for expression in expressions {
				collect_literals(expression, alphabet);
			}
		}
		ExpressionKind::Reference { .. } => {}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}

fn bounded_words(alphabet: &[String], bound: usize) -> Language {
	let mut all = BTreeSet::from([Word::new()]);
	let mut frontier = BTreeSet::from([Word::new()]);

	for _ in 0..bound {
		let mut next = Language::new();

		for prefix in &frontier {
			for terminal in alphabet {
				let mut word = prefix.clone();
				word.push(terminal.clone());
				next.insert(word);
			}
		}

		all.extend(next.iter().cloned());
		frontier = next;
	}

	all
}

struct Tokens {
	tokens: Vec<SimpleSymbol>,
	position: usize,
}

impl Tokens {
	fn new(word: &Word) -> Self {
		Self {
			tokens: word.iter().map(|terminal| SimpleSymbol::terminal(terminal.as_str())).collect(),
			position: 0,
		}
	}
}

impl TokenSource for Tokens {
	fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
		let symbol: Option<SimpleSymbol> = self.tokens.get(self.position).cloned();
		symbol.map(|symbol| {
			crate::pilot::token::TerminalSymbol::from_terminal(symbol)
				.expect("TokenSource fixture contains only authored terminals")
		})
	}

	fn bump(&mut self) { self.position += 1; }
}

/// Return ordinary accept/reject only.
///
/// Conflicts, unsupported mappings, nullable runtime cycles, and internal
/// failures are not "reject". A comparison fixture that reaches one is outside
/// the intended current production-comparison subset and must fail loudly.
fn production_accepts(
	pilot: &super::super::source_pilot::SourcePilot,
	word: &Word,
) -> Result<bool, ParseErrorKind> {
	let mut tokens = Tokens::new(word);

	match recognize_source_elr0(pilot, &mut tokens) {
		Ok(()) => Ok(true),
		Err(error) => {
			let kind = error.parse.kind;
			match kind {
				ParseErrorKind::UnexpectedToken | ParseErrorKind::EarlyEof => Ok(false),
				other => Err(other),
			}
		}
	}
}

fn assert_bounded_production_equivalence(source_text: &str, bound: usize) {
	let source = parse_and_resolve(source_text).expect("fixture source must validate");
	let expected = bounded_axiom_language(&source, bound);
	let alphabet = terminal_alphabet(&source);
	let lowered = lower(&source).expect("comparison fixture must be supported by source lowering");
	let pilot = build_source_elr_0(&lowered);

	for word in bounded_words(&alphabet, bound) {
		let expected_accept = expected.contains(&word);
		let actual_accept = production_accepts(&pilot, &word).unwrap_or_else(|kind| {
			panic!(
				"whole-net comparison fixture left the ordinary ELR(0) accept/reject subset: \
 word={word:?}, error={kind:?}, source={source_text:?}"
			)
		});

		assert_eq!(
			actual_accept, expected_accept,
			"whole-net terminal-language mismatch for word={word:?}, source={source_text:?}"
		);
	}
}

fn language(words: &[&[&str]]) -> Language {
	words.iter().map(|word| word.iter().map(|terminal| (*terminal).to_string()).collect()).collect()
}

#[test]
fn bounded_reference_expands_simple_nonterminal_calls() {
	let source = parse_and_resolve(r#"axiom S; S = A "c"; A = "a" | "b";"#).unwrap();

	assert_eq!(bounded_axiom_language(&source, 3), language(&[&["a", "c"], &["b", "c"]]));
}

#[test]
fn bounded_reference_handles_nullable_callee_and_continuation() {
	let source = parse_and_resolve(r#"axiom S; S = A "b"; A = "a"?;"#).unwrap();

	assert_eq!(bounded_axiom_language(&source, 2), language(&[&["b"], &["a", "b"]]));
}

#[test]
fn bounded_reference_handles_nullable_repeat_operand() {
	let source = parse_and_resolve(r#"axiom S; S = ("a"?)*;"#).unwrap();

	assert_eq!(bounded_axiom_language(&source, 2), language(&[&[], &["a"], &["a", "a"]]));
}

#[test]
fn bounded_reference_handles_nullable_one_or_more_operand() {
	let source = parse_and_resolve(r#"axiom S; S = ("a"?)+;"#).unwrap();

	assert_eq!(bounded_axiom_language(&source, 2), language(&[&[], &["a"], &["a", "a"]]));
}

#[test]
fn bounded_reference_converges_for_nullable_left_recursion() {
	let source = parse_and_resolve(r#"axiom S; S = A; A = (A "a")?;"#).unwrap();

	assert_eq!(
		bounded_axiom_language(&source, 3),
		language(&[&[], &["a"], &["a", "a"], &["a", "a", "a"]])
	);
}

#[test]
fn bounded_reference_handles_mutual_recursion() {
	let source =
		parse_and_resolve(r#"axiom S; S = A "x"; A = "a" B | "b"; B = "c" A | "d";"#).unwrap();

	assert_eq!(
		bounded_axiom_language(&source, 4),
		language(&[&["b", "x"], &["a", "d", "x"], &["a", "c", "b", "x"],])
	);
}

#[test]
fn production_matches_reference_for_simple_call_and_continuation() {
	assert_bounded_production_equivalence(r#"axiom S; S = A "c"; A = "a" | "b";"#, 3);
}

#[test]
fn production_matches_reference_for_nested_calls() {
	assert_bounded_production_equivalence(r#"axiom S; S = A "z"; A = B "y"; B = "x";"#, 4);
}

#[test]
fn production_matches_reference_without_leaking_unreachable_rules() {
	assert_bounded_production_equivalence(r#"axiom S; S = A; A = "a"; Dead = "b";"#, 1);
}

#[test]
fn production_matches_reference_for_repeated_calls_to_same_callee() {
	assert_bounded_production_equivalence(r#"axiom S; S = A A; A = "a";"#, 3);
}

#[test]
fn production_matches_reference_for_direct_right_recursion() {
	assert_bounded_production_equivalence(r#"axiom S; S = A; A = "a" A | "b";"#, 4);
}

#[test]
fn production_matches_reference_for_mutual_right_recursion() {
	assert_bounded_production_equivalence(
		r#"axiom S; S = A "x"; A = "a" B | "b"; B = "c" A | "d";"#,
		4,
	);
}

#[test]
fn bounded_reference_expands_recursive_axiom_through_parentheses() {
	let source = parse_and_resolve(r#"axiom S; S = "a" | "(" S ")";"#).unwrap();
	// L(S) = {"a"} U { "(" L(S) ")" }; up to 3 symbols: "a" and "(a)".
	assert_eq!(bounded_axiom_language(&source, 3), language(&[&["a"], &["(", "a", ")"]]));
}

#[test]
fn production_matches_reference_for_recursive_axiom() {
	// The grammar `S = "a" | "(" S ")"` is recursion through the axiom rule. Its
	// independent bounded terminal language (L above) is compared against the
	// production recognizer over the same words; a recursive-axiom construction
	// that mis-derived the language would fail here before any parser-capability
	// question.
	assert_bounded_production_equivalence(r#"axiom S; S = "a" | "(" S ")";"#, 3);
}

#[test]
fn bounded_reference_machine_net_e_t_separates_language_from_capability() {
	// E = T* ; T = "a" | "(" E ")". This is a machine-language witness only:
	// recursive/cyclic and nullable E. It does NOT claim deterministic ELR(0)
	// capability (the * repeat needs lookahead to decide repeat-vs-exit).
	let source = parse_and_resolve(r#"axiom E; E = T*; T = "a" | "(" E ")";"#).unwrap();
	let lang = bounded_axiom_language(&source, 3);
	for word in [(&[][..]), &["a"], &["a", "a"], &["(", ")"], &["(", "a", ")"], &["a", "(", ")"]] {
		assert!(
			lang.contains(&word.iter().map(|s| s.to_string()).collect::<Vec<_>>()),
			"positive machine-language member missing: {word:?}"
		);
	}
	for word in [(&["("][..]), &[")"], &["(", ")"], &["a", ")"]] {
		let w = word.iter().map(|s| s.to_string()).collect::<Vec<_>>();
		// "()" IS a member; "(" and ")" alone are not.
		if w != vec!["(".to_string(), ")".to_string()] {
			assert!(!lang.contains(&w), "negative member erroneously present: {word:?}");
		}
	}
}

#[test]
fn bounded_reference_expands_named_target_terminal_as_a_terminal() {
	// A declared named target-terminal reference is a one-symbol terminal word,
	// not a nonterminal lookup; it must not panic or misclassify the empty word.
	let source = parse_and_resolve(r#"axiom S; terminal T; S = T "b";"#).unwrap();
	assert_eq!(bounded_axiom_language(&source, 2), language(&[&["T", "b"]]));
}

#[test]
fn bounded_reference_handles_nullable_named_target_terminal_continuation() {
	// Named terminals compose with the nullable/continuation and repetition
	// machinery like any terminal, so the checker stays a genuine whole-net
	// witness for grammars that use the named-terminal frontend feature.
	let source = parse_and_resolve(r#"axiom S; terminal T; S = T* "b";"#).unwrap();
	assert_eq!(
		bounded_axiom_language(&source, 3),
		language(&[&["b"], &["T", "b"], &["T", "T", "b"]])
	);
}

#[test]
fn production_matches_reference_for_named_target_terminal() {
	// The whole-net differential covers a named-terminal grammar: the production
	// recognizer is compared against the independent reference over the same
	// words, so a named-terminal lowering that mis-derived the language would
	// fail here independently of the vertical calculator slice.
	assert_bounded_production_equivalence(r#"axiom S; terminal T; S = T "b";"#, 2);
}

#[test]
fn production_matches_reference_for_nullable_named_target_terminal_repeat() {
	assert_bounded_production_equivalence(r#"axiom S; terminal T; S = T* "b";"#, 3);
}

/// Whole-net nullability of the lowered axiom entry, by `crate::machine_net`.
fn axiom_entry_nullable(source_text: &str) -> bool {
	let source = parse_and_resolve(source_text).expect("fixture must validate");
	let lowered = lower(&source).expect("fixture must lower");
	let entry = lowered.grammar.start_node_key().expect("axiom entry must resolve");
	MachineNetNullability::derive(&lowered.grammar).is_nullable(entry)
}

/// Independent oracle nullability: epsilon membership of the axiom's bounded
/// terminal language.
fn oracle_nullable(source_text: &str) -> bool {
	let source = parse_and_resolve(source_text).expect("fixture must validate");
	bounded_axiom_language(&source, 0).contains(&Vec::new())
}

/// Axiom-entry whole-net nullability must agree with the independent source
/// oracle's epsilon membership for representative lowered grammars.
#[test]
fn whole_net_nullability_matches_source_oracle_epsilon_membership() {
	for (source, expect_nullable) in [
		(r#"axiom S; S = A "c"; A = "a" | "b";"#, false),
		(r#"axiom S; S = A "b"; A = "a"?;"#, false),
		(r#"axiom S; S = A; A = "a"?;"#, true),
		(r#"axiom S; S = "a"?;"#, true),
		(r#"axiom E; E = T*; T = "a" | "(" E ")";"#, true),
		(r#"axiom S; S = "(" S ")";"#, false),
	] {
		assert_eq!(
			axiom_entry_nullable(source),
			expect_nullable,
			"whole-net nullability mismatch for source={source:?}"
		);
		assert_eq!(
			oracle_nullable(source),
			expect_nullable,
			"independent oracle mismatch for source={source:?}"
		);
	}
}
