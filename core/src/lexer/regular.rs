//! Pyglot-owned regular-language expressions.
//!
//! Unlike [`Pattern::Regex`](crate::lexer::Pattern::Regex), these expressions are
//! semantic structure rather than regex source text. They are lowered directly
//! to `regex-syntax` HIR, without printing and reparsing a regex.

use std::collections::BTreeMap;

use regex_syntax::hir::{Class, ClassUnicode, ClassUnicodeRange, Hir, Repetition};

use crate::lexer::error::{ExpressionOwner, LexError};
use crate::lexer::recognizer::Limits;
use crate::lexer::spec::{LexicalRuleId, LexicalSpec};

/// One inclusive range of Unicode scalar values in a character class.
///
/// `PartialOrd`/`Ord` give ranges a total order for canonical machine ordering
/// (for example the shared component stage's transition order); ordering carries
/// no lexical semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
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

/// A named set of Unicode scalar values, identified by Unicode property rather
/// than by an authored range list.
///
/// This is a *language* datum, not a regex spelling: it names the set of scalars
/// that carry a Unicode property, exactly as UAX#44 defines it, and the authored
/// notation (`\p{…}` / `\P{…}` inside a lexer-source class) is only one way to
/// construct it. Two authored forms are distinct:
///
/// * `name` only — a property whose value *is* the set: a binary property such as
///   `XID_Start`, or, by the UTS#18 §1.2 exception that Pyglot follows, a
///   general-category value (`L`, `Nd`, `Mn`, `Zs`, …) or a script value
///   (`Greek`). Which of these it is, is decided by the Unicode property tables
///   at resolution, not by an authored taxonomy.
/// * `name` + `value` — a property-value query such as `General_Category=L` or
///   `Script=Greek`. Only properties Unicode actually assigns values to resolve;
///   an unknown property or value is rejected at plan time.
///
/// Identity is the normalized property name (and value), so `\p{L}` and
/// `\p{General_Category=Letter}` denote the same set while remaining separately
/// attributable authored occurrences in the source layer.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnicodePropertyQuery {
	/// Property name (`XID_Start`) or property-name half of a value query
	/// (`General_Category`).
	pub name: String,
	/// Optional property value (`L` for `General_Category=L`). `None` selects the
	/// property named by `name` directly.
	pub value: Option<String>,
}

impl UnicodePropertyQuery {
	/// Creates a direct property query (`\p{Name}`).
	pub fn property(name: impl Into<String>) -> Self { Self { name: name.into(), value: None } }

	/// Creates a property-value query (`\p{Name=Value}`).
	pub fn value(name: impl Into<String>, value: impl Into<String>) -> Self {
		Self { name: name.into(), value: Some(value.into()) }
	}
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
	/// One Unicode scalar value whose Unicode property matches `query` (or, when
	/// `negated`, does not match it).
	///
	/// This variant keeps the *authored* semantics — "a scalar with this Unicode
	/// property" — instead of an expanded range list. The property tables are read
	/// once per distinct query during compilation and the resulting ranges are then
	/// handled exactly like an authored class, so scalar semantics are never
	/// reinterpreted as byte semantics: the expansion is a set of scalar values,
	/// and the recognizer matches UTF-8 encoded scalars.
	UnicodeProperty { query: UnicodePropertyQuery, negated: bool },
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

	/// Creates the class of scalars carrying the named Unicode property.
	pub fn unicode_property(query: UnicodePropertyQuery) -> Self {
		Self::UnicodeProperty { query, negated: false }
	}

	/// Creates the class of scalars **not** carrying the named Unicode property.
	pub fn negated_unicode_property(query: UnicodePropertyQuery) -> Self {
		Self::UnicodeProperty { query, negated: true }
	}

	/// Matches this expression zero or one time.
	pub fn optional(self) -> Self { Self::Optional(Box::new(self)) }

	/// Matches this expression zero or more times.
	pub fn zero_or_more(self) -> Self { Self::ZeroOrMore(Box::new(self)) }

	/// Matches this expression one or more times.
	pub fn one_or_more(self) -> Self { Self::OneOrMore(Box::new(self)) }

	/// Matches this expression between `min` and `max` times (`None` unbounded).
	///
	/// A count stays a count. It is never rewritten into `min` copies followed by
	/// optional copies: the two denote the same language but not the same authored
	/// expression, and the routes that price or label positions need that difference.
	/// The position algebra instantiates the copies, attributes each generated
	/// position to its authored origin, and charges the run one structural boundary
	/// per copy beyond the first (`component::derive_node`); the authored lexical
	/// stage refuses counts at its own staging boundary rather than pricing them
	/// here.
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
	/// Expanded Unicode property sets, interned by property query. One entry per
	/// distinct set regardless of how many occurrences or rules use it.
	properties: std::cell::RefCell<BTreeMap<UnicodePropertyQuery, Vec<UnicodeScalarRange>>>,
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

		let resolver = Self { spec, limits, definitions, properties: Default::default() };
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

