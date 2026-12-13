//! Lexical instantiation of the shared position-component stage.
//!
//! This module builds the source-position component of one authored scanner
//! rule: it expands the rule's native expression into one generated position
//! per consuming scalar occurrence, derives the shared position relations over
//! those occurrences, and constructs the canonically ordered
//! [`PositionComponent`] from [`crate::component`]. Like the grammar side, it
//! is a *construction* stage: it produces the finite component with complete
//! source causes, not an execution loop. Scanner execution remains the
//! production recognizer's job; this component is the authored-structure
//! counterpart that later linking stages will consume.
//!
//! # Label domain: scalar sets, not calls
//!
//! Every position here consumes exactly one Unicode scalar, labelled by a
//! [`ScalarAtom`]: a single scalar from a literal, an authored class, a
//! complemented class, or an *unevaluated* Unicode property query. A fragment
//! reference is **not** a call: it is an acyclic inlining, expanded per
//! occurrence, so the component never carries a lexical "callee". This is the
//! lexical counterpart of the grammar instantiation, whose references are atomic
//! recursive calls; the two label domains share the construction algebra only
//! and must not be conflated.
//!
//! # Per-occurrence fragment instantiation
//!
//! A named fragment is instantiated **per reference occurrence**, mirroring the
//! production regular-expression resolver: expansion re-enters the definition
//! for every reference, charges the expansion budget again, and builds a fresh
//! subtree, so each call site continues into its own following context. Sharing
//! one compiled subexpression between call sites — the size-saving optimisation
//! — would admit words no authored rule denotes (with `F = "x"`, `R1 = "a" F "b"`
//! and `R2 = "y" F "c"`, a shared exit additionally admits `xac` and `yab`).
//! The executable discriminators are in this module's tests.
//!
//! Cyclic fragment references are refused typed ([`LexicalComponentError::FragmentCycle`]),
//! and so is any expansion exceeding the configured budget or nesting depth —
//! the same resource limits the production resolver applies. A fragment
//! expansion whose size grows exponentially with its chain depth
//! (`F₀ = "x"`, `Fₙ₊₁ = Fₙ Fₙ`) is therefore refused, never approximated: the
//! component stage has no bounded-overapproximation mode.
//!
//! The derived relation is bounded separately from the expanded tree: the
//! cardinality preflight of [`crate::component`] counts structural FOLLOW cause
//! memberships and refuses with
//! [`LexicalComponentError::RelationCauseLimitExceeded`] before the first pair is
//! materialised. The budgets are independent because the quantities are: the
//! expansion budget counts visited nodes, this one counts the relation those
//! nodes denote, which a nullable repetition makes quadratic in the node count
//! (`"a"? "a"? …` fits any expansion budget while charging one boundary cause per
//! position pair). Neither is a byte bound, and neither is a statement about the
//! rule's language.
//!
//! # Generated identity and provenance
//!
//! Authored occurrences keep their source identity: a structural node outside
//! any fragment instance keeps the identity of its authored counterpart.
//! Consuming positions, by contrast, always carry generated component
//! identities — every scalar of a quoted literal, every alternating form of a
//! mixed class, every per-occurrence fragment instance, and every one-to-one
//! authored atom — because a position is a component-local identity. The
//! provenance sidecar records, for each generated position, the authored
//! occurrence it derives from and the generation causes that produced it.
//! Generated identities are allocated after every authored identity in the
//! source unit and are deterministic for identical source and limits, so the
//! constructed component is reproducible.
//!
//! Every generated position records an [`ExpansionProvenance`] entry: the
//! authored occurrence it directly derives from (`origin`) plus the ordered
//! generation causes that produced it — outermost fragment instance first,
//! local event (scalar decomposition, class part, or 1:1 keep) last. The
//! provenance sidecar is what keeps the identity chain answerable: a generated
//! position can always be traced back to the authored source node that caused
//! it, through every fragment instance it passed through.
//!
//! # Staging boundaries
//!
//! * Counted repetition (`X{m,n}`) is refused ([`LexicalComponentError::CountedRepetitionUnsupported`]):
//!   its correct component needs one generated position per counted copy with
//!   definition/caller causes, which is a domain expansion decision deferred
//!   with the rest of counted-repetition positions. The production recognizer
//!   already implements counted repetition semantically; this stage simply does
//!   not construct components for it yet.
//! * Unicode properties are carried as authored queries and evaluated by the
//!   backend, exactly as the production resolver does. The component stage
//!   never expands a property into a range list — that is what lets the
//!   compiled specification record *which* property was authored.
//! * Nullability is recorded, not rejected: a component whose RHS is structurally
//!   nullable carries the nullable-entry final record like any other component.
//!   Whether the *scanner* may accept a rule nullable as a whole is the plan
//!   construction's existing refusal, unchanged here.
//!
//! # Equivalence contract
//!
//! For a rule whose production recognizer is constructible (non-nullable as a
//! whole, no empty-language or malformed class members), the component's scalar
//! language equals the recognizer's language for the same authored source:
//! every position consumes exactly the scalars its authored atom denotes, and
//! the shared algebra composes them exactly as the regular-expression semantics
//! do. The tests in this module verify that contract by sweeping small
//! alphabets against the production recognizer compiled from the same source —
//! the equivalence is checked against production, not assumed.

use super::Span;
use super::ast::{
	ClassExpr, ClassMember, SourceExpression, SourceExpressionKind, SourceFragment, SourceRange,
};
use crate::component::{self, AuthoredPosition, PositionComponent, PositionRelations};
use crate::lex::Limits;
use crate::lex::regular::{UnicodePropertyQuery, UnicodeScalarRange};
use crate::source_expr::{OccurrenceId, SourceExpr};
use std::collections::BTreeMap;

/// One scalar-consuming label of the lexical component instantiation.
///
/// The label denotes a set of single Unicode scalars. Properties are carried as
/// the authored query, unevaluated: evaluating them is backend work, and keeping
/// the query is what preserves *which* property was authored.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ScalarAtom {
	/// One scalar denoted by an authored literal character.
	SingleScalar(char),
	/// An authored (possibly empty) set of scalar ranges. An empty set denotes
	/// the empty language, kept as the authored empty class.
	Class(Vec<UnicodeScalarRange>),
	/// An authored complemented class over scalar ranges.
	NegatedClass(Vec<UnicodeScalarRange>),
	/// An authored Unicode property query, carried unevaluated.
	UnicodeProperty { query: UnicodePropertyQuery, negated: bool },
}

/// State-generation reason in the lexical instantiation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LexicalPositionReason {
	/// The synthetic component entry (the rule boundary).
	DedicatedEntry,
	/// One generated scalar position instance.
	ScalarInstance,
}

