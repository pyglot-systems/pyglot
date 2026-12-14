//! Authored textual lexer-definition frontend.
//!
//! A small generic source language for lexical definitions that lowers into the
//! existing programmatic [`LexicalSpec`] model. This is the authored-language
//! route for lexical definitions, analogous in role to the parser grammar-source
//! frontend for syntax.
//!
//! # Frontend pipeline
//!
//! The frontend is organized as a source-faithful frontend followed by an
//! explicit semantic lowering, so authored structure and coordinates survive
//! long enough to explain the lowering and to attribute diagnostics:
//!
//! ```text
//! authored lexer source
//!   -> tokenize                       (lexer)
//!   -> source-faithful snapshot       (parser/ast: declarations + expression
//!                                      occurrences, spans, occurrence identity,
//!                                      explicit grouping, declaration order)
//!   -> source-local validation        (parser: source namespaces, dominance
//!                                      operands, source syntax)
//!   -> explicit lowering              (lowering: source snapshot -> LexicalSpec)
//!   -> scanner-semantic validation    (GlobalScannerPlan::build_default)
//!   -> recognizer / scanner backend
//! ```
//!
//! `syntax::lexer::parse` is a convenience facade returning the semantic
//! [`LexicalSpec`]; internally it uses a richer source snapshot (`ast::SourceLexerSpec`)
//! and an explicit lowering step. The source
//! snapshot is deliberately not a large public AST API: source fidelity is
//! preserved where the semantic boundary needs it (grouping, occurrence
//! identity, spans, declaration order) and then lowered deliberately, rather
//! than parsing directly into whichever semantic shape is convenient.
//!
//! # Semantic ownership
//!
//! This frontend owns authored **source syntax and source-local name
//! resolution**: rule names, fragment names, the typed fragment/rule/dominance
//! namespaces, expression structure, dispositions, explicit dominance, source
//! spans, and source-to-semantic correspondence. Source-local resolution covers
//! namespaces and source references (duplicate rules/fragments, dominance
//! operands as scanner-rule references, equal spellings across namespaces).
//! It deliberately does **not** resolve *fragment references inside native
//! expressions*: `RegularExpression::Reference(name)` resolution against
//! definitions, unknown-definition and cycle diagnostics, and all
//! regular-language semantics are owned by `GlobalScannerPlan::build_default`
//! (the `crate::lexer::regular::RegularResolver`). `crate::syntax::lexer::parse()`
//! therefore does not reject an expression reference to a rule name; the
//! downstream semantic layer reports it as an unknown fragment, which is the
//! intended ownership split.
//!
//! The frontend likewise does **not** validate regex/scanner semantics: that is
//! the existing canonical responsibility of `GlobalScannerPlan::build_default`,
//! which rejects invalid, nullable, empty, look-around, non-UTF-8, or non-greedy
//! regexes, resolves and validates native named fragments, and detects
//! unresolved lexical competition. Do not duplicate that semantic validation
//! here merely to produce an earlier rejection — it would create a second regex
//! semantic owner.
//!
//! The semantic layers continue to own exact regular-language semantics,
//! fragment expansion, nullable/empty-language scanner progress rules, the raw
//! regex supported subset, HIR lowering, recognizer construction, maximal
//! munch, lexical competition, and explicit dominance semantics.
//!
//! # Declaration language
//!
//! ```text
//! # reusable named lexical fragment (never a scanner competitor)
//! fragment NAME = expression
//!
//! # emit parser terminal NAME (rule name sugar)
//! NAME = PATTERN
//! # emit parser terminal TERMINAL
//! NAME = PATTERN -> TERMINAL
//! # skip/trivia rule
//! NAME = PATTERN -> skip
//!
//! # literal shorthand: a declaration headed by a bare quoted literal elaborates
//! # to an ordinary rule whose name and default emitted terminal are the decoded
//! # literal spelling; an explicit arrow overrides the default
//! "local"
//! "("
//! "0x" -> HEXPREFIX
//! "ignored" -> skip
//!
//! # generic rule groups: a named collection of literal declarations. Members
//! # are written all on the header line or all in the TAB-indented block that
//! # follows it; each member elaborates to an ordinary rule
//! group Reserved "local" "return" "end"
//!
//! group Punctuation
//! 	"("
//! 	")"
//! 	"="
//! 	","
//!
//! # explicit non-transitive lexical dominance; operands name rules or groups,
//! # and a group operand expands to its members' individual directed edges
//! A > B
//! Reserved > NAME
//! ```
//!
//! The literal shorthand is elaboration, not another semantic authority: each
//! bare-literal declaration introduces a separate lexical rule whose default
//! emitted terminal is identified by its decoded literal spelling (no mandatory
//! uppercasing, case folding, normalization, or generated human-facing
//! identifier). It names a terminal identity, not a text predicate — a token
//! whose payload happens to read `local` is not the literal terminal `local`.
//! The shorthand does not silently attach to or alias a named rule: an
//! explicitly authored `LOCAL = "local" -> LOCAL` and a shorthand `"local"` are
//! distinct declarations with distinct emitted terminals, and two rules matching
//! the same literal language without dominance are an unresolved competition
//! the semantic layer reports rather than a source-layer guess.
//!
//! # Generic rule groups
//!
//! A `group NAME` declaration is a named collection of literal declarations
//! used to organize a related set of exact-literal rules and to address them
//! collectively in dominance. It is **not** a built-in category: there is no
//! `keyword`-style taxonomy, and a group introduces no semantic entity. Every
//! member is an ordinary lexical rule (the literal shorthand with an optional
//! explicit arrow) that occupies one slot in the rule namespace, keeps its own
//! rule identity and provenance, and is emitted as its decoded spelling unless
//! an explicit arrow says otherwise.
//!
//! Members are written either all on the group's header line or all in the
//! TAB-indented block that follows the header. Membership is relative: a
//! member line sits exactly one indentation level deeper than the group's own
//! declaration line (at top level, one structural TAB per member line), while
//! a content line at or above the header's depth belongs to the enclosing
//! declaration block — a group nested inside an indented description keeps its
//! members one level below its own indentation. Blank and comment lines inside
//! the block carry no member. Mixing the two forms is refused rather than
//! silently reinterpreted, a literal member line deeper than the member depth
//! is a typed layout error rather than a silently standalone declaration, and
//! a group must have at least one member.
//!
//! Group-level dominance `G > H` expands to the individual directed edges
//! members(G) × members(H): each pair is a direct dominance declaration, and
//! expansion never implies transitivity. An operand resolving to both a rule
//! and a group is ambiguous and refused at its authored occurrence. `G > G` is
//! refused as self-dominance, and a group paired with one of its own member
//! rules (for example `group G "x" "y"` with `G > y`) denotes a realizable
//! self-edge despite the differing spellings and is refused as an expansion
//! self-pair. Two groups can never share a member because every member
//! occupies one slot in the rule namespace.
//!
//! A lexer-source file is the declaration list directly; there is no enclosing
//! `lexer { ... }` wrapper. A logical newline normally separates complete
//! declarations. A semicolon is an explicit hard separator, allowing declarations
//! on the same line, and is also accepted after the final declaration. Horizontal
//! whitespace by itself never separates declarations. Declaration names, `=`,
//! dominance syntax, and the arrow's disposition remain together on their
//! respective lines; newline is not a generic token-by-token continuation
//! mechanism.
//!
//! `#` starts an ordinary line comment: trivia of the lexer-source
//! meta-language, consumed while reading the source and never emitted into the
//! returned [`LexicalSpec`] (it creates no [`crate::lexer::LexicalRule`], consumes
//! no rule identity, and is not target skip/dominance/provenance). A comment
//! runs to the end of the line (before any Unicode newline); a `#` inside a
//! quoted literal, raw regex, or character class remains literal content.
//!
//! # Namespaces
//!
//! Reusable fragments, scanner-visible rules, and generic rule groups are
//! distinct typed namespaces. A fragment is referenced by name from expressions
//! and is never a scanner competitor; a rule is a top-level scanner participant;
//! a group is a named collection of literal rules that addresses them
//! collectively in dominance. Because the namespaces are distinct, a fragment,
//! a rule, and a group may legitimately share a textual name without
//! conflation: an expression reference resolves only in the fragment namespace,
//! and a dominance operand resolves to a rule or a group — a name present in
//! both is ambiguous and refused at its authored occurrence rather than
//! resolved by namespace priority. Duplicates within one namespace are source
//! errors. Declaration order is never lexical priority; dominance is explicit,
//! directed, and non-transitive.
//!
//! # Consuming patterns
//!
//! `fragment` is ordinary identifier text. Only the complete top-level prefix
//! `fragment IDENT =` introduces a fragment; `fragment = ...` is an ordinary
//! rule declaration, `fragment > R` is a dominance declaration, and expression
//! references may be named `fragment`. `group` participates contextually the
//! same way: only `group IDENT` introduces a rule group, while `group = ...`
//! is an ordinary rule declaration named `group` and `group > R` a dominance
//! declaration. Other identifiers use the ASCII spelling
//! `[A-Za-z_][A-Za-z0-9_]*`. `skip` is contextual: outside an arrow disposition
//! it is an ordinary identifier; after `->` it denotes the skip disposition
//! rather than a terminal name.
//!
//! A rule's consuming pattern (`PATTERN` above) is one of:
//!
//! - a whole-rule raw regex literal (`/[A-Za-z_][A-Za-z0-9_]*/`), which lowers
//!   to [`crate::lexer::Pattern::Regex`] (the deliberately opaque
//!   interoperability/reference path);
//! - a native expression, which includes quoted literals, classes, references,
//!   sequence, alternation, postfix — including counted repetition — and grouping.
//!   Every native rule RHS is
//!   uniformly a source `SourceExpression`; semantic lowering decides whether
//!   a lone exact literal specializes to the dedicated
//!   [`crate::lexer::Pattern::Literal`] or stays [`crate::lexer::Pattern::Regular`].
//!   Grouping is precedence-only source structure the semantic layer does not
//!   observe, so whether the author wrote `"a"` or `("a")` cannot change the
//!   lowered specialization: both lower to `Pattern::Literal`.
//!
//! A raw regex literal is delimited by unescaped `/`; a slash that should be
//! part of the pattern is written `\/` and is retained verbatim in the regex
//! source (e.g. `/a\/b/` denotes the pattern `a\/b`, which matches the literal
//! text `a/b`). A raw regex is a whole-rule pattern only: it cannot be combined
//! with native expression atoms, and it never appears inside a `fragment`.
//!
//! Every native expression, and every `fragment`,
//! lowers structurally to the Pyglot-owned [`crate::lexer::regular::RegularExpression`]
//! model and are compiled directly to regex-syntax HIR without generating and
//! reparsing regex text. Rule identity (`NAME`), reusable fragment identity, and
//! emitted parser terminal identity may all differ (e.g. two rules `DEC` and
//! `HEX` both emitting `NUMBER`), and `skip` is an explicit disposition.
//!
//! # Native expression language
//!
//! The native expression language used by a rule RHS and by every `fragment` is:
//!
//! ```text
//! expression  := alternation
//! alternation := sequence ("|" sequence)*
//! sequence    := postfix+
//! postfix     := atom ("?" | "*" | "+" | count)?
//! count       := "{" DIGIT+ ("," DIGIT*)? "}"
//! atom        := quoted_literal | class | IDENT | "(" expression ")"
//! class       := "[" "^"? element* "]"
//! element     := scalar | scalar "-" scalar
//! scalar      := bare_char | quoted_scalar
//! ```
//!
//! - a quoted literal is one exact UTF-8 string;
//! - a class is a union of Unicode scalar values and inclusive ranges, e.g.
//!   `[0-9a-fA-F_]` and `[" " \t \r \n]`; a `^` immediately after the opening
//!   `[` complements the class over the full scalar space, e.g. `[^\n]` matches
//!   any scalar except line feed;
//! - `IDENT` is an exact, case-sensitive reference to a reusable `fragment` name
//!   (never a rule name and never an implicit scanner competitor);
//! - juxtaposition is sequence, `|` is alternation, and `?`/`*`/`+` are postfix
//!   (zero-or-one, zero-or-more, one-or-more);
//! - `{m}`, `{m,n}` and `{m,}` are counted repetition: at least `m` and at most `n`
//!   copies of the atom or group immediately before them, with an omitted upper bound
//!   (`{m,}`) left open. A count bounds exactly one primary, so `("ab"){2}` is `abab`
//!   and not `aabb`, and a numeric literal `[0-9]{1,3}` stops after its third digit
//!   rather than extending the token. The counts are retained as authored; a
//!   repetition is not rewritten into explicit copies. `X{0}` is the empty string —
//!   the zero-th power of any expression, including an empty one — so a rule whose
//!   whole pattern is `"a"{0}` is a zero-length rule and plan construction refuses it
//!   as nullable;
//! - parentheses group and affect precedence.
//!
//! Postfix binds tightest, then sequence, then alternation: `"a" | "b"*` is
//! `"a"` or (`"b"` repeated). At most one postfix operator applies per atom, so
//! `"a"*?`, `"a"*{2}` and `"a"{2}{3}` are all source-syntax
//! [`LexerSourceErrorKind::ChainedPostfix`] errors, matching the parser
//! grammar-source frontend.
//!
//! A count that is malformed as a count — a lower bound left out (`{,3}`), a
//! character where a bound belongs (`{2,x}`), a group cut off by end of input (`{2`),
//! or a bound too large for a count to hold — is
//! [`LexerSourceErrorKind::MalformedCount`]. Its span begins at the `{` and ends after
//! the offending character; when the lower bound is missing the span is the brace
//! alone, and when end of input leaves no character to point past, the span stops at
//! the source length, because a diagnostic slices the reported span out of the source.
//! A `{` with nothing count-shaped after it is
//! [`LexerSourceErrorKind::InvalidCharacter`] at the brace itself, because the
//! declaration language has no other use for a brace. Two refusals belong to the
//! semantic layer instead, which can name the owning rule: a reversed interval such as
//! `{5,2}` is a well-formed count denoting an empty set of lengths, and a bound too
//! large to build is refused by the backend automaton's size limit, surfacing as
//! [`crate::lexer::LexError::ResourceLimit`] before any expansion is attempted. A count
//! over an operand that can itself match the empty string is admissible —
//! `("a"?){2,} "b"` accepts `b`,
//! `ab` and `aab` — because a nullable operand only makes each copy able to contribute
//! nothing; it is the *rule* that plan construction refuses when it is nullable as a
//! whole, not the counted form.
//!
//! A class `[` `]` is a single atom and must not contain a raw logical newline.
//! Inside a class, whitespace separates elements and a bare `-` is always the
//! range operator, so a literal space or hyphen is written as a quoted scalar
//! (`" "`, `"-"`). That is a deliberate divergence from the regex convention, under
//! which whitespace inside a bracketed class is an ordinary member: whitespace is
//! layout everywhere else in this language, so making it content inside `[ ]` would
//! make the class the one construct whose accepted language changes when the text is
//! reflowed. The divergence has one cost a migrating author should meet here rather
//! than in a differential run. A positive class copied character for character from a
//! raw regex loses the space member, and that is usually loud — the class may hold
//! nothing but the separator and be refused as an empty language, a `*` whitespace rule
//! may then be zero-length and be refused, or a `+` rule leaves the space unlexable and
//! the scanner selects no token where the space is. A *negated* class is the quiet
//! case: dropping the space from the excluded list widens the language, so `[^ \r]`
//! accepts spaces that the same characters inside a raw regex would have refused.
//! `a_migrated_whitespace_class_fails_loudly_except_when_it_widens` pins both
//! directions. No diagnostic is offered for a bare space, and none could be: the bare
//! space is the separator in every class written in this style, so an accidental one is
//! indistinguishable from required layout, and a warning would fire on the documented
//! spelling of every class. A class member may also be a Unicode property set, written
//! `\p{Name}` or `\p{Name=Value}` (and its complement `\P{…}`), where the name is
//! a binary property (`XID_Start`), a general-category value (`L`, `Nd`, `Mn`,
//! `Zs`), a script value (`Greek`), or a `General_Category=` / `Script=` value
//! query; the set is the Unicode definition of that property over scalar values,
//! never a byte-class approximation. Properties are members of a union and are not
//! admitted inside a negated class.
//! Bare `\X` escapes are supported for the common cases `\t`
//! `\n` `\r` `\\` `\"` `\]` `\[` `\-` `\^`, so a whitespace class is
//! `[" " \t \r \n]` and a literal leading caret is `[\^]`. A quoted scalar in a
//! class must decode to exactly one Unicode scalar and admits the same escapes
//! as a quoted literal. A quoted element is opened and closed by `"` within one
//! line: an element left open is reported at its opening quote as
//! [`LexerSourceErrorKind::UnterminatedClassQuote`], with the class opening carried
//! alongside it, rather than at the line end the scan stopped on, and a bare logical
//! newline between elements is `NewlineInClass`. Reversed ranges are diagnosed by the semantic layer
//! (not here). An empty class `[]` lowers to the semantic empty language; it is
//! valid reusable structure, while a scanner rule that remains empty is rejected
//! by scanner-plan construction, which is what reports it rather than a rule that
//! silently matches nothing. A negated class `[^ ... ]` whose authored
//! ranges cover every scalar is likewise empty.
//!
//! A scalar can be named by value as well as written bare: `\xNN` is exactly two hex
//! digits and `\u{…}` one to six hex digits in braces, and each denotes one Unicode
//! scalar, never a byte. A class of such scalars matches UTF-8-encoded input like any
//! other member, so `[\x00-\x1F]` is the C0 scalar range and `"\u{1F600}"` is a single
//! four-byte scalar. `\v` and `\f` name U+000B and U+000C, the two whitespace scalars a
//! C `isspace` enumeration carries that `\t`/`\r`/`\n` do not cover. A value that is
//! not a Unicode scalar — a surrogate, which UTF-8 cannot encode, or anything above
//! `U+10FFFF` — is refused where it is written, so no expression can denote a scalar the
//! scanner cannot match; and a `\x` digit run shorter than two is refused there rather
//! than read as a shorter escape with an orphan digit behind it.
//!
//! # Newline continuation
//!
//! Within a rule RHS or a `fragment`, newlines continue the expression where its
//! structure earns it: after `=`, after `|`, inside `( )`, before a postfix
//! operator, and between sequence atoms when the next line does not begin a new
//! declaration (a `fragment` keyword, or an `IDENT` followed by `=` or `>`).
//! Declaration headers stay line-local; a sequence line that looks like a new
//! declaration header ends the current declaration.
//!
//! # Declared limits of the authored language
//!
//! Three capabilities the raw-regex habit expects are absent here on purpose. Each is a
//! limit of what this layer can promise, with the reason stated next to it, so an author
//! who needs one knows which layer has to change rather than assuming the syntax is
//! simply missing.
//!
//! - **Contextual admission stays caller-side.** A rule declares that it *participates* in
//!   contextual scanning and a caller declares that a context *admits* a token; no `.lex`
//!   declaration states when a rule set becomes active. Participation and admissibility are
//!   already the model's two separate notions, and the missing third is an answer to
//!   "which set is active now", which is parser state —
//!   [`crate::lexer::ContextualScannerPlan`] is caller-admitted by design. Authoring the rule
//!   *sets* fits this model and would remove the host-side plan construction; authoring the
//!   *selection* would attach an authored promise to a condition no layer in this crate can
//!   evaluate, which is a worse outcome than the gap.
//! - **No trailing or preceding context.** A rule wins on its own language and the static
//!   dominance relation, never on what surrounds the match, so adjacent spellings a language
//!   wants split or reassembled — `x > > 2` against `x >> 2` — are settled by which rules
//!   exist and by maximal munch, and no declaration can settle them per position.
//!   `adjacency_is_decided_by_the_rule_set_and_not_by_context` pins that the two spellings
//!   yield different token streams under one rule set. The cursor's
//!   [`crate::lexer::GlobalScanner::offset`] and lexeme accessors keep source adjacency
//!   recoverable, so that decision belongs to a consumer above the scanner; a lexical
//!   construct for it would be conditional trailing context, a new notion rather than a flag
//!   on an existing one.
//! - **A property cannot appear inside a negated class.** `[\P{L}]` states the complement of
//!   one property, but `[^ \p{L} 0-9]` — the complement of a union that contains a property —
//!   is inexpressible, because the model complements the authored range list and has neither
//!   intersection nor negation over a union. A property inside `[^ …]` is refused as
//!   [`LexerSourceErrorKind::PropertyInNegatedClass`] rather than silently reinterpreted, and
//!   `a_single_property_complement_is_expressible_and_a_union_complement_is_not` pins both
//!   sides of the boundary. No raw pattern in the family uses this shape today, so it limits
//!   future authored rules rather than blocking any migration; if a language does need it, the
//!   answer is intersection or complement-over-a-union in this model, not retention of the
//!   raw-pattern route, whose expression of the shape is unpinned by any witness.
//!
//! # Provenance and correspondence
//!
//! Semantic entities carry authored evidence across the lowering boundary: a
//! source rule's authored name is retained as [`crate::lexer::LexicalRule`]
//! provenance, and a source fragment's authored name becomes its semantic
//! [`crate::lexer::LexicalDefinition`] name. Native-expression diagnostics
//! therefore name the authored rule/fragment rather than only an opaque
//! snapshot-local id. An authored name is authored spelling evidence, distinct
//! from authored source span, from source-unit identity, and from the semantic
//! rule/fragment/terminal/backend identities; the source snapshot retains the
//! exact UTF-8 byte spans for source-local diagnostics.

