//! Migration-scoped conversion evidence: raw regex spelling versus native
//! expression spelling, compared through production lowering.
//!
//! **This file exists only as long as the raw-regex authoring route does.** It is
//! deleted together with `Pattern::Regex`, `emit_regex`, `skip_regex` and authored
//! `/.../` spellings. Nothing here is infrastructure: the *equivalence question* in
//! [`crate::lexer::equivalence`] outlives the raw route, the *conversion* of a raw
//! spelling into a native one does not.
//!
//! # What is being claimed, and what is not
//!
//! For one authored rule set this module produces the contract-1 evidence: the raw
//! route and the mechanically native-translated route accept the same complete
//! rule-identity sets at every comparable observation. It says nothing about
//! lexical selection (contexts, dominance, dispositions) and nothing about parser
//! languages; see the module documentation of [`crate::lexer::equivalence`] for why
//! those are separate contracts and for the one implication that does hold.
//!
//! The conversion factors through the same `regex-syntax` HIR the raw route
//! compiles to, so a translation that preserves the HIR preserves the language —
//! and the comparison then *checks* that claim against production lowering rather
//! than assuming it. Where the native model cannot name what the raw form names,
//! [`MigrationGap`] records it by name instead of approximating, and the file is
//! reported [`MigrationStatus::Inconclusive`] rather than compared with a rule
//! dropped: dropping a rule changes which competitors exist at every endpoint it
//! could have matched, so a comparison without it would prove nothing about the
//! migration.
//!
//! # Why both routes are compared through production
//!
//! Neither side is lowered by this module. Both the raw spec and the translated
//! native spec go through the production plan builder and [`machine_of_plan`], so
//! the raw side is compiled by the route being removed and the native side by the
//! route replacing it, each by the real lowerer. The only thing this module
//! implements is the *spelling conversion* between the two authoring forms, which
//! is precisely the migration artefact and precisely what disappears with the raw
//! route.
//!
//! # Fixture taxonomy
//!
//! The in-repository fixtures exercise the authored shapes that the corpus survey
//! found in the rules consumers actually write, so the fixture set is representative
//! by construction rather than by taste. Every entry is an executable test in
//! `core/tests/lexical_authoring_migration.rs` — that root is this module's consumer,
//! and the fixture column is its test name. Of the 19 authored `.lex` files surveyed
//! across the examples and languages repositories:
//!
//! | shape | files | fixture |
//! |---|---|---|
//! | `.` any-scalar class | 10 | `dot_matches_every_scalar_but_line_feed` |
//! | alternation `\|` | 9 | `alternation_and_escape_spellings` |
//! | bounded repetition `{n,m}` | 8 | `bounded_repetition_and_nested_groups` |
//! | named fragment reuse | 8 | `shared_fragment_exits_keep_rule_identity_sets` |
//! | negated class `[^…]` | 4 | `negated_class_and_escape_spellings` |
//! | escapes (`\.`, `\{`, `\n`, `\t`, `\x{1F600}`) | 4 | `escape_classes_are_ranges` |
//! | Unicode property `\p{L}` | 2 | `property_class_translates_to_scalar_ranges` |
//! | literal containing a metacharacter (`"|"`) | 1 | `literal_rule_is_untouched_by_translation` |
//!
//! Two structural shapes are fixtures too even though no survey line counts them,
//! because they are the shapes the comparison is sound *about*: rules that share one
//! fragment (`shared_fragment_exits_keep_rule_identity_sets`), and a rule that accepts at
//! end of input without accepting at any interior boundary
//! (`end_of_input_acceptance_is_compared_through_production`). The second is authored as
//! two *separate* files compared against each other: two rules in one file that both match
//! the same prefix are an unresolved lexical conflict, which the plan builder rejects
//! before any comparison could run — a fact about lexical competition, not about this
//! comparison, and the reason the pair is a paired-spec comparison rather than a file.

use std::collections::BTreeSet;

use regex_syntax::hir::{Class, Hir, HirKind};