/// One generation event that produced a generated position occurrence.
///
/// Causes compose per nesting level: a position generated inside a fragment
/// instance that itself came from a literal decomposition records the instance
/// cause first and the decomposition cause last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GenerationCause {
	/// The position corresponds 1:1 to one authored consuming occurrence (an
	/// atom whose authored form already denotes exactly one scalar set).
	Kept,
	/// One of `total` scalar positions generated from one authored literal
	/// occurrence (UTF-8 scalar decomposition).
	ScalarDecomposition { index: usize, total: usize },
	/// One of `total` positions generated from one authored class occurrence
	/// whose members denote more than one alternating scalar-set form.
	ClassPart { index: usize, total: usize },
	/// The position was generated inside one per-occurrence fragment instance.
	/// `reference` is the authored reference occurrence that instantiated the
	/// fragment; `definition_span` is the instantiated definition's span.
	FragmentInstance { name: String, reference: OccurrenceId, definition_span: Span },
}

/// Provenance of one generated position occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GeneratedProvenance {
	/// The generated occurrence identity (a component state's identity source).
	pub occurrence: OccurrenceId,
	/// The authored occurrence this position directly derives from: the source
	/// node that generated it, whether in the rule body or a fragment definition.
	pub origin: OccurrenceId,
	/// Generation events, outermost fragment instance first, local event last.
	/// Empty only for positions with no generation event — which the expansion
	/// never produces: every generated position records what generated it.
	pub causes: Vec<GenerationCause>,
}

/// Complete provenance of one rule component's generated positions.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct ExpansionProvenance {
	entries: Vec<GeneratedProvenance>,
}

impl ExpansionProvenance {
	/// All provenance entries, in canonical occurrence order.
	pub(crate) fn entries(&self) -> &[GeneratedProvenance] { &self.entries }
	/// The provenance of one generated occurrence, if it is a generated position.
	pub(crate) fn entry(&self, occurrence: OccurrenceId) -> Option<&GeneratedProvenance> {
		self
			.entries
			.binary_search_by_key(&occurrence, |entry| entry.occurrence)
			.ok()
			.map(|index| &self.entries[index])
	}
}

/// Typed failure of the lexical component stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LexicalComponentError {
	/// A reference names no authored fragment. `chain` is the reference chain
	/// followed so far, ending with the unknown name.
	UnknownFragment { name: String, span: Span, chain: Vec<String> },
	/// Fragment references recurse. The chain starts and ends with the same
	/// name, making the deterministic cycle explicit.
	FragmentCycle { chain: Vec<String> },
	/// Expansion exceeded the configured structural budget (the same limit the
	/// production resolver applies to expanded expressions).
	ExpansionLimitExceeded { charged: usize, limit: usize },
	/// Expansion nesting exceeded the configured depth limit.
	ExpansionDepthExceeded { depth: usize, limit: usize },
	/// Counted repetition is a staging boundary of this stage (see the module
	/// documentation): its component needs per-copy generated positions.
	CountedRepetitionUnsupported { span: Span },
	/// The shared stage's cardinality preflight refused the expanded expression:
	/// its structural FOLLOW cause memberships exceed the configured budget, so
	/// the relation was never materialised. `causes` is the saturated
	/// membership count the refusal carries (`min(exact, limit + 1)`).
	///
	/// A resource refusal only — the expression's language, productivity or
	/// emptiness is not in question, and a structurally dead expression over the
	/// budget refuses exactly like a productive one.
	RelationCauseLimitExceeded { causes: usize, limit: usize },
	/// The shared construction stage reported a structural failure. Unreachable
	/// for well-formed expansions — every relation endpoint is a generated
	/// position — but mapped typed rather than panicked.
	PositionConstruction(crate::component::ConstructError),
}

/// The constructed lexical position component of one authored rule, with the
/// provenance of its generated positions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LexicalComponent {
	/// The canonically ordered position component over scalar-set labels.
	pub(crate) component: PositionComponent<ScalarAtom, Span, LexicalPositionReason>,
	/// Provenance of every generated position occurrence.
	pub(crate) provenance: ExpansionProvenance,
}

/// One active fragment instance during expansion (provenance context).
#[derive(Clone, Debug)]
struct InstanceMark {
	name: String,
	reference: OccurrenceId,
	definition_span: Span,
}

/// Expansion state: allocation, budget, provenance, and position collection.
struct Expander<'a> {
	fragments: BTreeMap<&'a str, &'a SourceFragment>,
	limits: &'a Limits,
	/// Next generated occurrence identity. Generated identities start strictly
	/// after every authored identity in the source unit.
	next_id: usize,
	/// Expansion budget charged so far (mirrors the production resolver's
	/// accounting: one per visited node, literal UTF-8 bytes, class range counts).
	charge_total: usize,
	instances: Vec<InstanceMark>,
	provenance: Vec<GeneratedProvenance>,
	positions: Vec<AuthoredPosition<Span, ScalarAtom, LexicalPositionReason>>,
}

impl<'a> Expander<'a> {
	fn alloc(&mut self) -> OccurrenceId {
		let id = OccurrenceId(self.next_id);
		self.next_id += 1;
		id
	}
	fn charge(&mut self, amount: usize) -> Result<(), LexicalComponentError> {
		let limit = self.limits.regular_expression_expansion;
		let Some(charged) = self.charge_total.checked_add(amount) else {
			return Err(LexicalComponentError::ExpansionLimitExceeded { charged: usize::MAX, limit });
		};
		if charged > limit {
			return Err(LexicalComponentError::ExpansionLimitExceeded { charged, limit });
		}
		self.charge_total = charged;
		Ok(())
	}

	/// Generates one scalar position occurrence and records its provenance.
	fn emit_atom(
		&mut self,
		origin: OccurrenceId,
		span: Span,
		atom: ScalarAtom,
		local: GenerationCause,
		carrier: ClassExpr,
	) -> SourceExpression {
		let occurrence = self.alloc();
		let mut causes: Vec<GenerationCause> = self
			.instances
			.iter()
			.map(|instance| GenerationCause::FragmentInstance {
				name: instance.name.clone(),
				reference: instance.reference,
				definition_span: instance.definition_span,
			})
			.collect();
		causes.push(local);
		self.provenance.push(GeneratedProvenance { occurrence, origin, causes });
		self.positions.push(AuthoredPosition {
			occurrence,
			span,
			symbol: atom,
			reason: LexicalPositionReason::ScalarInstance,
		});
		SourceExpr { id: occurrence, span, annotation: None, kind: SourceExpressionKind::Atom(carrier) }
	}