mod ast;
// Lexical instantiation of the shared position-component stage. Staged before
// execution-side consumption: the component is constructed and verified against
// the production recognizer here, and linked into scanner execution later.
#[cfg_attr(not(test), allow(dead_code))]
mod component;
mod lowering;
mod parser;
// Tokenization of the authored lexer-source DSL: source text to source tokens with
// exact byte spans, the stage that feeds `parser`. Named for the stage, not for the
// domain, because this module *is* the lexical domain's own source frontend.
mod tokenizer;

use crate::lexer::{Disposition, LexicalSpec};

use ast::SourceLexerSpec;

/// Half-open UTF-8 byte range `[start, end)` into lexer-source text.
///
/// Domain-distinct from grammar-source `Span` and target-input `TargetSpan`.
/// `PartialOrd`/`Ord` give spans a total order for canonical machine ordering
/// (for example the shared component stage's transition order); ordering
/// carries no source-layout semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span {
	pub start: usize,
	pub end: usize,
}

impl crate::source_expr::ByteSpan for Span {
	fn span(start: usize, end: usize) -> Self { Self { start, end } }
	fn start(self) -> usize { self.start }
	fn end(self) -> usize { self.end }
}

/// Structured failure while parsing authored lexer source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexerSourceError {
	pub kind: LexerSourceErrorKind,
	pub span: Span,
}

