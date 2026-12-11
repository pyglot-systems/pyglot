use super::ast::{Expression, ExpressionKind, NamedTerminal, SourceRule};
use super::error::{GrammarSourceError, GrammarSourceErrorKind};
use super::span::{SourceRuleId, Span};
use std::collections::HashMap;

/// The resolved target of one authored reference occurrence.
///
/// A reference resolves either to a source rule (a nonterminal call) or to a
/// declared named target-token (a terminal whose lexeme varies).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ReferenceTarget {
	Rule(SourceRuleId),
	Terminal,
}

/// Complete validated grammar-source snapshot, constructed atomically.
///
/// Rules retain source order. `references` is indexed by dense snapshot-local
/// occurrence ID: only reference expressions contain `Some(ReferenceTarget)`;
/// all other authored expression occurrences contain `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ValidatedGrammarSource {
	pub(super) rules: Vec<SourceRule>,
	pub(super) axiom: String,
	pub(super) axiom_span: Span,
	pub(super) axiom_name_span: Span,
	pub(super) references: Vec<Option<ReferenceTarget>>,
	/// Resolved source-rule target named by the axiom declaration.
	pub(super) axiom_rule: SourceRuleId,
	pub(super) named_terminals: Vec<NamedTerminal>,
}
/// Validates declarations and resolves all authored references.
///
/// Source-rule IDs are dense declaration-order identities. On any lexical,
/// syntax, or semantic failure this returns no validated snapshot.
pub(super) fn validate_and_resolve(
	rules: Vec<SourceRule>,
	axiom: String,
	axiom_span: Span,
	axiom_name_span: Span,
	occurrence_count: usize,
	named_terminals: Vec<NamedTerminal>,
) -> Result<ValidatedGrammarSource, GrammarSourceError> {
	let names: HashMap<_, _> =
		rules.iter().enumerate().map(|(i, r)| (r.name.clone(), SourceRuleId(i))).collect();
	let Some(&axiom_rule) = names.get(&axiom) else {
		return Err(GrammarSourceError {
			kind: GrammarSourceErrorKind::UnknownAxiomRule(axiom),
			span: axiom_name_span,
		});
	};
	// A name cannot be both a rule and a named target-token. Report the span of
	// the terminal declaration that actually collides with the rule name.
	let terminals: HashMap<_, ()> = named_terminals.iter().map(|nt| (nt.name.clone(), ())).collect();
	for nt in &named_terminals {
		if names.contains_key(&nt.name) {
			return Err(GrammarSourceError {
				kind: GrammarSourceErrorKind::TerminalNameCollision(nt.name.clone()),
				span: nt.name_span,
			});
		}
	}
	// Only reference occurrences receive a target; structural and literal slots
	// remain `None` in the occurrence-indexed vector.
	let mut references = vec![None; occurrence_count];
	for rule in &rules {
		resolve(&rule.expression, &names, &terminals, &mut references)?;
	}
	Ok(ValidatedGrammarSource {
		rules,
		axiom,
		axiom_span,
		axiom_name_span,
		references,
		axiom_rule,
		named_terminals,
	})
}
fn resolve(
	expr: &Expression,
	names: &HashMap<String, SourceRuleId>,
	terminals: &HashMap<String, ()>,
	refs: &mut [Option<ReferenceTarget>],
) -> Result<(), GrammarSourceError> {
	match &expr.kind {
		ExpressionKind::Reference { name } => {
			let span = expr.span;
			if let Some(rule) = names.get(name) {
				refs[expr.id.0] = Some(ReferenceTarget::Rule(*rule));
			} else if terminals.contains_key(name) {
				refs[expr.id.0] = Some(ReferenceTarget::Terminal);
			} else {
				return Err(GrammarSourceError {
					kind: GrammarSourceErrorKind::UndefinedReference(name.clone()),
					span,
				});
			}
		}
		ExpressionKind::Group(x)
		| ExpressionKind::Optional(x)
		| ExpressionKind::ZeroOrMore(x)
		| ExpressionKind::OneOrMore(x) => resolve(x, names, terminals, refs)?,
		ExpressionKind::Sequence(xs) | ExpressionKind::Alternation(xs) => {
			for x in xs {
				resolve(x, names, terminals, refs)?
			}
		}
		ExpressionKind::Literal(_) => {}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
	Ok(())
}
