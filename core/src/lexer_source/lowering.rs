//! Explicit lowering from the source-faithful snapshot to the semantic
//! [`LexicalSpec`] model.
//!
//! This is the deliberate semantic-lowering boundary. It maps source structure
//! to the accepted [`crate::lex::regular::RegularExpression`] model, erasing
//! source-only structure (explicit grouping, spans, occurrence identity) only
//! here, after the source-facing phase has preserved it. Native expressions
//! lower structurally to `RegularExpression` and are compiled directly to HIR
//! downstream; they are never printed back into regex text and reparsed.
//!
//! The semantic [`crate::lex::Pattern::Literal`] / [`crate::lex::Pattern::Regular`]
//! split is decided here, not in the source model. Grouping is precedence-only
//! source structure the lexical semantic layer explicitly does not observe, so
//! lowering may erase it: a native expression that is exactly one exact literal
//! (authored bare as `"a"` or grouped as `("a")`) specializes to the dedicated
//! `Literal` pattern. The permission to erase grouping comes from the target
//! layer's observation contract, not from a general "equal regular language"
//! normalization rule; other source distinctions (duplicate alternatives,
//! occurrences, references) are erased only where the semantic layer does not
//! observe them.
//!
//! Correspondence between a source occurrence and a semantic entity is
//! index-based over the typed views of the ordered declaration snapshot: the
//! i-th source rule becomes the i-th semantic [`crate::lex::LexicalRule`], and
//! the j-th source fragment becomes the j-th semantic
//! [`crate::lex::LexicalDefinition`]. An authored rule name is carried as
//! semantic provenance and an authored fragment name becomes its semantic
//! definition name.

use std::collections::HashMap;

use crate::lex::LexicalSpec;
use crate::lex::regular::{RegularExpression, UnicodeScalarRange};
use crate::lex::spec::{Disposition, Pattern};
use crate::pilot::token::TerminalSymbol;

use super::ast::{
	ClassExpr, ClassMember, SourceDisposition, SourceExpression, SourceExpressionKind,
	SourceLexerSpec, SourcePattern,
};

/// Lowers a validated source snapshot to the semantic [`LexicalSpec`].
///
/// Fragment declaration order (within the fragment typed view) is preserved in
/// the semantic definition list, and rule declaration order in the semantic
/// rule list (which becomes backend pattern order). `definitions` and `rules`
/// are separate semantic vectors, so the authored interleaving of the two
/// declaration kinds does not affect either order.
///
/// Generic rule groups are source-level organization and are erased here: a
/// group introduces no semantic entity, and only the individual directed
/// dominance edges that group operands expand to (member × member pairs)
/// survive into the semantic model.
pub(super) fn lower(spec: SourceLexerSpec) -> LexicalSpec {
	let mut b = LexicalSpec::builder();

	for fragment in spec.fragments() {
		b.define(fragment.name.clone(), lower_expr(&fragment.expression));
	}

	let mut rule_ids: HashMap<String, crate::lex::LexicalRuleId> = HashMap::new();
	for rule in spec.rules() {
		let disposition = match &rule.disposition {
			SourceDisposition::Emit { terminal, .. } => {
				Disposition::Emit(TerminalSymbol::terminal(terminal.clone()))
			}
			SourceDisposition::Skip { .. } => Disposition::Skip,
			SourceDisposition::ImplicitEmit => {
				Disposition::Emit(TerminalSymbol::terminal(rule.name.clone()))
			}
		};
		let id = b.rule_with_provenance(lower_pattern(&rule.pattern), disposition, rule.name.clone());
		rule_ids.insert(rule.name.clone(), id);
	}

	// Group name -> member rule names, for expanding group-level dominance
	// operands. The source layer has already validated that every operand
	// resolves to exactly one namespace and that no expansion produces a
	// self-edge; lowering repeats the resolution to map operand names to
	// semantic rule identities. A group itself is not a semantic entity: only
	// the individual directed pairs its operands expand to survive.
	let group_members: HashMap<String, Vec<String>> = spec
		.groups()
		.map(|group| {
			(group.name.clone(), group.members.iter().map(|member| member.rule_name.clone()).collect())
		})
		.collect();

	for d in spec.dominance() {
		for dominant in expand_dominance_operand(&d.dominant, &rule_ids, &group_members) {
			for submissive in expand_dominance_operand(&d.submissive, &rule_ids, &group_members) {
				b.dominates(dominant, submissive);
			}
		}
	}

	b.build()
}