	/// Resolves one named Unicode property set to inclusive scalar ranges.
	///
	/// The property tables are the pinned Unicode data already present through the
	/// backend's syntax crate; Pyglot adds no property tables of its own and no
	/// authored spelling beyond the property itself. An unknown property or value is
	/// a malformed specification ([`LexError::UnknownUnicodeProperty`]), never an
	/// empty class, so a typo cannot silently widen or narrow a token's language.
	fn resolve_property(
		&self,
		query: &UnicodePropertyQuery,
		owner: &ExpressionOwner,
	) -> Result<Vec<UnicodeScalarRange>, LexError> {
		if let Some(cached) = self.properties.borrow().get(query) {
			return Ok(cached.clone());
		}
		// The property set is read through the pinned syntax crate by parsing a
		// synthesized pattern that is exactly one property atom, because that crate
		// exposes its Unicode tables only behind its parser. The name alphabet is
		// validated here (the frontend restricts it identically) so the synthesized
		// text cannot be anything but a property atom: no operator, no group, and no
		// way for a property name to influence the pattern around it. This is an
		// implementation detail behind a semantic datum, not a regex authoring path.
		let valid_name = |name: &str| {
			!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
		};
		let name_ok = valid_name(&query.name) && query.value.as_deref().is_none_or(valid_name);
		let spelling = match &query.value {
			Some(value) if name_ok => format!("\\p{{{}={}}}", query.name, value),
			None if name_ok => format!("\\p{{{}}}", query.name),
			_ => {
				return Err(LexError::UnknownUnicodeProperty {
					owner: owner.clone(),
					query: query.clone(),
				});
			}
		};
		let hir = regex_syntax::parse(&spelling).map_err(|_| LexError::UnknownUnicodeProperty {
			owner: owner.clone(),
			query: query.clone(),
		})?;
		let ranges: Vec<UnicodeScalarRange> = match hir.kind() {
			regex_syntax::hir::HirKind::Class(regex_syntax::hir::Class::Unicode(class)) => class
				.ranges()
				.iter()
				.map(|range| UnicodeScalarRange::new(range.start(), range.end()))
				.collect(),
			// A property atom always lowers to a Unicode class; anything else would
			// mean the tables changed shape under us, which is a hard error rather
			// than a silently empty class.
			_ => {
				return Err(LexError::UnknownUnicodeProperty {
					owner: owner.clone(),
					query: query.clone(),
				});
			}
		};
		self.properties.borrow_mut().insert(query.clone(), ranges.clone());
		Ok(ranges)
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
						// ranges cover every scalar. Use the HIR class operation so
						// complement boundaries skip the non-scalar surrogate interval.
						let mut complement = ClassUnicode::new(hir_ranges);
						complement.negate();
						let ranges = complement.ranges().to_vec();
						let empty = ranges.is_empty();
						(ranges, empty)
					}
					_ => unreachable!(),
				};
				(
					Hir::class(Class::Unicode(ClassUnicode::new(hir))),
					LanguageProperties { empty, nullable: false },
				)
			}
			RegularExpression::UnicodeProperty { query, negated } => {
				// Property expansion is a table lookup over the Unicode scalar
				// space, cached per distinct query: one authored `\p{…}` occurrence
				// and one reused fragment occurrence of the same set must not each
				// pay for the table, and must produce identical ranges. The result is
				// charged to the expansion budget like any other class, because the
				// compiled HIR carries every range.
				let ranges = self.resolve_property(query, owner)?;
				budget.consume(ranges.len(), owner, self.limits.regular_expression_expansion)?;
				let mut hir_ranges = Vec::with_capacity(ranges.len());
				for range in &ranges {
					hir_ranges.push(ClassUnicodeRange::new(range.start, range.end));
				}
				let mut class = ClassUnicode::new(hir_ranges);
				if *negated {
					// Complement over the full scalar space, through the HIR class
					// operation so the surrogate interval is never matched.
					class.negate();
				}
				let empty = class.ranges().is_empty();
				(Hir::class(Class::Unicode(class)), LanguageProperties { empty, nullable: false })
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
			// Counted repetition is lowered as one interval node and never desugared
			// into concatenated copies of the subexpression here. That choice keeps the
			// authored occurrence structure: the derived shape `E E E*` for `E{2,}` or
			// `E E E? E?` for `E{2,4}` would duplicate the subexpression syntactically,
			// and the `?`-chain form accepts a given length through several routes, so
			// language equality would hide an ambiguity that the authored expression
			// does not have. The distinct consuming positions a finite maximum needs are
			// created by the backend's expansion of this node — one per count, so a
			// single self-loop cannot stand in for a bounded count without a counter in
			// the runtime, which is deliberately not part of the contract — and the
			// resulting automaton is bounded by the NFA size limit rather than by an
			// upfront per-count charge here, because the count is expanded inside the
			// backend, not into the HIR.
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
						// A repetition is nullable when it can be taken zero
						// times *or* when one iteration can consume nothing:
						// `("a"?){2,4}` accepts the empty string even though its
						// minimum count is two. `min == 0` alone reports such a
						// subexpression as consuming, which hides a zero-length
						// scanner rule from the non-nullability check while still
						// compiling it, and misstates a nullable fragment as
						// consuming to every consumer of these properties.
						// A nullable operand is therefore admissible counted
						// structure, refused nowhere here: the count is what makes it
						// finite and the language stays regular. The refusal lives one
						// layer up and applies to a rule that is nullable *as a whole*,
						// which is why `("a"?){2,} "b"` is a usable rule and
						// `("a"?){2,}` alone is a zero-length one.
						LanguageProperties { empty: false, nullable: *min == 0 || child.nullable },
					)
				};
				(hir, properties)
			}
			// A named fragment is instantiated **per occurrence**: lowering re-enters
			// here for every `Reference` in the caller, charges the expansion budget
			// again, and returns a freshly built subtree, so each call site continues
			// into its own following context. Per-occurrence instantiation is what
			// prevents shared-exit crosstalk. With `F = "a"`, `R1 = "x" F "b"` and
			// `R2 = "y" F "c"`, only `xab` and `yac` are in the language; reusing one
			// compiled subexpression for both callers — the tempting optimisation,
			// because it saves states and leaves rule counts, terminals and size
			// figures plausible — would additionally admit `xac` and `yab`, changing
			// the recognised language. Do not memoise a lowered definition by identity
			// without giving each call site its own continuation; the executable
			// discriminator is `fragment_occurrences_are_instantiated_per_call_site`.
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
