use super::ast::{Expression, ExpressionKind, NamedTerminal, SourceRule};
use super::error::{GrammarSourceError, GrammarSourceErrorKind};
use super::span::{SourceRuleId, Span};
use std::collections::HashMap;

/// The resolved target of one authored reference occurrence.
///
/// A reference resolves either to a source rule (a nonterminal call) or to a
/// declared named target-token (a terminal whose lexeme varies).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReferenceTarget {
	Rule(SourceRuleId),
	Terminal,
}

/// One authored lexical declaration that emits a terminal identity.
///
/// Evidence, not a second semantic authority: the emitted identity is the one
/// the linked lexical section's lowered disposition carries. The span is in
/// combined-source coordinates, so a diagnostic can point at the emitting
/// declaration in the original source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EmittedTerminal {
	/// The emitting rule's authored name, when the rule is named.
	pub rule_name: Option<String>,
	/// Span of the emitting rule's declaration in the combined source.
	pub rule_span: Span,
}

/// The resolved visible terminal environment of a linked parser section.
///
/// This generalizes the resolver's terminal input from "explicitly declared
/// `terminal` names" to the environment the combined source actually presents:
/// terminals emitted by the linked lexical rules, recorded here so the resolver
/// can resolve references to them, refuse literals the scanner cannot produce,
/// and diagnose grammar rules that collide with an emitted terminal identity.
///
/// Declared and emitted names denote one identity space: a name both declared
/// and emitted is a single terminal with two causes, never an ambiguity. The
/// resolver still resolves rule references rule-first, exactly as in an
/// unlinked source.
#[derive(Clone, Debug, Default)]
pub(crate) struct LinkedTerminals {
	/// Emitted terminal name -> emission evidence, in authored order.
	emitted: HashMap<String, Vec<EmittedTerminal>>,
}

impl LinkedTerminals {
	/// Builds the visible-emission environment from emission evidence, in
	/// authored order.
	pub(crate) fn new(emissions: Vec<(String, EmittedTerminal)>) -> Self {
		let mut emitted: HashMap<String, Vec<EmittedTerminal>> = HashMap::new();
		for (terminal, evidence) in emissions {
			emitted.entry(terminal).or_default().push(evidence);
		}
		Self { emitted }
	}

	/// Whether the given terminal identity is emitted by a linked lexical rule.
	pub(crate) fn contains(&self, name: &str) -> bool { self.emitted.contains_key(name) }

	/// This terminal's emission evidence in authored order, if it is emitted.
	pub(crate) fn get(&self, name: &str) -> Option<&[EmittedTerminal]> {
		self.emitted.get(name).map(Vec::as_slice)
	}
}

/// Complete validated grammar-source snapshot, constructed atomically.
///
/// Rules retain source order. `references` is indexed by dense snapshot-local
/// occurrence ID: only reference expressions contain `Some(ReferenceTarget)`;
/// all other authored expression occurrences contain `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ValidatedGrammarSource {
	pub(crate) rules: Vec<SourceRule>,
	pub(super) axiom: String,
	pub(super) axiom_span: Span,
	pub(super) axiom_name_span: Span,
	pub(crate) references: Vec<Option<ReferenceTarget>>,
	/// Resolved source-rule target named by the axiom declaration.
	pub(super) axiom_rule: SourceRuleId,
	/// Declared parser-facing terminals, in authored order. Widened to the
	/// crate so the combined source environment can report the explicit
	/// external terminal identities a linked language declares.
	pub(crate) named_terminals: Vec<NamedTerminal>,
}
/// Validates declarations and resolves all authored references.
///
/// Source-rule IDs are dense declaration-order identities. On any lexical,
/// syntax, or semantic failure this returns no validated snapshot.
///
/// `linked` is `Some` exactly for a parser section of a combined source that
/// carries a `lexer` section: the visible terminal environment then includes
/// the emitted terminals, a quoted literal must have a producer (emitted or
/// declared), and a grammar rule colliding with an emitted terminal identity is
/// refused. `None` is the unlinked projection: references resolve against rules
/// and declared terminals only, and bare literals remain external terminal
/// identities for host-supplied token streams.
pub(super) fn validate_and_resolve(
	rules: Vec<SourceRule>,
	axiom: String,
	axiom_span: Span,
	axiom_name_span: Span,
	occurrence_count: usize,
	named_terminals: Vec<NamedTerminal>,
	linked: Option<&LinkedTerminals>,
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
	// The same collision rule extends to the linked terminal environment: a
	// grammar rule and an emitted terminal identity are distinct parser-facing
	// concepts, and a reference could never reach the emitted one (rule
	// references resolve rule-first), so the pairing is ambiguous rather than
	// layered. Report the emitting declaration's span; among several emitters
	// the earliest-authored one is reported, keeping the diagnostic
	// deterministic without worklist ordering.
	if let Some(linked) = linked {
		for rule in &rules {
			if terminals.contains_key(&rule.name) {
				continue; // the declared-side check above owns this collision
			}
			if let Some(evidence) = linked.get(&rule.name).map(|e| &e[0]) {
				return Err(GrammarSourceError {
					kind: GrammarSourceErrorKind::TerminalNameCollision(rule.name.clone()),
					span: evidence.rule_span,
				});
			}
		}
	}
	// Only reference occurrences receive a target; structural and literal slots
	// remain `None` in the occurrence-indexed vector.
	let mut references = vec![None; occurrence_count];
	for rule in &rules {
		resolve(&rule.expression, &names, &terminals, linked, &mut references)?;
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
	linked: Option<&LinkedTerminals>,
	refs: &mut [Option<ReferenceTarget>],
) -> Result<(), GrammarSourceError> {
	match &expr.kind {
		ExpressionKind::Reference { name } => {
			let span = expr.span;
			if let Some(rule) = names.get(name) {
				refs[expr.id.0] = Some(ReferenceTarget::Rule(*rule));
			} else if terminals.contains_key(name) || linked.is_some_and(|l| l.contains(name)) {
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
		| ExpressionKind::OneOrMore(x) => resolve(x, names, terminals, linked, refs)?,
		ExpressionKind::Sequence(xs) | ExpressionKind::Alternation(xs) => {
			for x in xs {
				resolve(x, names, terminals, linked, refs)?
			}
		}
		ExpressionKind::Literal(value) => {
			// In a linked environment a quoted literal names a terminal identity
			// the scanner must be able to produce: emitted by a linked lexical
			// rule or declared as an intentional external terminal. The literal
			// notation still names the terminal, never a text predicate — a rule
			// whose *pattern* matches the spelling but emits a different terminal
			// does not produce the identity, so text match is not a producer.
			if let Some(linked) = linked {
				if !terminals.contains_key(value) && !linked.contains(value) {
					return Err(GrammarSourceError {
						kind: GrammarSourceErrorKind::LinkedTerminalWithoutProducer(value.clone()),
						span: expr.span,
					});
				}
			}
		}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
	Ok(())
}