/// Lexical, source-syntax, and source-resolution failure kinds for the
/// lexer-source frontend.
///
/// Scanner/regular-language semantic failures (invalid or nullable or empty
/// regexes, unknown or cyclic fragment references, reversed ranges, lexical
/// competition) are deliberately NOT produced here; they belong to
/// [`crate::lexer::GlobalScannerPlan::build_default`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LexerSourceErrorKind {
	/// A character that is not valid lexer-source syntax.
	InvalidCharacter(char),
	ExpectedRuleName,
	/// A `fragment` declaration was not followed by a fragment name.
	ExpectedFragmentName,
	/// A `group` declaration was not followed by a group name.
	ExpectedGroupName,
	/// A `group` declaration had no literal member: every member is a bare
	/// quoted-literal declaration (with an optional explicit disposition
	/// arrow), written on the group's header line or in the TAB-indented block
	/// that follows it.
	ExpectedGroupMember,
	ExpectedEquals,
	/// A native expression (or non-literal/regex pattern) was expected.
	ExpectedExpression,
	ExpectedRightParen,
	/// A `|` was followed by no alternative.
	EmptyAlternative,
	/// A second postfix operator applied to an already-postfixed atom (e.g.
	/// `"a"*?`), matching the parser grammar-source frontend.
	ChainedPostfix,
	ExpectedSkipOrTerminal,
	/// A completed declaration was not followed by a logical newline,
	/// semicolon, or end of file.
	ExpectedDeclarationSeparator,
	UnterminatedString,
	UnterminatedRegex,
	/// A `[` character class had no closing `]`.
	UnterminatedClass,
	/// A raw logical newline appeared inside a quoted literal.
	NewlineInString,
	/// A raw logical newline appeared between the elements of a `[ ... ]` character
	/// class, or as an escaped character inside one.
	///
	/// A class is one line: it cannot contain a logical newline. When the newline is
	/// inside a quoted element the frontend reports
	/// [`Self::UnterminatedClassQuote`] instead, because there the unclosed quote is
	/// what the author must fix.
	NewlineInClass,
	/// A quoted element of a `[ ... ]` character class was never closed, so it ran to
	/// the line end or to end of input.
	///
	/// A class element is separated from the next by whitespace, and a literal scalar
	/// is written either bare or as a quoted scalar; a literal double quote as a
	/// member is written `\"`, because a bare `"` opens a quoted element. The error
	/// span is the opening `"` that has no closing partner, and `class` is the `[`
	/// that opened the class, so a renderer can point at both the element and its
	/// class. The full element grammar is in this module's expression-language
	/// documentation.
	UnterminatedClassQuote {
		/// The `[` that opened the class containing the unclosed element.
		class: Span,
	},
	/// An escape sequence that is not in the supported set.
	UnsupportedEscape(char),
	/// A `\p{…}` / `\P{…}` class element was malformed: missing braces, an empty
	/// name, or a name/value character outside `A-Za-z0-9_-`.
	MalformedUnicodeProperty,
	/// A Unicode property appeared inside a negated class (`[^ ... \p{…} ... ]`).
	///
	/// The semantic model complements the *authored* range list of a negated class;
	/// a property set inside a complement would require resolution before
	/// complementation, which no authored consumer needs. Write the complement of an
	/// explicit range list, or complement the property with `\P{…}` inside a union.
	PropertyInNegatedClass,
	/// A rule with this name was declared more than once (rule namespace).
	DuplicateRule(String),
	/// A reusable fragment with this name was declared more than once
	/// (fragment namespace).
	DuplicateFragment(String),
	/// A generic rule group with this name was declared more than once
	/// (group namespace). Group names live in their own namespace: a group may
	/// share its name with a rule without conflation, but a dominance operand
	/// that resolves to both is refused as ambiguous.
	DuplicateGroup(String),
	/// A raw regex literal was combined with other pattern atoms or used where
	/// only a native expression is allowed.
	RawRegexInExpression,
	/// A bare scalar character that cannot be a character-class element.
	InvalidClass(char),
	/// A `\\u{…}` scalar escape was malformed: missing braces, no or non-hex digits,
	/// more than six digits, or a value outside the Unicode scalar space (including
	/// the surrogate interval, which UTF-8 cannot encode).
	InvalidScalarEscape,
	/// A `{m}` / `{m,n}` / `{m,}` counted repetition that begins like a count but is
	/// not a well-formed one: a lower bound left out (`{,3}`), a character where a bound
	/// belongs (`{2,x}`), a bound too large for the count type, or a closing brace that
	/// never arrives. An open upper bound is the separator with nothing after it and its
	/// own closing brace, so a brace missing at that position is the unterminated form
	/// rather than the open one. A brace with no count-shaped content at all is reported
	/// as
	/// `InvalidCharacter('{')` instead, because the file grammar has no other use for a
	/// brace. Bounds are not compared here: a reversed interval is a semantic error that
	/// the plan reports with the owning rule named, which the tokenizer cannot know.
	MalformedCount,
	/// A quoted scalar in a class did not decode to exactly one character.
	ClassScalarNotSingle,
	/// A dominance relation referenced a name that is neither a declared rule
	/// nor a declared group (at the exact authored occurrence of that name).
	UnknownRuleInDominance(String),
	/// A dominance operand name resolved to both a rule and a group. The two
	/// namespaces are distinct, so the declaration is ambiguous at its exact
	/// authored occurrence rather than resolved by namespace priority.
	AmbiguousDominanceOperand(String),
	/// A group mixed its two member forms: literal members on the group's
	/// header line and further TAB-indented literal lines after it. Members are
	/// either all on the header line or all in the indented block; the span is
	/// the first offending literal token.
	MixedGroupMemberForms,
	/// A group's literal member line was authored deeper than the single
	/// structural level a member may occupy. Membership is relative: member
	/// lines sit exactly one indentation level deeper than the group's own
	/// declaration line, and a literal line deeper than that cannot be a member
	/// — silently accepting it would reinterpret the line as a separate
	/// standalone declaration. Payload: the expected member depth and the found
	/// line's depth; the span is the offending literal token.
	UnexpectedGroupMemberDepth {
		expected: usize,
		found: usize,
	},
	/// A dominance relation declared an operand as dominating itself, by operand
	/// name identity: `A > A` names the same rule or group twice. This is the
	/// identical-spelling case, refused at the declaration's dominant operand.
	/// A self-edge that arises from expansion rather than identical spelling —
	/// a group operand paired with one of its own member rules — is refused
	/// separately as [`Self::DominanceExpansionSelfPair`].
	SelfDominance(String),
	/// A dominance relation's group operands expand to overlapping rule sets,
	/// so the declaration denotes a realizable self-edge (a rule dominating
	/// itself) even though the operand spellings differ — for example a group
	/// `Keywords` paired with one of its own members: `Keywords > else`. The
	/// expansion is refused at the declaration rather than lowered to a no-op
	/// self-edge. The payload names the actual overlapping rule and pins both
	/// operand occurrences; the error span is the whole dominance declaration.
	DominanceExpansionSelfPair {
		/// The rule name forming the self-edge (the expansion overlap).
		rule: String,
		/// Exact authored span of the dominant operand.
		dominant_span: Span,
		/// Exact authored span of the submissive operand.
		submissive_span: Span,
	},
}