	/// Generates one structural node with a fresh generated identity (no
	/// position; identity only). Used for nodes the expansion itself creates,
	/// such as the sequence wrapper around a decomposed literal.
	fn gen_node(&mut self, kind: SourceExpressionKind, span: Span) -> SourceExpression {
		let id = self.alloc();
		SourceExpr { id, span, annotation: None, kind }
	}

	/// Identity for the structural wrapper of one authored expression node.
	///
	/// Outside any fragment instance a structural node corresponds one-to-one
	/// to its authored occurrence and keeps that authored identity; inside a
	/// fragment instance the node is a per-occurrence clone and receives a
	/// fresh generated identity. Consuming positions are unaffected: they
	/// always carry generated identities with provenance.
	fn struct_node(
		&mut self,
		expression: &SourceExpression,
		kind: SourceExpressionKind,
	) -> SourceExpression {
		let id = if self.instances.is_empty() { expression.id } else { self.alloc() };
		SourceExpr { id, span: expression.span, annotation: None, kind }
	}
}

/// Builds the source-position component of one authored rule expression.
///
/// `expression` is the rule's native RHS (a [`SourcePattern::Regular`]); whole-rule
/// raw regexes have no authored positions to construct and are not inputs here.
/// `fragments` is the source unit's fragment environment; references resolve only
/// in that namespace. `limits` supplies the same expansion budget and depth limit
/// the production resolver applies.
///
/// The component entry span is the RHS span. The result is deterministic for
/// identical source and limits: generated identities, provenance order and the
/// constructed component are canonical functions of the inputs.
pub(crate) fn build_component<'a>(
	expression: &SourceExpression,
	fragments: impl IntoIterator<Item = &'a SourceFragment>,
	limits: &Limits,
) -> Result<LexicalComponent, LexicalComponentError> {
	// Fragment environment: names are unique in a parsed source unit (the parser
	// rejects duplicates); first-wins keeps the lookup total regardless. The max
	// scan covers every authored identity in one pass, including any shadowed
	// duplicate, so generated identities can never collide with authored ones.
	let mut environment: BTreeMap<&str, &SourceFragment> = BTreeMap::new();
	let mut max_id = expression.id;
	collect_max_id(expression, &mut max_id);
	for fragment in fragments {
		collect_max_id(&fragment.expression, &mut max_id);
		environment.entry(fragment.name.as_str()).or_insert(fragment);
	}

	let mut expander = Expander {
		fragments: environment,
		limits,
		next_id: max_id.0 + 1,
		charge_total: 0,
		instances: Vec::new(),
		provenance: Vec::new(),
		positions: Vec::new(),
	};
	let expanded = expand(expression, 1, &mut Vec::new(), &mut expander)?;
	let relations =
		PositionRelations::derive_bounded(&expanded, expander.next_id, limits.position_relation_causes)
			.map_err(|error| {
				match error {
					// Unreachable: the expansion refuses counted repetition before the
					// algebra ever sees one. Mapped typed so a future shape change fails as
					// a diagnostic, not a panic.
					component::PositionAlgebraError::CountedRepetition { span } => {
						LexicalComponentError::CountedRepetitionUnsupported { span }
					}
					// Reachable: the expansion budget bounds the expanded *tree*, while this
					// budget bounds the relation it denotes, which can be quadratic in it
					// (`(a? a? …)` charges no expansion beyond its nodes but one boundary
					// cause per position pair).
					component::PositionAlgebraError::RelationCauseLimitExceeded { causes, limit } => {
						LexicalComponentError::RelationCauseLimitExceeded { causes, limit }
					}
				}
			})?;
	let constructed = component::construct(
		expanded.span,
		LexicalPositionReason::DedicatedEntry,
		expander.positions,
		&relations,
	)
	.map_err(LexicalComponentError::PositionConstruction)?;

	// Canonical provenance order for reproducible publication.
	let mut provenance = expander.provenance;
	provenance.sort_by_key(|entry| entry.occurrence);
	Ok(LexicalComponent {
		component: constructed,
		provenance: ExpansionProvenance { entries: provenance },
	})
}

/// Expands one authored expression into the generated tree the algebra consumes.
///
/// Structural nodes outside fragment instances keep the identity of their
/// authored counterparts; their subtrees are still expanded in place. Nodes
/// inside a fragment instance are per-occurrence clones with fresh generated
/// identities. Consuming positions always carry generated identities; the
/// provenance sidecar ties each one back to the authored occurrence that
/// caused it.
fn expand(
	expression: &SourceExpression,
	depth: usize,
	chain: &mut Vec<String>,
	expander: &mut Expander,
) -> Result<SourceExpression, LexicalComponentError> {
	if depth > expander.limits.regular_expression_depth {
		return Err(LexicalComponentError::ExpansionDepthExceeded {
			depth,
			limit: expander.limits.regular_expression_depth,
		});
	}
	expander.charge(1)?;
	Ok(match &expression.kind {
		SourceExpressionKind::Literal(text) => {
			// One position per UTF-8 scalar of the literal. The literal notation
			// names consuming occurrences, so a multi-scalar literal denotes a
			// sequence of scalar positions, each traced to this occurrence.
			expander.charge(text.len())?;
			let scalars: Vec<char> = text.chars().collect();
			match scalars.len() {
				0 => {
					// The empty literal denotes the empty word: a nullable
					// structural carrier with no positions.
					expander.gen_node(SourceExpressionKind::Sequence(Vec::new()), expression.span)
				}
				1 => {
					let atom = ScalarAtom::SingleScalar(scalars[0]);
					let carrier = ClassExpr {
						negated: false,
						members: vec![ClassMember::Range(SourceRange {
							start: scalars[0],
							end: scalars[0],
							span: expression.span,
						})],
					};
					expander.emit_atom(
						expression.id,
						expression.span,
						atom,
						GenerationCause::ScalarDecomposition { index: 0, total: 1 },
						carrier,
					)
				}
				total => {
					let mut parts = Vec::with_capacity(total);
					for (index, scalar) in scalars.iter().enumerate() {
						let carrier = ClassExpr {
							negated: false,
							members: vec![ClassMember::Range(SourceRange {
								start: *scalar,
								end: *scalar,
								span: expression.span,
							})],
						};
						parts.push(expander.emit_atom(
							expression.id,
							expression.span,
							ScalarAtom::SingleScalar(*scalar),
							GenerationCause::ScalarDecomposition { index, total },
							carrier,
						));
					}
					expander.gen_node(SourceExpressionKind::Sequence(parts), expression.span)
				}
			}
		}
		SourceExpressionKind::Atom(class) => expand_atom(expression, class, expander)?,
		SourceExpressionKind::Reference { name } => {
			// Per-occurrence fragment instantiation: re-enter the definition for
			// this reference, charge the budget again, and build a fresh subtree
			// so this call site continues into its own following context.
			if let Some(cycle_start) = chain.iter().position(|part| part == name) {
				let mut cycle = chain[cycle_start..].to_vec();
				cycle.push(name.clone());
				return Err(LexicalComponentError::FragmentCycle { chain: cycle });
			}
			let Some(definition) = expander.fragments.get(name.as_str()) else {
				let mut reference_chain = chain.clone();
				reference_chain.push(name.clone());
				return Err(LexicalComponentError::UnknownFragment {
					name: name.clone(),
					span: expression.span,
					chain: reference_chain,
				});
			};
			chain.push(name.clone());
			expander.instances.push(InstanceMark {
				name: name.clone(),
				reference: expression.id,
				definition_span: definition.span,
			});
			let result = expand(&definition.expression, depth + 1, chain, expander);
			expander.instances.pop();
			chain.pop();
			result?
		}
		SourceExpressionKind::Group(inner) => {
			let child = expand(inner, depth + 1, chain, expander)?;
			expander.struct_node(expression, SourceExpressionKind::Group(Box::new(child)))
		}
		SourceExpressionKind::Sequence(parts) => {
			let mut children = Vec::with_capacity(parts.len());
			for part in parts {
				children.push(expand(part, depth + 1, chain, expander)?);
			}
			expander.struct_node(expression, SourceExpressionKind::Sequence(children))
		}
		SourceExpressionKind::Alternation(parts) => {
			let mut children = Vec::with_capacity(parts.len());
			for part in parts {
				children.push(expand(part, depth + 1, chain, expander)?);
			}
			expander.struct_node(expression, SourceExpressionKind::Alternation(children))
		}
		SourceExpressionKind::Optional(inner) => {
			let child = expand(inner, depth + 1, chain, expander)?;
			expander.struct_node(expression, SourceExpressionKind::Optional(Box::new(child)))
		}
		SourceExpressionKind::ZeroOrMore(inner) => {
			let child = expand(inner, depth + 1, chain, expander)?;
			expander.struct_node(expression, SourceExpressionKind::ZeroOrMore(Box::new(child)))
		}
		SourceExpressionKind::OneOrMore(inner) => {
			let child = expand(inner, depth + 1, chain, expander)?;
			expander.struct_node(expression, SourceExpressionKind::OneOrMore(Box::new(child)))
		}
		// Counted repetition is a staging boundary of this stage: one authored
		// count denotes one or more generated copies, and generating those copies
		// with definition/caller causes is a deferred domain expansion decision.
		// The production recognizer implements counted repetition semantically;
		// this construction stage refuses it typed rather than approximating it.
		SourceExpressionKind::Repeat { .. } => {
			return Err(LexicalComponentError::CountedRepetitionUnsupported { span: expression.span });
		}
	})
}

