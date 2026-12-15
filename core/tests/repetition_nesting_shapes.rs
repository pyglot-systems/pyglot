//! Repetition nesting in authored lexical patterns: which words each shape accepts.
//!
//! A repetition whose operand is itself a repetition, or whose operand can match nothing at
//! all, is the family of shapes where a construction that expands one operator at a time can
//! lose the path that skips the operand entirely. That failure is not visible from a
//! description of the automaton, so each shape here is pinned by the words it must accept and
//! the words it must reject.
//!
//! Two authoring routes are checked against the same word tables: the authored `.lex` regex
//! spelling, which reaches the expression model through the lexer-source parser and its
//! lowering, and a hand-written [`RegularExpression`] tree. The routes share the backend but
//! not the front of the pipeline, so agreement between them and with the tables constrains the
//! parser, the lowering and the backend together. The tables state language membership as the
//! shapes are defined: `(?:R)*` admits zero iterations of `R` whatever `R` is, `(?:R)+` demands
//! at least one, and a counted repetition admits exactly the stated multiplicity per iteration.

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec, RegularExpression};
use pyglot::pilot::types::{NoTokenCause, TokenSource};
use pyglot::syntax::lexer::parse;

/// One nesting shape: its authored regex spelling, the same language as a hand-written
/// expression tree, and the words the resulting language accepts and rejects.
struct Shape {
	name: &'static str,
	spellings: &'static str,
	native: fn() -> RegularExpression,
	accepted: &'static [&'static str],
	rejected: &'static [&'static str],
}

fn digit() -> RegularExpression { RegularExpression::character_class([('0', '9')]) }

fn scalar(value: char) -> RegularExpression { RegularExpression::literal(value.to_string()) }

/// A group body made of `first` followed by `second`.
fn body(first: RegularExpression, second: RegularExpression) -> RegularExpression {
	RegularExpression::sequence([first, second])
}

