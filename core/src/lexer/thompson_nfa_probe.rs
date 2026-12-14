//! Test-only Thompson epsilon-NFA over public lexical semantic expressions.
//!
//! Consuming-position counts and NFA state IDs are synthetic construction
//! coordinates; positions are not first/last/follow states. This is a bounded
//! independent lexical-language oracle, not evidence for source provenance or
//! shared grammar construction. References and unsupported forms are rejected
//! rather than reimplementing resolver or backend semantics.

use crate::lexer::GlobalScanner;
use crate::lexer::plan::GlobalScannerPlan;
use crate::lexer::regular::RegularExpression as Re;
use crate::lexer::spec::LexicalSpec;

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
	/// Unrolling a count allocates one fragment per copy, and the probe is an oracle
	/// over small witnesses, so a count beyond this is refused instead of built. A real
	/// rule cannot reach it: the backend automaton's size limit refuses an enormous
	/// bound during plan construction, before any expression reaches this probe.
	const MAX_UNROLLED_COPIES: u32 = 64;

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
				return Err("unicode property classes must be resolved before probing");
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
			Re::Repeat { expression, min, max } => {
				// A count states *multiplicity*, so the independent model states it the
				// same way: `min` mandatory copies of the operand, then `max - min`
				// copies that may each be skipped, or one Kleene copy when the upper
				// bound is left open. Each copy is its own fragment — nothing is folded
				// into a loop or shared between copies — which is what makes this a second
				// reading of the authored count rather than a restatement of how the
				// backend expands it. A reversed interval denotes the empty language, so
				// it is refused here as a boundary the plan already reports better.
				let extra = match *max {
					Some(upper) if upper < *min => return Err("reversed repetition bounds"),
					Some(upper) => upper - *min,
					None => 1,
				};
				if min.saturating_add(extra) > Self::MAX_UNROLLED_COPIES {
					return Err("count beyond the unrolling cap of the bounded slice");
				}
				let mut pieces: Vec<Re> = Vec::new();
				for _ in 0..*min {
					pieces.push((**expression).clone());
				}
				match *max {
					Some(upper) => {
						for _ in *min..upper {
							pieces.push((**expression).clone().optional());
						}
					}
					None => pieces.push((**expression).clone().zero_or_more()),
				}
				let (a, b) = self.fragment(&Re::Sequence(pieces))?;
				self.states[start].epsilon.push(a);
				self.states[b].epsilon.push(end);
			}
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
			Err(crate::lexer::error::LexError::Unsupported(_))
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
		ThompsonNfa::compile(&Re::literal("a").repeat(2, Some(1))).err(),
		Some("reversed repetition bounds")
	);
	assert_eq!(
		ThompsonNfa::compile(&Re::literal("a").repeat(65, Some(65))).err(),
		Some("count beyond the unrolling cap of the bounded slice")
	);

	let mut builder = LexicalSpec::builder();
	builder.define("piece", Re::literal("ab"));
	builder.emit(Re::sequence([Re::reference("piece"), Re::literal("c")]), "TOKEN");
	let plan = GlobalScannerPlan::build_default(&builder.build()).unwrap();
	assert!(scanner_accepts(&plan, "abc"));
}

#[test]
fn a_counted_repetition_unrolls_to_the_stated_number_of_copies() {
	// Multiplicity is the property a count states, and it is what the probe can assert
	// about size: consuming positions grow with the count, where `?`/`*`/`+` each
	// contribute one however many times the input repeats the operand. The production
	// automaton's state count is not observable through any public API, so no state
	// count is claimed here.
	let exact = ThompsonNfa::compile(&Re::literal("a").repeat(3, Some(3))).unwrap();
	assert_eq!(exact.consuming_positions, 3, "three mandatory copies, three consuming positions");
	assert!(exact.accepts("aaa"));
	assert!(!exact.accepts("aa"), "one copy short of the lower bound");
	assert!(!exact.accepts("aaaa"), "one copy over the upper bound");
	let open = ThompsonNfa::compile(&Re::literal("a").repeat(2, None)).unwrap();
	assert_eq!(open.consuming_positions, 3, "two mandatory copies plus one unbounded copy");
	assert!(open.accepts("aaaaaaaaaa"));
	assert!(!open.accepts("a"), "the lower bound survives the open upper bound");
}

#[test]
fn counted_repetition_agrees_with_the_compiled_scanner_over_small_words() {
	// Differential evidence for the operator: the probe builds a count by concatenating
	// separate copies while the backend builds it through its own expansion, so
	// agreement over every word of a small alphabet is not two readings of one
	// construction. Each expression keeps a required literal behind the count so plan
	// construction does not refuse the rule as zero-length.
	let cases = [
		Re::literal("a").repeat(2, Some(3)),
		Re::sequence([Re::literal("a").repeat(1, Some(2)), Re::literal("b")]),
		Re::sequence([Re::literal("ab").repeat(1, Some(2)), Re::literal("c")]),
		Re::sequence([Re::literal("a").repeat(2, None), Re::literal("b")]),
	];
	for expression in cases {
		let nfa = ThompsonNfa::compile(&expression).unwrap();
		let mut builder = LexicalSpec::builder();
		builder.emit(expression, "TOKEN");
		let plan = GlobalScannerPlan::build_default(&builder.build()).unwrap();
		for word in bounded_words(&['a', 'b'], 6) {
			assert_eq!(nfa.accepts(&word), scanner_accepts(&plan, &word), "{word}");
		}
	}
}

#[test]
fn nested_repetition_agrees_with_the_compiled_scanner_over_small_words() {
	// The cases above place a count beside a literal or at the top level. Nesting is the
	// different exposure: a repetition whose operand is itself a repetition forces the
	// construction to keep the path that skips the operand while the operand's own repetition
	// stays live behind it, which is where an expansion that handles one operator at a time can
	// drop an iteration. Repetition of an operand that can match nothing is the other half:
	// every iteration may consume nothing, so the enclosing sequence has to remain reachable
	// through the loop. Each expression keeps a required literal so neither side can settle the
	// question by refusing the rule as zero-length.
	let corpus = bounded_words(&['a', 'x', 'y'], 4);
	let cases = [
		// Star over a group whose body begins with a one-or-more.
		Re::sequence([
			Re::literal("a"),
			Re::sequence([Re::literal("x").one_or_more(), Re::literal("y")]).zero_or_more(),
		]),
		// Star whose whole operand is a one-or-more.
		Re::sequence([Re::literal("a"), Re::literal("x").one_or_more().zero_or_more()]),
		// One-or-more over a group whose body begins with a counted repetition.
		Re::sequence([
			Re::literal("a"),
			Re::sequence([Re::literal("x").repeat(1, Some(3)), Re::literal("y")]).one_or_more(),
		]),
		// Counted repetition over a nullable operand, behind a required closer.
		Re::sequence([
			Re::literal("a"),
			Re::literal("x").repeat(0, Some(2)).repeat(2, Some(3)),
			Re::literal("y"),
		]),
		// Star and one-or-more over a nullable operand between required scalars.
		Re::sequence([
			Re::literal("a"),
			Re::literal("x").zero_or_more().zero_or_more(),
			Re::literal("y"),
		]),
		Re::sequence([
			Re::literal("a"),
			Re::literal("x").zero_or_more().one_or_more(),
			Re::literal("y"),
		]),
		// The inner repetition is not first in the body.
		Re::sequence([
			Re::literal("a"),
			Re::sequence([Re::literal("y"), Re::literal("x").one_or_more()]).zero_or_more(),
		]),
	];
	for expression in cases {
		compare(expression, &corpus);
	}
}