/// Expands one authored class atom into its scalar-set position(s).
///
/// Mirrors the production lowering's class semantics: an authored union class
/// denotes one scalar-range set plus one property form per property member —
/// the alternation of those forms. A class with exactly one form keeps that
/// form as a single position; a class with no members stays the authored empty
/// class (the empty scalar set), never an absent subexpression.
fn expand_atom(
	expression: &SourceExpression,
	class: &ClassExpr,
	expander: &mut Expander,
) -> Result<SourceExpression, LexicalComponentError> {
	if class.negated {
		// The parser rejects property members in a negated class, so only
		// authored scalar ranges reach the complement.
		let ranges: Vec<UnicodeScalarRange> = class
			.members
			.iter()
			.filter_map(|member| match member {
				ClassMember::Range(range) => Some(UnicodeScalarRange::new(range.start, range.end)),
				ClassMember::Property { .. } => None,
			})
			.collect();
		expander.charge(ranges.len())?;
		let carrier = class.clone();
		Ok(expander.emit_atom(
			expression.id,
			expression.span,
			ScalarAtom::NegatedClass(ranges),
			GenerationCause::Kept,
			carrier,
		))
	} else {
		let mut parts: Vec<(ScalarAtom, ClassExpr)> = Vec::new();
		let mut ranges = Vec::new();
		let mut range_members: Vec<ClassMember> = Vec::new();
		for member in &class.members {
			match member {
				ClassMember::Range(range) => {
					ranges.push(UnicodeScalarRange::new(range.start, range.end));
					range_members.push(member.clone());
				}
				ClassMember::Property { query, negated, .. } => parts.push((
					ScalarAtom::UnicodeProperty { query: query.clone(), negated: *negated },
					ClassExpr { negated: false, members: vec![member.clone()] },
				)),
			}
		}
		if !ranges.is_empty() {
			parts.insert(
				0,
				(ScalarAtom::Class(ranges.clone()), ClassExpr { negated: false, members: range_members }),
			);
		}
		expander.charge(ranges.len())?;
		match parts.len() {
			// A class with no members stays the authored empty class.
			0 => {
				let carrier = class.clone();
				Ok(expander.emit_atom(
					expression.id,
					expression.span,
					ScalarAtom::Class(Vec::new()),
					GenerationCause::Kept,
					carrier,
				))
			}
			1 => {
				let (atom, carrier) = parts.pop().expect("one part");
				Ok(expander.emit_atom(expression.id, expression.span, atom, GenerationCause::Kept, carrier))
			}
			total => {
				let mut children = Vec::with_capacity(total);
				for (index, (atom, carrier)) in parts.into_iter().enumerate() {
					children.push(expander.emit_atom(
						expression.id,
						expression.span,
						atom,
						GenerationCause::ClassPart { index, total },
						carrier,
					));
				}
				Ok(expander.gen_node(SourceExpressionKind::Alternation(children), expression.span))
			}
		}
	}
}

/// Collects the maximum authored occurrence identity in one expression tree.
fn collect_max_id(expression: &SourceExpression, max: &mut OccurrenceId) {
	if expression.id > *max {
		*max = expression.id;
	}
	match &expression.kind {
		SourceExpressionKind::Atom(_)
		| SourceExpressionKind::Literal(_)
		| SourceExpressionKind::Reference { .. } => {}
		SourceExpressionKind::Group(inner)
		| SourceExpressionKind::Optional(inner)
		| SourceExpressionKind::ZeroOrMore(inner)
		| SourceExpressionKind::OneOrMore(inner) => collect_max_id(inner, max),
		SourceExpressionKind::Sequence(parts) | SourceExpressionKind::Alternation(parts) => {
			for part in parts {
				collect_max_id(part, max);
			}
		}
		SourceExpressionKind::Repeat { expression, .. } => collect_max_id(expression, max),
	}
}
#[cfg(test)]
mod tests {
	//! Discriminators and equivalence evidence for the lexical component stage.
	//!
	//! The oracle is the production recognizer: the same authored source goes
	//! through the production lowering into a `LexicalSpec`, the plan is compiled
	//! with the production resolver, and rule-scoped membership is read from
	//! `scan_at`. Component/recognizer language equivalence is swept over small
	//! alphabets and checked against production, never assumed.
	//!
	//! The membership DP below is test-only: it evaluates class/scalar labels
	//! directly. Unicode property labels are evaluated by the backend, so
	//! expressions containing properties are covered by structural tests, not
	//! swept.

