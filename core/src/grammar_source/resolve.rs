use super::ast::{Expression, ExpressionKind, SourceRule};
use super::error::{GrammarSourceError, GrammarSourceErrorKind};
use super::span::{SourceRuleId, Span};
use std::collections::HashMap;

/// Complete validated grammar-source snapshot, constructed atomically.
///
/// Rules retain source order. `references` is indexed by dense snapshot-local
/// occurrence ID: only reference expressions contain `Some(SourceRuleId)`;
/// all other authored expression occurrences contain `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ValidatedGrammarSource {
	pub(super) rules: Vec<SourceRule>,
	pub(super) axiom: String,
	pub(super) axiom_span: Span,
	pub(super) axiom_name_span: Span,
	pub(super) references: Vec<Option<SourceRuleId>>,
	pub(super) axiom_rule: SourceRuleId,
}
/// Validates declarations and resolves all authored nonterminal references.
///
/// Source-rule IDs are dense declaration-order identities. On any lexical,
/// syntax, or semantic failure this returns no validated snapshot.
pub(super) fn validate_and_resolve(
	rules: Vec<SourceRule>,
	axiom: String,
	axiom_span: Span,
	axiom_name_span: Span,
	occurrence_count: usize,
) -> Result<ValidatedGrammarSource, GrammarSourceError> {
	let names: HashMap<_, _> =
		rules.iter().enumerate().map(|(i, r)| (r.name.clone(), SourceRuleId(i))).collect();
	let Some(&axiom_rule) = names.get(&axiom) else {
		return Err(GrammarSourceError {
			kind: GrammarSourceErrorKind::UnknownAxiomRule(axiom),
			span: axiom_name_span,
		});
	};
	// Only reference occurrences receive a target; structural and literal slots
	// remain `None` in the occurrence-indexed vector.
	let mut references = vec![None; occurrence_count];
	for rule in &rules {
		resolve(&rule.expression, &names, &mut references)?;
	}
	Ok(ValidatedGrammarSource { rules, axiom, axiom_span, axiom_name_span, references, axiom_rule })
}
fn resolve(
	expr: &Expression,
	names: &HashMap<String, SourceRuleId>,
	refs: &mut [Option<SourceRuleId>],
) -> Result<(), GrammarSourceError> {
	match &expr.kind {
		ExpressionKind::Reference { name, span } => {
			let Some(&rule) = names.get(name) else {
				return Err(GrammarSourceError {
					kind: GrammarSourceErrorKind::UndefinedNonterminal(name.clone()),
					span: *span,
				});
			};
			refs[expr.id.0] = Some(rule);
		}
		ExpressionKind::Group(x)
		| ExpressionKind::Optional(x)
		| ExpressionKind::Repeat(x)
		| ExpressionKind::OneOrMore(x) => resolve(x, names, refs)?,
		ExpressionKind::Sequence(xs) | ExpressionKind::Alternative(xs) => {
			for x in xs {
				resolve(x, names, refs)?
			}
		}
		ExpressionKind::Literal(_) => {}
	}
	Ok(())
}