fn shapes() -> Vec<Shape> {
	let v = vec![
		// Star over a group whose body *begins* with a one-or-more: the shape reported as
		// unable to match zero iterations. The body is not nullable, so every iteration
		// consumes, and zero iterations is the empty word.
		Shape {
			name: "star_plus_first",
			spellings: "p(?:_+q)*",
			native: || {
				RegularExpression::sequence([
					scalar('p'),
					body(scalar('_').one_or_more(), scalar('q')).zero_or_more(),
				])
			},
			accepted: &["p", "p_q", "p__q", "p_q_q", "p_q__q"],
			rejected: &["pq", "p_", "p_q_", "pq_q"],
		},
		// The same shape with a body that can begin without consuming the separator.
		Shape {
			name: "star_optional_first",
			spellings: "o(?:_?q)*",
			native: || {
				RegularExpression::sequence([
					scalar('o'),
					body(scalar('_').optional(), scalar('q')).zero_or_more(),
				])
			},
			accepted: &["o", "oq", "o_q", "oqq", "o_q_q", "o_qq"],
			rejected: &["o__q", "o_"],
		},
		// Star over a group whose body begins with a counted repetition.
		Shape {
			name: "star_counted_first",
			spellings: "c(?:_{1,3}q)*",
			native: || {
				RegularExpression::sequence([
					scalar('c'),
					body(scalar('_').repeat(1, Some(3)), scalar('q')).zero_or_more(),
				])
			},
			accepted: &["c", "c_q", "c__q", "c___q", "c_q__q", "c___q_q"],
			rejected: &["cq", "c____q"],
		},
		// Star over a group whose body begins with another star.
		Shape {
			name: "star_star_first",
			spellings: "s(?:_*q)*",
			native: || {
				RegularExpression::sequence([
					scalar('s'),
					body(scalar('_').zero_or_more(), scalar('q')).zero_or_more(),
				])
			},
			accepted: &["s", "sq", "s_q", "s__q", "sqq"],
			rejected: &["s_q_sq", "s_"],
		},
		// Counted repetition with a zero minimum inside the star: `{0,2}` can itself match
		// nothing, so the group body is nullable and the star's iterations need not consume.
		Shape {
			name: "star_counted_zero_minimum_first",
			spellings: "z(?:_{0,2}q)*",
			native: || {
				RegularExpression::sequence([
					scalar('z'),
					body(scalar('_').repeat(0, Some(2)), scalar('q')).zero_or_more(),
				])
			},
			accepted: &["z", "zq", "z_q", "z__q", "zq_q", "z_qq"],
			rejected: &["z___q"],
		},
		// A repetition whose whole operand is a repetition, with no companion element.
		Shape {
			name: "star_plus_operand_alone",
			spellings: "m(?:_+)*",
			native: || {
				RegularExpression::sequence([scalar('m'), scalar('_').one_or_more().zero_or_more()])
			},
			accepted: &["m", "m_", "m__"],
			rejected: &["m_q", "mq"],
		},
		Shape {
			name: "star_counted_operand_alone",
			spellings: "r(?:_{2,4})*",
			native: || {
				RegularExpression::sequence([scalar('r'), scalar('_').repeat(2, Some(4)).zero_or_more()])
			},
			accepted: &["r", "r__", "r___", "r____", "r_____"],
			rejected: &["r_", "r__q"],
		},
		// One-or-more over the same bodies: the difference between `*` and `+` is exactly the
		// zero-iteration word, so these are the control for the shapes above.
		Shape {
			name: "plus_plus_first",
			spellings: "g(?:_+q)+",
			native: || {
				RegularExpression::sequence([
					scalar('g'),
					body(scalar('_').one_or_more(), scalar('q')).one_or_more(),
				])
			},
			accepted: &["g_q", "g_q_q"],
			rejected: &["g", "gq"],
		},
		Shape {
			name: "plus_counted_first",
			spellings: "h(?:_{1,2})+q",
			native: || {
				RegularExpression::sequence([
					scalar('h'),
					scalar('_').repeat(1, Some(2)).one_or_more(),
					scalar('q'),
				])
			},
			accepted: &["h_q", "h__q", "h___q"],
			rejected: &["hq", "h__"],
		},
		// The inner repetition is *not* first in the body: the boundary of the reported class,
		// pinned so that a future construction cannot satisfy the first-element cases alone.
		Shape {
			name: "star_plus_last",
			spellings: "n(?:q_+)*",
			native: || {
				RegularExpression::sequence([
					scalar('n'),
					body(scalar('q'), scalar('_').one_or_more()).zero_or_more(),
				])
			},
			accepted: &["n", "nq_", "nq__", "nq__q_", "nq_q_"],
			rejected: &["nq", "nq_q"],
		},
		Shape {
			name: "star_counted_last",
			spellings: "t(?:q_{1,2})*",
			native: || {
				RegularExpression::sequence([
					scalar('t'),
					body(scalar('q'), scalar('_').repeat(1, Some(2))).zero_or_more(),
				])
			},
			accepted: &["t", "tq_", "tq__", "tq__q_"],
			rejected: &["tq", "tq___"],
		},
		// One-or-more over a group whose body begins with a one-or-more over a class.
		Shape {
			name: "plus_plus_first_class",
			spellings: "k(?:[0-9]+[x])+",
			native: || {
				RegularExpression::sequence([
					scalar('k'),
					body(digit().one_or_more(), scalar('x')).one_or_more(),
				])
			},
			accepted: &["k1x", "k12x", "k123x", "k1x2x"],
			rejected: &["k", "kx"],
		},
		// A digit followed by groups that each begin with a separator. Adjacent digits are not
		// in this language: after the first digit every further digit must be preceded by at
		// least one separator, so `123` is not one word here however it is quantified.
		Shape {
			name: "digit_then_plus_separated_digit",
			spellings: "f[0-9](?:_+[0-9])*",
			native: || {
				RegularExpression::sequence([
					scalar('f'),
					digit(),
					body(scalar('_').one_or_more(), digit()).zero_or_more(),
				])
			},
			accepted: &["f1", "f1_2", "f1_2_3", "f1__2"],
			rejected: &["f", "f12", "f123", "f1_"],
		},
		Shape {
			name: "digit_then_counted_separated_digit",
			spellings: "e[0-9](?:_{1,3}[0-9])*",
			native: || {
				RegularExpression::sequence([
					scalar('e'),
					digit(),
					body(scalar('_').repeat(1, Some(3)), digit()).zero_or_more(),
				])
			},
			accepted: &["e1", "e1_2", "e1__2___3"],
			rejected: &["e12", "e1____2", "e1_"],
		},
		// The three digit-run shapes side by side. Only the middle one is a digit *run*: a
		// leading `+` on the digit class, or an optional separator, is what admits adjacent
		// digits; a mandatory separator inside the star does not.
		Shape {
			name: "one_digit_then_mandatory_separated_digits",
			spellings: "[0-9](?:_{1,3}[0-9])*",
			native: || {
				RegularExpression::sequence([
					digit(),
					body(scalar('_').repeat(1, Some(3)), digit()).zero_or_more(),
				])
			},
			accepted: &["1", "1_2", "1__2___3"],
			rejected: &["12", "123", "1____2", "1_"],
		},
		Shape {
			name: "digit_run_with_repeated_separators",
			spellings: "[0-9]+(?:_{1,3}[0-9]+)*",
			native: || {
				RegularExpression::sequence([
					digit().one_or_more(),
					body(scalar('_').repeat(1, Some(3)), digit().one_or_more()).zero_or_more(),
				])
			},
			accepted: &["1", "12", "123", "1_2", "1__2___3", "1_2__3"],
			rejected: &["1____2", "1_"],
		},
		Shape {
			name: "digit_run_with_single_separators",
			spellings: "[0-9](?:_?[0-9])*",
			native: || {
				RegularExpression::sequence([digit(), body(scalar('_').optional(), digit()).zero_or_more()])
			},
			accepted: &["1", "12", "123", "1_2"],
			rejected: &["1__2", "1_"],
		},
		// Repetition of an operand that can itself match nothing. Each iteration may consume
		// nothing, so the enclosing sequence must still reach the rest of the token.
		Shape {
			name: "star_of_nullable_operand",
			spellings: "a(?:x*)*",
			native: || {
				RegularExpression::sequence([scalar('a'), scalar('x').zero_or_more().zero_or_more()])
			},
			accepted: &["a", "ax", "axx"],
			rejected: &["axy", "axbx"],
		},
		Shape {
			name: "plus_of_nullable_operand",
			spellings: "a(?:x*)+",
			native: || {
				RegularExpression::sequence([scalar('a'), scalar('x').zero_or_more().one_or_more()])
			},
			accepted: &["a", "ax", "axx"],
			rejected: &["axy", "axbx"],
		},
		Shape {
			name: "plus_of_optional_operand",
			spellings: "a(?:x?)+",
			native: || RegularExpression::sequence([scalar('a'), scalar('x').optional().one_or_more()]),
			accepted: &["a", "ax", "axx"],
			rejected: &["axy", "axbx"],
		},
		Shape {
			name: "plus_of_counted_zero_minimum",
			spellings: "a(?:x{0,2})+",
			native: || {
				RegularExpression::sequence([scalar('a'), scalar('x').repeat(0, Some(2)).one_or_more()])
			},
			accepted: &["a", "ax", "axx", "axxxx"],
			rejected: &["axy"],
		},
		// A counted repetition with a minimum above one over a nullable operand, followed by a
		// mandatory scalar: every iteration may be empty and the token still has to close. The
		// capacity is the product of the two counts, so up to six `x` are admitted and seven are
		// not, and the closing `y` is required whatever the iterations consumed.
		Shape {
			name: "counted_at_least_two_of_nullable_operand",
			spellings: "a(?:x{0,2}){2,3}y",
			native: || {
				RegularExpression::sequence([
					scalar('a'),
					scalar('x').repeat(0, Some(2)).repeat(2, Some(3)),
					scalar('y'),
				])
			},
			accepted: &["ay", "axy", "axxy", "axxxy", "axxxxy", "axxxxxxy"],
			rejected: &["axxx", "axxxxxxxy"],
		},
		// The empty iteration is mid-token: the skipped path is between two mandatory scalars.
		Shape {
			name: "nullable_operand_between_literals",
			spellings: "b(?:x*)*c",
			native: || {
				RegularExpression::sequence([
					scalar('b'),
					scalar('x').zero_or_more().zero_or_more(),
					scalar('c'),
				])
			},
			accepted: &["bc", "bxc", "bxxc"],
			rejected: &["bx", "bxcxc"],
		},
		// The only accepting branch of the rest of the pattern needs the skipped path, so a
		// construction that forces the operand to consume can never reach the closing `d`.
		Shape {
			name: "nullable_operand_before_a_required_scalar",
			spellings: "b(?:x*)*xd",
			native: || {
				RegularExpression::sequence([
					scalar('b'),
					scalar('x').zero_or_more().zero_or_more(),
					scalar('x'),
					scalar('d'),
				])
			},
			accepted: &["bxd", "bxxd", "bxxxxd"],
			rejected: &["bd", "bxx"],
		},
	];
	v
}

