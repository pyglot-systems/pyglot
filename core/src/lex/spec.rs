//! Canonical lexical specification (`LexicalSpec`).
//!
//! This is the authored/semantic input to scanner generation. It deliberately
//! keeps the following domains separate so that no derived backend coordinate
//! becomes canonical language identity:
//!
//! ```text
//! LexicalRuleId            authored lexical rule identity (snapshot-local)
//! Pattern                  Literal | Regex | Regular (consuming language)
//! LexicalDefinitionId      named reusable regular-language fragment identity
//! Disposition              Emit(parser terminal) | Skip
//! provenance               optional authored/source evidence
//! dominance                explicit non-transitive lexical-dominance relation
//! ```
//!
//! `LexicalRuleId` is distinct from parser terminal identity ([`TerminalSymbol`]).
//! Multiple lexical rules may legitimately emit the same parser terminal (for
//! example `DECIMAL_INTEGER` and `HEX_INTEGER` both emitting `NUMBER`). Parser
//! control therefore depends only on the emitted terminal, never on which lexical
//! rule produced it.
//!
//! Dominance is explicit, directed, and **non-transitive**: `a > b` and
//! `b > c` do not declare `a > c`. It is not declaration/file order. Length is
//! decided before dominance, and dominance is decided per observable candidate
//! set.

use std::collections::BTreeSet;

use crate::pilot::token::TerminalSymbol;

use super::regular::RegularExpression;

/// Snapshot-local identity of one authored lexical rule.
///
/// Identifies a rule within one [`LexicalSpec`] snapshot. It is distinct from
/// parser-terminal identity, source occurrences, backend `PatternID`, and DFA
/// state. No numeric-stability promise is made across separately rebuilt
/// snapshots, and the raw numeric representation is **opaque**: it is not
/// possible to fabricate an ID from a raw number, so callers obtain IDs only
/// from the rules the [`LexicalSpecBuilder`] hands back.
///
/// Opacity is bounded API hardening, not a generative proof of ownership: an ID
/// obtained from one snapshot and passed to another snapshot's methods is still
/// type-compatible and is not rejected at compile time. The intended usage is
/// therefore to refer to rules of one specification only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LexicalRuleId(usize);

impl LexicalRuleId {
	/// Dense positional index of this rule within its specification snapshot.
	///
	/// Derived machinery for internal rule-set bitmasks (rule ordering is
	/// stable within one snapshot), not a semantic identity and not a stable
	/// cross-snapshot contract.
	pub(crate) fn index(self) -> usize { self.0 }
}

/// Snapshot-local identity of one named reusable lexical definition.
///
/// Definition identity is separate from lexical-rule identity, parser-terminal
/// identity, and backend pattern identity. A definition is never itself a
/// scanner competitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LexicalDefinitionId(usize);

/// The consuming regular-language pattern authored for a lexical rule.
#[derive(Clone, Debug)]
pub enum Pattern {
	/// An exact literal byte string (valid UTF-8). Compiles to a literal
	/// recognizer without interpreting any regex metacharacters.
	Literal(String),
	/// A consuming regex in the supported scanner subset.
	Regex(String),
	/// A native Pyglot regular-language expression, lowered structurally to HIR.
	Regular(RegularExpression),
}

impl Pattern {
	/// A regex rendering of the pattern, when one exists, or `None` for native
	/// structured expressions.
	///
	/// For [`Pattern::Literal`] this is a **regex-escaped** rendering of the
	/// literal (e.g. `a\+b` for the literal `a+b`), not necessarily the original
	/// authored lexer-source spelling. For [`Pattern::Regex`] it is the stored
	/// regex source verbatim. For [`Pattern::Regular`] there is no canonical
	/// regex-source spelling, so this is `None`. This is a provisional
	/// inspection/display helper, not authored source text and not a semantic
	/// identity.
	pub fn to_pattern_string(&self) -> Option<String> {
		match self {
			Pattern::Literal(literal) => Some(regex_syntax::escape(literal)),
			Pattern::Regex(regex) => Some(regex.clone()),
			Pattern::Regular(_) => None,
		}
	}
}

impl From<RegularExpression> for Pattern {
	fn from(expression: RegularExpression) -> Self { Self::Regular(expression) }
}

