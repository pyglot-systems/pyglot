//! Parses authored lexer-source tokens into a source-faithful snapshot and
//! performs source-local validation.
//!
//! This module owns authored source syntax and source namespaces (rule and
//! fragment names, dominance operands) and source spans. It does **not** perform
//! scanner/regular-language semantic validation; that is the canonical
//! responsibility of [`crate::lexer::GlobalScannerPlan::build_default`]. It
//! produces [`SourceLexerSpec`], which an explicit lowering step maps to the
//! semantic [`crate::lexer::LexicalSpec`].

use std::collections::HashMap;

use crate::source_expr::{
	ExprCursor, ExprError, ExprToken, OccurrenceId as SourceOccurrenceId, parse_expression,
};

use super::LexerSourceError;
use super::LexerSourceErrorKind;
use super::Span;
use super::ast::{
	ClassExpr, ClassMember, ResolvedDominance, SourceDeclaration, SourceDisposition, SourceDominance,
	SourceExpression, SourceExpressionKind, SourceFragment, SourceGroup, SourceGroupMember,
	SourceLexerSpec, SourcePattern, SourceRange, SourceRule,
};
use super::tokenizer::{LexToken, Tok};
use crate::lexer::regular::UnicodePropertyQuery;

/// Parses one authored lexer-source snapshot from its token stream.
pub(super) struct Parser<'a> {
	tokens: &'a [LexToken],
	pos: usize,
	next_id: usize,
}

