//! Pyglot-owned regular-language expressions.
//!
//! Unlike [`Pattern::Regex`](crate::lex::Pattern::Regex), these expressions are
//! semantic structure rather than regex source text. They are lowered directly
//! to `regex-syntax` HIR, without printing and reparsing a regex.

use std::collections::BTreeMap;

use regex_syntax::hir::{Class, ClassUnicode, ClassUnicodeRange, Hir, Repetition};

use crate::lex::error::{ExpressionOwner, LexError};
use crate::lex::recognizer::Limits;
use crate::lex::spec::{LexicalRuleId, LexicalSpec};

/// One inclusive range of Unicode scalar values in a character class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnicodeScalarRange {
	/// Inclusive lower bound.
	pub start: char,
	/// Inclusive upper bound.
	pub end: char,
}

impl UnicodeScalarRange {
	/// Creates an inclusive range. Reversed ranges are diagnosed when the
	/// specification is compiled, including when they occur in unused definitions.
	pub const fn new(start: char, end: char) -> Self { Self { start, end } }

	/// Creates a range containing one scalar value.
	pub const fn scalar(value: char) -> Self { Self::new(value, value) }
}

impl From<char> for UnicodeScalarRange {
	fn from(value: char) -> Self { Self::scalar(value) }
}

impl From<(char, char)> for UnicodeScalarRange {
	fn from((start, end): (char, char)) -> Self { Self::new(start, end) }
}

/// A native regular-language expression owned by Pyglot.
///
/// `Reference` resolves an exact, case-sensitive semantic definition name in
/// the enclosing [`LexicalSpec`]. Definitions are reusable language fragments;
/// they are not scanner rules, terminals, or backend patterns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegularExpression {
	/// The empty language, which matches no string.
	Never,
	/// The language containing only the empty string.
	Epsilon,
	/// One exact UTF-8 string.
	Literal(String),
	/// One Unicode scalar value from any inclusive range. An empty class is
	/// [`Never`](Self::Never).
	CharacterClass(Vec<UnicodeScalarRange>),
	/// Any Unicode scalar value **not** in the given inclusive ranges. The
	/// complement is taken over the full scalar space `'\0'..='\u{10FFFF}'`. A
	/// negated class whose ranges cover every scalar is empty
	/// ([`Never`](Self::Never)).
	NegatedCharacterClass(Vec<UnicodeScalarRange>),
	/// Concatenation. An empty sequence is [`Epsilon`](Self::Epsilon).
	Sequence(Vec<RegularExpression>),
	/// Union. An empty alternation is [`Never`](Self::Never).
	Alternation(Vec<RegularExpression>),
	/// Zero or one occurrence.
	Optional(Box<RegularExpression>),
	/// Zero or more occurrences.
	ZeroOrMore(Box<RegularExpression>),
	/// One or more occurrences.
	OneOrMore(Box<RegularExpression>),
	/// Between `min` and `max` occurrences (`max = None` is unbounded).
	///
	/// This is the generalized repetition form. The dedicated
	/// [`Optional`](Self::Optional) / [`ZeroOrMore`](Self::ZeroOrMore) /
	/// [`OneOrMore`](Self::OneOrMore) variants cover the common cases; `Repeat`
	/// is required by real bounded repetition need (e.g. JSON
	/// `\u[0-9A-Fa-f]{4}`).
	Repeat { expression: Box<RegularExpression>, min: u32, max: Option<u32> },
	/// An exact, case-sensitive reference to a named lexical definition.
	Reference(String),
}

impl RegularExpression {
	/// Creates an exact literal expression.
	pub fn literal(value: impl Into<String>) -> Self { Self::Literal(value.into()) }

	/// Creates a character class from scalar values and/or inclusive ranges.
	pub fn character_class<I, R>(ranges: I) -> Self
	where
		I: IntoIterator<Item = R>,
		R: Into<UnicodeScalarRange>,
	{
		Self::CharacterClass(ranges.into_iter().map(Into::into).collect())
	}

	/// Creates a character class containing one inclusive range.
	pub fn range(start: char, end: char) -> Self {
		Self::CharacterClass(vec![UnicodeScalarRange::new(start, end)])
	}