fn shape(name: &str) -> Shape {
	shapes().into_iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no shape named {name}"))
}

/// The plan for one shape authored as a single-rule `.lex` source.
fn authored_plan(shape: &Shape) -> GlobalScannerPlan {
	let source = format!("TOKEN = /{}/\n", shape.spellings);
	let spec = parse(&source).unwrap_or_else(|error| {
		panic!("{}: authored spelling `{}` must parse: {error:?}", shape.name, shape.spellings)
	});
	GlobalScannerPlan::build_default(&spec)
		.unwrap_or_else(|error| panic!("{}: plan build failed: {error:?}", shape.name))
}

/// The plan for the same shape as a hand-written expression tree.
fn native_plan(shape: &Shape) -> GlobalScannerPlan {
	let mut builder = LexicalSpec::builder();
	builder.emit((shape.native)(), "TOKEN");
	let spec = builder.build();
	GlobalScannerPlan::build_default(&spec)
		.unwrap_or_else(|error| panic!("{}: plan build failed: {error:?}", shape.name))
}

/// Every token of `source` as `(lexeme, start, end)` and whether the scan stopped at the end
/// of input rather than at a position where no rule applies.
fn scan(plan: &GlobalScannerPlan, source: &str) -> (Vec<(String, usize, usize)>, bool) {
	let mut scanner = GlobalScanner::new(source, plan);
	let mut tokens = Vec::new();
	while scanner.peek().is_some() {
		let span = scanner.token_span().expect("a token was peeked");
		tokens.push((
			scanner.current_lexeme().expect("a peeked token has a lexeme").to_string(),
			span.start,
			span.end,
		));
		scanner.bump();
	}
	(tokens, matches!(scanner.no_token_cause(), NoTokenCause::EndOfInput))
}