use crate::lexer::equivalence::{
	EquivalenceMachine, InconclusiveReason, Outcome, PairReport, RuleIdentity, TraversalLimits,
	compare_byte_level, compare_scalar_boundary, machine_of_plan, rule_identity,
};
use crate::lexer::plan::GlobalScannerPlan;
use crate::lexer::regular::RegularExpression;
use crate::lexer::spec::{LexicalSpec, LexicalSpecBuilder, Pattern};
use crate::syntax::lexer;

/// A named place where the native expression model cannot name what the raw form
/// names, or can name it only by enumeration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapKind {
	/// The raw language contains byte strings that are not Unicode scalar
	/// sequences. Native classes are ranges of scalars, so **no** native
	/// expression denotes this language.
	NonUtf8ByteLanguage,
	/// A look-around or width assertion, or a non-greedy repetition: a construct with no
	/// language of its own, rejected by **both** routes, so this is not a native-only
	/// limitation and must not be counted as one. Recorded from the lowering side and
	/// therefore defensive: the same `regex-syntax` AST parser both routes use refuses
	/// look-around before an expression tree exists, and production inspects the tree for
	/// non-greedy repetition, so today these spellings usually surface as
	/// [`GapKind::SpellingRejectedByBothRoutes`] instead. Which of the two names fired says
	/// *where* the refusal happened, never whether a comparison ran: neither path compares
	/// anything.
	AssertionUnsupportedByBothRoutes,
	/// The raw spelling does not parse or translate into an expression tree at all, so
	/// neither route compiles the file and no comparison can run. This is deliberately
	/// distinct from an assertion gap and from a native gap: the byte-mode spelling
	/// `(?-u)…` lands here, because the translator this conversion uses refuses byte mode
	/// before the lowered form could ever record a [`GapKind::NonUtf8ByteLanguage`].
	/// Recording it under its own name keeps "the raw route cannot compile this either"
	/// from being reported as a limitation of the native model.
	SpellingRejectedByBothRoutes,
	/// `.` becomes an explicit enumeration of every scalar except line feed. The kind names a
	/// mapping hazard, not a native inexpressibility: an empty authored complement (`[^]`)
	/// denotes every scalar **including** line feed while `.` excludes it, so a mechanical `.`
	/// to "complement of nothing" mapping silently widens the language, and this is where that
	/// decision is recorded. A native rule can name both sets --
	/// [`crate::lexer::regular::RegularExpression::negated_character_class`] is the complement
	/// primitive and its empty form denotes every scalar -- so an enumeration recorded here
	/// describes the expression this conversion produced, not what a native rule is permitted to
	/// say. Whether the conversion could produce something narrower is not claimed here.
	DotComplementEnumeration,
	/// An authored negated class becomes an explicit scalar enumeration.
	NegatedClassEnumeration,
	/// A Unicode property, Perl class or other wide class becomes explicit scalar
	/// ranges. The enumeration is forced by the route this conversion takes, not by the
	/// native model: the `regex-syntax` HIR it reads has already expanded a property class
	/// into ranges, so the property name is gone before a native expression exists and the
	/// conversion cannot hand back a query. A hand translation is not bound to that route —
	/// [`crate::lexer::regular::RegularExpression::unicode_property` names the class directly,
	/// and `the_authored_roles_whitespace_rule_matches_the_regex_spelling` in
	/// `core/tests/lexical_authoring_migration.rs` compares such a kept query against the
	/// enumeration through production lowering. So the recorded cost here is the enumeration
	/// this conversion produces, and it is not a limitation of the native model: it is counted
	/// by [`GapKind::is_enumeration`] and excluded from
	/// [`GapKind::is_native_limitation`]. A name-preserving conversion -- one that maps the
	/// authored property name onto a query instead of reading the expanded ranges back -- would
	/// retire this gap rather than shrink it.
	WideClassEnumeration,
}