impl<'a> Parser<'a> {
	pub(super) fn new(tokens: &'a [LexToken]) -> Self { Self { tokens, pos: 0, next_id: 0 } }

	fn peek(&self) -> &'a Tok { &self.tokens[self.pos].kind }
	fn span(&self) -> Span { self.tokens[self.pos].span }
	fn bump(&mut self) {
		if self.pos + 1 < self.tokens.len() {
			self.pos += 1;
		}
	}
	fn error<T>(&self, kind: LexerSourceErrorKind) -> Result<T, LexerSourceError> {
		Err(LexerSourceError { kind, span: self.span() })
	}
	fn skip_newlines(&mut self) {
		while matches!(self.peek(), Tok::Newline) {
			self.bump();
		}
	}
	/// Skips declaration-level layout: logical newlines and structural TAB
	/// indentation tokens between declarations. Indentation is structural only
	/// inside a rule group; at the declaration level an indented declaration is
	/// accepted exactly as before group layout existed (TAB was ordinary
	/// horizontal whitespace there), so group support does not change what
	/// standalone sources accept.
	fn skip_declaration_layout(&mut self) {
		while matches!(self.peek(), Tok::Newline | Tok::Indent(_)) {
			self.bump();
		}
	}
	fn skip_newlines_before_arrow(&mut self) {
		// The arrow belongs to the declaration whose literal or pattern precedes
		// it; a continuation line's structural indentation is invisible here, so
		// the scan runs over newline and indentation alike. (Before group layout
		// existed TAB produced no token, and an indented arrow continuation was
		// accepted; skipping indentation preserves that contract.)
		let mut next = self.pos;
		while matches!(self.tokens[next].kind, Tok::Newline | Tok::Indent(_)) {
			next += 1;
		}
		if matches!(self.tokens[next].kind, Tok::Arrow) {
			self.pos = next;
		}
	}

	pub(super) fn parse(&mut self) -> Result<SourceLexerSpec, LexerSourceError> {
		// The complete authored declaration sequence is a first-class
		// source-fidelity property: every rule, fragment, and dominance relation
		// is recorded in `declarations` in authored order. Preserving this order
		// is NOT declaration-order lexical priority (the scanner explicitly
		// rejects declaration order as implicit priority); it is source fidelity.
		let mut declarations: Vec<SourceDeclaration> = Vec::new();
		// Source namespaces are typed and separate: a fragment name and a rule
		// name may coincide without conflation because expression references
		// resolve only in the fragment namespace and dominance only in the rule
		// namespace. Duplicates within one namespace are source errors. The rule
		// namespace maps each rule name to a dense declaration-local slot (the
		// i-th rule declaration is slot `i`), the single identity space that
		// dominance operands resolve into.
		let mut rule_names: HashMap<String, usize> = HashMap::new();
		let mut fragment_names: HashMap<String, ()> = HashMap::new();
		// The group namespace is distinct from the rule and fragment namespaces:
		// a group name may coincide with a rule name without conflation. A
		// dominance operand resolving to both is ambiguous and is refused at its
		// exact authored occurrence rather than resolved by namespace priority.
		let mut group_names: HashMap<String, ()> = HashMap::new();
		self.skip_declaration_layout();
		while !matches!(self.peek(), Tok::Eof) {
			if matches!(self.peek(), Tok::String(_)) {
				// A declaration headed by a quoted literal is the literal shorthand.
				// It is elaboration, not another semantic authority: it produces the
				// same `SourceRule` shape a named rule produces, with the rule name
				// and the default emitted terminal identified by the decoded literal
				// spelling. The shorthand occupies one ordinary slot in the rule
				// namespace, so a named rule and a shorthand may not coincide.
				let rule = self.literal_declaration(&mut rule_names)?;
				declarations.push(SourceDeclaration::Rule(rule));
			} else if !matches!(self.peek(), Tok::Ident(_)) {
				return self.error(LexerSourceErrorKind::ExpectedRuleName);
			} else if starts_fragment_declaration(self.tokens, self.pos) {
				let fragment = self.fragment_declaration(&mut fragment_names)?;
				declarations.push(SourceDeclaration::Fragment(fragment));
			} else if starts_group_declaration(self.tokens, self.pos) {
				let (group, member_rules) = self.group_declaration(&mut rule_names, &mut group_names)?;
				// The group record precedes its member rules in the declaration
				// order: the header is authored first and the members follow it,
				// so the snapshot's complete authored order matches the source.
				declarations.push(SourceDeclaration::Group(group));
				for rule in member_rules {
					declarations.push(SourceDeclaration::Rule(rule));
				}
			} else {
				let decl = self.rule_or_dominance_declaration(&mut rule_names)?;
				declarations.push(decl);
			}
			match self.peek() {
				Tok::Semi => {
					self.bump();
					self.skip_declaration_layout();
				}
				Tok::Newline => self.skip_declaration_layout(),
				Tok::Eof => {}
				_ => return self.error(LexerSourceErrorKind::ExpectedDeclarationSeparator),
			}
		}

		// Resolve authored dominance operands once, after all rules and groups
		// are known, so declaration order never becomes name-resolution semantics
		// and lowering never re-resolves names. An operand resolves to the dense
		// rule slots it denotes: a rule (its own slot) or a group (its members in
		// authored order); a name in both namespaces is ambiguous, and a name in
		// neither is unknown. Fragments never participate: a fragment is not a
		// scanner competitor. A group operand expands to its members, so a
		// group-level declaration `G > H` denotes the individual directed pairs
		// members(G) × members(H) — direct edges, never a transitive closure.
		//
		// Resolution is also where the expansion self-edge check belongs. `A > A`
		// is refused at declaration time by operand-name identity
		// (`SelfDominance`); this pass additionally refuses an expansion that
		// pairs a group with one of its own member rules (`Keywords > else`),
		// which denotes a realizable self-edge despite differing spellings. The
		// semantic model therefore receives only genuine cross-rule edges.
		// Group name -> member rule names, derived from the group declarations:
		// the AST's SourceGroup.members is the single source of truth for
		// membership, so this resolution pass reads it instead of maintaining a
		// parallel map during parsing.
		let group_members: HashMap<String, Vec<String>> = declarations
			.iter()
			.filter_map(|d| match d {
				SourceDeclaration::Group(g) => {
					Some((g.name.clone(), g.members.iter().map(|m| m.rule_name.clone()).collect()))
				}
				_ => None,
			})
			.collect();
		// Dense slot -> rule name, to report the overlapping rule in an expansion
		// self-pair diagnostic. Slots are dense and assigned in declaration order,
		// so the i-th scanner-visible rule declaration is slot `i`.
		let slot_names: Vec<String> = declarations
			.iter()
			.filter_map(|d| match d {
				SourceDeclaration::Rule(r) => Some(r.name.clone()),
				_ => None,
			})
			.collect();
		let mut resolved_dominance: Vec<ResolvedDominance> = Vec::new();
		for d in declarations.iter().filter_map(|d| match d {
			SourceDeclaration::Dominance(d) => Some(d),
			_ => None,
		}) {
			let dominant =
				resolve_dominance_operand(&d.dominant, d.dominant_span, &rule_names, &group_members)?;
			let submissive =
				resolve_dominance_operand(&d.submissive, d.submissive_span, &rule_names, &group_members)?;
			// The expansion intersection is checked after resolution: identical
			// spellings are already refused as `SelfDominance` at declaration
			// time, but a group paired with one of its own members (`Keywords >
			// else`) denotes a realizable self-edge despite differing spellings.
			// Report the actual overlapping rule and both operand spans.
			if let Some(slot) = dominant.iter().find(|slot| submissive.contains(slot)) {
				return Err(LexerSourceError {
					kind: LexerSourceErrorKind::DominanceExpansionSelfPair {
						rule: slot_names[*slot].clone(),
						dominant_span: d.dominant_span,
						submissive_span: d.submissive_span,
					},
					span: d.span,
				});
			}
			resolved_dominance.push(ResolvedDominance { dominant, submissive, origin: d.span });
		}
		Ok(SourceLexerSpec::new(declarations, resolved_dominance))
	}

	/// Parses a literal shorthand declaration: one quoted literal with an optional
	/// explicit disposition arrow.
	///
	/// The shorthand is elaboration over the explicit declaration semantics, not a
	/// second semantic authority: it yields the same [`SourceRule`] shape
	/// `NAME = "literal"` yields, with the rule name and the default emitted
	/// terminal identified by the **decoded literal spelling** — no mandatory
	/// uppercasing, case folding, normalization, or generated human-facing
	/// identifier. `"local"` therefore denotes rule `local` emitting terminal
	/// `local`; it names a terminal identity, not a text predicate over tokens
	/// whose payload happens to read `local`.
	///
	/// An explicit arrow overrides the default exactly as for a named rule
	/// (`"x" -> skip`, `"x" -> OTHER`). The shorthand registers in the same rule
	/// namespace as named rules, so a duplicate spelling (another shorthand or a
	/// named rule with the same name) is a source error rather than a silent
	/// second recognizer; a named rule that merely *matches* the same literal
	/// language under a different name is a scanner competition the semantic
	/// layer arbitrates, not something the source layer guesses at.
	fn literal_declaration(
		&mut self,
		rule_names: &mut HashMap<String, usize>,
	) -> Result<SourceRule, LexerSourceError> {
		let start_span = self.span();
		let Tok::String(spelling) = self.peek().clone() else {
			return self.error(LexerSourceErrorKind::ExpectedRuleName);
		};
		let name_span = self.span();
		self.bump();
		if rule_names.contains_key(&spelling) {
			return Err(LexerSourceError {
				kind: LexerSourceErrorKind::DuplicateRule(spelling.clone()),
				span: name_span,
			});
		}
		// Dense declaration-local slot: the rule namespace has no duplicates, so
		// the current size is the next free slot, assigned in declaration order.
		let slot = rule_names.len();
		rule_names.insert(spelling.clone(), slot);
		// The shorthand pattern is uniformly a native source expression: exactly
		// one exact-literal occurrence, the same shape a bare literal has inside
		// a grouped pattern. Lowering decides whether it specializes to the
		// semantic Pattern::Literal; the source model does not.
		let pattern = SourcePattern::Regular(SourceExpression {
			id: SourceOccurrenceId(self.next_id),
			span: name_span,
			annotation: None,
			kind: SourceExpressionKind::Literal(spelling.clone()),
		});
		self.next_id += 1;
		self.skip_newlines_before_arrow();
		let disposition = self.disposition()?;
		let end = match &disposition {
			SourceDisposition::Emit { span, .. } | SourceDisposition::Skip { span } => span.end,
			SourceDisposition::ImplicitEmit => name_span.end,
		};
		Ok(SourceRule {
			name: spelling,
			name_span,
			span: Span { start: start_span.start, end },
			pattern,
			disposition,
		})
	}

	/// The structural depth of the declaration line at the parser's current
	/// position: the TAB indentation run immediately before the line's first
	/// token, or zero for a column-0 line. Group membership is relative to this
	/// depth — member lines sit exactly one level deeper — and a content line at
	/// or above it belongs to the enclosing declaration block. (The run is the
	/// token immediately before the declaration's first token because the lexer
	/// emits one `Indent` per line-start TAB run and nothing between the run and
	/// the line's tokens.)
	fn declaration_depth(&self) -> usize {
		match self.tokens.get(self.pos.wrapping_sub(1)).map(|token| &token.kind) {
			Some(Tok::Indent(count)) => *count,
			_ => 0,
		}
	}

	/// Scans forward from `from` to the next content line, returning the index
	/// of its first token and the line's structural depth. Blank lines — an
	/// optional `Indent` run followed by a `Newline` — and their indentation are
	/// layout; a content line's depth is the `Indent` run immediately preceding
	/// its first token, or zero. The scan may land on end of file.
	fn next_content_line(&self, from: usize) -> (usize, usize) {
		let mut next = from;
		while matches!(
			self.tokens.get(next).map(|token| &token.kind),
			Some(Tok::Newline) | Some(Tok::Indent(_))
		) {
			next += 1;
		}
		let depth = match self.tokens.get(next.wrapping_sub(1)).map(|token| &token.kind) {
			Some(Tok::Indent(count)) => *count,
			_ => 0,
		};
		(next, depth)
	}

	/// Scans for the next member line of a rule group's indented block, whose
	/// member depth is `member_depth` (the group header's own line depth plus
	/// one). Returns the position of the member line's indentation token, or
	/// `None` when the block ends here. Blank lines — unindented, or indented
	/// but carrying nothing (a blank or comment line) — never carry a member
	/// and never end the block by themselves; the first content line decides: a
	/// member-depth line beginning with a quoted literal continues the block, a
	/// literal line deeper than the member depth is an unexpected layout
	/// (refused rather than silently reinterpreted as a standalone declaration),
	/// and anything else — a dedented declaration, an indented non-literal, end
	/// of file — ends it. The scan never advances the parser: when the block
	/// ends, the position must stay on the declaration separator the main loop
	/// expects.
	fn group_next_member_line(&self, member_depth: usize) -> Result<Option<usize>, LexerSourceError> {
		let mut next = self.pos;
		loop {
			// An unindented blank line carries nothing; skip it.
			if matches!(self.tokens.get(next).map(|token| &token.kind), Some(Tok::Newline)) {
				next += 1;
				continue;
			}
			// An indented line: blank when its indentation run is followed by a
			// newline, otherwise a content line at the run's depth.
			let count = match self.tokens.get(next).map(|token| &token.kind) {
				Some(Tok::Indent(count)) => {
					if matches!(self.tokens.get(next + 1).map(|token| &token.kind), Some(Tok::Newline)) {
						next += 2;
						continue;
					}
					*count
				}
				// A column-0 content line belongs to the enclosing block.
				_ => return Ok(None),
			};
			return match self.tokens.get(next + 1).map(|token| &token.kind) {
				Some(Tok::String(_)) if count == member_depth => Ok(Some(next)),
				Some(Tok::String(_)) if count > member_depth => Err(LexerSourceError {
					kind: LexerSourceErrorKind::UnexpectedGroupMemberDepth {
						expected: member_depth,
						found: count,
					},
					span: self.tokens[next + 1].span,
				}),
				// An indented line whose first token is not a literal is not a
				// member line; the block ends there and the declaration
				// following it is reported by the main loop (or, with no
				// members yet, the group is refused as empty).
				_ => Ok(None),
			};
		}
	}

	/// Parses a `group NAME` declaration: a generic rule group whose members are
	/// literal declarations.
	///
	/// Every member elaborates to an ordinary rule — returned in authored order
	/// and occupying one slot in the rule namespace — and the group records
	/// membership so group-level dominance can expand to individual directed
	/// rule pairs and source provenance can report which declaration block
	/// introduced each member. A group is not a semantic entity: lowering erases
	/// it, keeping only the individual directed dominance edges its group
	/// operands expand to. The caller records the group before its member rules
	/// so the snapshot's complete authored order matches the source.
	///
	/// Members are written either all on the group's header line
	/// (`group Reserved "local" "return"`) or all in the TAB-indented block that
	/// follows it. Membership is relative to the group's own line depth: member
	/// lines sit exactly one level deeper, and a content line at or above the
	/// header's depth belongs to the enclosing declaration block. Mixing the two
	/// forms would silently reinterpret an indented literal line as a separate
	/// standalone declaration, so it is refused at the offending literal; a
	/// literal line deeper than the member depth is refused as an unexpected
	/// layout rather than silently standalone; indented comment or blank lines
	/// carry no member and do not conflict. A group must have at least one
	/// member.
	fn group_declaration(
		&mut self,
		rule_names: &mut HashMap<String, usize>,
		group_names: &mut HashMap<String, ()>,
	) -> Result<(SourceGroup, Vec<SourceRule>), LexerSourceError> {
		let start_span = self.span();
		// Membership is relative to this declaration's own line depth: member
		// lines sit exactly one level deeper, and a content line at or above
		// the header's depth belongs to the enclosing declaration block.
		let depth = self.declaration_depth();
		let member_depth = depth + 1;
		self.bump(); // consume `group`
		let Tok::Ident(name) = self.peek().clone() else {
			return self.error(LexerSourceErrorKind::ExpectedGroupName);
		};
		let name_span = self.span();
		self.bump();
		if group_names.contains_key(&name) {
			return Err(LexerSourceError {
				kind: LexerSourceErrorKind::DuplicateGroup(name.clone()),
				span: name_span,
			});
		}

		let mut member_rules: Vec<SourceRule> = Vec::new();
		// Form 1: literal members on the group's header line.
		while matches!(self.peek(), Tok::String(_)) {
			member_rules.push(self.literal_declaration(rule_names)?);
		}
		if !member_rules.is_empty() {
			// A literal member on a later member-depth line would be silently
			// reinterpreted as a separate standalone declaration; refuse the
			// mixed form at the offending literal. Membership is established by
			// relative depth first: only a content line at the member depth is
			// a member candidate. A literal line at or above the header's own
			// depth belongs to the enclosing declaration block (the group ends
			// and the following declaration stands on its own); a literal line
			// deeper than the member depth is an unexpected layout, refused as
			// such. Indented comment or blank lines produce no literal token
			// and do not conflict.
			let (next, next_depth) = self.next_content_line(self.pos);
			match self.tokens.get(next).map(|token| &token.kind) {
				Some(Tok::String(_)) if next_depth == member_depth => {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::MixedGroupMemberForms,
						span: self.tokens[next].span,
					});
				}
				Some(Tok::String(_)) if next_depth > member_depth => {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::UnexpectedGroupMemberDepth {
							expected: member_depth,
							found: next_depth,
						},
						span: self.tokens[next].span,
					});
				}
				_ => {}
			}
		} else {
			// Form 2: the TAB-indented block after the header. The block ends at
			// the first content line that is not a member-depth literal line;
			// when it ends, the parser position stays on the member's line
			// terminator so the main loop's separator check still sees a
			// declaration separator.
			while let Some(indent_pos) = self.group_next_member_line(member_depth)? {
				self.pos = indent_pos; // move to the member line's indentation
				self.bump(); // consume it; a literal must follow (scan guarantee)
				member_rules.push(self.literal_declaration(rule_names)?);
			}
			if member_rules.is_empty() {
				return Err(LexerSourceError {
					kind: LexerSourceErrorKind::ExpectedGroupMember,
					span: name_span,
				});
			}
		}

		let span = Span {
			start: start_span.start,
			end: member_rules.last().expect("a group has at least one member").span.end,
		};
		let members: Vec<SourceGroupMember> = member_rules
			.iter()
			.map(|rule| SourceGroupMember { rule_name: rule.name.clone(), span: rule.span })
			.collect();
		group_names.insert(name.clone(), ());
		Ok((SourceGroup { name, name_span, span, members }, member_rules))
	}

	/// Parses a `fragment NAME = expression` declaration, recording the authored
	/// occurrence in the fragment namespace. A fragment is a reusable named
	/// fragment, never a scanner competitor, and carries no disposition.
	fn fragment_declaration(
		&mut self,
		fragment_names: &mut HashMap<String, ()>,
	) -> Result<SourceFragment, LexerSourceError> {
		let start_span = self.span();
		self.bump(); // consume `fragment`
		let Tok::Ident(name) = self.peek().clone() else {
			return self.error(LexerSourceErrorKind::ExpectedFragmentName);
		};
		let name_span = self.span();
		self.bump();
		if !matches!(self.peek(), Tok::Eq) {
			return self.error(LexerSourceErrorKind::ExpectedEquals);
		}
		self.bump();
		self.skip_newlines();
		if matches!(self.peek(), Tok::Regex(_)) {
			// A fragment is a native expression; a raw regex cannot be a
			// fragment (raw regex is a whole-rule pattern only).
			return self.error(LexerSourceErrorKind::RawRegexInExpression);
		}
		if fragment_names.contains_key(&name) {
			return Err(LexerSourceError {
				kind: LexerSourceErrorKind::DuplicateFragment(name),
				span: name_span,
			});
		}
		let expression = self.expression()?;
		fragment_names.insert(name.clone(), ());
		Ok(SourceFragment {
			name,
			name_span,
			span: Span { start: start_span.start, end: expression.span.end },
			expression,
		})
	}

	/// Parses a rule declaration (`NAME = ...`) or a dominance relation
	/// (`A > B`) into an ordered [`SourceDeclaration`].
	fn rule_or_dominance_declaration(
		&mut self,
		rule_names: &mut HashMap<String, usize>,
	) -> Result<SourceDeclaration, LexerSourceError> {
		let start_span = self.span();
		let Tok::Ident(name) = self.peek().clone() else {
			return self.error(LexerSourceErrorKind::ExpectedRuleName);
		};
		let name_span = self.span();
		self.bump();
		match self.peek() {
			Tok::Gt => {
				// dominance: A > B
				self.bump();
				let Tok::Ident(sub) = self.peek().clone() else {
					return self.error(LexerSourceErrorKind::ExpectedRuleName);
				};
				let sub_span = self.span();
				self.bump();
				if name == sub {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::SelfDominance(name),
						span: name_span,
					});
				}
				Ok(SourceDeclaration::Dominance(SourceDominance {
					dominant: name,
					dominant_span: name_span,
					submissive: sub,
					submissive_span: sub_span,
					// Whole-declaration extent: dominant-name start through
					// submissive-name end, excluding any separator/trailing
					// comment, consistently with rule/fragment declaration spans.
					span: Span { start: name_span.start, end: sub_span.end },
				}))
			}
			Tok::Eq => {
				// rule: NAME = rhs [-> (TERMINAL | skip)]
				self.bump();
				self.skip_newlines();
				if rule_names.contains_key(&name) {
					return Err(LexerSourceError {
						kind: LexerSourceErrorKind::DuplicateRule(name),
						span: name_span,
					});
				}
				let pattern = self.rhs()?;
				self.skip_newlines_before_arrow();
				let disposition = self.disposition()?;
				let end = match &disposition {
					SourceDisposition::Emit { span, .. } | SourceDisposition::Skip { span } => span.end,
					SourceDisposition::ImplicitEmit => pattern_end(&pattern),
				};
				// Dense declaration-local slot: the current size is the next
				// free slot, assigned in declaration order.
				let slot = rule_names.len();
				rule_names.insert(name.clone(), slot);
				Ok(SourceDeclaration::Rule(SourceRule {
					name,
					name_span,
					span: Span { start: start_span.start, end },
					pattern,
					disposition,
				}))
			}
			_ => self.error(LexerSourceErrorKind::ExpectedEquals),
		}
	}

	/// Parses the optional disposition after a rule RHS. Defaults to emitting a
	/// parser terminal named after the rule.
	fn disposition(&mut self) -> Result<SourceDisposition, LexerSourceError> {
		if !matches!(self.peek(), Tok::Arrow) {
			return Ok(SourceDisposition::ImplicitEmit);
		}
		self.bump();
		match self.peek().clone() {
			Tok::Ident(t) => {
				let span = self.span();
				self.bump();
				if t == "skip" {
					Ok(SourceDisposition::Skip { span })
				} else {
					Ok(SourceDisposition::Emit { terminal: t, span })
				}
			}
			_ => self.error(LexerSourceErrorKind::ExpectedSkipOrTerminal),
		}
	}

	/// Parses a rule's consuming pattern into the source [`SourcePattern`]:
	///
	/// - a whole-rule raw regex literal (`Regex`, the deliberately opaque
	///   parallel/reference path);
	/// - a native source expression (`Regular`), which uniformly includes a
	///   bare or grouped quoted literal.
	///
	/// Whether a lowered native expression deserves the semantic
	/// [`crate::lexer::Pattern::Literal`] specialization (a lone exact literal) or
	/// [`crate::lexer::Pattern::Regular`] is decided by semantic lowering, not
	/// here: grouping is precedence-only source structure the semantic layer
	/// does not observe, so whether the author grouped a literal cannot affect
	/// the lowered `Pattern`.
	fn rhs(&mut self) -> Result<SourcePattern, LexerSourceError> {
		if let Tok::Regex(regex) = self.peek().clone() {
			let span = self.span();
			self.bump();
			// A raw regex is a whole-rule pattern; combining it with native
			// expression atoms is a source-syntax error.
			if !matches!(self.peek(), Tok::Arrow | Tok::Semi | Tok::Newline | Tok::Eof) {
				return self.error(LexerSourceErrorKind::RawRegexInExpression);
			}
			return Ok(SourcePattern::Regex { source: regex, span });
		}
		let expr = self.expression()?;
		Ok(SourcePattern::Regular(expr))
	}

	/// Parses one native language expression from the current token position via
	/// the shared source-expression parser ([`crate::source_expr`]). The lexer
	/// supplies its domain atom (character class) through [`LexerCursor`]; the
	/// shared parser owns the expression structure (sequence/alternation/
	/// postfix/group/reference/literal) used by both authored frontends.
	fn expression(&mut self) -> Result<SourceExpression, LexerSourceError> {
		let mut cursor = LexerCursor { tokens: self.tokens, pos: self.pos };
		let mut id = SourceOccurrenceId(self.next_id);
		let expr = parse_expression(&mut cursor, true, &mut id)?;
		self.pos = cursor.pos;
		self.next_id = id.0;
		Ok(expr)
	}
}

