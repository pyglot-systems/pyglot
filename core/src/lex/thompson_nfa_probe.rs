//! Test-only Thompson epsilon-NFA over public lexical semantic expressions.
//!
//! Consuming-position counts and NFA state IDs are synthetic construction
//! coordinates; positions are not first/last/follow states. This is a bounded
//! independent lexical-language oracle, not evidence for source provenance or
//! shared grammar construction. References and unsupported forms are rejected
//! rather than reimplementing resolver or backend semantics.

use crate::lex::GlobalScanner;
use crate::lex::plan::GlobalScannerPlan;
use crate::lex::regular::RegularExpression as Re;
use crate::lex::spec::LexicalSpec;

#[derive(Clone, Copy)]
enum Label {
	Scalar(char),
	Range(char, char),
}

impl Label {
	fn accepts(self, c: char) -> bool {
		match self {
			Self::Scalar(wanted) => c == wanted,
			Self::Range(start, end) => start <= c && c <= end,
		}
	}
}

#[derive(Default)]
struct State {
	epsilon: Vec<usize>,
	edges: Vec<(Label, usize)>,
}

struct ThompsonNfa {
	states: Vec<State>,
	start: usize,
	accept: usize,
	consuming_positions: usize,
}

impl ThompsonNfa {
	fn state(&mut self) -> usize {
		let id = self.states.len();
		self.states.push(State::default());
		id
	}

	fn compile(expression: &Re) -> Result<Self, &'static str> {
		let mut nfa = Self { states: Vec::new(), start: 0, accept: 0, consuming_positions: 0 };
		let (start, accept) = nfa.fragment(expression)?;
		nfa.start = start;
		nfa.accept = accept;
		Ok(nfa)
	}

	fn fragment(&mut self, expr: &Re) -> Result<(usize, usize), &'static str> {
		let start = self.state();
		let end = self.state();
		match expr {
			Re::Never => {}
			Re::Epsilon => self.states[start].epsilon.push(end),
			Re::Literal(text) => {
				let mut from = start;
				for c in text.chars() {
					let to = self.state();
					self.states[from].edges.push((Label::Scalar(c), to));
					self.consuming_positions += 1;
					from = to;
				}
				self.states[from].epsilon.push(end);
			}
			Re::CharacterClass(ranges) => {
				if !ranges.is_empty() {
					self.consuming_positions += 1;
				}
				for range in ranges {
					if range.start > range.end {
						return Err("reversed character-class range");
					}
					self.states[start].edges.push((Label::Range(range.start, range.end), end));
				}
			}
			// A Unicode property set is resolved to scalar ranges during plan
			// compilation, before this probe ever sees an expression, so it is not a
			// construct this standalone construction can be handed directly.
			Re::UnicodeProperty { .. } => {
				return Err("unicode property classes must be resolved before probing")
			}
			Re::Sequence(parts) => {
				let mut from = start;
				for part in parts {
					let (a, b) = self.fragment(part)?;
					self.states[from].epsilon.push(a);
					from = b;
				}
				self.states[from].epsilon.push(end);
			}
			Re::Alternation(parts) => {
				for part in parts {
					let (a, b) = self.fragment(part)?;
					self.states[start].epsilon.push(a);
					self.states[b].epsilon.push(end);
				}
			}
			Re::Optional(part) => {
				let (a, b) = self.fragment(part)?;
				self.states[start].epsilon.extend([a, end]);
				self.states[b].epsilon.push(end);
			}
			Re::ZeroOrMore(part) => {
				let (a, b) = self.fragment(part)?;
				self.states[start].epsilon.extend([a, end]);
				self.states[b].epsilon.extend([a, end]);
			}
			Re::OneOrMore(part) => {
				let (a, b) = self.fragment(part)?;
				self.states[start].epsilon.push(a);
				self.states[b].epsilon.extend([a, end]);
			}
			Re::NegatedCharacterClass(_) => return Err("negated classes not in bounded slice"),
			Re::Repeat { .. } => return Err("general Repeat not in bounded slice"),
			Re::Reference(_) => return Err("named Reference is a resolver boundary"),
		}
		Ok((start, end))
	}

	fn closure(&self, seeds: impl IntoIterator<Item = usize>) -> Vec<usize> {
		let mut seen = vec![false; self.states.len()];
		let mut stack: Vec<_> = seeds.into_iter().collect();
		while let Some(q) = stack.pop() {
			if seen[q] {
				continue;
			}
			seen[q] = true;
			stack.extend(self.states[q].epsilon.iter().copied());
		}
		seen.into_iter().enumerate().filter_map(|(i, yes)| yes.then_some(i)).collect()
	}

	fn accepts(&self, word: &str) -> bool {
		let mut active = self.closure([self.start]);
		for c in word.chars() {
			let next = active
				.iter()
				.flat_map(|&q| self.states[q].edges.iter())
				.filter_map(|(label, target)| label.accepts(c).then_some(*target));
			active = self.closure(next);
		}
		active.contains(&self.accept)
	}

	fn edge_count(&self) -> usize { self.states.iter().map(|s| s.edges.len()).sum() }
}