	/// Creates a negated character class: any scalar not in the given ranges.
	pub fn negated_character_class<I, R>(ranges: I) -> Self
	where
		I: IntoIterator<Item = R>,
		R: Into<UnicodeScalarRange>,
	{
		Self::NegatedCharacterClass(ranges.into_iter().map(Into::into).collect())
	}

	/// Creates a concatenation.
	pub fn sequence(expressions: impl IntoIterator<Item = Self>) -> Self {
		Self::Sequence(expressions.into_iter().collect())
	}

	/// Creates an alternation.
	pub fn alternation(expressions: impl IntoIterator<Item = Self>) -> Self {
		Self::Alternation(expressions.into_iter().collect())
	}

	/// Creates a named, case-sensitive reference.
	pub fn reference(name: impl Into<String>) -> Self { Self::Reference(name.into()) }

	/// Matches this expression zero or one time.
	pub fn optional(self) -> Self { Self::Optional(Box::new(self)) }

	/// Matches this expression zero or more times.
	pub fn zero_or_more(self) -> Self { Self::ZeroOrMore(Box::new(self)) }

	/// Matches this expression one or more times.
	pub fn one_or_more(self) -> Self { Self::OneOrMore(Box::new(self)) }

	/// Matches this expression between `min` and `max` times (`None` unbounded).
	pub fn repeat(self, min: u32, max: Option<u32>) -> Self {
		Self::Repeat { expression: Box::new(self), min, max }
	}
}

impl Drop for RegularExpression {
	fn drop(&mut self) {
		fn detach_children(expression: &mut RegularExpression, pending: &mut Vec<RegularExpression>) {
			match expression {
				RegularExpression::Sequence(children) | RegularExpression::Alternation(children) => {
					pending.extend(std::mem::take(children));
				}
				RegularExpression::Optional(child)
				| RegularExpression::ZeroOrMore(child)
				| RegularExpression::OneOrMore(child)
				| RegularExpression::Repeat { expression: child, .. } => {
					let child = std::mem::replace(child, Box::new(RegularExpression::Never));
					pending.push(*child);
				}
				_ => {}
			}
		}

		// Programmatic callers can construct a tree deeper than compilation permits.
		// Detach descendants iteratively so rejecting such a tree does not merely
		// defer an unbounded recursive walk to its destructor.
		let mut pending = Vec::new();
		detach_children(self, &mut pending);
		while let Some(mut expression) = pending.pop() {
			detach_children(&mut expression, &mut pending);
		}
	}
}

/// Exact regular-language properties computed from Pyglot structure.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LanguageProperties {
	pub empty: bool,
	pub nullable: bool,
}

/// Resolver and direct HIR lowerer for one specification.
pub(crate) struct RegularResolver<'a> {
	spec: &'a LexicalSpec,
	limits: &'a Limits,
	definitions: BTreeMap<&'a str, usize>,
}

impl<'a> RegularResolver<'a> {
	/// Indexes names, rejects duplicates, and validates every definition. The
	/// latter deliberately includes definitions no scanner rule references.
	pub fn new(spec: &'a LexicalSpec, limits: &'a Limits) -> Result<Self, LexError> {
		let mut definitions: BTreeMap<&str, usize> = BTreeMap::new();
		for (index, definition) in spec.definitions().iter().enumerate() {
			if let Some(&first_index) = definitions.get(definition.name.as_str()) {
				return Err(LexError::DuplicateDefinition {
					name: definition.name.clone(),
					first: spec.definitions()[first_index].id,
					duplicate: definition.id,
				});
			}
			definitions.insert(definition.name.as_str(), index);
		}

		let resolver = Self { spec, limits, definitions };
		for definition in spec.definitions() {
			let owner = ExpressionOwner::Definition(definition.id, definition.name.clone());
			let mut budget = Budget::default();
			let mut chain = vec![definition.name.clone()];
			resolver.lower(&definition.expression, &owner, 1, &mut budget, &mut chain)?;
		}
		Ok(resolver)
	}

	/// Lowers one scanner rule expression and returns its exact structural
	/// language properties alongside the HIR.
	pub fn lower_rule(
		&self,
		rule: LexicalRuleId,
		expression: &RegularExpression,
	) -> Result<(Hir, LanguageProperties), LexError> {
		let provenance = self.spec.rule(rule).and_then(|r| r.provenance.clone());
		let owner = ExpressionOwner::Rule(rule, provenance);
		let mut budget = Budget::default();
		self.lower(expression, &owner, 1, &mut budget, &mut Vec::new())
	}