impl GapKind {
	/// True when this gap limits the native model and not both routes equally.
	///
	/// A property class is deliberately absent. The native model names a Unicode property
	/// directly with [`crate::lexer::regular::RegularExpression::unicode_property`] and its
	/// negation, so a wide class that this conversion turns into ranges is a cost of the
	/// conversion's route through the expanded HIR, not a boundary of the native surface;
	/// counting it here would misreport our own capability as a limitation and would put it
	/// in the same column as the byte-language case, where no native expression exists at all.
	/// A gap that merely *shapes* the native expression -- an enumeration the native model can
	/// carry -- is reported by [`GapKind::is_enumeration`] instead, and the two questions are
	/// kept apart on purpose. This predicate claims nothing about the dot and negated-class
	/// entries beyond what was already recorded for them: it says a property class is not a
	/// native limitation, and it says nothing about whether those two belong here or only in
	/// [`GapKind::is_enumeration`].
	pub fn is_native_limitation(self) -> bool {
		matches!(
			self,
			GapKind::NonUtf8ByteLanguage
				| GapKind::DotComplementEnumeration
				| GapKind::NegatedClassEnumeration
		)
	}

	/// True when the native form this conversion produces names the class by enumerating
	/// scalar ranges rather than by a single primitive.
	///
	/// Orthogonal to [`GapKind::is_native_limitation`]: this asks what the translated
	/// expression looks like, not who is out of options. It is what the per-file
	/// "enumerated forms" count reports, so a file whose only wide class is a property keeps
	/// showing the enumeration it really carries even though that enumeration no longer counts
	/// against the native model.
	///
	/// An enumeration describes the translated expression, not what a native rule may say. The
	/// native model has a complement primitive --
	/// [`crate::lexer::regular::RegularExpression::negated_character_class`], whose empty form
	/// denotes any scalar -- so a class this conversion spells out as ranges is not, on that
	/// account, unnameable in a natively authored rule. Whether this conversion could avoid the
	/// enumeration is a question about the conversion, and this predicate does not answer it.
	pub fn is_enumeration(self) -> bool {
		matches!(
			self,
			GapKind::DotComplementEnumeration
				| GapKind::NegatedClassEnumeration
				| GapKind::WideClassEnumeration
		)
	}

	/// True when no native expression can express the language at all, as opposed
	/// to expressing it by enumeration.
	pub fn is_inexpressible(self) -> bool { self == GapKind::NonUtf8ByteLanguage }
}

/// One recorded gap occurrence for one authored rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationGap {
	/// Authored rule name (provenance): the human-readable authored identity.
	pub rule: RuleIdentity,
	/// The named gap.
	pub kind: GapKind,
	/// Number of scalar or byte ranges the native form must enumerate, when the gap
	/// is an enumeration gap; zero otherwise.
	pub ranges: usize,
	/// A one-line concrete detail for the report.
	pub detail: String,
}

/// The native translation of one authored consuming pattern.
#[derive(Clone, Debug)]
pub struct TranslatedRule {
	/// Authored rule name.
	pub name: RuleIdentity,
	/// `None` when the rule is inexpressible natively; the whole file is then
	/// reported as inconclusive rather than compared with a dropped rule.
	pub expression: Option<RegularExpression>,
	/// Gaps recorded for this rule.
	pub gaps: Vec<MigrationGap>,
}

/// Total scalar cardinality of a set of HIR Unicode ranges, saturating at
/// `u32::MAX` per range.
fn unicode_cardinality(ranges: &[regex_syntax::hir::ClassUnicodeRange]) -> u64 {
	ranges
		.iter()
		.map(|range| (range.end() as u32 as u64).saturating_sub(range.start() as u32 as u64) + 1)
		.sum()
}

/// True when the class is exactly "every scalar except line feed", i.e. what `.`
/// becomes after translation.
///
/// The test is on the compiled class rather than the authored spelling, which is
/// the point: after translation `.` and `[^\n]` *are* the same class, and that
/// identity is the hazard being recorded rather than a distinction to preserve.
fn is_dot_class(ranges: &[regex_syntax::hir::ClassUnicodeRange]) -> bool {
	ranges.len() == 2
		&& ranges[0].start() == '\0'
		&& ranges[0].end() == '\u{9}'
		&& ranges[1].start() == '\u{b}'
		&& ranges[1].end() == char::from_u32(0x10_FFFF).expect("U+10FFFF is a scalar")
}