/// The directive word is ordinary identifier text everywhere. Only this complete
/// declaration prefix is a fragment directive; `fragment = ...` and `fragment > R`
/// remain ordinary rule and dominance declarations.
fn starts_fragment_declaration(tokens: &[LexToken], at: usize) -> bool {
	matches!(tokens.get(at).map(|token| &token.kind), Some(Tok::Ident(name)) if name == "fragment")
		&& matches!(tokens.get(at + 1).map(|token| &token.kind), Some(Tok::Ident(_)))
		&& matches!(tokens.get(at + 2).map(|token| &token.kind), Some(Tok::Eq))
}

/// The directive word `group` is ordinary identifier text everywhere. Only the
/// complete declaration prefix `group IDENT` introduces a generic rule group;
/// `group = ...` remains an ordinary rule declaration named `group`, and
/// `group > R` a dominance declaration whose dominant operand is the rule
/// `group`. This mirrors the `fragment` directive's contextual participation.
fn starts_group_declaration(tokens: &[LexToken], at: usize) -> bool {
	matches!(tokens.get(at).map(|token| &token.kind), Some(Tok::Ident(name)) if name == "group")
		&& matches!(tokens.get(at + 1).map(|token| &token.kind), Some(Tok::Ident(_)))
}

/// Resolves one dominance operand to the dense rule slots it denotes: a rule
/// name denotes its own slot; a group name denotes its members' slots in
/// authored order. A name resolving to both namespaces is ambiguous, and a name
/// resolving to neither is unknown; both diagnostics point at the operand's
/// exact authored occurrence. The result is the expansion target of the
/// operand: one slot for a rule, the member slot list for a group. Slot lookup
/// is total: a rule operand's name was just found in the rule namespace, and
/// every group member is an ordinary declared rule occupying one slot.
fn resolve_dominance_operand(
	name: &str,
	span: Span,
	rule_slots: &HashMap<String, usize>,
	group_members: &HashMap<String, Vec<String>>,
) -> Result<Vec<usize>, LexerSourceError> {
	let in_rules = rule_slots.contains_key(name);
	let members = group_members.get(name);
	match (in_rules, members) {
		(true, Some(_)) => Err(LexerSourceError {
			kind: LexerSourceErrorKind::AmbiguousDominanceOperand(name.to_string()),
			span,
		}),
		(true, None) => Ok(vec![rule_slots[name]]),
		(false, Some(members)) => {
			Ok(members.iter().map(|member| rule_slots[member.as_str()]).collect())
		}
		(false, None) => Err(LexerSourceError {
			kind: LexerSourceErrorKind::UnknownRuleInDominance(name.to_string()),
			span,
		}),
	}
}

#[cfg(test)]
pub(crate) fn expression_signature_for_test(
	source: &str,
) -> Vec<(usize, usize, usize, String, String)> {
	fn collect(expression: &SourceExpression, out: &mut Vec<(usize, usize, usize, String, String)>) {
		out.push((
			expression.id.0,
			expression.span.start,
			expression.span.end,
			format!("{:?}", expression.kind),
			format!("{:?}", expression.annotation),
		));
		match &expression.kind {
			SourceExpressionKind::Group(inner)
			| SourceExpressionKind::Optional(inner)
			| SourceExpressionKind::ZeroOrMore(inner)
			| SourceExpressionKind::OneOrMore(inner)
			| SourceExpressionKind::Repeat { expression: inner, .. } => collect(inner, out),
			SourceExpressionKind::Sequence(parts) | SourceExpressionKind::Alternation(parts) => {
				for part in parts {
					collect(part, out);
				}
			}
			SourceExpressionKind::Atom(_)
			| SourceExpressionKind::Literal(_)
			| SourceExpressionKind::Reference { .. } => {}
		}
	}
	let tokens = super::tokenizer::lex(source).expect("valid lexer-source test fixture");
	let mut parser = Parser::new(&tokens);
	let snapshot = parser.parse().expect("valid lexer-source test fixture");
	let Some(rule) = snapshot.rules().next() else { panic!("test fixture has a rule") };
	let SourcePattern::Regular(expression) = &rule.pattern else {
		panic!("test fixture uses native expression syntax")
	};
	let mut signature = Vec::new();
	collect(expression, &mut signature);
	signature
}