	fn lower(
		&self,
		expression: &RegularExpression,
		owner: &ExpressionOwner,
		depth: usize,
		budget: &mut Budget,
		chain: &mut Vec<String>,
	) -> Result<(Hir, LanguageProperties), LexError> {
		if depth > self.limits.regular_expression_depth {
			return Err(LexError::ExpressionDepthLimit {
				owner: owner.clone(),
				limit: self.limits.regular_expression_depth,
			});
		}
		budget.consume(1, owner, self.limits.regular_expression_expansion)?;

		let lowered = match expression {
			RegularExpression::Never => {
				(Hir::fail(), LanguageProperties { empty: true, nullable: false })
			}
			RegularExpression::Epsilon => {
				(Hir::empty(), LanguageProperties { empty: false, nullable: true })
			}
			RegularExpression::Literal(literal) => {
				budget.consume(literal.len(), owner, self.limits.regular_expression_expansion)?;
				(
					Hir::literal(literal.as_bytes()),
					LanguageProperties { empty: false, nullable: literal.is_empty() },
				)
			}
			RegularExpression::CharacterClass(ranges)
			| RegularExpression::NegatedCharacterClass(ranges) => {
				budget.consume(ranges.len(), owner, self.limits.regular_expression_expansion)?;
				let mut hir_ranges =
					Vec::with_capacity(ranges.len().min(self.limits.regular_expression_expansion));
				for range in ranges {
					if range.start > range.end {
						return Err(LexError::InvalidCharacterRange {
							owner: owner.clone(),
							start: range.start,
							end: range.end,
						});
					}
					hir_ranges.push(ClassUnicodeRange::new(range.start, range.end));
				}
				let (hir, empty) = match expression {
					RegularExpression::CharacterClass(_) => (hir_ranges, ranges.is_empty()),
					RegularExpression::NegatedCharacterClass(_) => {
						// The complement is taken over the full Unicode scalar
						// space; a negated class is empty only when its authored
						// ranges cover every scalar.
						let complement = complement_unicode(&ClassUnicode::new(hir_ranges));
						let empty = complement.is_empty();
						(complement, empty)
					}
					_ => unreachable!(),
				};
				(
					Hir::class(Class::Unicode(ClassUnicode::new(hir))),
					LanguageProperties { empty, nullable: false },
				)
			}
			RegularExpression::Sequence(expressions) => {
				let mut hirs =
					Vec::with_capacity(expressions.len().min(self.limits.regular_expression_expansion));
				let mut properties = LanguageProperties { empty: false, nullable: true };
				for expression in expressions {
					let (hir, child) = self.lower(expression, owner, depth + 1, budget, chain)?;
					hirs.push(hir);
					properties.empty |= child.empty;
					properties.nullable &= child.nullable;
				}
				let hir = if properties.empty { Hir::fail() } else { Hir::concat(hirs) };
				(hir, properties)
			}
			RegularExpression::Alternation(expressions) => {
				let mut hirs =
					Vec::with_capacity(expressions.len().min(self.limits.regular_expression_expansion));
				let mut properties = LanguageProperties { empty: true, nullable: false };
				for expression in expressions {
					let (hir, child) = self.lower(expression, owner, depth + 1, budget, chain)?;
					if !child.empty {
						hirs.push(hir);
					}
					properties.empty &= child.empty;
					properties.nullable |= child.nullable;
				}
				(Hir::alternation(hirs), properties)
			}
			RegularExpression::Optional(expression) => {
				let (hir, child) = self.lower(expression, owner, depth + 1, budget, chain)?;
				let hir = if child.empty {
					Hir::empty()
				} else {
					Hir::repetition(Repetition { min: 0, max: Some(1), greedy: true, sub: Box::new(hir) })
				};
				(hir, LanguageProperties { empty: false, nullable: true })
			}
			RegularExpression::ZeroOrMore(expression) => {
				let (hir, child) = self.lower(expression, owner, depth + 1, budget, chain)?;
				let hir = if child.empty {
					Hir::empty()
				} else {
					Hir::repetition(Repetition { min: 0, max: None, greedy: true, sub: Box::new(hir) })
				};
				(hir, LanguageProperties { empty: false, nullable: true })
			}
			RegularExpression::OneOrMore(expression) => {
				let (hir, child) = self.lower(expression, owner, depth + 1, budget, chain)?;
				let hir = if child.empty {
					Hir::fail()
				} else {
					Hir::repetition(Repetition { min: 1, max: None, greedy: true, sub: Box::new(hir) })
				};
				(hir, child)
			}
			RegularExpression::Repeat { expression, min, max } => {
				if let Some(max) = max {
					if *min > *max {
						// A reversed repetition interval is malformed (no count
						// lies in [min, max]), analogous to a reversed
						// character-class range. Reject it rather than let the
						// downstream Thompson construction silently compile the
						// bound with accidental behavior.
						return Err(LexError::InvalidRepetitionBounds {
							owner: owner.clone(),
							min: *min,
							max: *max,
						});
					}
				}
				let (child_hir, child) = self.lower(expression, owner, depth + 1, budget, chain)?;
				let (hir, properties) = if child.empty {
					if *min == 0 {
						// `empty{0, n}` matches only the empty string.
						(Hir::empty(), LanguageProperties { empty: false, nullable: true })
					} else {
						// `empty{m, n}` with m > 0 matches nothing.
						(Hir::fail(), LanguageProperties { empty: true, nullable: false })
					}
				} else {
					(
						Hir::repetition(Repetition {
							min: *min,
							max: *max,
							greedy: true,
							sub: Box::new(child_hir),
						}),
						LanguageProperties { empty: false, nullable: *min == 0 },
					)
				};
				(hir, properties)
			}
			RegularExpression::Reference(name) => {
				let Some(&index) = self.definitions.get(name.as_str()) else {
					let mut reference_chain = chain.clone();
					reference_chain.push(name.clone());
					return Err(LexError::UnknownDefinition {
						name: name.clone(),
						owner: owner.clone(),
						chain: reference_chain,
					});
				};
				if let Some(cycle_start) = chain.iter().position(|part| part == name) {
					let mut cycle = chain[cycle_start..].to_vec();
					cycle.push(name.clone());
					return Err(LexError::DefinitionCycle { chain: cycle });
				}
				let definition = &self.spec.definitions()[index];
				chain.push(name.clone());
				let definition_owner = ExpressionOwner::Definition(definition.id, definition.name.clone());
				let result =
					self.lower(&definition.expression, &definition_owner, depth + 1, budget, chain);
				chain.pop();
				result?
			}
		};
		Ok(lowered)
	}
}