/// Classifies one HIR Unicode class into the enumeration gap it forces, if any.
fn classify_unicode_class(
	rule: &str,
	class: &regex_syntax::hir::ClassUnicode,
	gaps: &mut Vec<MigrationGap>,
) {
	let ranges = class.ranges();
	if is_dot_class(ranges) {
		gaps.push(MigrationGap {
			rule: rule.to_string(),
			kind: GapKind::DotComplementEnumeration,
			ranges: ranges.len(),
			detail: "`.` enumerated as every scalar except line feed".to_string(),
		});
		return;
	}
	let cardinal = unicode_cardinality(ranges);
	// A class spanning above the Basic Multilingual Plane in this shape is what an
	// authored negation produces: `[^\n]`-shaped complements enumerate the whole
	// scalar space, so the highest range end reaches U+10FFFF without being a dot.
	let complement_shaped = ranges
		.last()
		.is_some_and(|last| last.end() == char::from_u32(0x10_FFFF).expect("U+10FFFF is a scalar"));
	let kind = if complement_shaped {
		GapKind::NegatedClassEnumeration
	} else if ranges.len() > 8 || cardinal > 1024 {
		GapKind::WideClassEnumeration
	} else {
		return;
	};
	gaps.push(MigrationGap {
		rule: rule.to_string(),
		kind,
		ranges: ranges.len(),
		detail: format!("{} ranges, {cardinal} scalars", ranges.len()),
	});
}

/// Lowers one HIR into a native expression, recording gaps.
///
/// Returns the expression and sets `inexpressible` when a hard gap makes the rule
/// unnameable natively. Adjacent literals merge because the native expansion budget
/// counts literal bytes and structural nodes, and HIR keeps one `Hir::Literal` per
/// authored escape in the worst case.
fn lower_hir(
	rule: &str,
	hir: &Hir,
	gaps: &mut Vec<MigrationGap>,
	inexpressible: &mut bool,
) -> RegularExpression {
	match hir.kind() {
		// `Hir::Empty` is the language containing only the empty string, which is
		// exactly what `Epsilon` denotes.
		HirKind::Empty => RegularExpression::Epsilon,
		// `hir::Literal` is a newtype over the exact literal bytes.
		HirKind::Literal(literal) => match std::str::from_utf8(&literal.0) {
			Ok(text) => RegularExpression::Literal(text.to_string()),
			Err(_) => {
				*inexpressible = true;
				gaps.push(MigrationGap {
					rule: rule.to_string(),
					kind: GapKind::NonUtf8ByteLanguage,
					ranges: 0,
					detail: "literal contains bytes outside any scalar sequence".to_string(),
				});
				RegularExpression::Never
			}
		},
		HirKind::Class(class) => match class {
			Class::Unicode(unicode) => {
				classify_unicode_class(rule, unicode, gaps);
				RegularExpression::CharacterClass(
					unicode
						.ranges()
						.iter()
						.map(|range| crate::lexer::regular::UnicodeScalarRange::new(range.start(), range.end()))
						.collect(),
				)
			}
			Class::Bytes(byte_class) => {
				let all_ascii = byte_class
					.ranges()
					.iter()
					.all(|range| range.start() <= range.end() && range.end() < 0x80);
				if !all_ascii {
					*inexpressible = true;
					gaps.push(MigrationGap {
						rule: rule.to_string(),
						kind: GapKind::NonUtf8ByteLanguage,
						ranges: byte_class.ranges().len(),
						detail: "byte class contains non-ASCII byte members".to_string(),
					});
					return RegularExpression::Never;
				}
				RegularExpression::CharacterClass(
					byte_class
						.ranges()
						.iter()
						.map(|range| {
							crate::lexer::regular::UnicodeScalarRange::new(
								range.start() as char,
								range.end() as char,
							)
						})
						.collect(),
				)
			}
		},
		HirKind::Look(_) => {
			*inexpressible = true;
			gaps.push(MigrationGap {
				rule: rule.to_string(),
				kind: GapKind::AssertionUnsupportedByBothRoutes,
				ranges: 0,
				detail: "assertion has no language of its own".to_string(),
			});
			RegularExpression::Never
		}
		HirKind::Capture(capture) => lower_hir(rule, &capture.sub, gaps, inexpressible),
		HirKind::Concat(children) => {
			let mut parts: Vec<RegularExpression> = Vec::with_capacity(children.len());
			for child in children {
				let lowered = lower_hir(rule, child, gaps, inexpressible);
				if let (Some(RegularExpression::Literal(last)), RegularExpression::Literal(next)) =
					(parts.last_mut(), &lowered)
				{
					if !next.is_empty() {
						last.push_str(next);
						continue;
					}
				}
				parts.push(lowered);
			}
			RegularExpression::Sequence(parts)
		}
		HirKind::Alternation(children) => RegularExpression::Alternation(
			children.iter().map(|child| lower_hir(rule, child, gaps, inexpressible)).collect(),
		),
		HirKind::Repetition(repetition) => {
			if !repetition.greedy {
				*inexpressible = true;
				gaps.push(MigrationGap {
					rule: rule.to_string(),
					kind: GapKind::AssertionUnsupportedByBothRoutes,
					ranges: 0,
					detail: "non-greedy repetition has no preference semantics here".to_string(),
				});
				return RegularExpression::Never;
			}
			lower_hir(rule, &repetition.sub, gaps, inexpressible).repeat(repetition.min, repetition.max)
		}
	}
}