/// One semantic named reusable lexical definition.
#[derive(Clone, Debug)]
pub struct LexicalDefinition {
	/// Snapshot-local definition identity.
	pub id: LexicalDefinitionId,
	/// Exact, case-sensitive reference name.
	pub name: String,
	/// Defined native regular language.
	pub expression: RegularExpression,
}

/// What happens after a lexical rule is selected by arbitration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Disposition {
	/// Expose a token carrying the given parser terminal identity.
	Emit(TerminalSymbol),
	/// Consume the matched span and scan again (e.g. whitespace/comments).
	Skip,
}

/// One authored lexical rule.
#[derive(Clone, Debug)]
pub struct LexicalRule {
	/// Snapshot-local authored identity.
	pub id: LexicalRuleId,
	/// The consuming pattern.
	pub pattern: Pattern,
	/// Emit-or-skip disposition after selection.
	pub disposition: Disposition,
	/// Optional authored/source evidence (diagnostic-only, never control).
	pub provenance: Option<String>,
}

/// The canonical lexical/source snapshot from which scanners are derived.
#[derive(Clone, Debug)]
pub struct LexicalSpec {
	rules: Vec<LexicalRule>,
	definitions: Vec<LexicalDefinition>,
	/// Explicit `(dominant, submissive)` pairs: `dominant > submissive`.
	/// Non-transitive by construction.
	dominance: BTreeSet<(LexicalRuleId, LexicalRuleId)>,
}

/// Builder for a programmatic [`LexicalSpec`].
#[derive(Clone, Debug, Default)]
pub struct LexicalSpecBuilder {
	rules: Vec<LexicalRule>,
	definitions: Vec<LexicalDefinition>,
	dominance: BTreeSet<(LexicalRuleId, LexicalRuleId)>,
}

impl LexicalSpecBuilder {
	/// Creates an empty spec builder.
	pub fn new() -> Self { Self::default() }

	fn push(
		&mut self,
		pattern: Pattern,
		disposition: Disposition,
		provenance: Option<String>,
	) -> LexicalRuleId {
		let id = LexicalRuleId(self.rules.len());
		self.rules.push(LexicalRule { id, pattern, disposition, provenance });
		id
	}

	/// Adds an emit rule whose pattern is an exact literal.
	pub fn emit_literal(
		&mut self,
		literal: impl Into<String>,
		terminal: impl Into<String>,
	) -> LexicalRuleId {
		self.push(
			Pattern::Literal(literal.into()),
			Disposition::Emit(TerminalSymbol::terminal(terminal)),
			None,
		)
	}

	/// Adds a skip rule whose pattern is an exact literal.
	pub fn skip_literal(&mut self, literal: impl Into<String>) -> LexicalRuleId {
		self.push(Pattern::Literal(literal.into()), Disposition::Skip, None)
	}

	/// Adds an emit rule whose pattern is a consuming regex.
	pub fn emit_regex(
		&mut self,
		regex: impl Into<String>,
		terminal: impl Into<String>,
	) -> LexicalRuleId {
		self.push(
			Pattern::Regex(regex.into()),
			Disposition::Emit(TerminalSymbol::terminal(terminal)),
			None,
		)
	}

	/// Adds a skip rule whose pattern is a consuming regex.
	pub fn skip_regex(&mut self, regex: impl Into<String>) -> LexicalRuleId {
		self.push(Pattern::Regex(regex.into()), Disposition::Skip, None)
	}

	/// Adds a scanner rule using a native regular-language expression.
	pub fn emit(
		&mut self,
		expression: RegularExpression,
		terminal: impl Into<String>,
	) -> LexicalRuleId {
		self.push(
			Pattern::Regular(expression),
			Disposition::Emit(TerminalSymbol::terminal(terminal)),
			None,
		)
	}

	/// Adds a skip rule using a native regular-language expression.
	pub fn skip(&mut self, expression: RegularExpression) -> LexicalRuleId {
		self.push(Pattern::Regular(expression), Disposition::Skip, None)
	}