fn assert_accepted(plan: &GlobalScannerPlan, shape: &Shape, word: &str) {
	let (tokens, at_end) = scan(plan, word);
	assert_eq!(
		tokens,
		vec![(word.to_string(), 0, word.len())],
		"{}: `{word}` must be one token spanning the whole word",
		shape.name
	);
	assert!(at_end, "{}: `{word}` must scan to end of input", shape.name);
}

fn assert_rejected(plan: &GlobalScannerPlan, shape: &Shape, word: &str) {
	let whole_word = vec![(word.to_string(), 0, word.len())];
	let (tokens, _) = scan(plan, word);
	assert_ne!(
		tokens, whole_word,
		"{}: `{word}` must not be a single token for the whole input",
		shape.name
	);
}

#[test]
fn the_authored_regex_spelling_accepts_exactly_the_pinned_words() {
	for shape in shapes() {
		let plan = authored_plan(&shape);
		for word in shape.accepted {
			assert_accepted(&plan, &shape, word);
		}
		for word in shape.rejected {
			assert_rejected(&plan, &shape, word);
		}
	}
}

#[test]
fn the_hand_written_expression_tree_accepts_exactly_the_pinned_words() {
	for shape in shapes() {
		let plan = native_plan(&shape);
		for word in shape.accepted {
			assert_accepted(&plan, &shape, word);
		}
		for word in shape.rejected {
			assert_rejected(&plan, &shape, word);
		}
	}
}

#[test]
fn both_authoring_routes_produce_the_same_tokens_for_every_pinned_word() {
	for shape in shapes() {
		let authored = authored_plan(&shape);
		let native = native_plan(&shape);
		for word in shape.accepted.iter().chain(shape.rejected) {
			assert_eq!(
				scan(&authored, word),
				scan(&native, word),
				"{}: routes disagree for `{word}`",
				shape.name
			);
		}
	}
}