/// The mechanical migration mapping for one whole-rule raw regex.
///
/// The regex is parsed and translated exactly as the raw route does, then the HIR is
/// lowered into a native expression. A rule that does not parse or translate is
/// recorded as a gap rather than silently skipped, because the authored file would
/// not compile on the raw route either and the caller reports the file as
/// inconclusive.
pub fn translate_regex(rule: &str, regex: &str) -> TranslatedRule {
	let failure = |detail: String| TranslatedRule {
		name: rule.to_string(),
		expression: None,
		gaps: vec![MigrationGap {
			rule: rule.to_string(),
			kind: GapKind::SpellingRejectedByBothRoutes,
			ranges: 0,
			detail,
		}],
	};
	let ast = match regex_syntax::ast::parse::Parser::new().parse(regex) {
		Ok(ast) => ast,
		Err(error) => return failure(format!("raw regex does not parse: {error}")),
	};
	let hir =
		match regex_syntax::hir::translate::TranslatorBuilder::new().build().translate(regex, &ast) {
			Ok(hir) => hir,
			Err(error) => return failure(format!("raw regex does not translate: {error}")),
		};
	let mut gaps = Vec::new();
	let mut inexpressible = false;
	let expression = lower_hir(rule, &hir, &mut gaps, &mut inexpressible);
	TranslatedRule {
		name: rule.to_string(),
		expression: (!inexpressible).then_some(expression),
		gaps,
	}
}

/// Builds the native-route spec from an authored spec plus translations.
///
/// Returns `None` when any raw rule is inexpressible. Rule order, dispositions,
/// emitted terminals, provenance, named definitions and dominance edges are copied
/// exactly, so authored rule identity corresponds one-to-one between the routes and
/// the comparison's identity precondition can hold.
pub fn native_spec(authored: &LexicalSpec, translated: &[TranslatedRule]) -> Option<LexicalSpec> {
	let mut builder = LexicalSpecBuilder::new();
	for (rule, translation) in authored.rules().iter().zip(translated) {
		let pattern = match &rule.pattern {
			// A raw rule whose language the native model cannot name means no native-route
			// spec exists at all: reporting a spec with that rule *missing* would compare a
			// different rule set and could call it equivalent.
			Pattern::Regex(_) => Pattern::Regular(translation.expression.clone()?),
			other => other.clone(),
		};
		builder.rule_with_provenance(pattern, rule.disposition.clone(), rule_identity(rule));
	}
	for definition in authored.definitions() {
		builder.define(definition.name.clone(), definition.expression.clone());
	}
	for (dominant, submissive) in authored.dominance() {
		builder.dominates(*dominant, *submissive);
	}
	Some(builder.build())
}