	use super::*;
	use crate::component::FinalKind;
	use crate::lex::{LexicalRuleId, RecognizerPlan};

	// ---- helpers ----

	fn snapshot(source: &str) -> super::super::ast::SourceLexerSpec {
		let tokens = super::super::lexer::lex(source).expect("test source must lex");
		super::super::parser::Parser::new(&tokens).parse().expect("test source must parse")
	}

	/// The component of one authored rule, found by name.
	fn component_of_named(source: &str, rule_name: &str) -> LexicalComponent {
		let spec = snapshot(source);
		let rule = spec
			.rules()
			.find(|rule| rule.name == rule_name)
			.unwrap_or_else(|| panic!("snapshot must contain rule {rule_name}"));
		let expr = match &rule.pattern {
			super::super::ast::SourcePattern::Regular(expr) => expr,
			other => panic!("component test rule must use a native expression, got {other:?}"),
		};
		build_component(expr, spec.fragments(), &Limits::default())
			.unwrap_or_else(|error| panic!("component must construct: {error:?}"))
	}

	/// The production recognizer plan compiled from the same authored source,
	/// plus the lowered identity of one authored rule name.
	fn oracle(source: &str, rule_name: &str) -> (RecognizerPlan, LexicalRuleId) {
		let lowered = super::super::lowering::lower(snapshot(source));
		let plan = RecognizerPlan::compile(&lowered, &Limits::default())
			.unwrap_or_else(|error| panic!("oracle plan must compile: {error:?}"));
		let rule = lowered
			.rules()
			.iter()
			.find(|rule| rule.provenance.as_deref() == Some(rule_name))
			.unwrap_or_else(|| panic!("oracle spec must contain rule {rule_name}"));
		(plan, rule.id)
	}

	/// Membership in the production recognizer's language: the rule matches the
	/// whole word starting at offset zero.
	fn oracle_accepts(plan: &RecognizerPlan, rule_id: LexicalRuleId, word: &str) -> bool {
		match plan.scan_at(word, 0, &[rule_id]) {
			None => false,
			Some(recognition) => recognition.end == word.len() && recognition.rule_ids.contains(&rule_id),
		}
	}

	/// Membership by scalar-set DP over the constructed component: every
	/// transition consumes exactly one scalar matching its label, and acceptance
	/// means a final state is reachable after consuming the whole word.
	fn component_accepts(component: &LexicalComponent, word: &str) -> bool {
		let states = &component.component.states;
		let transitions = &component.component.transitions;
		let mut reachable = vec![false; states.len()];
		reachable[0] = true;
		for scalar in word.chars() {
			let mut next = vec![false; states.len()];
			for transition in transitions {
				if reachable[transition.from] && scalar_matches(&transition.symbol, scalar) {
					next[transition.to] = true;
				}
			}
			reachable = next;
		}
		component.component.finals.iter().any(|state| reachable[*state])
	}

	fn scalar_matches(atom: &ScalarAtom, scalar: char) -> bool {
		match atom {
			ScalarAtom::SingleScalar(denoted) => *denoted == scalar,
			ScalarAtom::Class(ranges) => in_ranges(ranges, scalar),
			ScalarAtom::NegatedClass(ranges) => !in_ranges(ranges, scalar),
			ScalarAtom::UnicodeProperty { .. } => {
				unreachable!(
					"the membership sweep excludes property expressions; property evaluation is backend work"
				)
			}
		}
	}

	fn in_ranges(ranges: &[UnicodeScalarRange], scalar: char) -> bool {
		ranges.iter().any(|range| range.start <= scalar && scalar <= range.end)
	}

	/// All words over `alphabet` up to `max_len` inclusive (exhaustive sweep).
	fn words(alphabet: &[char], max_len: usize) -> Vec<String> {
		let mut words = vec![String::new()];
		let mut frontier = vec![String::new()];
		for _ in 0..max_len {
			let mut next = Vec::new();
			for word in &frontier {
				for scalar in alphabet {
					next.push(format!("{word}{scalar}"));
				}
			}
			words.extend(next.iter().cloned());
			frontier = next;
		}
		words
	}

	/// One sweep case: asserts component/oracle language equivalence on every
	/// enumerated word.
	fn sweep(source: &str, rule_name: &str, alphabet: &[char], max_len: usize) {
		let component = component_of_named(source, rule_name);
		let (plan, rule_id) = oracle(source, rule_name);
		for word in words(alphabet, max_len) {
			assert_eq!(
				component_accepts(&component, &word),
				oracle_accepts(&plan, rule_id, &word),
				"component and production recognizer must agree on {word:?} for rule {rule_name}"
			);
		}
	}

	// ---- structural discriminators ----

	#[test]
	fn literal_scalars_decompose_into_one_position_per_scalar() {
		// One authored literal occurrence is one source identity but three
		// consuming positions; provenance ties every position back to that
		// occurrence with its decomposition index.
		let component = component_of_named("R = \"abc\" -> T\n", "R");
		assert_eq!(component.component.states.len(), 4, "entry plus three scalar positions");
		let entries = component.provenance.entries();
		assert_eq!(entries.len(), 3);
		assert!(
			entries.windows(2).all(|pair| pair[0].origin == pair[1].origin),
			"all positions trace to one literal occurrence"
		);
		for (index, entry) in entries.iter().enumerate() {
			assert_eq!(
				entry.causes,
				vec![GenerationCause::ScalarDecomposition { index, total: 3 }],
				"position {index} records its decomposition event"
			);
			let found = component
				.provenance
				.entry(entry.occurrence)
				.unwrap_or_else(|| panic!("provenance must be lookable by generated identity"));
			assert_eq!(found, entry, "identity lookup agrees with the sorted list");
		}
	}

	#[test]
	fn single_scalar_literal_is_one_position() {
		let component = component_of_named("R = \"a\" -> T\n", "R");
		assert_eq!(component.component.states.len(), 2);
		assert_eq!(component.provenance.entries().len(), 1);
		assert_eq!(
			component.provenance.entries()[0].causes,
			vec![GenerationCause::ScalarDecomposition { index: 0, total: 1 }]
		);
	}