#[test]
fn a_star_over_a_group_admits_zero_iterations_whatever_the_group_body_is() {
	// The zero-iteration word of each starred shape: the word in which the group contributes
	// nothing. A starred group admits it whether the body begins with a one-or-more, a counted
	// repetition, another star, an optional, or nothing but the repetition itself.
	for (name, zero_iteration_word) in [
		("star_plus_first", "p"),
		("star_optional_first", "o"),
		("star_counted_first", "c"),
		("star_star_first", "s"),
		("star_counted_zero_minimum_first", "z"),
		("star_plus_operand_alone", "m"),
		("star_counted_operand_alone", "r"),
		("digit_then_plus_separated_digit", "f1"),
		("digit_then_counted_separated_digit", "e1"),
		("one_digit_then_mandatory_separated_digits", "1"),
		("star_plus_last", "n"),
		("star_counted_last", "t"),
	] {
		let shape = shape(name);
		assert_accepted(&authored_plan(&shape), &shape, zero_iteration_word);
		assert_accepted(&native_plan(&shape), &shape, zero_iteration_word);
	}
}

#[test]
fn a_one_or_more_over_the_same_groups_demands_one_iteration() {
	// The control for the test above: the same bodies under `+` refuse the word that `*`
	// admits, so the admitted words are the quantifier's doing and not an accident of shape.
	for (name, refused_word) in
		[("plus_plus_first", "g"), ("plus_counted_first", "hq"), ("plus_plus_first_class", "k")]
	{
		let shape = shape(name);
		assert_rejected(&authored_plan(&shape), &shape, refused_word);
		assert_rejected(&native_plan(&shape), &shape, refused_word);
	}
}

#[test]
fn a_digit_separator_group_needs_its_separator_unless_the_star_takes_no_iteration() {
	// `1_2_3` iterates the separator group; `123` cannot, because a group that begins with a
	// mandatory separator refuses to start at a digit. A digit run therefore needs the
	// repetition on the digits, not on the separator.
	let mandatory = shape("one_digit_then_mandatory_separated_digits");
	let run = shape("digit_run_with_repeated_separators");
	let optional_separator = shape("digit_run_with_single_separators");
	for plan in [authored_plan(&mandatory), native_plan(&mandatory)] {
		assert_accepted(&plan, &mandatory, "1");
		assert_accepted(&plan, &mandatory, "1__2___3");
		assert_rejected(&plan, &mandatory, "123");
	}
	for plan in [authored_plan(&run), native_plan(&run)] {
		assert_accepted(&plan, &run, "123");
		assert_accepted(&plan, &run, "1__2___3");
		assert_rejected(&plan, &run, "1____2");
	}
	for plan in [authored_plan(&optional_separator), native_plan(&optional_separator)] {
		assert_accepted(&plan, &optional_separator, "123");
		assert_rejected(&plan, &optional_separator, "1__2");
	}
}

#[test]
fn an_unmatched_tail_after_the_star_leaves_the_shorter_token_and_a_failure() {
	// `f123` is not a word of `f[0-9](?:_+[0-9])*`, and the scanner does not reject the input
	// wholesale: it emits the maximal token `f1` and then reports that no rule applies at the
	// `2`. The partial token is the evidence that the star took its empty iteration and the
	// scan then stopped, rather than the repetition being unable to yield zero iterations.
	let shape = shape("digit_then_plus_separated_digit");
	for plan in [authored_plan(&shape), native_plan(&shape)] {
		let (tokens, at_end) = scan(&plan, "f123");
		assert_eq!(tokens, vec![("f1".to_string(), 0, 2)]);
		assert!(!at_end, "the scan must stop at the unconsumed tail");
		let failure = {
			let mut scanner = GlobalScanner::new("f123", &plan);
			scanner.peek();
			scanner.bump();
			scanner.peek();
			scanner.no_token_cause()
		};
		assert!(
			matches!(failure, NoTokenCause::LexicalFailure { span } if span.is_some()),
			"the tail must be reported as a lexical failure: {failure:?}"
		);
	}
}