/// Parses authored lexer-source text into the existing [`LexicalSpec`] semantic
/// model.
///
/// The returned [`LexicalSpec`] is semantically equivalent to what the
/// programmatic [`crate::lexer::LexicalSpecBuilder`] API would produce for the
/// same rules and fragments (same order, patterns/expressions, emit/skip
/// dispositions, and explicit dominance), and in addition retains each authored
/// rule name as `LexicalRule` provenance so scanner-generation diagnostics can
/// identify the authored rule. The result is then compiled and validated by
/// [`crate::lexer::GlobalScannerPlan::build_default`].
pub fn parse(source: &str) -> Result<LexicalSpec, LexerSourceError> {
	let tokens = tokenizer::lex(source)?;
	let snapshot: SourceLexerSpec = parser::Parser::new(&tokens).parse()?;
	Ok(lowering::lower(snapshot))
}

/// Source-level evidence that one authored lexical rule emits one terminal
/// identity, in the coordinates of the combined source the rule was declared
/// in.
///
/// This is the linkage input the grammar resolver needs: which parser-facing
/// terminal identities a linked lexical section actually produces, and which
/// authored declaration produced each. It carries no semantic authority of its
/// own — the emitted identity is exactly the `Disposition` the lowered
/// [`LexicalSpec`] rule carries, so linkage cannot disagree with the scanner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EmittedTerminalEvidence {
	/// The emitted terminal identity (decoded from the rule's disposition).
	pub terminal: String,
	/// The emitting rule's authored name, when the rule is named.
	pub rule_name: Option<String>,
	/// Span of the emitting rule's declaration in the combined source.
	pub rule_span: Span,
}

/// One parsed `lexer` section: the lowered specification plus the emission
/// evidence the combined environment needs for terminal linkage.
#[derive(Clone, Debug)]
pub(crate) struct LinkedLexicalOutput {
	/// The lowered lexical specification — semantically identical to what
	/// [`parse`] returns for an equivalent standalone lexer-source unit.
	pub spec: LexicalSpec,
	/// Emission evidence for every rule that emits a terminal, in authored
	/// order. Rules that skip (whitespace, comments) contribute no evidence.
	pub emissions: Vec<EmittedTerminalEvidence>,
}

/// Parses one `lexer` section slice of a combined source and produces the
/// lowered specification plus emission evidence, with every span reported in
/// the combined source's coordinates (`base` is the slice's offset there).
///
/// Semantics are exactly [`parse`]'s: the slice goes through the same lexer,
/// parser, and lowering, so a section and an equivalent standalone lexer-source
/// unit produce the same [`LexicalSpec`]. The combined environment is a
/// projection over these existing front ends, not a second semantic authority.
pub(crate) fn parse_section(
	source: &str,
	base: usize,
) -> Result<LinkedLexicalOutput, LexerSourceError> {
	let tokens = tokenizer::lex_section(source, base)?;
	let snapshot: SourceLexerSpec = parser::Parser::new(&tokens).parse()?;
	// Pairing contract: lowering maps each authored rule to exactly one
	// `LexicalRule` in authored order — fragments contribute definitions, not
	// rules, and group members are already ordinary rules in this sequence — so
	// the snapshot's rule slice and the lowered spec's rule slice align
	// index-for-index and emission evidence can be read from the lowered
	// dispositions while spans come from the snapshot.
	let authored_spans: Vec<Span> = snapshot.rules().map(|rule| rule.span).collect();
	let spec = lowering::lower(snapshot);
	debug_assert_eq!(
		authored_spans.len(),
		spec.rules().len(),
		"lowering preserves authored rule order one-to-one"
	);
	let mut emissions = Vec::new();
	for (span, rule) in authored_spans.into_iter().zip(spec.rules()) {
		if let Disposition::Emit(terminal) = &rule.disposition {
			emissions.push(EmittedTerminalEvidence {
				terminal: terminal.name().to_string(),
				rule_name: rule.provenance.clone(),
				rule_span: span,
			});
		}
	}
	Ok(LinkedLexicalOutput { spec, emissions })
}

#[cfg(test)]
pub(crate) fn expression_signature_for_test(
	source: &str,
) -> Vec<(usize, usize, usize, String, String)> {
	parser::expression_signature_for_test(source)
}

#[cfg(test)]
mod authored_syntax {
	//! End-to-end tests for what the authored class syntax can *name*: numeric scalar
	//! escapes and Unicode property sets, from description text through lowering to
	//! the compiled scanner. These exercise the real consumer route — `parse` then
	//! `GlobalScannerPlan::build_default` — because both capabilities are only
	//! meaningful in the compiled specification: `\xNN` because a language specifies
	//! control scalars by enumeration, and `\p{…}` because a language specifies a set
	//! by Unicode property.

	use super::*;
	use crate::lexer::{GlobalScanner, GlobalScannerPlan, LexError};
	use crate::pilot::types::TokenSource;

	fn plan(text: &str) -> GlobalScannerPlan {
		let spec = parse(text).unwrap_or_else(|error| panic!("authored text must parse: {error:?}"));
		GlobalScannerPlan::build_default(&spec)
			.unwrap_or_else(|error| panic!("authored text must compile: {error:?}"))
	}

	/// Selected terminal plus exact lexeme per token, so a scalar mis-decoded by one
	/// unit of length shows up as a different lexeme rather than silently.
	fn tokens(text: &str, source: &str) -> Vec<(crate::pilot::token::TerminalSymbol, String)> {
		let plan = plan(text);
		let mut scanner = GlobalScanner::new(source, &plan);
		let mut observed = Vec::new();
		while let Some(terminal) = scanner.peek() {
			observed.push((terminal, scanner.current_lexeme().unwrap_or_default().to_string()));
			scanner.bump();
		}
		observed
	}