	#[test]
	fn empty_literal_is_a_nullable_structural_carrier() {
		// The empty literal denotes the empty word: one nullable structural
		// carrier, no consuming positions. The component records it; whether a
		// scanner may accept it is the plan construction's existing refusal.
		let source = "R = \"\" -> T\n";
		let component = component_of_named(source, "R");
		assert_eq!(component.component.states.len(), 1, "entry only");
		assert!(component.component.finals.contains(&0));
		assert!(component_accepts(&component, ""));
		assert!(!component_accepts(&component, "a"));
		let lowered = super::super::lowering::lower(snapshot(source));
		assert!(
			RecognizerPlan::compile(&lowered, &Limits::default()).is_err(),
			"the plan must refuse the empty-language rule"
		);
	}

	#[test]
	fn fragment_instances_are_per_occurrence_with_distinct_provenance() {
		// The same fragment definition instantiated at two reference occurrences
		// yields two distinct position instances, each traced to its own
		// reference occurrence and to the shared authored definition occurrence.
		let source = "fragment D = [0-9];\nR = D+ (\".\" D+)? -> T\n";
		let component = component_of_named(source, "R");
		// positions: first D+ instance, ".", second D+ instance
		assert_eq!(component.component.states.len(), 4);
		let digit_entries: Vec<_> =
			component.provenance.entries().iter().filter(|entry| entry.causes.len() == 2).collect();
		assert_eq!(digit_entries.len(), 2, "one position per D instantiation");
		assert_eq!(
			digit_entries[0].origin, digit_entries[1].origin,
			"both instances trace to the same authored definition occurrence"
		);
		let references: Vec<OccurrenceId> = digit_entries
			.iter()
			.map(|entry| match &entry.causes[0] {
				GenerationCause::FragmentInstance { reference, .. } => *reference,
				other => panic!("expected a fragment instance cause, got {other:?}"),
			})
			.collect();
		assert_ne!(references[0], references[1], "distinct reference occurrences");
	}

	#[test]
	fn group_structure_is_preserved_without_becoming_positions() {
		// A group is source structure, not a consuming occurrence: ("ab")+ has
		// two scalar positions and no group state.
		let component = component_of_named("R = (\"ab\")+ -> T\n", "R");
		assert_eq!(component.component.states.len(), 3, "entry plus two scalar positions");
		assert_eq!(component.provenance.entries().len(), 2);
	}

	// ---- crosstalk discriminators ----

	#[test]
	fn repeated_fragment_occurrences_do_not_cross_continuations() {
		// With a shared fragment exit, the second occurrence could continue into
		// the first's context (or vice versa). Per-occurrence inlining keeps each
		// call site's continuation: axb/cxd are in the language, axd/cxb are not.
		let source = "fragment F = \"x\";\nR = \"a\" F \"b\" | \"c\" F \"d\" -> T\n";
		let component = component_of_named(source, "R");
		let (plan, rule_id) = oracle(source, "R");
		for word in ["axb", "cxd"] {
			assert!(component_accepts(&component, word), "{word} must be accepted");
			assert!(oracle_accepts(&plan, rule_id, word), "oracle must accept {word}");
		}
		for word in ["axd", "cxb", "x", ""] {
			assert!(!component_accepts(&component, word), "{word} must be rejected");
			assert!(!oracle_accepts(&plan, rule_id, word), "oracle must reject {word}");
		}
	}

	#[test]
	fn separate_rules_sharing_a_fragment_keep_separate_languages() {
		// Mirrors the production resolver's discriminator: two rules sharing one
		// fragment. Each component is built from its own rule's expansion, so no
		// cross-product word enters either language.
		let source = "fragment F = \"x\";\nR1 = \"a\" F \"b\" -> T1\nR2 = \"y\" F \"c\" -> T2\n";
		let r1 = component_of_named(source, "R1");
		let r2 = component_of_named(source, "R2");
		assert!(component_accepts(&r1, "axb"));
		assert!(component_accepts(&r2, "yxc"));
		assert!(!component_accepts(&r1, "yac"));
		assert!(!component_accepts(&r2, "axc"));
		assert!(!component_accepts(&r1, "x"));
	}

	// ---- resource and refusal discriminators ----

	#[test]
	fn exponential_fragment_chain_is_refused_by_the_expansion_budget() {
		// F_n = F_{n-1} F_{n-1} doubles the expanded size per link. The budget is
		// the same limit the production resolver applies; exceeding it is a typed
		// refusal, never an approximation or a hang.
		let mut source = String::from("fragment F0 = \"x\";\n");
		for index in 1..=7 {
			source.push_str(&format!("fragment F{index} = F{} F{};\n", index - 1, index - 1));
		}
		source.push_str("R = F7 -> T\n");
		let spec = snapshot(&source);
		let rules: Vec<_> = spec.rules().collect();
		let expr = match &rules[0].pattern {
			super::super::ast::SourcePattern::Regular(expr) => expr,
			_ => unreachable!("test rule uses a native expression"),
		};
		let limits = Limits { regular_expression_expansion: 64, ..Limits::default() };
		let error = build_component(expr, spec.fragments(), &limits)
			.expect_err("the exponential chain must exceed the small budget");
		assert!(
			matches!(error, LexicalComponentError::ExpansionLimitExceeded { .. }),
			"expected a budget refusal, got {error:?}"
		);
	}

	#[test]
	fn relation_cause_budget_refuses_a_quadratic_rule_before_construction() {
		// End-to-end wiring evidence: the authored rule `"a"? "a"? …` over 300
		// optional positions expands to 300 nullable positions, which denote
		// 300·299/2 = 44 850 boundary cause memberships — a relation the shared
		// stage must refuse through the threaded `Limits` field, mapped into this
		// stage's own typed refusal. The expansion budget is set beyond any
		// reachable charge so the refusal can only come from the relation budget:
		// the two gates are independent, and the expanded *tree* here is small.
		let positions = 300usize;
		let exact = positions * (positions - 1) / 2;
		let mut source = String::from("R = ");
		for _ in 0..positions {
			source.push_str("\"a\"? ");
		}
		source.push_str("-> T\n");
		let spec = snapshot(&source);
		let rules: Vec<_> = spec.rules().collect();
		let expr = match &rules[0].pattern {
			super::super::ast::SourcePattern::Regular(expr) => expr,
			_ => unreachable!("test rule uses a native expression"),
		};
		let unlimited_expansion = Limits {
			regular_expression_expansion: usize::MAX,
			position_relation_causes: 1_000,
			..Limits::default()
		};
		let error = build_component(expr, spec.fragments(), &unlimited_expansion)
			.expect_err("a quadratic relation must not be materialised under a small budget");
		assert_eq!(
			error,
			LexicalComponentError::RelationCauseLimitExceeded { causes: 1_001, limit: 1_000 },
			"the refusal reports the saturated membership count and the configured budget"
		);

		// The same rule admits at exactly its membership count, proving the
		// threaded budget is the one the gate consults and that the boundary is
		// exact rather than approximate.
		let exact_budget = Limits {
			regular_expression_expansion: usize::MAX,
			position_relation_causes: exact,
			..Limits::default()
		};
		build_component(expr, spec.fragments(), &exact_budget)
			.expect("the exact membership count admits");
		let one_short = Limits {
			regular_expression_expansion: usize::MAX,
			position_relation_causes: exact - 1,
			..Limits::default()
		};
		assert_eq!(
			build_component(expr, spec.fragments(), &one_short)
				.err()
				.expect("one membership below the count must refuse"),
			LexicalComponentError::RelationCauseLimitExceeded { causes: exact, limit: exact - 1 }
		);

		// A default-configured construction of an ordinary rule is untouched by
		// the new gate: authored rules accumulate hundreds of memberships, and the
		// default budget is orders of magnitude above that.
		let ordinary = component_of_named("R = \"a\" (\".\" \"b\")* -> T\n", "R");
		assert_eq!(ordinary.component.states.len(), 4, "entry, a, dot, b");
	}