	/// Defines a named reusable native regular-language fragment.
	///
	/// Names are exact and case-sensitive. Duplicate names are retained here so
	/// compilation can report both distinct definition identities.
	pub fn define(
		&mut self,
		name: impl Into<String>,
		expression: RegularExpression,
	) -> LexicalDefinitionId {
		let id = LexicalDefinitionId(self.definitions.len());
		self.definitions.push(LexicalDefinition { id, name: name.into(), expression });
		id
	}

	/// Adds a rule with explicit source provenance evidence (diagnostic-only).
	pub fn rule_with_provenance(
		&mut self,
		pattern: Pattern,
		disposition: Disposition,
		provenance: impl Into<String>,
	) -> LexicalRuleId {
		self.push(pattern, disposition, Some(provenance.into()))
	}

	/// Declares that `dominant > submissive` (explicit, non-transitive).
	pub fn dominates(&mut self, dominant: LexicalRuleId, submissive: LexicalRuleId) -> &mut Self {
		self.dominance.insert((dominant, submissive));
		self
	}

	/// Finishes the specification.
	pub fn build(self) -> LexicalSpec {
		LexicalSpec { rules: self.rules, definitions: self.definitions, dominance: self.dominance }
	}
}

impl LexicalSpec {
	/// Builds a new empty specification.
	pub fn builder() -> LexicalSpecBuilder { LexicalSpecBuilder::new() }

	/// All lexical rules in declaration order.
	pub fn rules(&self) -> &[LexicalRule] { &self.rules }

	/// All named reusable definitions in declaration order.
	pub fn definitions(&self) -> &[LexicalDefinition] { &self.definitions }

	/// Looks up one definition by snapshot-local identity.
	pub fn definition(&self, id: LexicalDefinitionId) -> Option<&LexicalDefinition> {
		self.definitions.get(id.0)
	}

	/// Looks up one rule by id.
	pub fn rule(&self, id: LexicalRuleId) -> Option<&LexicalRule> { self.rules.get(id.0) }

	/// The explicit dominance pairs `(dominant, submissive)`.
	pub fn dominance(&self) -> &BTreeSet<(LexicalRuleId, LexicalRuleId)> { &self.dominance }

	/// True when `dominant` is declared to dominate `submissive`.
	pub fn dominates(&self, dominant: LexicalRuleId, submissive: LexicalRuleId) -> bool {
		self.dominance.contains(&(dominant, submissive))
	}
}

impl Disposition {
	/// The emitted parser terminal name, for diagnostics; `None` for `Skip`.
	pub fn name(&self) -> Option<&str> {
		match self {
			Disposition::Emit(terminal) => Some(terminal.name()),
			Disposition::Skip => None,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn builder_assigns_snapshot_local_ids_and_retains_rules() {
		let mut b = LexicalSpec::builder();
		let if_id = b.emit_literal("if", "IF");
		let ident_id = b.emit_regex("[a-z]+", "IDENT");
		let ws_id = b.skip_regex(r"\s+");
		let spec = b.build();
		assert_eq!(spec.rules().len(), 3);
		assert_eq!(spec.rule(if_id).unwrap().pattern.to_pattern_string().as_deref(), Some("if"));
		assert_eq!(spec.rule(ident_id).unwrap().disposition.name(), Some("IDENT"));
		assert!(matches!(spec.rule(ws_id).unwrap().disposition, Disposition::Skip));
	}

	#[test]
	fn multiple_rules_may_emit_one_terminal() {
		let mut b = LexicalSpec::builder();
		let dec = b.emit_regex("[0-9]+", "NUMBER");
		let hex = b.emit_regex("0x[0-9a-fA-F]+", "NUMBER");
		let spec = b.build();
		assert_eq!(spec.rule(dec).unwrap().disposition.name(), Some("NUMBER"));
		assert_eq!(spec.rule(hex).unwrap().disposition.name(), Some("NUMBER"));
	}

	#[test]
	fn dominance_is_explicit_and_non_transitive() {
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		let bb = b.emit_literal("b", "B");
		let c = b.emit_literal("c", "C");
		b.dominates(a, bb).dominates(bb, c);
		let spec = b.build();
		assert!(spec.dominates(a, bb));
		assert!(spec.dominates(bb, c));
		assert!(!spec.dominates(a, c), "a > c is not declared by a > b and b > c");
	}
}