	#[test]
	fn hex_escape_names_a_unicode_scalar_range_in_a_class() {
		// `[\\x00-\\x1F]` is the C0 *scalar* range, matched as UTF-8-encoded scalars
		// like any other class member: it is not a byte class, so the extent ends on a
		// scalar boundary and a multi-byte scalar is never split.
		let authored = "CTRL = [\\x00-\\x1F] -> CTRL\nWORD = [a-z]+ -> WORD\n";
		assert_eq!(
			tokens(authored, "\u{1}abc\u{1f}"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("CTRL"), "\u{1}".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("WORD"), "abc".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("CTRL"), "\u{1f}".to_string()),
			]
		);
		// DEL is one past the authored upper bound.
		let compiled = plan(authored);
		let scanner = GlobalScanner::new("\u{7f}", &compiled);
		assert_eq!(scanner.peek(), None, "U+007F lies outside the authored range");
	}

	#[test]
	fn named_control_scalars_are_distinct_scalars_in_a_class() {
		// `\\v` is U+000B and `\\f` is U+000C — the two scalars the C `isspace` family
		// includes and that a whitespace enumeration in a language description must be
		// able to name. Each token is one scalar, so the two spellings cannot collapse
		// onto each other or onto `\\n`.
		let authored = "TRIV = [\\v\\f] -> TRIV\nWORD = [a-z]+ -> WORD\n";
		assert_eq!(
			tokens(authored, "a\u{b}\u{c}b"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("WORD"), "a".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("TRIV"), "\u{b}".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("TRIV"), "\u{c}".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("WORD"), "b".to_string()),
			]
		);
	}

	#[test]
	fn numeric_escapes_name_scalars_in_string_atoms_too() {
		// One spelling per scalar across both atom kinds: `"\\x41b"` is `Ab`, and the
		// braced form reaches beyond the Basic Multilingual Plane.
		assert_eq!(
			tokens("ESC = \"\\x41b\" -> ESC\n", "Ab"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("ESC"), "Ab".to_string())]
		);
		let astral = "MAX = \"\\u{10FFFF}\" -> MAX\n";
		let compiled = plan(astral);
		let mut scanner = GlobalScanner::new("\u{10FFFF}", &compiled);
		assert_eq!(scanner.peek(), Some(crate::pilot::token::TerminalSymbol::terminal("MAX")));
		scanner.bump();
		assert_eq!(scanner.offset(), 4, "the authored escape denotes one 4-byte scalar");
	}

	#[test]
	fn scalar_escapes_outside_the_scalar_space_are_refused_with_their_span() {
		// UTF-8 cannot encode a surrogate, and no valid text contains a scalar above
		// U+10FFFF, so these are refused where they are written rather than lowered
		// into an expression that can never match input.
		let authored = "BAD = \"\\u{d800}\" -> BAD\n";
		let error = parse(authored).expect_err("a surrogate is not a scalar");
		assert!(matches!(error.kind, LexerSourceErrorKind::InvalidScalarEscape), "{error:?}");
		assert_eq!(&authored[error.span.start..error.span.end], "\\u{d800}");

		let above = "BAD = \"\\u{110000}\" -> BAD\n";
		let error = parse(above).expect_err("past the last scalar");
		assert!(matches!(error.kind, LexerSourceErrorKind::InvalidScalarEscape), "{error:?}");

		// `\\xNN` is fixed-width: a one-digit run is an error instead of a silently
		// shorter escape with an orphan digit behind it.
		let short = "BAD = \"\\x1\" -> BAD\n";
		let error = parse(short).expect_err("one hex digit is not an escape");
		assert!(matches!(error.kind, LexerSourceErrorKind::InvalidScalarEscape), "{error:?}");
		let non_hex = "BAD = [\\xZZ] -> BAD\n";
		let error = parse(non_hex).expect_err("not hex digits");
		assert!(matches!(error.kind, LexerSourceErrorKind::InvalidScalarEscape), "{error:?}");
	}

	#[test]
	fn unicode_property_members_are_a_set_of_scalars_beside_authored_ranges() {
		// A property member and an authored range in one class are unioned as scalar
		// sets, and the property is *named* in the authored rule rather than expanded
		// into a range list the author could not have written.
		let authored = "WORD = [\\p{L}_]+ -> WORD\nDIGIT = [0-9]+ -> DIGIT\nSP = [\\x20]+ -> skip\n";
		assert_eq!(
			tokens(authored, "abc αβ_1 42"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("WORD"), "abc".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("WORD"), "\u{3b1}\u{3b2}_".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("DIGIT"), "1".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("DIGIT"), "42".to_string()),
			],
			"a letter class must accept non-Latin letters and reject digits"
		);
	}

	#[test]
	fn property_value_queries_and_the_start_continue_pair_are_resolvable() {
		// The identifier-shape pair a real language description needs, plus the
		// `name=value` spelling and its negation.
		let authored = "ID = [\\p{XID_Start} \\p{XID_Continue}]+ -> ID\n";
		let compiled = plan(authored);
		let mut scanner = GlobalScanner::new("\u{3c0}_1 x", &compiled);
		assert_eq!(scanner.peek(), Some(crate::pilot::token::TerminalSymbol::terminal("ID")));
		scanner.bump();
		assert_eq!(
			(scanner.offset(), scanner.peek()),
			(4, None),
			"one start scalar plus two continue scalars is one identifier, and the space that follows is no rule"
		);
		let value = "ID = [\\p{General_Category=Lowercase_Letter}]+ -> ID\nOP = [+]+ -> OP\n";
		assert_eq!(
			tokens(value, "abc+ABC"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("ID"), "abc".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("OP"), "+".to_string()),
			],
			"`\\p{{General_Category=Lowercase_Letter}}` must accept lowercase only, and the capitals that follow are no rule at all"
		);
		// The outer-negated member complements over the whole scalar space, so it
		// accepts the space between the two runs and is not merely "everything the
		// letter class matched minus letters".
		let negated_member = "SYM = [\\P{L}]+ -> SYM\n";
		assert_eq!(
			tokens(negated_member, "1+2 ab"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("SYM"), "1+2 ".to_string())]
		);
		let letter_plan = plan(negated_member);
		let letters = GlobalScanner::new("ab", &letter_plan);
		assert_eq!(letters.peek(), None, "letters are exactly the complement of this rule");
	}

	#[test]
	fn an_unknown_property_is_refused_when_the_plan_is_built() {
		// Which names the Unicode tables know is not knowable while parsing, so the
		// refusal happens at plan build with the property named, and it happens for a
		// definition no rule references as well: a silently unusable fragment must not
		// survive to a later, more confusing failure.
		let unknown = "WORD = [\\p{NotAProperty}]+ -> WORD\n";
		let spec = parse(unknown).expect("syntax is well formed");
		let error = GlobalScannerPlan::build_default(&spec).expect_err("unknown property");
		assert!(matches!(error, LexError::UnknownUnicodeProperty { .. }), "{error:?}");
		assert!(format!("{error}").contains("NotAProperty"), "the name must appear: {error}");

		let unreferenced = "fragment Unused = [\\p{AlsoNotAProperty}]\nWORD = [\\p{L}]+ -> WORD\n";
		let spec = parse(unreferenced).expect("syntax is well formed");
		let error = GlobalScannerPlan::build_default(&spec).expect_err("checked anyway");
		assert!(matches!(error, LexError::UnknownUnicodeProperty { .. }), "{error:?}");
	}

	#[test]
	fn authored_counts_bound_escapes_and_digit_runs() {
		// The counting a real language description states: a `\u` escape carries
		// exactly four hex digits, an `\x` escape exactly two, and a numeric literal
		// at most three digits. Without counting, the nearest native spelling would be
		// `[0-9A-Fa-f]*`, which accepts `\u0` and `\xAG`-shaped input as readily as the
		// well-formed forms.
		let authored = r#"HEX = "\\u"[0-9A-Fa-f]{4} -> HEX; HEXESC = "\\x"[0-9A-Fa-f]{2} -> HEXESC; NUM = [0-9]{1,3} -> NUM"#;
		assert_eq!(
			tokens(authored, "\\u0041"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("HEX"), "\\u0041".to_string())],
			"exactly four hex digits follow the escape introducer"
		);
		assert_eq!(
			tokens(authored, "\\x41"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("HEXESC"), "\\x41".to_string())]
		);
		assert_eq!(
			tokens(authored, "1234"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("NUM"), "123".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("NUM"), "4".to_string()),
			],
			"a count ends the token it bounds, so an over-long run splits rather than extending the token"
		);
		let compiled = plan(authored);
		for rejected in ["\\u00G1", "\\u004", "\\xAG", "\\x1"] {
			let scanner = GlobalScanner::new(rejected, &compiled);
			assert_eq!(scanner.peek(), None, "{rejected} is below the authored count or off the set");
		}
	}

	#[test]
	fn an_authored_open_count_is_unbounded_and_still_has_a_minimum() {
		let authored = "NUM = [0-9]{2,} -> NUM\n";
		assert_eq!(
			tokens(authored, "12345"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("NUM"), "12345".to_string())],
			"an open upper bound does not cap the token"
		);
		let compiled = plan(authored);
		let scanner = GlobalScanner::new("1", &compiled);
		assert_eq!(scanner.peek(), None, "one digit is below the authored minimum of two");
	}

	#[test]
	fn an_authored_count_bounds_one_primary_not_a_sequence() {
		// `("a" "b"){2}` is `abab`: the count applies to the group, so the sequence is
		// repeated as a unit and `aabb` is not in the language.
		let authored = "AB = (\"a\" \"b\"){2} -> AB\n";
		assert_eq!(
			tokens(authored, "abab"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("AB"), "abab".to_string())]
		);
		let compiled = plan(authored);
		for rejected in ["aabb", "ab", "aba"] {
			let scanner = GlobalScanner::new(rejected, &compiled);
			assert_eq!(scanner.peek(), None, "{rejected} is not two copies of the sequence");
		}
	}

	#[test]
	fn an_authored_zero_count_is_a_zero_length_rule() {
		// `X{0}` is the empty string — the zero-th power exists even when `X` is
		// non-empty and even when it is empty — so the rule is nullable and plan
		// construction refuses it as a zero-length rule rather than treating `{0}` as
		// "matches nothing".
		let spec = parse("A = \"a\"{0} -> A\n").expect("syntax is well formed");
		let error = GlobalScannerPlan::build_default(&spec).expect_err("nullable rule");
		assert!(matches!(error, LexError::Unsupported(_)), "{error:?}");
		assert!(format!("{error}").contains("nullable"), "the refusal must name nullability: {error}");
		// A zero count contributes nothing where it is not the whole pattern: `"a"{0}
		// "b"` is `"b"`, so the count is the empty string rather than the absent set.
		let authored = "OPT = \"a\"{0} \"b\" -> OPT\n";
		assert_eq!(
			tokens(authored, "b"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("OPT"), "b".to_string())]
		);
	}

	#[test]
	fn a_count_over_a_nullable_operand_is_admissible_structure() {
		// A counted repetition whose operand can match the empty string is accepted, not
		// refused:
		// `("a"?){2}` denotes `"" | "a" | "aa"`, so a copy may contribute nothing, and no
		// count turns a regular operand into an irregular one. What plan construction
		// refuses is a rule that is nullable *as a whole*, so the same counted form is
		// usable beside a required literal and is a zero-length rule on its own.
		let authored = "R = (\"a\"?){2,} \"b\" -> R\n";
		assert_eq!(
			tokens(authored, "b"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("R"), "b".to_string())],
			"each counted copy may take the operand's empty alternative"
		);
		assert_eq!(
			tokens(authored, "aab"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("R"), "aab".to_string())],
			"maximal munch still takes the longest match over the nullable copies"
		);
		// A closed upper bound is a bound, not a minimum: `{2}` over this operand is
		// `b | ab | aab`, so three scalars before the `b` leave no prefix that is a token
		// at all. Reading `{2}` as `{2,}` would instead accept `aaab` here.
		let bounded = "R = (\"a\"?){2} \"b\" -> R\n";
		assert_eq!(
			tokens(bounded, "ab"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("R"), "ab".to_string())],
			"two copies of the operand, one of them taking the empty alternative, satisfy the count"
		);
		assert_eq!(
			tokens(bounded, "aaab"),
			Vec::new(),
			"three scalars before the `b` exceed the closed count, so no prefix of the input is in the language"
		);
		let bounded = plan(bounded);
		let scanner = GlobalScanner::new("a", &bounded);
		assert_eq!(
			scanner.peek(),
			None,
			"one scalar is neither two copies plus `b` nor their empty contribution"
		);
		let whole = parse("R = (\"a\"?){2,} -> R\n").expect("well-formed syntax");
		let error =
			GlobalScannerPlan::build_default(&whole).expect_err("the rule is nullable as a whole");
		assert!(
			matches!(error, LexError::Unsupported(_)),
			"refusal is the zero-length rule, not the count: {error:?}"
		);
		assert!(format!("{error}").contains("nullable"), "the refusal names nullability: {error}");
	}

	#[test]
	fn a_bare_space_in_a_class_is_a_separator_not_a_member() {
		// A raw regex has no element grammar, so a raw whitespace class such as
		// `[ \t\r\n\f\v]` takes ASCII space as one of its members. A native class
		// separates its elements with whitespace instead, so the identical spelling loses
		// the space without any diagnostic at the class: `[a ]+` stops at a space rather
		// than consuming it, and `[ ]+` denotes no string at all, which plan construction
		// refuses as an empty language. This is the one place where the raw-to-native
		// rewrite can change a language silently, so a rule that must consume U+0020 names
		// it `" "` or takes it from `\p{Zs}`, whose members include the ASCII space.
		let named = plan("X = [\" \"]+ -> X\n");
		let scanner = GlobalScanner::new("  ", &named);
		assert!(scanner.peek().is_some(), "a quoted space is a class member");
		let shrunk = plan("X = [a ]+ -> X\n");
		let scanner = GlobalScanner::new("a a", &shrunk);
		assert!(scanner.peek().is_some(), "the class still matches its members");
		let lexeme = scanner.current_lexeme().unwrap_or_default().to_string();
		assert_eq!(lexeme, "a", "the class stops at the space it does not contain");
		let empty = parse("X = [ ]+ -> X\n").expect("well-formed syntax");
		let error = GlobalScannerPlan::build_default(&empty).expect_err("the class holds no member");
		assert!(
			matches!(error, LexError::EmptyLanguage(_)),
			"the bare space is a separator: {error:?}"
		);
	}

	#[test]
	fn a_single_property_complement_is_expressible_and_a_union_complement_is_not() {
		// The boundary of the negated-class rule, stated as a capability rather than a
		// refusal: one property can be complemented because the complement is taken over the
		// authored range list, so the property is the whole list; a union containing a
		// property has no complement to take, and saying so is more useful than approximating
		// it, which would silently widen or narrow the language.
		let text = "T = [\\P{White_Space}]+ -> T\n";
		assert_eq!(
			tokens(text, "ab cd"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("T"), "ab".to_string())],
			"the token stops at the space, which is the one scalar the complemented property excludes"
		);
		let error =
			parse("T = [^ \\p{L} 0-9]+ -> T\n").expect_err("a union complement is inexpressible");
		assert!(matches!(error.kind, LexerSourceErrorKind::PropertyInNegatedClass), "{error:?}");
	}

	#[test]
	fn adjacency_is_decided_by_the_rule_set_and_not_by_context() {
		// The two spellings differ in the source by one space and in the token stream by one
		// rule: with both `>` and `>>` declared, maximal munch selects the longer rule where
		// the scalars are adjacent and the shorter where they are not. Nothing consulted a
		// position, a context, or a neighbouring token, which is why splitting or reassembling
		// them per position is above this layer rather than inside it.
		let text = "GT = \">\" -> GT\nSHR = \">>\" -> SHR\nWORD = [a-z]+ -> WORD\nNUM = [0-9]+ -> NUM\nSP = [\" \"]+ -> skip\n";
		let terminal = |name: &str| crate::pilot::token::TerminalSymbol::terminal(name);
		assert_eq!(
			tokens(text, "x >> 2"),
			vec![
				(terminal("WORD"), "x".to_string()),
				(terminal("SHR"), ">>".to_string()),
				(terminal("NUM"), "2".to_string()),
			]
		);
		assert_eq!(
			tokens(text, "x > > 2"),
			vec![
				(terminal("WORD"), "x".to_string()),
				(terminal("GT"), ">".to_string()),
				(terminal("GT"), ">".to_string()),
				(terminal("NUM"), "2".to_string()),
			]
		);
	}

	#[test]
	fn a_migrated_whitespace_class_fails_loudly_except_when_it_widens() {
		// The one case where a bare space changes a language silently is bounded, and the
		// bound is worth pinning because it decides how much protection this class needs.
		// The regex habit is `[ \t\r\n]+` as a whitespace rule; read natively the space is
		// a separator, and that does *not* pass quietly: the class can no longer match the
		// space, so a whole-rule-empty class like `[ ]` is refused as an empty language, a
		// `*` rule that then matches nothing but the empty string is refused as a
		// zero-length rule, and a `+` rule leaves a space in the input unlexable, which the
		// scanner reports as a failure at the space. What none of those layers can see is a
		// negated class, where dropping the space from the excluded list *widens* the
		// language: the complement of the remaining members contains the space, so a line
		// comment written `[^ \r]` swallows spaces that the same characters in a raw regex
		// would have stopped at. Both directions are pinned here rather than argued.
		let empty = parse("X = [ ]+ -> X\n").expect("well-formed syntax");
		assert!(
			matches!(GlobalScannerPlan::build_default(&empty), Err(LexError::EmptyLanguage(_))),
			"a class whose only member is a separator denotes no string"
		);
		let zero_length = "WS = [ \\t \\r \\n]* -> skip\nWORD = [a-z]+ -> WORD\n";
		let spec = parse(zero_length).expect("well-formed syntax");
		assert!(
			matches!(GlobalScannerPlan::build_default(&spec), Err(LexError::Unsupported(_))),
			"a whitespace rule that lost its space is refused as zero-length, not shipped"
		);
		let unlexable = "WS = [ \\t \\r \\n]+ -> skip\nWORD = [a-z]+ -> WORD\n";
		let compiled = plan(unlexable);
		let scanner = GlobalScanner::new(" x", &compiled);
		assert!(scanner.peek().is_none(), "the space the class lost is not lexable here");
		let widened = plan("LC = \"//\"[^ \\r]+ -> LC\n");
		let scanner = GlobalScanner::new("//a b", &widened);
		assert_eq!(
			scanner.current_lexeme(),
			Some("//a b"),
			"a space excluded by a raw negated class is a member of the native one"
		);
	}

	#[test]
	fn the_spellings_the_raw_regex_consumers_ask_for_are_native() {
		// Every example grammar that still authors a rule through the raw-regex path
		// carries a comment naming the native capability it believed it lacked: a scalar
		// escape to name NEL or the supplementary planes in a class, a general-category
		// property class, and `{n,m}` bounded repetition. All three have landed, so each
		// case below pins one of the shapes those comments ask for, which is the
		// executable acceptance test for retiring the raw path: it says the consumer
		// rules have native spellings, without editing the example repository. A scalar
		// escape works as a negated-class member and as both endpoints of a range; a
		// form feed, a vertical tab, a property abbreviation and a scalar escape share
		// one class, and `\p{Zs}` supplies the ASCII space among its members; a count
		// bounds a string atom and an open upper bound is accepted;
		// and `"\\" "u" [0-9A-Fa-f]{4}` matches four hex digits of a *scanned* `\uXXXX`
		// escape without being confused with the authored `\u{…}` escape.
		type Case = (&'static str, Option<&'static str>);
		type Fixture = (&'static str, &'static [Case]);
		let fixtures: &[Fixture] = &[
			(
				r#"LC = "//" [^ \r \n \u{85} \u{2028} \u{2029}]* -> LC"#,
				&[("//a", Some("//a")), ("//a\u{2028}b", Some("//a")), ("//a\u{85}c", Some("//a"))],
			),
			(
				"WS = [ \\t \\r \\n \\f \\v \\u{85} \\u{2028} \\u{2029} \\p{Zs}]+ -> skip\nWORD = [a-z]+ -> WORD\n",
				&[("\u{a0}\u{2028}\u{b}\u{c}ab", Some("ab")), (" \t ab", Some("ab")), ("\u{1f600}", None)],
			),
			(
				r#"RAW = "$"* "\""{3,} -> RAW"#,
				&[("\"\"\"", Some("\"\"\"")), ("$\"\"\"", Some("$\"\"\"")), ("\"\"", None)],
			),
			(
				r#"CH = "\u{27}" ([^\u{27} \\ \r \n \u{10000}-\u{10FFFF}]) "\u{27}" -> CH"#,
				&[
					("\u{27}a\u{27}", Some("\u{27}a\u{27}")),
					("\u{27}\u{ffff}\u{27}", Some("\u{27}\u{ffff}\u{27}")),
					("\u{27}\u{10000}\u{27}", None),
				],
			),
			(
				r#"ID = "@"? [_ \p{L} \p{Nl}] [_ \p{L} \p{Nl} \p{Mn} \p{Mc} \p{Nd} \p{Pc} \p{Cf}]* -> ID"#,
				&[
					("ab", Some("ab")),
					("@ident", Some("@ident")),
					("a\u{200d}b", Some("a\u{200d}b")),
					("1ab", None),
				],
			),
			(
				r#"ES = "\\" "u" [0-9A-Fa-f]{4} -> ES"#,
				&[("\\u00FF", Some("\\u00FF")), ("\\uFFFF0000", Some("\\uFFFF")), ("\\u00F", None)],
			),
			(
				"fragment ESC = \"\\\\\" ( [abfnrtv\\\"'\\\\] | [0-9]{1,3} | \"x\"[0-9A-Fa-f]{2} | \"u\" \"{\" [0-9A-Fa-f]+ \"}\" | \"z\"[\" \" \\t \\r \\n \\v \\f]* | \"\\r\"? \"\\n\" | \"\\r\" )\nSTR = ( \"\\\"\" ([^\\\" \\\\ \\r \\n] | ESC)* \"\\\"\" | \"'\" ([^' \\\\ \\r \\n] | ESC)* \"'\" ) -> STR\n",
				&[
					("\"abc\"", Some("\"abc\"")),
					("\"\\x41\"", Some("\"\\x41\"")),
					("\"\\u{1F600}\"", Some("\"\\u{1F600}\"")),
					("\"\\z   \"", Some("\"\\z   \"")),
					("'a\\n'", Some("'a\\n'")),
					("\"\\x4\"", None),
					("\"abc", None),
				],
			),
		];
		for &(authored, cases) in fixtures {
			let compiled = plan(authored);
			for &(source, expected) in cases {
				let scanner = GlobalScanner::new(source, &compiled);
				let observed = if scanner.peek().is_some() {
					Some(scanner.current_lexeme().unwrap_or_default().to_string())
				} else {
					None
				};
				assert_eq!(observed.as_deref(), expected, "{authored} on {source:?}");
			}
		}
	}

	#[test]
	fn a_count_bounds_a_fragment_reference_as_many_copies_of_its_expansion() {
		// The count applies to the reference, and each occurrence instantiates the
		// fragment independently, so a counted reference behaves like the counted
		// expansion of the same text rather than sharing one compiled copy.
		let authored = "fragment F = \"ab\"\nR = F{2} -> R\n";
		assert_eq!(
			tokens(authored, "abab"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("R"), "abab".to_string())]
		);
		let compiled = plan(authored);
		let scanner = GlobalScanner::new("ab", &compiled);
		assert_eq!(scanner.peek(), None, "one copy is below the authored minimum of two");
	}

	#[test]
	fn malformed_and_reversed_authored_counts_are_refused_where_written() {
		// A `{` with nothing count-shaped inside it stays the invalid character it is,
		// so a wrapper block is diagnosed at the brace rather than described as a broken
		// count.
		let stray =
			parse("lexer {\nA = \"a\" -> A\n}".to_string().leak()).expect_err("no wrapper block syntax");
		assert_eq!(stray.kind, LexerSourceErrorKind::InvalidCharacter('{'));
		for text in [
			"A = \"a\"{,3} -> A\n",
			"A = \"a\"{2, -> A\n",
			"A = \"a\"{2 -> A\n",
			"A = \"a\"{4294967296} -> A\n",
		] {
			let error = parse(text).expect_err("malformed count");
			assert_eq!(error.kind, LexerSourceErrorKind::MalformedCount, "{text}: {error:?}");
		}
		// A reversed interval is a well-formed count denoting an empty interval, refused
		// by the plan, which can name the owning rule.
		let spec = parse("A = \"a\"{5,2} -> A\n").expect("syntax is well formed");
		let error = GlobalScannerPlan::build_default(&spec).expect_err("reversed interval");
		assert!(matches!(error, LexError::InvalidRepetitionBounds { .. }), "{error:?}");
		let started = std::time::Instant::now();
		let spec = parse("A = \"a\"{1,400000000} -> A\n").expect("a large count is well-formed syntax");
		let error = GlobalScannerPlan::build_default(&spec)
			.expect_err("the backend automaton's size limit refuses it");
		assert!(
			matches!(error, LexError::ResourceLimit { .. }),
			"the automaton size limit refuses the count, got {error:?}"
		);
		assert!(
			started.elapsed().as_secs() < 5,
			"refusal must not require attempting the expansion: {:?}",
			started.elapsed()
		);
	}

	#[test]
	fn an_authored_count_is_not_chainable_with_other_repetition() {
		for text in [
			"A = \"a\"*{2} -> A\n",
			"A = \"a\"{2}* -> A\n",
			"A = \"a\"{2}{3} -> A\n",
			"A = \"a\"{2}? -> A\n",
		] {
			let error = parse(text).expect_err("repetition is not chainable");
			assert_eq!(error.kind, LexerSourceErrorKind::ChainedPostfix, "{text}: {error:?}");
		}
	}

	#[test]
	fn a_trailing_count_does_not_swallow_the_following_rule() {
		// A count ends at its closing brace, so the declaration that follows is still a
		// declaration: the count cannot consume the newline or the next rule's header.
		let spec = parse("A = \"a\"{2} -> A\nB = \"b\"{2} -> B\n").expect("two declarations");
		assert_eq!(spec.rules().len(), 2);
		assert_eq!(
			tokens("A = \"a\"{2} -> A\nB = \"b\"{2} -> B\n", "aabb"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("A"), "aa".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("B"), "bb".to_string()),
			]
		);
	}

	#[test]
	fn malformed_property_syntax_and_negated_class_use_are_refused_as_authored() {
		for (text, expected) in [
			("A = [\\p{}] -> A\n", LexerSourceErrorKind::MalformedUnicodeProperty),
			("A = [\\p{L] -> A\n", LexerSourceErrorKind::MalformedUnicodeProperty),
			("A = [\\p{L L}] -> A\n", LexerSourceErrorKind::MalformedUnicodeProperty),
			("A = [^a \\p{L}] -> A\n", LexerSourceErrorKind::PropertyInNegatedClass),
		] {
			let error = parse(text).expect_err("must be refused");
			assert!(
				std::mem::discriminant(&error.kind) == std::mem::discriminant(&expected),
				"{text}: {error:?}"
			);
		}
	}

	#[test]
	fn literal_shorthand_elaborates_to_a_rule_emitting_its_decoded_spelling() {
		// The shorthand's default emitted terminal is the decoded literal spelling
		// itself: no uppercasing, no case folding, no generated identifier. The
		// token stream carries the terminal identity `end`, not a payload
		// predicate over some other terminal's text. Explicit dominance resolves
		// the keyword/identifier competition the way a real description would.
		let authored = "\"end\"\nKEY = [a-z]+ -> KEY\nend > KEY\nWS = [\\x20]+ -> skip\n";
		assert_eq!(
			tokens(authored, "end key"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("end"), "end".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("KEY"), "key".to_string()),
			]
		);
		// Punctuation shorthand works for spellings that are not identifiers at
		// all; the terminal identity is the decoded punctuation.
		assert_eq!(
			tokens("\"(\"; \")\"; \",\"; \";\"\nWS = [\\x20]+ -> skip\n", "( ) , ;"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("("), "(".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal(")"), ")".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal(","), ",".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal(";"), ";".to_string()),
			]
		);
		// Escapes decode before the terminal identity is formed: `"\t"` is one
		// tab scalar, and the emitted terminal spelling is that decoded scalar.
		assert_eq!(
			tokens("\"\\t\"\n", "\t"),
			vec![(crate::pilot::token::TerminalSymbol::terminal("\t"), "\t".to_string())]
		);
	}

	#[test]
	fn literal_shorthand_and_explicit_forms_elaborate_equivalently() {
		// Acceptance evidence: the concise form and the explicit same-name form
		// elaborate to equivalent rule identities, dispositions and provenance.
		// `local = "local"` (implicit same-name emission) and the shorthand
		// `"local"` must produce the same observable scanner behaviour.
		let concise = parse("\"local\"\nWS = [ \\t]+ -> skip\n").expect("concise parses");
		let explicit = parse("local = \"local\"\nWS = [ \\t]+ -> skip\n").expect("explicit parses");
		assert_eq!(concise.rules().len(), explicit.rules().len());
		for (c, e) in concise.rules().iter().zip(explicit.rules().iter()) {
			assert_eq!(c.provenance.as_deref(), e.provenance.as_deref());
			assert_eq!(c.disposition, e.disposition);
			assert_eq!(c.pattern.to_pattern_string(), e.pattern.to_pattern_string());
		}
		assert_eq!(tokens("\"local\"\n", "local"), tokens("local = \"local\"\n", "local"));
		// An explicit arrow on the shorthand overrides the default emission,
		// exactly as the explicit named form's arrow does. The two rules match
		// disjoint languages here, so no competition arises.
		assert_eq!(
			tokens("\"0x\" -> HEXPREFIX\nHEX = [0-9]+ -> HEX\n", "0x12"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("HEXPREFIX"), "0x".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("HEX"), "12".to_string()),
			],
			"the shorthand's explicit arrow renames its emitted terminal"
		);
		// `"x" -> skip` consumes without emitting, like any explicit skip.
		assert_eq!(
			tokens("\" \" -> skip\nA = \"a\" -> A\n", " a "),
			vec![(crate::pilot::token::TerminalSymbol::terminal("A"), "a".to_string())]
		);
	}

	#[test]
	fn literal_shorthand_does_not_alias_a_named_rule_and_duplicates_are_refused() {
		// The shorthand occupies an ordinary slot in the rule namespace: a named
		// rule whose name equals the decoded shorthand spelling is a duplicate,
		// not a silent second recognizer or an alias.
		let spec = parse("\"local\"\nlocal = \"x\"\n").expect_err("duplicate rule spelling");
		assert!(
			matches!(spec.kind, LexerSourceErrorKind::DuplicateRule(ref n) if n == "local"),
			"{spec:?}"
		);
		// Two shorthands with the same spelling collide the same way.
		let dup = parse("\"a\"\n\"a\"\n").expect_err("duplicate shorthand");
		assert!(matches!(dup.kind, LexerSourceErrorKind::DuplicateRule(ref n) if n == "a"), "{dup:?}");
		// A named rule whose name differs from the literal it matches is a
		// different rule name: both elaborate, but the scanner refuses the
		// unresolved competition between two recognizers of `local`. The source
		// layer does not merge them or pick a winner.
		let spec = parse("\"local\"\nLOCAL = \"local\" -> LOCAL\n").expect("source is well formed");
		let error = GlobalScannerPlan::build_default(&spec).expect_err("unresolved competition");
		let message = format!("{error}");
		assert!(
			message.contains("local") || message.contains("LOCAL"),
			"the competition diagnostic must name the competing rules: {error}"
		);
		// ...unless an explicit dominance declaration resolves it. The shorthand
		// rule is addressable by its decoded spelling when that spelling is a
		// valid identifier, so `LOCAL > local` gives it identity and disposition
		// without a generated name; the dominant rule emits its own terminal.
		let spec = parse("\"local\"\nLOCAL = \"local\" -> LOCAL\nLOCAL > local\n")
			.expect("shorthand addressable by spelling");
		let compiled = GlobalScannerPlan::build_default(&spec).expect("dominance resolves competition");
		let scanner = GlobalScanner::new("local", &compiled);
		assert_eq!(scanner.peek(), Some(crate::pilot::token::TerminalSymbol::terminal("LOCAL")));
	}

	#[test]
	fn an_empty_literal_shorthand_is_refused_where_it_cannot_make_progress() {
		// The shorthand lowers to an ordinary rule, so the semantic layer's
		// progress contract applies unchanged: a zero-length rule is refused with
		// the owning rule named, rather than becoming a zero-width token.
		let spec = parse("\"\"\n").expect("syntax is well formed");
		let error = GlobalScannerPlan::build_default(&spec).expect_err("nullable rule");
		assert!(format!("{error}").contains("nullable"), "{error}");
	}

	#[test]
	fn generic_group_with_group_level_dominance_drives_the_scanner() {
		// The worked example: fragments, a named rule, two generic groups, and a
		// group-level dominance declaration. `Reserved > NAME` expands to one
		// directed edge per member, so each reserved word wins its own
		// competition with NAME while an ordinary identifier still lexes as NAME.
		// Group membership confers no built-in category meaning: `Reserved` is an
		// ordinary user-defined group name with no semantic authority of its own.
		let authored = "fragment Digit = [0-9]\nNUMBER = Digit+ -> NUMBER\ngroup Reserved \"local\" \"return\" \"end\"\ngroup Punctuation \"(\" \")\" \"=\" \",\"\nReserved > NAME\nNAME = [A-Za-z_][A-Za-z0-9_]* -> NAME\nWS = [\\x20\\t]+ -> skip\n";
		assert_eq!(
			tokens(authored, "return 42 ( nam , end"),
			vec![
				(crate::pilot::token::TerminalSymbol::terminal("return"), "return".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("NUMBER"), "42".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("("), "(".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("NAME"), "nam".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal(","), ",".to_string()),
				(crate::pilot::token::TerminalSymbol::terminal("end"), "end".to_string()),
			]
		);
		// Without the group-level dominance the same recognizers compete: the
		// semantic layer refuses the unresolved competition instead of guessing,
		// exactly as for a shorthand versus a named rule.
		let spec = parse("group Reserved \"return\"\nNAME = [A-Za-z_][A-Za-z0-9_]* -> NAME\n")
			.expect("source is well formed");
		let error = GlobalScannerPlan::build_default(&spec).expect_err("unresolved competition");
		assert!(
			format!("{error}").contains("return") || format!("{error}").contains("NAME"),
			"the competition diagnostic must name the competing rules: {error}"
		);
	}

	#[test]
	fn indented_group_block_form_compiles_like_the_header_form() {
		// The TAB-indented block form is layout for the same member semantics:
		// the same ordinary rules, the same emitted terminals, the same scanner
		// behaviour. Indentation is structural only inside a group; the same
		// source without the block still parses because an indented declaration
		// at top level was always accepted.
		let block = "group Reserved\n\t\"local\"\n\t\"return\"\nReserved > NAME\nNAME = [A-Za-z_][A-Za-z0-9_]* -> NAME\n";
		let header = "group Reserved \"local\" \"return\"\nReserved > NAME\nNAME = [A-Za-z_][A-Za-z0-9_]* -> NAME\n";
		assert_eq!(tokens(block, "return local nam"), tokens(header, "return local nam"));
	}

	#[test]
	fn indented_source_scans_like_its_column_zero_form() {
		// Indentation is structural only inside a group block: a whole source
		// indented at declaration level — group, members one level deeper,
		// dominance, named rule — scans exactly like its column-0 form.
		let indented = "\tgroup Reserved\n\t\t\"local\"\n\t\t\"return\"\n\tReserved > NAME\n\tNAME = [A-Za-z_][A-Za-z0-9_]* -> NAME\n";
		let plain = "group Reserved \"local\" \"return\"\nReserved > NAME\nNAME = [A-Za-z_][A-Za-z0-9_]* -> NAME\n";
		assert_eq!(tokens(indented, "return local nam"), tokens(plain, "return local nam"));
	}

	#[test]
	fn group_member_dominance_keeps_member_identities_and_longest_match_wins() {
		// Positive control for the expansion self-pair refusal (the parser tests
		// pin `group_paired_with_own_member_is_refused_as_expansion_self_pair`):
		// a group paired with a distinct rule is valid. Each member keeps its own
		// terminal identity, the dominance edges stay direct, and maximal extent
		// still beats the shorter member match — `xy` lexes as NAME, not as x
		// followed by y. The header-line and indented-block spellings of the
		// group scan identically.
		let inline = "group G \"x\" \"y\"\nNAME = [a-z]+\nG > NAME\nWS = [\\x20\\t]+ -> skip\n";
		let block = "group G\n\t\"x\"\n\t\"y\"\nNAME = [a-z]+\nG > NAME\nWS = [\\x20\\t]+ -> skip\n";
		let expected = vec![
			(crate::pilot::token::TerminalSymbol::terminal("x"), "x".to_string()),
			(crate::pilot::token::TerminalSymbol::terminal("y"), "y".to_string()),
			(crate::pilot::token::TerminalSymbol::terminal("NAME"), "xy".to_string()),
		];
		assert_eq!(tokens(inline, "x y xy"), expected);
		assert_eq!(tokens(block, "x y xy"), expected);
	}

	#[test]
	fn inline_and_block_group_forms_project_to_the_same_semantics() {
		// Layout equivalence: the same declarations written with header-line
		// group members and with the indented block form project to the same
		// semantic view — the same rule identities in the same order, the same
		// dispositions, and the same direct dominance edges by member identity.
		// The two sources have different byte offsets, so this compares the
		// semantic projection rather than source snapshots or diagnostic spans,
		// and it compares projected semantics rather than parser storage layout.
		let inline = "group Keywords \"if\" \"else\"\n\"(\"\n\")\"\nNAME = [a-z]+\nKeywords > NAME\n";
		let block =
			"group Keywords\n\t\"if\"\n\t\"else\"\n\"(\"\n\")\"\nNAME = [a-z]+\nKeywords > NAME\n";
		let projection = |source: &str| {
			let spec = parse(source).expect("source is well formed");
			let name_of = |id: crate::lexer::spec::LexicalRuleId| {
				spec
					.rules()
					.iter()
					.find(|rule| rule.id == id)
					.and_then(|rule| rule.provenance.clone())
					.unwrap_or_else(|| format!("<rule {id:?}>"))
			};
			(
				spec
					.rules()
					.iter()
					.map(|rule| (rule.provenance.clone(), rule.disposition.clone()))
					.collect::<Vec<_>>(),
				spec
					.dominance()
					.iter()
					.map(|(dominant, submissive)| (name_of(*dominant), name_of(*submissive)))
					.collect::<Vec<_>>(),
			)
		};
		assert_eq!(projection(inline), projection(block));
	}

	#[test]
	fn group_level_dominance_lowers_to_individual_directed_edges() {
		// Acceptance evidence for the erasure contract: a group is not a
		// semantic entity; only the member × member directed edges survive
		// lowering, each a direct declaration, and no transitive closure is
		// implied by the group-level spelling.
		let spec = parse("group A \"x\" \"y\"\ngroup B \"z\"\nA > B\n").expect("parses");
		let id = |name: &str| {
			spec
				.rules()
				.iter()
				.find(|rule| rule.provenance.as_deref() == Some(name))
				.unwrap_or_else(|| panic!("rule {name} must be declared"))
				.id
		};
		assert!(spec.dominates(id("x"), id("z")));
		assert!(spec.dominates(id("y"), id("z")));
		assert_eq!(spec.dominance().len(), 2, "group operands expand to individual directed edges");
		assert!(!spec.dominates(id("x"), id("y")), "no edge arises between unrelated members");
	}
}