	#[test]
	fn cyclic_fragment_references_are_refused_with_an_explicit_chain() {
		let source = "fragment A = B \"x\";\nfragment B = A | \"y\";\nR = A -> T\n";
		let spec = snapshot(source);
		let rules: Vec<_> = spec.rules().collect();
		let expr = match &rules[0].pattern {
			super::super::ast::SourcePattern::Regular(expr) => expr,
			_ => unreachable!("test rule uses a native expression"),
		};
		let error = build_component(expr, spec.fragments(), &Limits::default())
			.expect_err("a fragment cycle must be refused");
		assert_eq!(
			error,
			LexicalComponentError::FragmentCycle { chain: vec!["A".into(), "B".into(), "A".into()] },
			"the cycle chain starts and ends with the same name"
		);
	}

	#[test]
	fn counted_repetition_is_a_typed_refusal_of_this_stage() {
		// The production recognizer implements counted repetition semantically;
		// the component stage refuses it typed because per-copy generated
		// positions are a deferred domain expansion decision.
		let source = "R = \"a\"{1,2} -> T\n";
		let spec = snapshot(source);
		let rules: Vec<_> = spec.rules().collect();
		let expr = match &rules[0].pattern {
			super::super::ast::SourcePattern::Regular(expr) => expr,
			_ => unreachable!("test rule uses a native expression"),
		};
		let error = build_component(expr, spec.fragments(), &Limits::default())
			.expect_err("counted repetition must be refused");
		match &error {
			LexicalComponentError::CountedRepetitionUnsupported { span } => {
				let text = &source[span.start..span.end];
				assert!(
					text.contains("{1,2}"),
					"the refusal span names the counted repetition, got {text:?}"
				);
			}
			other => panic!("expected a counted-repetition refusal, got {other:?}"),
		}
	}

	#[test]
	fn unknown_fragment_references_are_refused_with_their_chain() {
		let source = "R = Missing \"x\" -> T\n";
		let spec = snapshot(source);
		let rules: Vec<_> = spec.rules().collect();
		let expr = match &rules[0].pattern {
			super::super::ast::SourcePattern::Regular(expr) => expr,
			_ => unreachable!("test rule uses a native expression"),
		};
		let error = build_component(expr, spec.fragments(), &Limits::default())
			.expect_err("an unknown fragment reference must be refused");
		match &error {
			LexicalComponentError::UnknownFragment { name, span, chain } => {
				assert_eq!(name, "Missing");
				assert_eq!(chain, &vec!["Missing".to_string()]);
				assert_eq!(
					&source[span.start..span.end],
					"Missing",
					"the refusal span names the reference"
				);
			}
			other => panic!("expected an unknown-fragment refusal, got {other:?}"),
		}
	}

	#[test]
	fn nullable_rhs_is_recorded_not_rejected_by_the_component() {
		// The component records structural nullability as a nullable-entry
		// final; whether a scanner may accept a nullable rule as a whole is the
		// plan construction's existing refusal, unchanged.
		let source = "R = \"a\"? -> T\n";
		let component = component_of_named(source, "R");
		assert!(
			component
				.component
				.final_records
				.iter()
				.any(|record| matches!(record.kind, FinalKind::NullableEntry)),
			"a nullable RHS must carry the nullable-entry final record"
		);
		assert!(component_accepts(&component, ""));
		assert!(component_accepts(&component, "a"));
		let lowered = super::super::lowering::lower(snapshot(source));
		assert!(
			RecognizerPlan::compile(&lowered, &Limits::default()).is_err(),
			"the plan must refuse a nullable rule"
		);
	}

	#[test]
	fn empty_class_denotes_the_empty_language() {
		// An authored empty class stays the authored empty class: one position
		// denoting no scalar. The component accepts nothing; the production plan
		// refuses the empty-language rule.
		let source = "R = [] -> T\n";
		let component = component_of_named(source, "R");
		assert_eq!(component.component.states.len(), 2);
		let symbol = match &component.component.states[1].symbol {
			Some(ScalarAtom::Class(ranges)) => ranges,
			other => panic!("expected an empty class position, got {other:?}"),
		};
		assert!(symbol.is_empty());
		for word in ["", "a", "x"] {
			assert!(
				!component_accepts(&component, word),
				"the empty class accepts nothing, not even {word:?}"
			);
		}
		let lowered = super::super::lowering::lower(snapshot(source));
		assert!(
			RecognizerPlan::compile(&lowered, &Limits::default()).is_err(),
			"the plan must refuse an empty-language rule"
		);
	}

	#[test]
	fn determinism_repeated_builds_are_identical() {
		let source = "fragment F = \"x\" | [a-c];\nR = F \"a\"? (F | \"z\")+ -> T\n";
		let first = component_of_named(source, "R");
		let second = component_of_named(source, "R");
		assert_eq!(first, second, "identical source and limits must construct identical components");
	}