/// The lexer-source cursor adapts the token slice to the shared expression
/// parser. It owns the lexer's domain atom (a `[ ... ]` character class) and its
/// declaration-header recognition (`fragment`/rule/dominance), mapping shared
/// expression errors to the lexer's error type.
struct LexerCursor<'a> {
	tokens: &'a [LexToken],
	pos: usize,
}

impl<'a> LexerCursor<'a> {
	fn peek(&self) -> &'a Tok { &self.tokens[self.pos].kind }
	fn span(&self) -> Span { self.tokens[self.pos].span }
}

impl<'a> ExprCursor<Span, ClassExpr, (), LexerSourceError> for LexerCursor<'a> {
	fn token(&self) -> ExprToken {
		match self.peek() {
			Tok::Ident(s) => ExprToken::Ident(s.clone()),
			Tok::String(s) => ExprToken::String(s.clone()),
			Tok::LParen => ExprToken::LParen,
			Tok::RParen => ExprToken::RParen,
			Tok::Pipe => ExprToken::Pipe,
			Tok::Question => ExprToken::Question,
			Tok::Star => ExprToken::Star,
			Tok::Plus => ExprToken::Plus,
			Tok::CountedRepetition { .. } => ExprToken::CountedRepetition,
			Tok::Semi => ExprToken::Semi,
			Tok::Newline => ExprToken::Newline,
			// Structural TAB indentation is declaration-level layout; inside an
			// expression it is invisible line continuation, exactly as before
			// group layout existed (when TAB produced no token at all). Mapping
			// it onto the newline case lets the shared expression parser run a
			// continuation line's indentation over with its newline run; the
			// declaration-level lookaheads below measure real tokens through
			// `first_non_newline`, which skips indentation as well.
			Tok::Indent(_) => ExprToken::Newline,
			Tok::Eof => ExprToken::Eof,
			_ => ExprToken::Other,
		}
	}

	fn span(&self) -> Span { LexerCursor::span(self) }

	/// Consumes a counted-repetition token and hands its decoded bounds to the shared
	/// expression parser, which attaches them to exactly one preceding primary. The
	/// token carries the bounds because the brace spelling is lexer-source syntax,
	/// while the *position* a count may occupy is shared expression grammar.
	fn counted_repetition(&mut self) -> Result<Option<(u32, Option<u32>, Span)>, LexerSourceError> {
		let bounds = match self.peek() {
			Tok::CountedRepetition { min, max } => (*min, *max),
			_ => return Ok(None),
		};
		let span = self.span();
		self.bump()?;
		Ok(Some((bounds.0, bounds.1, span)))
	}

	fn bump(&mut self) -> Result<(), LexerSourceError> {
		if self.pos + 1 < self.tokens.len() {
			self.pos += 1;
		}
		Ok(())
	}

	fn is_atom_start(&self) -> bool {
		// A `[ ... ]` class is a lexer domain atom; a raw `/.../` regex inside a
		// native expression is diagnosed as RawRegexInExpression (see `atom`).
		matches!(
			self.peek(),
			Tok::Ident(_) | Tok::String(_) | Tok::Class(_) | Tok::LParen | Tok::Regex(_)
		)
	}

	fn atom(&mut self) -> Result<Option<ClassExpr>, LexerSourceError> {
		match self.peek() {
			Tok::Class(content) => {
				let span = self.span();
				let (negated, members) = parse_class(content, span.start + 1)?;
				self.bump()?;
				Ok(Some(ClassExpr { negated, members }))
			}
			Tok::Regex(_) => Err(LexerSourceError {
				kind: LexerSourceErrorKind::RawRegexInExpression,
				span: self.span(),
			}),
			_ => Ok(None),
		}
	}

	fn newline_starts_declaration(&mut self) -> Result<bool, LexerSourceError> {
		let next = self.first_non_newline(self.pos);
		Ok(match self.tokens.get(next).map(|t| &t.kind) {
			Some(Tok::Ident(_)) => {
				starts_fragment_declaration(self.tokens, next)
					|| matches!(self.tokens.get(next + 1).map(|t| &t.kind), Some(Tok::Eq) | Some(Tok::Gt))
			}
			_ => false,
		})
	}

	fn newline_precedes_postfix(&mut self) -> Result<bool, LexerSourceError> {
		let next = self.first_non_newline(self.pos);
		Ok(matches!(
			self.tokens.get(next).map(|t| &t.kind),
			Some(Tok::Question) | Some(Tok::Star) | Some(Tok::Plus)
		))
	}

	fn ident_starts_declaration_header(&mut self) -> Result<bool, LexerSourceError> {
		Ok(
			starts_fragment_declaration(self.tokens, self.pos)
				|| (matches!(self.peek(), Tok::Ident(_))
					&& matches!(
						self.tokens.get(self.pos + 1).map(|t| &t.kind),
						Some(Tok::Eq) | Some(Tok::Gt)
					)),
		)
	}

	fn expression_error(&self, reason: ExprError) -> LexerSourceError {
		let kind = match reason {
			ExprError::EmptyAlternative => LexerSourceErrorKind::EmptyAlternative,
			ExprError::ExpectedExpression => LexerSourceErrorKind::ExpectedExpression,
			ExprError::ExpectedRightParen => LexerSourceErrorKind::ExpectedRightParen,
			ExprError::ChainedPostfix => LexerSourceErrorKind::ChainedPostfix,
		};
		LexerSourceError { kind, span: self.span() }
	}
}

impl<'a> LexerCursor<'a> {
	/// The index of the first token at or after `k` that is not a newline.
	/// The first token at or after `k` that is not line or structural-indent
	/// layout: declaration-start and postfix lookaheads must see a continuation
	/// line's first real token, not the indentation that introduces it.
	fn first_non_newline(&self, mut k: usize) -> usize {
		while k < self.tokens.len() && matches!(self.tokens[k].kind, Tok::Newline | Tok::Indent(_)) {
			k += 1;
		}
		k
	}
}

/// The half-open end offset of a rule pattern (used as the declaration end for
/// an implicit disposition).
fn pattern_end(pattern: &SourcePattern) -> usize {
	match pattern {
		SourcePattern::Regex { span, .. } => span.end,
		SourcePattern::Regular(expr) => expr.span.end,
	}
}

/// Parses the raw interior of a `[ ... ]` class into its negation flag and a
/// union of inclusive Unicode scalar ranges.
///
/// A `^` immediately after the opening `[` complements the class (`[^a-z]`);
/// elsewhere `^` is an ordinary scalar member (matching conventional regex
/// spelling). The ranges then follow the element grammar of
/// [`parse_class_ranges`].
fn parse_class(content: &str, base: usize) -> Result<(bool, Vec<ClassMember>), LexerSourceError> {
	if let Some(stripped) = content.strip_prefix('^') {
		let members = parse_class_members(stripped, base + 1, true)?;
		Ok((true, members))
	} else {
		let members = parse_class_members(content, base, false)?;
		Ok((false, members))
	}
}

/// Parses one `\p{…}` / `\P{…}` Unicode-property class member at relative offset
/// `rel`, returning it and the offset just past the closing brace.
///
/// The inner text is a property name or `name=value`, passed through as authored:
/// which Unicode property a name denotes is decided by the property tables during
/// resolution, not by the frontend, and the frontend keeps no taxonomy of its own.
/// Name characters are restricted to the Unicode-name alphabet (`A-Za-z0-9_-`) so a
/// stray `]`, space or `\` cannot be silently absorbed into a property name.
fn parse_class_property(
	content: &str,
	base: usize,
	rel: usize,
) -> Result<(ClassMember, usize), LexerSourceError> {
	let malformed = |end: usize| LexerSourceError {
		kind: LexerSourceErrorKind::MalformedUnicodeProperty,
		span: Span { start: base + rel, end: base + end },
	};
	let negated = content[rel + 1..].starts_with('P');
	let body_start = rel + 3;
	let Some(body_end) = content[body_start..].find('}') else {
		return Err(malformed(content.len()));
	};
	let body = &content[body_start..body_start + body_end];
	let valid_name = |name: &str| {
		!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
	};
	let query = match body.split_once('=') {
		Some((name, value)) if valid_name(name) && valid_name(value) => {
			UnicodePropertyQuery::value(name, value)
		}
		None if valid_name(body) => UnicodePropertyQuery::property(body),
		_ => return Err(malformed(body_start + body_end + 1)),
	};
	let end = body_start + body_end + 1;
	Ok((
		ClassMember::Property { query, negated, span: Span { start: base + rel, end: base + end } },
		end,
	))
}

/// Parses a numeric scalar escape `\u{…}` (braced, up to six hex digits) or
/// `\xNN` (exactly two hex digits) at relative offset `rel`, returning the scalar
/// and the offset just past the escape.
///
/// Both spellings name one **Unicode scalar**, never a byte: `\x1F` is U+001F and
/// `[\x00-\x1F]` is the C0 control scalar range, matched as a UTF-8 encoded scalar
/// like every other class member. `\u{…}` is braced rather than fixed-width so it
/// reaches astral scalars without a second spelling; values outside the scalar space
/// — including the surrogate interval, which UTF-8 cannot encode — are rejected here
/// instead of lowered, so no expression can denote an unencodable scalar.
pub(super) fn parse_numeric_escape(
	content: &str,
	base: usize,
	rel: usize,
) -> Result<(char, usize), LexerSourceError> {
	let invalid = |end: usize| LexerSourceError {
		kind: LexerSourceErrorKind::InvalidScalarEscape,
		span: Span { start: base + rel, end: base + end },
	};
	let introducer = content[rel + 1..].chars().next().expect("checked by caller");
	let (digits_start, digits) = if introducer == 'u' {
		let body_start = rel + 3;
		let Some(body_end) = content[body_start..].find('}') else {
			return Err(invalid(content.len()));
		};
		(body_start, &content[body_start..body_start + body_end])
	} else {
		// `\xNN` is fixed-width, so a shorter digit run is an error rather than a
		// silently shorter escape: `\x1` would otherwise read as U+0001 and leave a
		// following digit unattached to the escape that named it.
		let available: String = content[rel + 2..].chars().take(2).collect();
		if available.chars().count() != 2 {
			return Err(invalid(rel + 2 + available.len()));
		}
		let digits_start = rel + 2;
		let digits_end = digits_start + available.len();
		(digits_start, &content[digits_start..digits_end])
	};
	if digits.is_empty() || digits.len() > 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
		return Err(invalid(digits_start + digits.len()));
	}
	let value = u32::from_str_radix(digits, 16).map_err(|_| invalid(digits_start + digits.len()))?;
	let end = digits_start + digits.len() + if introducer == 'u' { 1 } else { 0 };
	let Some(scalar) = char::from_u32(value) else { return Err(invalid(end)) };
	Ok((scalar, end))
}