fn scanner_accepts(plan: &GlobalScannerPlan, word: &str) -> bool {
	let scanner = GlobalScanner::new(word, plan);
	// Scanner plans reject zero-length rules to guarantee progress; nullable
	// language behavior is checked against the NFA separately.
	scanner.current_lexeme() == Some(word) && !word.is_empty()
}

fn bounded_words(alphabet: &[char], max_len: usize) -> Vec<String> {
	let mut words = vec![String::new()];
	let mut frontier = vec![String::new()];
	for _ in 0..max_len {
		let mut next = Vec::with_capacity(frontier.len() * alphabet.len());
		for prefix in &frontier {
			for &scalar in alphabet {
				let mut word = prefix.clone();
				word.push(scalar);
				next.push(word);
			}
		}
		words.extend(next.iter().cloned());
		frontier = next;
	}
	words
}

fn compare(expression: Re, corpus: &[String]) -> ThompsonNfa {
	let nfa = ThompsonNfa::compile(&expression).expect("bounded expression compiles");
	assert!(!nfa.accepts(""), "top-level scanner-comparison patterns are non-nullable");
	let mut builder = LexicalSpec::builder();
	builder.emit(expression, "TOKEN");
	let spec = builder.build();
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	for word in corpus {
		assert_eq!(nfa.accepts(word), scanner_accepts(&plan, word), "word {word:?}");
	}
	nfa
}

#[test]
fn thompson_nfa_matches_scanner_on_exhaustive_bounded_words() {
	use Re as R;
	let corpus = bounded_words(&['a', 'b', 'c'], 5);
	let optional = R::sequence([R::literal("a").optional(), R::literal("b")]);
	let nfa = compare(optional, &corpus);
	assert_eq!(nfa.consuming_positions, 2);
	assert_eq!(nfa.edge_count(), 2);
	assert_eq!(nfa.states.len(), 10);
	assert!(nfa.accepts("b"));
	assert!(nfa.accepts("ab"));
	assert!(!nfa.accepts("a"), "reject a missing required suffix");
	assert!(!nfa.accepts("ba"), "reject an extra prefix");
	assert!(!nfa.accepts("abb"), "reject an extra suffix");

	compare(
		R::sequence([R::alternation([R::literal("a"), R::literal("b")]), R::literal("c")]),
		&corpus,
	);
	let repeated_pair =
		compare(R::sequence([R::literal("ab").zero_or_more(), R::literal("c")]), &corpus);
	assert!(repeated_pair.accepts("ababc"), "exercise the repeated-pair loop");
	let one_or_more = compare(R::sequence([R::literal("a").one_or_more(), R::literal("b")]), &corpus);
	assert!(one_or_more.accepts("aab"), "exercise one-or-more beyond its minimum");
	assert!(!one_or_more.accepts("aba"), "reject an extra suffix");

	let class_corpus = ["", "a", "b", "c", "d", "ab", "bc"].map(String::from);
	let overlapping_class = compare(R::character_class([('a', 'b'), ('b', 'c')]), &class_corpus);
	assert_eq!(overlapping_class.consuming_positions, 1);
	assert_eq!(overlapping_class.edge_count(), 2);
	assert!(overlapping_class.accepts("b"), "both overlapping ranges include b");
	assert!(!overlapping_class.accepts("ab"), "the class consumes one scalar only");

	let unicode_corpus = ["", "λ", "x", "λx", "λλx"].map(String::from);
	compare(R::sequence([R::range('λ', 'λ'), R::literal("x")]), &unicode_corpus);
}