	#[test]
	fn provenance_is_complete_and_authored_anchored() {
		// Every generated position records its generation causes, and every
		// origin is an authored occurrence of the source unit (rule body or any
		// fragment definition).
		let source = "fragment G = \"y\" Z;\nfragment Z = [0-2];\nR = G | \"w\" Z -> T\n";
		let component = component_of_named(source, "R");
		let spec = snapshot(source);
		let mut authored_max = OccurrenceId(0);
		for rule in spec.rules() {
			if let super::super::ast::SourcePattern::Regular(expr) = &rule.pattern {
				collect_max_id(expr, &mut authored_max);
			}
		}
		for fragment in spec.fragments() {
			collect_max_id(&fragment.expression, &mut authored_max);
		}
		let entries = component.provenance.entries();
		assert!(!entries.is_empty());
		for entry in entries {
			assert!(!entry.causes.is_empty(), "every generated position records what generated it");
			assert!(entry.origin <= authored_max, "origins are authored occurrences");
			if let Some(GenerationCause::FragmentInstance { name, reference, definition_span }) =
				entry.causes.first()
			{
				assert!(
					spec.fragments().any(|fragment| fragment.name == *name),
					"instance causes name an authored fragment"
				);
				assert!(*reference <= authored_max, "the reference is an authored occurrence");
				assert!(
					definition_span.end > definition_span.start,
					"the definition span addresses authored text"
				);
			}
		}
		// The Z occurrence inside the G instance nests two instance causes,
		// outermost first; the top-level Z occurrence nests one.
		let nested: Vec<_> = entries.iter().filter(|entry| entry.causes.len() == 3).collect();
		assert_eq!(nested.len(), 1, "the Z occurrence inside the G instance nests two instance causes");
		match &nested[0].causes[..] {
			[
				GenerationCause::FragmentInstance { name: outer, .. },
				GenerationCause::FragmentInstance { name: inner, .. },
				GenerationCause::Kept,
			] => {
				assert_eq!(outer, "G");
				assert_eq!(inner, "Z");
			}
			other => panic!("expected nested instance causes then the local event, got {other:?}"),
		}
	}

	#[test]
	fn unicode_properties_are_carried_unevaluated() {
		// A property member stays the authored query in the component label;
		// evaluating it is backend work. The structural carrier is pinned here;
		// the production recognizer evaluates properties for real through the
		// existing scanner tests.
		let component = component_of_named("R = [\\p{L}]+ -> T\n", "R");
		assert_eq!(component.component.states.len(), 2);
		match &component.component.states[1].symbol {
			Some(ScalarAtom::UnicodeProperty { query, negated }) => {
				assert_eq!(query.name, "L");
				assert!(!negated);
			}
			other => panic!("expected a property position, got {other:?}"),
		}
		// mixed class: ranges and properties alternate as separate forms
		let mixed = component_of_named("R = [a-c\\p{L}] -> T\n", "R");
		assert_eq!(mixed.component.states.len(), 3, "entry plus two alternating forms");
	}

	// ---- equivalence sweeps against the production recognizer ----

	#[test]
	fn equivalence_sweep_fragment_crosstalk() {
		sweep(
			"fragment F = \"x\";\nR = \"a\" F \"b\" | \"c\" F \"d\" -> T\n",
			"R",
			&['a', 'b', 'c', 'd', 'x'],
			4,
		);
	}

	#[test]
	fn equivalence_sweep_number_shape() {
		sweep(
			"fragment Digit = [0-9];\nR = Digit+ (\".\" Digit+)? -> T\n",
			"R",
			&['0', '1', '2', '.'],
			4,
		);
		// longer shapes beyond the sweep length
		let source = "fragment Digit = [0-9];\nR = Digit+ (\".\" Digit+)? -> T\n";
		let component = component_of_named(source, "R");
		let (plan, rule_id) = oracle(source, "R");
		for (word, expected) in [
			("123", true),
			("123.45", true),
			("123.", false),
			(".45", false),
			("12.34.56", false),
			("", false),
			("0", true),
			("0.0", true),
		] {
			assert_eq!(component_accepts(&component, word), expected, "component on {word:?}");
			assert_eq!(oracle_accepts(&plan, rule_id, word), expected, "oracle on {word:?}");
		}
	}

	#[test]
	fn equivalence_sweep_star_and_optional() {
		sweep("R = (\"a\" | \"b\")* \"c\" -> T\n", "R", &['a', 'b', 'c'], 5);
		sweep("R = \"a\"? \"b\"* \"ab\" -> T\n", "R", &['a', 'b'], 6);
	}

	#[test]
	fn equivalence_sweep_classes_and_complements() {
		sweep("R = [a-c]+ [^a-c]* -> T\n", "R", &['a', 'b', 'c', 'x'], 4);
	}

	#[test]
	fn equivalence_sweep_nested_fragments() {
		sweep(
			"fragment G = \"y\";\nfragment F = G \"z\" | \"w\" G;\nR = F \"q\" | G F -> T\n",
			"R",
			&['w', 'y', 'z', 'q'],
			4,
		);
	}

	#[test]
	fn equivalence_sweep_empty_operands_between_consumers() {
		// "a" "" "" "b" denotes the same language as "ab": the empty literals
		// are nullable structural carriers with empty FIRST/LAST, and the
		// rolling FOLLOW frontier must carry the 'a' -> 'b' boundary across
		// them exactly as the direct form produces it. The padded rule must
		// agree with the direct form on every word and with the production
		// recognizer compiled from the same source.
		let direct_source = "R = \"ab\" -> T\n";
		let padded_source = "R = \"a\" \"\" \"\" \"b\" -> T\n";
		let direct = component_of_named(direct_source, "R");
		let padded = component_of_named(padded_source, "R");

		// Same accepting skeleton: entry, one 'a' position, one 'b' position.
		// State numbering is canonical (entry, then positions in occurrence
		// order), the empty operands add no states, and the 'b' position is
		// the only final in both components.
		let skeleton = |component: &LexicalComponent| {
			(
				component.component.states.len(),
				component.component.finals.clone(),
				component
					.component
					.transitions
					.iter()
					.map(|transition| (transition.from, transition.to, transition.symbol.clone()))
					.collect::<Vec<_>>(),
			)
		};
		assert_eq!(skeleton(&direct), skeleton(&padded));
		assert_eq!(direct.component.states.len(), 3);
		assert_eq!(direct.component.finals, std::collections::BTreeSet::from([2]));

		// The boundary relation itself: both components carry exactly one
		// SequenceBoundary cause from the 'a' position to the 'b' position.
		for component in [&direct, &padded] {
			let boundaries = component
				.component
				.transitions
				.iter()
				.filter(|transition| (transition.from, transition.to) == (1, 2))
				.flat_map(|transition| transition.causes.iter())
				.filter(|cause| matches!(cause, component::RelationCause::SequenceBoundary { .. }))
				.count();
			assert_eq!(boundaries, 1, "exactly one sequence boundary across the operands");
		}

		// Same accepting behaviour as the direct form on every word ...
		for word in ["", "a", "b", "ab", "ba", "aab", "abb", "aba", "abab"] {
			assert_eq!(
				component_accepts(&direct, word),
				component_accepts(&padded, word),
				"{word:?} must accept identically in both forms"
			);
		}
		// ... and both agree with the production recognizer.
		sweep(direct_source, "R", &['a', 'b'], 3);
		sweep(padded_source, "R", &['a', 'b'], 3);
	}
}