/// Expands one dominance operand to semantic rule identities: a rule name maps
/// to its own identity; a group name maps to its members' identities in
/// authored order. Resolution was validated at the source layer (every member
/// of a declared group is an ordinary declared rule), so a missing name here
/// would be an internal inconsistency rather than an authored error; such a
/// name contributes no edge instead of panicking inside lowering.
fn expand_dominance_operand(
	name: &str,
	rule_ids: &HashMap<String, crate::lex::LexicalRuleId>,
	group_members: &HashMap<String, Vec<String>>,
) -> Vec<crate::lex::LexicalRuleId> {
	if let Some(members) = group_members.get(name) {
		members.iter().filter_map(|member| rule_ids.get(member).copied()).collect()
	} else {
		rule_ids.get(name).copied().into_iter().collect()
	}
}

/// Lowers one source rule pattern to the semantic [`Pattern`].
fn lower_pattern(pattern: &SourcePattern) -> Pattern {
	match pattern {
		SourcePattern::Regex { source, .. } => Pattern::Regex(source.clone()),
		SourcePattern::Regular(expr) => {
			let lowered = lower_expr(expr);
			// Grouping is precedence-only source structure the semantic layer
			// does not observe, so once it is erased a lone exact literal — bare
			// `"a"` or grouped `("a")` — specializes to the dedicated Literal
			// pattern on one direct-HIR path. `RegularExpression` has an
			// iterative Drop, so a field cannot be moved out of it; the String
			// is cloned here.
			match &lowered {
				RegularExpression::Literal(s) => Pattern::Literal(s.clone()),
				_ => Pattern::Regular(lowered),
			}
		}
	}
}

/// Lowers one native source expression to the semantic [`RegularExpression`],
/// erasing source-only grouping (parentheses only affect precedence).
fn lower_expr(expr: &SourceExpression) -> RegularExpression {
	match &expr.kind {
		SourceExpressionKind::Literal(s) => RegularExpression::Literal(s.clone()),
		SourceExpressionKind::Atom(ClassExpr { negated: false, members }) => {
			// A union class lowers to one authored class of its scalar ranges plus one
			// property expression per property member: each denotes a set of single
			// scalars, so the authored union is exactly the alternation of those forms.
			// Leaving properties unevaluated here is what lets the compiled
			// specification record *which* Unicode property was authored instead of an
			// opaque expanded range list.
			let mut parts: Vec<RegularExpression> = Vec::new();
			let mut ranges = Vec::new();
			for member in members {
				match member {
					ClassMember::Range(range) => {
						ranges.push(UnicodeScalarRange::new(range.start, range.end));
					}
					ClassMember::Property { query, negated, .. } => parts
						.push(RegularExpression::UnicodeProperty { query: query.clone(), negated: *negated }),
				}
			}
			if !ranges.is_empty() {
				parts.insert(0, RegularExpression::CharacterClass(ranges));
			}
			match parts.len() {
				// A class with no members at all stays the authored empty *class* rather
				// than becoming an absent subexpression: `[]` denotes the empty set of
				// scalars, plan construction reports such a rule as an empty language, and
				// the semantic form keeps the spelling the author wrote.
				0 => RegularExpression::CharacterClass(Vec::new()),
				1 => parts.pop().expect("one part"),
				_ => RegularExpression::Alternation(parts),
			}
		}
		SourceExpressionKind::Atom(ClassExpr { negated: true, members }) => {
			// The parser rejects property members in a negated class, so only authored
			// scalar ranges reach the semantic complement here.
			let ranges: Vec<_> = members
				.iter()
				.filter_map(|member| match member {
					ClassMember::Range(range) => Some(UnicodeScalarRange::new(range.start, range.end)),
					ClassMember::Property { .. } => None,
				})
				.collect();
			RegularExpression::NegatedCharacterClass(ranges)
		}
		// Counted repetition lowers to the semantic counted repetition rather than to
		// authored copies, so the compiled specification still records the count the
		// author wrote and the backend creates the per-count positions itself.
		SourceExpressionKind::Repeat { expression, min, max } => {
			lower_expr(expression).repeat(*min, *max)
		}
		SourceExpressionKind::Reference { name } => RegularExpression::Reference(name.clone()),
		SourceExpressionKind::Sequence(parts) => {
			RegularExpression::Sequence(parts.iter().map(lower_expr).collect())
		}
		SourceExpressionKind::Alternation(parts) => {
			RegularExpression::Alternation(parts.iter().map(lower_expr).collect())
		}
		SourceExpressionKind::Optional(inner) => {
			RegularExpression::Optional(Box::new(lower_expr(inner)))
		}
		SourceExpressionKind::ZeroOrMore(inner) => {
			RegularExpression::ZeroOrMore(Box::new(lower_expr(inner)))
		}
		SourceExpressionKind::OneOrMore(inner) => {
			RegularExpression::OneOrMore(Box::new(lower_expr(inner)))
		}
		SourceExpressionKind::Group(inner) => lower_expr(inner),
	}
}