/// Translates every consuming raw rule of an authored spec.
pub fn translate_spec(authored: &LexicalSpec) -> Vec<TranslatedRule> {
	authored
		.rules()
		.iter()
		.map(|rule| {
			let name = rule_identity(rule);
			match &rule.pattern {
				Pattern::Regex(regex) => translate_regex(&name, regex),
				Pattern::Literal(_) | Pattern::Regular(_) => {
					TranslatedRule { name, expression: None, gaps: Vec::new() }
				}
			}
		})
		.collect()
}

/// Why contract 1 did or did not hold for one authored file.
///
/// The three classes are exhaustive and mutually exclusive, and `Inconclusive` absorbs
/// every situation where no comparison completed: a hard gap, a route that does not compile,
/// a domain mismatch, a missing or duplicated authored identity, or a traversal that stopped
/// at either bound of [`TraversalLimits`] - the product-component bound or the
/// witness-length bound - with components left unexpanded. A machine-extraction refusal
/// arrives here as its own [`InconclusiveReason`], under the same name the extraction gives
/// it: an unsupported backend state such as a reachable quit state, or the cap on extracted
/// automaton states.
///
/// There is no path from "no difference was found" to `Equivalent` that does not go through
/// a traversal whose frontier drained by itself.
#[derive(Clone, Debug)]
pub enum MigrationStatus {
	/// The authoritative scalar-boundary traversal completed and agreed.
	Equivalent {
		/// Reached states per route, as a size signal for the reader.
		reachable: (usize, usize),
		/// Native gaps that were still translated successfully.
		enumeration_gaps: usize,
		/// The stronger byte-level claim, kept separate: it may itself be
		/// `Different` on inputs no scanner can present, which is reported and not
		/// conflated with this equivalence.
		byte_level: Outcome,
	},
	/// The authoritative traversal found a difference; the witness is shortest.
	Different {
		/// Shortest distinguishing input with both accepting sets.
		witness: crate::lexer::equivalence::Witness,
		/// Native gaps that were translated successfully before the difference.
		enumeration_gaps: usize,
	},
	/// No verdict was produced. Never counted as equivalent.
	Inconclusive {
		/// Why the comparison did not complete.
		reason: InconclusiveReason,
		/// The gap that blocked translation, when a gap was the reason.
		blocking_gap: Option<MigrationGap>,
	},
}

/// Per-file outcome of the migration differential.
#[derive(Clone, Debug)]
pub struct FileReport {
	/// Label of the authored file (repository-relative or fixture name).
	pub authored_path: String,
	/// Number of authored scanner rules.
	pub rules: usize,
	/// Number of named fragments reused by the rules.
	pub fragments: usize,
	/// Gaps recorded for the file.
	pub gaps: Vec<MigrationGap>,
	/// Both traversals, kept separate.
	pub pair: Option<PairReport>,
	/// The per-file outcome class.
	pub status: MigrationStatus,
}