/// Parses the raw interior of a `[ ... ]` class into a union of inclusive
/// Unicode scalar ranges. Elements are whitespace-separated single scalars or
/// `start-end` ranges; a bare `-` is always the range operator (a literal
/// hyphen must be quoted), and a quoted scalar must decode to exactly one
/// scalar. Reversed ranges are left as authored and diagnosed by the semantic
/// layer.
fn parse_class_members(
	content: &str,
	base: usize,
	negated_class: bool,
) -> Result<Vec<ClassMember>, LexerSourceError> {
	let mut ranges: Vec<ClassMember> = Vec::new();
	let mut rel = 0usize;
	while rel < content.len() {
		// Skip horizontal whitespace between elements. The shared logical-line
		// predicate keeps this "horizontal" notion aligned with the front end's
		// line model: a whitespace character that is also a line terminator must
		// never act as an element separator.
		while rel < content.len() {
			let c = content[rel..].chars().next().expect("valid char boundary");
			if c.is_whitespace() && !crate::logical_lines::is_logical_line_terminator(c) {
				rel += c.len_utf8();
			} else {
				break;
			}
		}
		if rel >= content.len() {
			break;
		}
		if content[rel..].starts_with("\\p{") || content[rel..].starts_with("\\P{") {
			let (member, after) = parse_class_property(content, base, rel)?;
			if negated_class {
				return Err(LexerSourceError {
					kind: LexerSourceErrorKind::PropertyInNegatedClass,
					span: member.span(),
				});
			}
			ranges.push(member);
			rel = after;
			continue;
		}
		let (first, first_span, mut end_rel) = parse_class_scalar(content, base, rel)?;
		if content[end_rel..].starts_with('-') {
			let after = end_rel + 1;
			let invalid = || LexerSourceError {
				kind: LexerSourceErrorKind::InvalidClass('-'),
				span: Span { start: base + end_rel, end: base + after },
			};
			// A `-` is the range operator only when directly followed by a
			// scalar start; otherwise it is an orphan range hyphen.
			let next = content[after..].chars().next().ok_or_else(invalid)?;
			if next == ']'
				|| next == '-'
				|| (next.is_whitespace() && !crate::logical_lines::is_logical_line_terminator(next))
			{
				return Err(invalid());
			}
			let (second, second_span, end_after) = parse_class_scalar(content, base, after)?;
			let range_span = Span { start: first_span.start, end: second_span.end };
			ranges.push(ClassMember::Range(SourceRange { start: first, end: second, span: range_span }));
			end_rel = end_after;
		} else {
			ranges.push(ClassMember::Range(SourceRange { start: first, end: first, span: first_span }));
		}
		rel = end_rel;
	}
	Ok(ranges)
}