/// Computes the complement of a canonical Unicode character class over the full
/// scalar space `'\0'..='\u{10FFFF}'`.
///
/// The input ranges are assumed canonical (sorted, non-overlapping, non-reversed),
/// as produced by [`ClassUnicode::new`]. The complement is a small set of ranges
/// bounded by the number of input intervals, so negated classes compile without
/// enumerating scalar values.
fn complement_unicode(class: &ClassUnicode) -> Vec<ClassUnicodeRange> {
	let mut out = Vec::new();
	let mut next: u32 = '\0' as u32;
	for range in class.ranges() {
		if next < range.start() as u32 {
			let start = char::from_u32(next).expect("valid scalar boundary");
			let end = char::from_u32(range.start() as u32 - 1).expect("valid scalar boundary");
			out.push(ClassUnicodeRange::new(start, end));
		}
		if range.end() == '\u{10FFFF}' {
			return out;
		}
		next = range.end() as u32 + 1;
	}
	let start = char::from_u32(next).expect("valid scalar boundary");
	out.push(ClassUnicodeRange::new(start, '\u{10FFFF}'));
	out
}

#[derive(Default)]
struct Budget {
	expansion: usize,
}

impl Budget {
	fn consume(
		&mut self,
		amount: usize,
		owner: &ExpressionOwner,
		limit: usize,
	) -> Result<(), LexError> {
		let Some(expansion) = self.expansion.checked_add(amount) else {
			return Err(LexError::ExpressionExpansionLimit { owner: owner.clone(), limit });
		};
		if expansion > limit {
			return Err(LexError::ExpressionExpansionLimit { owner: owner.clone(), limit });
		}
		self.expansion = expansion;
		Ok(())
	}
}