impl FileReport {
	/// One-line human-readable summary for a differential report.
	pub fn summary_line(&self) -> String {
		let status = match &self.status {
			MigrationStatus::Equivalent { reachable, enumeration_gaps, byte_level } => format!(
				"EQUIVALENT (states {}/{}, {} enumerated forms; byte-level: {})",
				reachable.0,
				reachable.1,
				enumeration_gaps,
				byte_level.describe()
			),
			MigrationStatus::Different { witness, enumeration_gaps } => format!(
				"DIFFERENT ({} differences; {} enumerated forms)",
				witness.rendered(),
				enumeration_gaps
			),
			MigrationStatus::Inconclusive { reason, blocking_gap } => match blocking_gap {
				Some(gap) => {
					format!("INCONCLUSIVE (blocked by {:?}: {}; {})", gap.kind, gap.detail, reason.describe())
				}
				None => format!("INCONCLUSIVE ({})", reason.describe()),
			},
		};
		format!(
			"{path}: {rules} rules, {fragments} fragments — {status}",
			path = self.authored_path,
			rules = self.rules,
			fragments = self.fragments
		)
	}

	/// The three-way outcome class label for aggregate counting.
	pub fn outcome_class(&self) -> &'static str {
		match &self.status {
			MigrationStatus::Equivalent { .. } => "equivalent",
			MigrationStatus::Different { .. } => "different",
			MigrationStatus::Inconclusive { .. } => "inconclusive",
		}
	}
}

/// Runs the whole migration differential for one authored file, through the real
/// lexer frontend and production lowering on both routes.
pub fn report_file(authored_path: &str, source: &str) -> FileReport {
	let authored = match lexer::parse(source) {
		Ok(spec) => spec,
		Err(error) => {
			return FileReport {
				authored_path: authored_path.to_string(),
				rules: 0,
				fragments: 0,
				gaps: Vec::new(),
				pair: None,
				status: MigrationStatus::Inconclusive {
					reason: InconclusiveReason::Compilation(format!(
						"authored file does not parse: {error:?}"
					)),
					blocking_gap: None,
				},
			};
		}
	};
	let translated = translate_spec(&authored);
	let gaps: Vec<MigrationGap> =
		translated.iter().flat_map(|translation| translation.gaps.clone()).collect();
	// The printed count answers "how many of these rules did the conversion have to spell out
	// as ranges", which is a property of the translated expression; whether a gap limits the
	// native model is the separate question `is_native_limitation` answers and is what decides
	// an inconclusive file's blocking reason below.
	let enumeration_gaps = gaps.iter().filter(|gap| gap.kind.is_enumeration()).count();
	let rules = authored.rules().len();
	let fragments = authored.definitions().len();
	// Every early exit below is an `Inconclusive` report; there is deliberately no
	// path from "no traversal ran" to `MigrationStatus::Equivalent`.
	let blocked = |reason: InconclusiveReason| FileReport {
		authored_path: authored_path.to_string(),
		rules,
		fragments,
		gaps: gaps.clone(),
		pair: None,
		status: MigrationStatus::Inconclusive {
			reason,
			blocking_gap: gaps.iter().find(|gap| gap.kind.is_inexpressible()).cloned(),
		},
	};

	let Some(native) = native_spec(&authored, &translated) else {
		// Name the gap that blocked the translation rather than reporting a generic
		// "no native expression": whether the blocker is a native limitation, an
		// assertion neither route supports, or a spelling neither route compiles decides
		// what a reader should do about the file.
		let reason = match gaps.iter().find(|gap| !gap.kind.is_native_limitation()) {
			Some(gap) => format!(
				"raw rule {} has no native expression: {gap_kind}: {detail}",
				gap.rule,
				gap_kind = match gap.kind {
					GapKind::NonUtf8ByteLanguage => "non-utf8-byte-language",
					GapKind::AssertionUnsupportedByBothRoutes => "assertion-unsupported-both-routes",
					GapKind::SpellingRejectedByBothRoutes => "spelling-rejected-both-routes",
					GapKind::DotComplementEnumeration => "dot-complement-enumeration",
					GapKind::NegatedClassEnumeration => "negated-class-enumeration",
					GapKind::WideClassEnumeration => "wide-class-enumeration",
				},
				detail = gap.detail,
			),
			None => "at least one raw rule has no native expression".to_string(),
		};
		return blocked(InconclusiveReason::Compilation(reason));
	};
	let raw_plan = match GlobalScannerPlan::build_default(&authored) {
		Ok(plan) => plan,
		Err(error) => {
			return blocked(InconclusiveReason::Compilation(format!("raw route: {error}")));
		}
	};
	let native_plan = match GlobalScannerPlan::build_default(&native) {
		Ok(plan) => plan,
		Err(error) => {
			return blocked(InconclusiveReason::Compilation(format!("native route: {error}")));
		}
	};
	let raw = match machine_of_plan(&authored, &raw_plan) {
		Ok(machine) => machine,
		Err(reason) => return blocked(reason),
	};
	let native = match machine_of_plan(&native, &native_plan) {
		Ok(machine) => machine,
		Err(reason) => return blocked(reason),
	};

	let limits = TraversalLimits::default();
	// The authoritative verdict is the scalar-boundary traversal. The byte-level
	// traversal is recorded next to it, never merged into it: it is strictly more
	// discriminating in principle, so it can report a difference on a byte string no
	// scanner can present — and for two routes that share one lowering, as here, it is
	// not expected to disagree at all, because both sides compile the same HIR into the
	// same UTF-8-conditioned automaton. Claiming a product-relevant byte-level
	// disagreement for such a pair would be inventing an observation; see the
	// byte-domain regression in `tests/lexical_equivalence.rs` for where the stronger
	// claim genuinely holds.
	let scalar_boundary = compare_scalar_boundary(&raw, &native, &limits);
	let byte_level = compare_byte_level(&raw, &native, &limits);
	let status = match &scalar_boundary {
		Outcome::Different(witness) => {
			MigrationStatus::Different { witness: witness.clone(), enumeration_gaps }
		}
		Outcome::Inconclusive(reason) => {
			MigrationStatus::Inconclusive { reason: reason.clone(), blocking_gap: None }
		}
		Outcome::Equivalent => MigrationStatus::Equivalent {
			reachable: (raw.reachable_state_count(), native.reachable_state_count()),
			enumeration_gaps,
			byte_level: byte_level.clone(),
		},
	};
	FileReport {
		authored_path: authored_path.to_string(),
		rules,
		fragments,
		gaps,
		pair: Some(PairReport { scalar_boundary, byte_level }),
		status,
	}
}

