//! Canonical lexical specification (`LexicalSpec`).
//!
//! This is the authored/semantic input to scanner generation. It deliberately
//! keeps the following domains separate so that no derived backend coordinate
//! becomes canonical language identity:
//!
//! ```text
//! LexicalRuleId            authored lexical rule identity (snapshot-local)
//! Pattern                  Literal | Regex (consuming language)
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

/// The consuming regular-language pattern authored for a lexical rule.
#[derive(Clone, Debug)]
pub enum Pattern {
	/// An exact literal byte string (valid UTF-8). Compiles to a literal
	/// recognizer without interpreting any regex metacharacters.
	Literal(String),
	/// A consuming regex in the supported scanner subset.
	Regex(String),
}

impl Pattern {
	/// Renders the pattern as a `regex-syntax` pattern string for analysis.
	pub fn to_pattern_string(&self) -> String {
		match self {
			Pattern::Literal(literal) => regex_syntax::escape(literal),
			Pattern::Regex(regex) => regex.clone(),
		}
	}
}

/// What happens after a lexical rule is selected by arbitration.
#[derive(Clone, Debug)]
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
	/// Explicit `(dominant, submissive)` pairs: `dominant > submissive`.
	/// Non-transitive by construction.
	dominance: BTreeSet<(LexicalRuleId, LexicalRuleId)>,
}

/// Builder for a programmatic [`LexicalSpec`].
#[derive(Clone, Debug, Default)]
pub struct LexicalSpecBuilder {
	rules: Vec<LexicalRule>,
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
	pub fn build(self) -> LexicalSpec { LexicalSpec { rules: self.rules, dominance: self.dominance } }
}

impl LexicalSpec {
	/// Builds a new empty specification.
	pub fn builder() -> LexicalSpecBuilder { LexicalSpecBuilder::new() }

	/// All lexical rules in declaration order.
	pub fn rules(&self) -> &[LexicalRule] { &self.rules }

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
		assert_eq!(spec.rule(if_id).unwrap().pattern.to_pattern_string(), "if");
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