/// Parses one class scalar at relative offset `rel` into `content`, returning
/// the scalar, its span, and the relative offset just past it. A scalar is
/// either a bare character or a quoted single-scalar string.
fn parse_class_scalar(
	content: &str,
	base: usize,
	rel: usize,
) -> Result<(char, Span, usize), LexerSourceError> {
	let c = content[rel..].chars().next().expect("valid char boundary");
	let scalar_span = Span { start: base + rel, end: base + rel + c.len_utf8() };
	if c == '"' {
		let mut j = rel + 1;
		let mut value = String::new();
		let mut closed = false;
		while j < content.len() {
			let cc = content[j..].chars().next().expect("valid char");
			if cc == '"' {
				closed = true;
				j += 1;
				break;
			}
			if cc == '\\' {
				let next = content[j + 1..].chars().next().ok_or(LexerSourceError {
					kind: LexerSourceErrorKind::UnterminatedString,
					span: Span { start: base + rel, end: base + content.len() },
				})?;
				let decoded = match next {
					'"' => '"',
					'\\' => '\\',
					'n' => '\n',
					'r' => '\r',
					't' => '\t',
					other => {
						return Err(LexerSourceError {
							kind: LexerSourceErrorKind::UnsupportedEscape(other),
							span: Span { start: base + j, end: base + j + next.len_utf8() + 1 },
						});
					}
				};
				value.push(decoded);
				j += next.len_utf8() + 1;
				continue;
			}
			value.push(cc);
			j += cc.len_utf8();
		}
		if !closed {
			return Err(LexerSourceError {
				kind: LexerSourceErrorKind::UnterminatedString,
				span: Span { start: base + rel, end: base + content.len() },
			});
		}
		let mut chars = value.chars();
		let invalid = || LexerSourceError {
			kind: LexerSourceErrorKind::ClassScalarNotSingle,
			span: Span { start: base + rel, end: base + j },
		};
		let Some(first) = chars.next() else {
			return Err(invalid());
		};
		if chars.next().is_some() {
			return Err(invalid());
		}
		return Ok((first, Span { start: base + rel, end: base + j }, j));
	}
	// Bare scalar: a character, or a `\X` escape producing a character. The
	// escape set lets `\t`/`\n`/`\r` and literal `]`/`-`/`\`/`"` be written
	// without a quoted scalar. A literal U+0020 space is NOT a bare scalar:
	// whitespace separates class elements (and is skipped here), so a space
	// member is written as a quoted scalar (`" "`) — e.g. a whitespace class is
	// `[" " \t \r \n]`, never `[ \t\r\n]` (which drops the space).
	if c == '\\' {
		let esc = content[rel + 1..].chars().next().ok_or(LexerSourceError {
			kind: LexerSourceErrorKind::UnterminatedString,
			span: scalar_span,
		})?;
		if esc == 'u' || esc == 'x' {
			let (scalar, end_rel) = parse_numeric_escape(content, base, rel)?;
			return Ok((scalar, Span { start: base + rel, end: base + end_rel }, end_rel));
		}
		let decoded = match esc {
			't' => '\t',
			'v' => '\u{0B}',
			'f' => '\u{0C}',
			'n' => '\n',
			'r' => '\r',
			'\\' => '\\',
			'"' => '"',
			']' => ']',
			'[' => '[',
			'-' => '-',
			'^' => '^',
			other => {
				return Err(LexerSourceError {
					kind: LexerSourceErrorKind::UnsupportedEscape(other),
					span: Span { start: base + rel, end: base + rel + 1 + esc.len_utf8() },
				});
			}
		};
		let end_rel = rel + 1 + esc.len_utf8();
		return Ok((decoded, Span { start: base + rel, end: base + end_rel }, end_rel));
	}
	if c.is_whitespace() || c == ']' || c == '-' || c == '"' {
		return Err(LexerSourceError {
			kind: LexerSourceErrorKind::InvalidClass(c),
			span: scalar_span,
		});
	}
	Ok((c, scalar_span, rel + c.len_utf8()))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::syntax::lexer::ast::SourceExpressionKind;
	use crate::syntax::lexer::tokenizer::lex;

	fn snapshot(source: &str) -> SourceLexerSpec {
		let tokens = lex(source).expect("lex");
		Parser::new(&tokens).parse().expect("parse")
	}

	fn snapshot_err(source: &str) -> LexerSourceError {
		let tokens = lex(source).expect("lex");
		Parser::new(&tokens).parse().expect_err("parse should fail")
	}

	#[test]
	fn explicit_grouping_is_preserved_at_the_source_facing_phase() {
		// Grouping has no RegularExpression semantic effect and is erased during
		// semantic lowering, but the source-facing phase must retain it so the
		// authored structure survives to the correspondence boundary.
		let src = "fragment A = (\"a\" | \"b\")*";
		let snap = snapshot(src);
		let expr = &snap.fragments().next().unwrap().expression;
		assert!(matches!(expr.kind, SourceExpressionKind::ZeroOrMore(_)));
		let SourceExpressionKind::ZeroOrMore(inner) = &expr.kind else { unreachable!() };
		assert!(matches!(inner.kind, SourceExpressionKind::Group(_)));
	}

	#[test]
	fn equal_valued_authored_occurrences_keep_distinct_source_identities() {
		// Two `"a"` literals have equal regular-language semantics but are
		// distinct authored occurrences; snapshot-local occurrence identity must
		// keep them distinguishable source-side.
		let src = "fragment A = \"a\" \"a\"";
		let snap = snapshot(src);
		let expr = &snap.fragments().next().unwrap().expression;
		let SourceExpressionKind::Sequence(parts) = &expr.kind else { panic!("expected sequence") };
		assert_eq!(parts.len(), 2);
		assert_ne!(parts[0].id, parts[1].id, "distinct occurrences must have distinct ids");
		let SourceExpressionKind::Literal(a) = &parts[0].kind else { panic!() };
		let SourceExpressionKind::Literal(b) = &parts[1].kind else { panic!() };
		assert_eq!(a, b, "semantically equal values");
		assert_eq!(parts[0].span.start, 13);
		assert_eq!(parts[1].span.start, 17);
	}

	#[test]
	fn occurrence_ids_are_deterministic_within_an_identical_snapshot() {
		let src = "fragment A = (\"a\" | \"b\")*\nN = A+ -> NUM";
		let a = snapshot(src);
		let b = snapshot(src);

		fn collect(
			e: &SourceExpression,
			out: &mut Vec<(std::mem::Discriminant<SourceExpressionKind>, usize)>,
		) {
			out.push((std::mem::discriminant(&e.kind), e.id.0));
			match &e.kind {
				SourceExpressionKind::Sequence(v) | SourceExpressionKind::Alternation(v) => {
					v.iter().for_each(|c| collect(c, out));
				}
				SourceExpressionKind::Optional(x)
				| SourceExpressionKind::ZeroOrMore(x)
				| SourceExpressionKind::OneOrMore(x)
				| SourceExpressionKind::Group(x) => collect(x, out),
				_ => {}
			}
		}
		let snapshot_ids =
			|snap: &SourceLexerSpec| -> Vec<(std::mem::Discriminant<SourceExpressionKind>, usize)> {
				let mut v = Vec::new();
				for f in snap.fragments() {
					collect(&f.expression, &mut v);
				}
				for r in snap.rules() {
					if let SourcePattern::Regular(e) = &r.pattern {
						collect(e, &mut v);
					}
				}
				v
			};
		assert_eq!(snapshot_ids(&a), snapshot_ids(&b), "identical source -> identical ids");
	}

	#[test]
	fn occurrence_ids_are_unique_and_post_order_within_a_snapshot() {
		fn collect_post_order(expr: &SourceExpression, ids: &mut Vec<usize>) {
			match &expr.kind {
				SourceExpressionKind::Sequence(parts) | SourceExpressionKind::Alternation(parts) => {
					parts.iter().for_each(|part| collect_post_order(part, ids));
				}
				SourceExpressionKind::Optional(inner)
				| SourceExpressionKind::ZeroOrMore(inner)
				| SourceExpressionKind::OneOrMore(inner)
				| SourceExpressionKind::Group(inner) => collect_post_order(inner, ids),
				_ => {}
			}
			ids.push(expr.id.0);
		}

		let snap = snapshot(r#"fragment A = (("a" | "b") "c"?)+"#);
		let mut ids = Vec::new();
		collect_post_order(&snap.fragments().next().unwrap().expression, &mut ids);
		assert_eq!(ids, (0..ids.len()).collect::<Vec<_>>());
	}

	#[test]
	fn duplicate_fragment_is_a_source_error_in_the_fragment_namespace() {
		let src = "fragment A = [0-9]\nfragment A = [a-z]";
		let tokens = lex(src).expect("lex");
		let e = Parser::new(&tokens).parse().expect_err("duplicate fragment name");
		assert!(matches!(e.kind, LexerSourceErrorKind::DuplicateFragment(_)));
		assert_eq!(e.span.start, src.rfind("A = [a-z]").unwrap());
	}

	#[test]
	fn fragment_is_contextual_only_in_the_complete_fragment_prefix() {
		let source =
			"fragment fragment = [0-9]\nNUMBER = fragment+\nfragment = \"x\"\nfragment > NUMBER";
		let snapshot = snapshot(source);
		let fragment = snapshot.fragments().next().unwrap();
		assert_eq!(fragment.name, "fragment");
		let number = snapshot.rules().find(|rule| rule.name == "NUMBER").unwrap();
		let SourcePattern::Regular(number_expression) = &number.pattern else { panic!() };
		let SourceExpressionKind::OneOrMore(reference) = &number_expression.kind else { panic!() };
		assert!(
			matches!(&reference.kind, SourceExpressionKind::Reference { name } if name == "fragment")
		);
		let rule_named_fragment = snapshot.rules().find(|rule| rule.name == "fragment").unwrap();
		assert!(matches!(&rule_named_fragment.pattern, SourcePattern::Regular(_)));
		assert_eq!(snapshot.dominance().count(), 1);
	}

	#[test]
	fn fragment_and_rule_namespaces_are_separate_and_allow_equal_spellings() {
		// A fragment and a rule may share a textual name because expression
		// references resolve only in the fragment namespace and dominance only
		// in the rule namespace.
		let src = "fragment A = [0-9]\nA = A+ -> NUM";
		let snap = snapshot(src);
		assert_eq!(snap.fragments().count(), 1);
		assert_eq!(snap.rules().count(), 1);
		assert_eq!(snap.fragments().next().unwrap().name, "A");
		assert_eq!(snap.rules().next().unwrap().name, "A");
	}

	#[test]
	fn source_rule_and_fragment_spans_are_exact_utf8_offsets() {
		let src = "fragment A = [0-9]\nB = A+ -> NUM";
		let snap = snapshot(src);
		assert_eq!(snap.fragments().next().unwrap().name_span, Span { start: 9, end: 10 });
		assert_eq!(snap.fragments().next().unwrap().span, Span { start: 0, end: 18 });
		assert_eq!(snap.rules().next().unwrap().name_span, Span { start: 19, end: 20 });
		assert_eq!(snap.rules().next().unwrap().span, Span { start: 19, end: 32 });
	}

	#[test]
	fn interleaved_declaration_order_is_preserved_in_the_snapshot() {
		// Complete authored declaration order (not just within-category order)
		// is a first-class source-fidelity property. Preserving it is unrelated
		// to lexical priority: the scanner still rejects declaration order as
		// implicit arbitration.
		let src = "fragment A = [0-9]\nR1 = A -> T1\nR1 > R2\nfragment B = [a-z]\nR2 = B -> T2";
		let snap = snapshot(src);
		use SourceDeclaration as D;
		let kinds: Vec<&str> = snap
			.declarations()
			.iter()
			.map(|d| match d {
				D::Rule(_) => "rule",
				D::Fragment(_) => "fragment",
				D::Group(_) => "group",
				D::Dominance(_) => "dominance",
			})
			.collect();
		assert_eq!(kinds, ["fragment", "rule", "dominance", "fragment", "rule"]);
		// Typed views preserve within-category order and see every category.
		let fragments: Vec<&str> = snap.fragments().map(|f| f.name.as_str()).collect();
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(fragments, ["A", "B"]);
		assert_eq!(rules, ["R1", "R2"]);
		assert_eq!(snap.dominance().count(), 1);

		// Every declaration carries an exact whole-declaration span, including
		// the dominance declaration (dominant-name start through submissive-name
		// end), so the snapshot really promises "exact span for every
		// declaration" across all SourceDeclaration variants.
		let spans: Vec<Span> = snap.declarations().iter().map(|d| d.span()).collect();
		assert_eq!(
			spans,
			[
				Span { start: 0, end: 18 },  // "fragment A = [0-9]"
				Span { start: 19, end: 31 }, // "R1 = A -> T1"
				Span { start: 32, end: 39 }, // "R1 > R2"
				Span { start: 40, end: 58 }, // "fragment B = [a-z]"
				Span { start: 59, end: 71 }, // "R2 = B -> T2"
			]
		);
	}

	#[test]
	fn grouped_and_bare_literals_are_distinct_source_side() {
		// Source fidelity keeps authored grouping and occurrence identity within
		// ONE snapshot: `"a"` is a bare Literal occurrence while `("a")` is a
		// Group occurrence wrapping a Literal occurrence, with distinct spans
		// and distinct snapshot-local occurrence ids. OccurrenceId is
		// snapshot-local, so ids are only compared within this single snapshot,
		// never across separately parsed snapshots. Semantic lowering
		// intentionally quotients both to the same literal language; that
		// quotient is a lowering decision, not a source-model collapse.
		let snap = snapshot("fragment BARE = \"a\"\nfragment GROUPED = (\"a\")");
		let mut frags = snap.fragments();
		let bare = frags.next().unwrap();
		let grouped = frags.next().unwrap();
		assert_eq!(bare.name, "BARE");
		assert_eq!(grouped.name, "GROUPED");
		let bare_expr = &bare.expression;
		let grouped_expr = &grouped.expression;
		assert!(matches!(bare_expr.kind, SourceExpressionKind::Literal(_)));
		assert!(matches!(grouped_expr.kind, SourceExpressionKind::Group(_)));
		let SourceExpressionKind::Group(inner) = &grouped_expr.kind else { unreachable!() };
		assert!(matches!(inner.kind, SourceExpressionKind::Literal(_)));
		assert_ne!(bare_expr.span, grouped_expr.span);
		assert_ne!(bare_expr.id, grouped_expr.id, "ids are distinct within one snapshot");
	}

	#[test]
	fn class_range_spans_are_retained() {
		let src = "fragment A = [0-9a-f]";
		let snap = snapshot(src);
		let expr = &snap.fragments().next().unwrap().expression;
		let SourceExpressionKind::Atom(ClassExpr { negated, members: ranges }) = &expr.kind else {
			panic!("expected class")
		};
		assert!(!negated);
		assert_eq!(ranges.len(), 2);
		assert_eq!(ranges[0].span(), Span { start: 14, end: 17 }); // "0-9"
		assert_eq!(ranges[1].span(), Span { start: 17, end: 20 }); // "a-f"
	}

	#[test]
	fn quoted_class_scalar_spans_cover_complete_authored_occurrences() {
		let src = r#"fragment A = ["α"-"ω" "\t"]"#;
		let snap = snapshot(src);
		let expr = &snap.fragments().next().unwrap().expression;
		let SourceExpressionKind::Atom(ClassExpr { negated, members: ranges }) = &expr.kind else {
			panic!("expected class")
		};
		assert!(!negated);
		assert_eq!(ranges.len(), 2);
		assert!(
			matches!(&ranges[0], ClassMember::Range(r)
				if (r.start, r.end, r.span) == ('\u{3b1}', '\u{3c9}', Span { start: 14, end: 23 })),
			"a range member covers the whole authored quoted-scalar pair"
		);
		assert!(
			matches!(&ranges[1], ClassMember::Range(r)
				if (r.start, r.end, r.span) == ('\t', '\t', Span { start: 24, end: 28 })),
			"a quoted escape member is one scalar decoded once, with its authored span"
		);
	}

	#[test]
	fn counted_repetition_bounds_one_primary_and_spans_the_count() {
		let src = "fragment A = \"ab\"{2,3}";
		let snap = snapshot(src);
		let expr = &snap.fragments().next().unwrap().expression;
		assert_eq!(expr.span, Span { start: 13, end: 22 }, "the span covers atom and count");
		let SourceExpressionKind::Repeat { expression, min, max } = &expr.kind else {
			panic!("expected counted repetition, got {:?}", expr.kind)
		};
		assert_eq!((*min, *max), (2, Some(3)));
		assert!(matches!(expression.kind, SourceExpressionKind::Literal(_)));
		assert_eq!(
			expression.span,
			Span { start: 13, end: 17 },
			"the bounded primary is the group or atom alone"
		);
	}

	#[test]
	fn source_local_resolution_reports_the_actual_occurrence() {
		let src = "A = [0-9]\nB = [a-z]\nA > MISSING";
		let tokens = lex(src).expect("lex");
		let e = Parser::new(&tokens).parse().expect_err("unknown rule in dominance");
		assert!(matches!(e.kind, LexerSourceErrorKind::UnknownRuleInDominance(n) if n == "MISSING"));
		let start = src.find("MISSING").unwrap();
		assert_eq!(e.span, Span { start, end: start + "MISSING".len() });
	}

	#[test]
	fn generic_group_members_are_ordinary_rules_in_authored_order() {
		// A group is not a semantic entity: every member elaborates to an ordinary
		// rule occupying one slot in the rule namespace, and the group records
		// membership for dominance expansion and source provenance. The group
		// record precedes its members in the declaration order because the header
		// is authored first.
		let src = "group Reserved \"local\" \"return\" \"end\"";
		let snap = snapshot(src);
		let group = snap.groups().next().expect("group");
		assert_eq!(group.name, "Reserved");
		let members: Vec<&str> = group.members.iter().map(|m| m.rule_name.as_str()).collect();
		assert_eq!(members, ["local", "return", "end"]);
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(rules, ["local", "return", "end"], "members are ordinary rules");
		use SourceDeclaration as D;
		let kinds: Vec<&str> = snap
			.declarations()
			.iter()
			.map(|d| match d {
				D::Rule(_) => "rule",
				D::Fragment(_) => "fragment",
				D::Group(_) => "group",
				D::Dominance(_) => "dominance",
			})
			.collect();
		assert_eq!(kinds, ["group", "rule", "rule", "rule"]);
		// Exact authored spans: the group name span, the whole-declaration span
		// (header start through last member end), and each member's own span.
		let name_start = src.find("Reserved").unwrap();
		assert_eq!(group.name_span, Span { start: name_start, end: name_start + "Reserved".len() });
		let last_end = src.rfind('"').unwrap() + 1;
		assert_eq!(group.span, Span { start: 0, end: last_end });
		for member in &group.members {
			assert!(member.span.start < member.span.end);
			assert_eq!(src[member.span.start..member.span.end].trim_matches('"'), member.rule_name);
		}
	}

	#[test]
	fn indented_group_block_members_elaborate_like_header_members() {
		// The TAB-indented block form produces the same ordinary rules; blank and
		// comment lines inside the block carry no member and do not end it.
		let src = "group Punctuation\n\t\"(\"\n\n\t# a comment line\n\t\")\"\n\t\"=\"\n";
		let snap = snapshot(src);
		let group = snap.groups().next().expect("group");
		let members: Vec<&str> = group.members.iter().map(|m| m.rule_name.as_str()).collect();
		assert_eq!(members, ["(", ")", "="]);
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(rules, ["(", ")", "="]);
		// A declaration after the block is not swallowed by it.
		let snap2 = snapshot("group G\n\t\"x\"\nAFTER = [0-9]\n");
		let rules2: Vec<&str> = snap2.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(rules2, ["x", "AFTER"], "the block ends at the first non-indented line");
		assert_eq!(snap2.groups().count(), 1);
	}

	#[test]
	fn mixed_group_member_forms_are_refused_at_the_offending_literal() {
		// Header-line members followed by an indented literal would silently
		// reinterpret that literal as a separate standalone declaration; the
		// mixed form is refused at the offending literal's exact span. Indented
		// comment or blank lines do not conflict.
		let src = "group G \"x\"\n\t\"y\"\n";
		let e = snapshot_err(src);
		assert_eq!(e.kind, LexerSourceErrorKind::MixedGroupMemberForms);
		let y_start = src.rfind("\"y\"").unwrap();
		assert_eq!(e.span, Span { start: y_start, end: y_start + 3 });
		// An indented comment after header members is trivia, not a member form.
		snapshot("group G \"x\"\n\t# comment\nNEXT = [0-9]\n");
	}

	#[test]
	fn empty_group_is_refused_at_the_group_name() {
		// A group must have at least one member; the diagnostic points at the
		// group name, which is the only span the header offers.
		let src = "group G\nNEXT = [0-9]\n";
		let e = snapshot_err(src);
		assert_eq!(e.kind, LexerSourceErrorKind::ExpectedGroupMember);
		let g_start = src.find('G').unwrap();
		assert_eq!(e.span, Span { start: g_start, end: g_start + 1 });
		snapshot_err("group G");
	}

	#[test]
	fn duplicate_group_name_is_refused_but_a_group_may_share_a_rule_name() {
		let src = "group G \"x\"\ngroup G \"y\"\n";
		let e = snapshot_err(src);
		assert_eq!(e.kind, LexerSourceErrorKind::DuplicateGroup("G".to_string()));
		let g_start = src.rfind("group G").unwrap() + "group ".len();
		assert_eq!(e.span, Span { start: g_start, end: g_start + 1 });
		// The group namespace is distinct: a group and a rule may share a name
		// without conflation at declaration time.
		let snap = snapshot("group R \"x\"\nR = [0-9] -> T\n");
		assert_eq!(snap.groups().count(), 1);
		assert_eq!(snap.rules().count(), 2, "member rule x and named rule R coexist");
	}

	#[test]
	fn ambiguous_dominance_operand_is_refused_at_its_authored_occurrence() {
		// A name resolving to both a rule and a group is ambiguous rather than
		// resolved by namespace priority.
		let src = "group Reserved \"local\"\nReserved = [0-9]\nReserved > OTHER\nOTHER = [a-z]\n";
		let e = snapshot_err(src);
		assert_eq!(e.kind, LexerSourceErrorKind::AmbiguousDominanceOperand("Reserved".to_string()));
		let op_start = src.rfind("Reserved >").unwrap();
		assert_eq!(e.span, Span { start: op_start, end: op_start + "Reserved".len() });
	}

	#[test]
	fn group_dominance_self_and_shared_member_cases_are_refused() {
		// `G > G` names the same group twice: refused as self-dominance at the
		// dominant operand's authored occurrence.
		let src = "group A \"x\"\nA > A\n";
		let e = snapshot_err(src);
		assert_eq!(e.kind, LexerSourceErrorKind::SelfDominance("A".to_string()));
		let a_start = src.find("A >").unwrap();
		assert_eq!(e.span, Span { start: a_start, end: a_start + 1 });
		// Two groups can never share a member: every member occupies one slot in
		// the rule namespace, so a repeated spelling is a duplicate rule, not a
		// second recognizer or an expansion self-edge.
		let e = snapshot_err("group A \"x\"\ngroup B \"x\"\n");
		assert_eq!(e.kind, LexerSourceErrorKind::DuplicateRule("x".to_string()));
	}

	#[test]
	fn tab_indented_expression_continuations_match_their_plain_forms() {
		// Structural TAB indentation is invisible inside an expression: a
		// continuation line carries the same expression structure as its
		// unindented form. Before group layout existed TAB produced no token at
		// all, so an indented continuation was accepted; group support must not
		// change what standalone sources accept. The comparison is structural
		// and span-free (indented forms sit at different offsets).
		fn shape(kind: &SourceExpressionKind) -> String {
			match kind {
				SourceExpressionKind::Literal(s) => format!("Literal({s:?})"),
				SourceExpressionKind::Reference { name } => format!("Reference({name})"),
				SourceExpressionKind::Group(inner) => format!("Group({})", shape(&inner.kind)),
				SourceExpressionKind::Sequence(parts) => {
					format!(
						"Sequence[{}]",
						parts.iter().map(|p| shape(&p.kind)).collect::<Vec<_>>().join(" ")
					)
				}
				SourceExpressionKind::Alternation(parts) => {
					format!(
						"Alternation[{}]",
						parts.iter().map(|p| shape(&p.kind)).collect::<Vec<_>>().join(" ")
					)
				}
				SourceExpressionKind::Optional(inner) => format!("Optional({})", shape(&inner.kind)),
				SourceExpressionKind::ZeroOrMore(inner) => format!("ZeroOrMore({})", shape(&inner.kind)),
				SourceExpressionKind::OneOrMore(inner) => format!("OneOrMore({})", shape(&inner.kind)),
				SourceExpressionKind::Repeat { expression, min, max } => {
					format!("Repeat({min}..{max:?}[{}])", shape(&expression.kind))
				}
				// Classes carry spans in their members; the equivalence cases
				// below hold no class, so a variant marker is enough.
				SourceExpressionKind::Atom(_) => "Atom".to_string(),
			}
		}
		fn shapes(source: &str) -> Vec<String> {
			snapshot(source)
				.declarations()
				.iter()
				.map(|d| match d {
					SourceDeclaration::Rule(rule) => match &rule.pattern {
						SourcePattern::Regular(expression) => shape(&expression.kind),
						SourcePattern::Regex { source, .. } => format!("Regex({source:?})"),
					},
					other => panic!("expected rules only, got {other:?}"),
				})
				.collect()
		}
		assert_eq!(
			shapes("NAME = \"a\"\n| \"b\""),
			shapes("NAME = \"a\"\n\t| \"b\""),
			"alternation continuation"
		);
		assert_eq!(shapes("NAME = \"a\"\n*"), shapes("NAME = \"a\"\n\t*"), "postfix continuation");
		assert_eq!(
			shapes("NAME = \"a\"\n-> TOK"),
			shapes("NAME = \"a\"\n\t-> TOK"),
			"arrow continuation"
		);
		assert_eq!(
			shapes("NAME = \"a\"\n\n| \"b\""),
			shapes("NAME = \"a\"\n\t\n\t| \"b\""),
			"blank line inside an expression"
		);
		// The arrow continuation keeps its explicit disposition in both forms.
		for source in ["NAME = \"a\"\n-> TOK", "NAME = \"a\"\n\t-> TOK"] {
			let snap = snapshot(source);
			let rule = snap.rules().next().expect("rule");
			assert!(
				matches!(&rule.disposition, SourceDisposition::Emit { terminal, .. } if terminal == "TOK"),
				"the indented arrow keeps the explicit terminal"
			);
		}
	}

	#[test]
	fn indented_declarations_are_accepted_like_column_zero_forms() {
		// Indentation is structural only inside a rule group. At declaration
		// level an indented declaration is accepted exactly as before group
		// layout existed (TAB was ordinary horizontal whitespace there), so a
		// whole indented source — rules, group block, following declaration and
		// dominance — parses with the same semantics as its column-0 form.
		let src = "\tNAME = \"a\"\n\tOTHER = \"b\"\n";
		let snap = snapshot(src);
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(rules, ["NAME", "OTHER"]);

		// A group nested at depth one keeps its members one level deeper than
		// the group's own line; the declaration after the block belongs to the
		// enclosing block.
		let src = "\tgroup Keywords\n\t\t\"if\"\n\t\t\"else\"\n\tNAME = [a-z]+\n\tKeywords > NAME\n";
		let snap = snapshot(src);
		let group = snap.groups().next().expect("group");
		let members: Vec<&str> = group.members.iter().map(|m| m.rule_name.as_str()).collect();
		assert_eq!(members, ["if", "else"]);
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(rules, ["if", "else", "NAME"]);
		let dominance = snap.dominance().next().expect("dominance");
		assert_eq!(dominance.dominant, "Keywords");
		assert_eq!(dominance.submissive, "NAME");
	}

	#[test]
	fn crlf_layout_matches_lf_for_rules_groups_and_continuations() {
		// CRLF line endings behave exactly as LF: the carriage return becomes
		// part of the newline token, so declaration separators, group blocks
		// and expression continuations see identical layout.
		let snap = snapshot("group Keywords\r\n\t\"if\"\r\n\t\"else\"\r\n");
		let members: Vec<&str> =
			snap.groups().next().expect("group").members.iter().map(|m| m.rule_name.as_str()).collect();
		assert_eq!(members, ["if", "else"]);
		snapshot("NAME = \"a\"\r\n| \"b\"\r\n");
		snapshot("NAME = \"a\"\r\n\t-> TOK\r\n");
		// A column-0 literal after header members stays an independent
		// declaration under CRLF, exactly as under LF.
		let snap = snapshot("group Keywords \"if\"\r\n\"(\" -> LPAREN\r\n");
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(rules, ["if", "("]);
	}

	#[test]
	fn header_form_followed_by_a_column_zero_declaration_is_not_mixed() {
		// Membership is established by relative depth first: a literal line at
		// or above the header's own depth belongs to the enclosing declaration
		// block, not to the group. The header form therefore composes with a
		// following standalone literal declaration — the earlier depth-blind
		// check refused it as a false mixed form.
		let snap = snapshot("group Keywords \"if\"\n\"(\" -> LPAREN\n\")\"\n");
		let group = snap.groups().next().expect("group");
		let members: Vec<&str> = group.members.iter().map(|m| m.rule_name.as_str()).collect();
		assert_eq!(members, ["if"]);
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(rules, ["if", "(", ")"]);
		// The true mixed form — a member-depth literal after header members —
		// is still refused at the offending literal.
		let e = snapshot_err("group Keywords \"if\"\n\t\"else\"\n");
		assert_eq!(e.kind, LexerSourceErrorKind::MixedGroupMemberForms);
	}

	#[test]
	fn member_lines_deeper_than_the_member_depth_are_a_typed_layout_error() {
		// A literal line deeper than the member depth cannot be a member;
		// silently accepting it would reinterpret the line as a separate
		// standalone declaration, so the layout is refused with the expected
		// and found depths rather than flattened.
		let e = snapshot_err("group G\n\t\"if\"\n\t\t\"else\"\n");
		assert!(matches!(
			e.kind,
			LexerSourceErrorKind::UnexpectedGroupMemberDepth { expected: 1, found: 2 }
		));
		let e = snapshot_err("group G \"x\"\n\t\t\"y\"\n");
		assert!(matches!(
			e.kind,
			LexerSourceErrorKind::UnexpectedGroupMemberDepth { expected: 1, found: 2 }
		));
		// Blank and comment lines at any depth carry nothing and never conflict.
		let snap = snapshot("group G\n\t\"if\"\n\t\t\n\t\t# comment\n\t\"else\"\n");
		let members: Vec<&str> =
			snap.groups().next().expect("group").members.iter().map(|m| m.rule_name.as_str()).collect();
		assert_eq!(members, ["if", "else"]);
	}

	#[test]
	fn member_depth_is_relative_to_a_nested_group_line() {
		// A member line at the group's own depth is not a member: the block
		// ends there and the group is refused as empty. A dedented declaration
		// after a nested block stands in the enclosing block.
		let e = snapshot_err("\tgroup G\n\t\"if\"\n");
		assert_eq!(e.kind, LexerSourceErrorKind::ExpectedGroupMember);
		let snap = snapshot("\tgroup G\n\t\t\"if\"\n\tOTHER = [0-9]\n");
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(rules, ["if", "OTHER"]);
	}

	#[test]
	fn group_blocks_terminate_cleanly_at_eof_and_trailing_layout() {
		// A member at end of file (no trailing newline) and a trailing
		// indentation-only line are both clean block terminations: the block
		// ends, no member is swallowed, and no layout error follows.
		let snap = snapshot("group G\n\t\"if\"");
		let members: Vec<&str> =
			snap.groups().next().expect("group").members.iter().map(|m| m.rule_name.as_str()).collect();
		assert_eq!(members, ["if"]);
		let snap = snapshot("group G\n\t\"if\"\n\t\n");
		let members: Vec<&str> =
			snap.groups().next().expect("group").members.iter().map(|m| m.rule_name.as_str()).collect();
		assert_eq!(members, ["if"]);
	}

	#[test]
	fn directive_words_are_contextual_identifiers() {
		// `group` is not a reserved word: a rule may be named `group`, and a
		// dominance operand may name that rule. The group header is recognised
		// only where a group declaration can actually start.
		let snap = snapshot("group = \"x\"\ngroup > B\nB = [0-9]\n");
		let rules: Vec<&str> = snap.rules().map(|r| r.name.as_str()).collect();
		assert_eq!(rules, ["group", "B"]);
		let dominance = snap.dominance().next().expect("dominance");
		assert_eq!(dominance.dominant, "group");
		// A group may itself be named `group`: the header is the leading
		// `group` keyword, the name is the following identifier.
		let snap = snapshot("group group \"x\"\n");
		assert_eq!(snap.groups().next().expect("group").name, "group");
	}

	#[test]
	fn class_space_members_require_an_explicit_spelling() {
		// Documented class ergonomics (mod.rs "character classes"): whitespace
		// separates class elements, so a bare space member is dropped — a
		// space member is authored as a quoted scalar `" "` or an escape
		// `\x20`. The parse pins each spelling's decoded members exactly.
		fn members(source: &str) -> Vec<(char, char)> {
			let snap = snapshot(source);
			let expr = &snap.fragments().next().expect("fragment").expression;
			let SourceExpressionKind::Atom(ClassExpr { members, .. }) = &expr.kind else {
				panic!("expected a class")
			};
			members
				.iter()
				.map(|m| match m {
					ClassMember::Range(r) => (r.start, r.end),
					other => panic!("expected scalar members, got {other:?}"),
				})
				.collect()
		}
		// The hazard: `[ \t]` holds only the tab — the space separates elements
		// and is not a member.
		assert_eq!(members("fragment A = [ \\t]"), [('\t', '\t')]);
		// The explicit spellings keep the space.
		assert_eq!(members("fragment A = [\\x20\\t]"), [(' ', ' '), ('\t', '\t')]);
		assert_eq!(members("fragment A = [\" \" \\t]"), [(' ', ' '), ('\t', '\t')]);
		// Single quotes are not class quoting: `[' ']` is two apostrophe
		// members with the space dropped as a separator.
		assert_eq!(members("fragment A = [' ']"), [('\'', '\''), ('\'', '\'')]);
	}

	#[test]
	fn group_paired_with_own_member_is_refused_as_expansion_self_pair() {
		// `A > A` is refused at declaration time by operand-name identity
		// (`SelfDominance`), but a group paired with one of its own member rules
		// denotes a realizable self-edge despite differing spellings: `else` is a
		// member of `Keywords`, so `Keywords > else` expands to directed pairs that
		// meet at `else`. That overlap is only visible after operands resolve to
		// rule slots, so the resolution pass refuses it and reports the actual
		// overlapping rule, pinning both operand occurrences.
		let src = "group Keywords \"if\" \"else\"\nKeywords > else\n";
		let e = snapshot_err(src);
		let dom = src.find("Keywords >").expect("dominant occurrence");
		let els = src.rfind("else").expect("submissive occurrence");
		assert_eq!(
			e.kind,
			LexerSourceErrorKind::DominanceExpansionSelfPair {
				rule: "else".to_string(),
				dominant_span: Span { start: dom, end: dom + "Keywords".len() },
				submissive_span: Span { start: els, end: els + "else".len() },
			},
			"the overlapping rule and both operand occurrences are reported"
		);
		assert_eq!(e.span, Span { start: dom, end: els + "else".len() }, "whole declaration");
		// The reverse direction: a member dominant over its own group denotes the
		// same realizable self-edge and is refused the same way.
		let src2 = "group Keywords \"if\" \"else\"\nelse > Keywords\n";
		let e2 = snapshot_err(src2);
		let els2 = src2.find("else >").expect("dominant occurrence");
		let kw2 = src2.rfind("Keywords").expect("submissive occurrence");
		assert_eq!(
			e2.kind,
			LexerSourceErrorKind::DominanceExpansionSelfPair {
				rule: "else".to_string(),
				dominant_span: Span { start: els2, end: els2 + "else".len() },
				submissive_span: Span { start: kw2, end: kw2 + "Keywords".len() },
			}
		);
	}

	#[test]
	fn resolved_dominance_records_expansion_targets_and_declaration_provenance() {
		// Resolution turns operand spellings into dense rule slots exactly once, at
		// source validation: a rule operand denotes its own slot and a group operand
		// its members' slots in authored order, so lowering consumes identities
		// without re-resolving names. Each resolved relation also preserves the
		// exact span of the declaration it came from.
		let src = "group Keywords \"if\" \"else\"\nNAME = [a-z]+\nKeywords > NAME\n";
		let snap = snapshot(src);
		let rd = snap.resolved_dominance().first().expect("resolved dominance");
		assert_eq!(rd.dominant, vec![0, 1], "Keywords members occupy slots 0 and 1");
		assert_eq!(rd.submissive, vec![2], "NAME occupies slot 2");
		// The declaration span pins the whole authored relation, start and end.
		let decl = "Keywords > NAME";
		let dom = src.find(decl).expect("declaration occurrence");
		assert_eq!(rd.origin.start, dom, "origin pins the authored declaration start");
		assert_eq!(rd.origin.end, dom + decl.len(), "origin pins the authored declaration end");
	}
}