#[test]
fn thompson_nfa_preserves_empty_and_nullable_language_cases() {
	use Re as R;

	fn check(expression: Re, accepted: &[&str], rejected: &[&str]) {
		let nfa = ThompsonNfa::compile(&expression).expect("bounded expression compiles");
		for &word in accepted {
			assert!(nfa.accepts(word), "expected {word:?} to be accepted by {expression:?}");
		}
		for &word in rejected {
			assert!(!nfa.accepts(word), "expected {word:?} to be rejected by {expression:?}");
		}
	}

	check(R::Never, &[], &["", "a"]);
	check(R::Epsilon, &[""], &["a"]);
	check(R::literal(""), &[""], &["a"]);
	check(R::sequence([]), &[""], &["a"]);
	check(R::alternation([]), &[], &["", "a"]);
	check(R::literal("a").optional(), &["", "a"], &["aa", "b"]);
	check(R::literal("a").zero_or_more(), &["", "a", "aa"], &["b", "ab"]);
	check(R::literal("a").one_or_more(), &["a", "aa"], &["", "b"]);
	check(R::literal("a").optional().zero_or_more(), &["", "a", "aa"], &["b"]);
	check(R::literal("a").optional().one_or_more(), &["", "a", "aa"], &["b"]);

	let mut builder = LexicalSpec::builder();
	builder.emit(R::literal("a").optional(), "NULLABLE");
	assert!(
		matches!(
			GlobalScannerPlan::build_default(&builder.build()),
			Err(crate::lex::error::LexError::Unsupported(_))
		),
		"scanner rules must reject zero-length matches to guarantee progress"
	);
}

#[test]
fn multi_scalar_literal_expands_to_unicode_scalar_transitions() {
	let nfa = ThompsonNfa::compile(&Re::literal("λ界")).unwrap();
	assert_eq!(nfa.consuming_positions, 2);
	assert_eq!(nfa.edge_count(), 2);
	assert!(nfa.accepts("λ界"));
	assert!(!nfa.accepts("λ"));
}

#[test]
fn unsupported_constructs_are_explicit_boundaries_and_reference_scanner_resolves() {
	assert_eq!(
		ThompsonNfa::compile(&Re::reference("piece")).err(),
		Some("named Reference is a resolver boundary")
	);
	assert_eq!(
		ThompsonNfa::compile(&Re::negated_character_class(['a'])).err(),
		Some("negated classes not in bounded slice")
	);
	assert_eq!(
		ThompsonNfa::compile(&Re::character_class([('z', 'a')])).err(),
		Some("reversed character-class range")
	);
	assert_eq!(
		ThompsonNfa::compile(&Re::literal("a").repeat(2, Some(3))).err(),
		Some("general Repeat not in bounded slice")
	);

	let mut builder = LexicalSpec::builder();
	builder.define("piece", Re::literal("ab"));
	builder.emit(Re::sequence([Re::reference("piece"), Re::literal("c")]), "TOKEN");
	let plan = GlobalScannerPlan::build_default(&builder.build()).unwrap();
	assert!(scanner_accepts(&plan, "abc"));
}