/// Convenience: compare two already-compiled specs directly (no translation
/// involved), returning both traversals.
///
/// Used by the fragment-sharing counterexample and by any consumer asking the
/// durable equivalence question about two rule sets it built itself.
pub fn compare_specs(
	left: &LexicalSpec,
	right: &LexicalSpec,
) -> Result<PairReport, InconclusiveReason> {
	let left_plan = GlobalScannerPlan::build_default(left)
		.map_err(|error| InconclusiveReason::Compilation(format!("left: {error}")))?;
	let right_plan = GlobalScannerPlan::build_default(right)
		.map_err(|error| InconclusiveReason::Compilation(format!("right: {error}")))?;
	let left = machine_of_plan(left, &left_plan)?;
	let right = machine_of_plan(right, &right_plan)?;
	Ok(left.compare(&right))
}

/// Convenience: compare two already-compiled machines.
pub fn compare_machines(left: &EquivalenceMachine, right: &EquivalenceMachine) -> PairReport {
	left.compare(right)
}

/// The set of gap kinds recorded across a batch of reports, for aggregate reporting.
pub fn gap_kinds(reports: &[FileReport]) -> BTreeSet<&'static str> {
	reports
		.iter()
		.flat_map(|report| report.gaps.iter())
		.map(|gap| match gap.kind {
			GapKind::NonUtf8ByteLanguage => "non-utf8-byte-language",
			GapKind::AssertionUnsupportedByBothRoutes => "assertion-unsupported-both-routes",
			GapKind::SpellingRejectedByBothRoutes => "spelling-rejected-both-routes",
			GapKind::DotComplementEnumeration => "dot-complement-enumeration",
			GapKind::NegatedClassEnumeration => "negated-class-enumeration",
			GapKind::WideClassEnumeration => "wide-class-enumeration",
		})
		.collect()
}
