//! Derived regular-recognition artifact (`RecognizerPlan`).
//!
//! `RecognizerPlan` is the derived recognition layer: it compiles the
//! [`LexicalSpec`]'s consuming regular languages
//! into one bounded multi-pattern recognizer (`regex-syntax` AST/HIR analysis
//! plus a bounded anchored `regex-automata` dense DFA) and exposes a
//! **participation-aware** recognition kernel.
//!
//! It is deliberately separate from the scanner *policy*. It does not assert
//! that the whole lexical specification is globally deterministic; that is the
//! `GlobalScannerPlan`'s job.
//!
//! The kernel is parameterized by an explicit set of **participating lexical
//! rules**. Participation is applied at every accepting endpoint rather than by
//! filtering a globally longest match afterward: a non-participating rule may
//! match farther than every participating rule.
//!
//! Recognition uses a **single combined automaton** over all rules, configured
//! with `MatchKind::All`, an anchored start, and no capture states. These are
//! deliberate, mutually-supporting choices rather than incidental backend
//! wiring:
//!
//! - One combined machine means every accepting state reports the complete
//!   candidate set of patterns ending there, which is what equal-endpoint
//!   competition and participation require. A leftmost-first single-match API
//!   would discard equal-endpoint competitors and therefore must not be
//!   substituted in. A different recognition implementation, including
//!   per-rule recognition, is semantically valid only if it preserves the same
//!   furthest-endpoint and complete equal-endpoint candidate-set semantics.
//! - Anchoring (`StartKind::Anchored`) is sound because the scanner always
//!   begins a token at a known committed offset; the forward walk therefore
//!   needs only the match end, never a start search. A single universal start
//!   state also makes the all-rules determinism BFS exact.
//! - Capture states are omitted (`WhichCaptures::None`) because lexical
//!   semantics do not retain captures; the supported language boundary keeps
//!   capture results out of lexical meaning.

use regex_automata::dfa::{Automaton, StartKind, dense};
use regex_automata::nfa::thompson::{Compiler, Config as ThompsonConfig, WhichCaptures};
use regex_automata::{Anchored, Input, MatchKind};
use regex_syntax::ast;
use regex_syntax::hir::translate::TranslatorBuilder;
use regex_syntax::hir::{Hir, Properties};

#[cfg(test)]
use std::cell::Cell;

use crate::lexer::error::LexError;
use crate::lexer::regular::RegularResolver;
use crate::lexer::spec::{LexicalRuleId, LexicalSpec, Pattern};
use crate::lexer::suffix_memo::ContextualSuffixMemo;

/// Finite configuration for the recognition backend.
///
/// These limit native-expression depth/expansion and **backend automaton
/// construction** (AST parsing nesting, the Thompson NFA heap, final dense-DFA
/// storage, and auxiliary determinization heap). They are not bounds on the
/// number of rules, source-string length, or total construction time. The
/// `dfa_size` limit covers the dense DFA only, not total plan/build memory; the
/// plan's derived arbitration table adds memory proportional to reachable
/// accepting states.
///
/// `position_relation_causes` configures the positional relation derivations —
/// the authored component stage of the lexical source front end, the
/// experimental shared-position route, and the grammar publication path (which
/// consumes the shared default, the grammar domain having no limits argument of
/// its own yet) — rather than automaton construction. This recognition route
/// builds its automata from the resolved HIR, derives no position relations, and
/// therefore never consults that field.
#[derive(Clone, Debug)]
pub struct Limits {
	/// Maximum AST parsing nesting depth for a regex rule.
	pub regex_nesting: u32,
	/// Maximum structural and named-reference nesting for a native expression.
	pub regular_expression_depth: usize,
	/// Maximum structural nodes, character-class ranges, and literal UTF-8 bytes
	/// visited after expanding named references for one native expression root.
	pub regular_expression_expansion: usize,
	/// Maximum heap bytes for the combined Thompson NFA.
	pub nfa_size: usize,
	/// Maximum auxiliary heap bytes used while determinizing the DFA.
	pub determinize_size: usize,
	/// Maximum heap bytes for the final dense DFA.
	pub dfa_size: usize,
	/// Maximum structural FOLLOW cause memberships one rule's positional relation
	/// derivation may accumulate before it is refused.
	///
	/// Enforced on the three routes that derive position relations: the
	/// authored-position component stage of the lexical source front end
	/// (`syntax::lexer::component`) and the experimental shared-position route
	/// (`lexer::scanner_bridge::compile_shared_position`), which thread a `Limits`,
	/// and the grammar publication path (`syntax::grammar::candidate`, reached from
	/// the public `ParserPlan::build`), which consumes this default as a constant
	/// because the grammar domain accepts no `Limits` parameter today. The two
	/// lexical routes are crate-internal and driven by in-repo differential tests.
	/// The production recognition route builds automata from the resolved HIR and
	/// derives no position relations, so it never consults this field even though
	/// [`GlobalScannerPlan::build`](crate::lexer::plan::GlobalScannerPlan::build)
	/// accepts a `Limits`: setting it through that public entry is a no-op today.
	/// That asymmetry — publicly settable, enforced on routes that are either
	/// crate-internal or default-consuming — is what closes when a relation-
	/// deriving route threads a caller-supplied limit from a public entry.
	///
	/// The charge counts relation *cause memberships* — one per (loop or
	/// sequence-boundary or counted-copy operator, endpoint pair) — before any pair
	/// is materialised, so `n` optional positions behind one mandatory position
	/// charge `n(n+1)/2`. A counted repetition is charged its own structure instead
	/// of that closure: `x{1,n}` carries one boundary per copy beyond the first
	/// (`component::derive_node`), because a word that uses `k` copies has a path
	/// through copies `1..=k` and every exit of the run is covered by the operator's
	/// own LAST set — so `a{1,500}` costs 499, not 124 750. It is not a byte bound:
	/// the constructed maps, per-edge cause vectors and states carry their own,
	/// larger memory per membership (measured about 223 MiB per million memberships),
	/// which is why this is a conservative *count* budget rather than a size
	/// estimate.
	///
	/// The 100,000 default is measured, not guessed: across the authored language
	/// corpus the widest single rule accumulates 169 memberships (`csharp` `REAL`, 72
	/// route positions), then 114 (`lua-5.4-expanded` `STRING`), 22 (`json` `STRING`)
	/// and 17 (`pyglot-query` `EMPTY_CATEGORY`) — 213 rules, 1 129 memberships in
	/// total, every one admitted at an uncapped budget. That is roughly 590× headroom
	/// over the widest authored rule while bounding one rule's relation near 22 MiB.
	/// The numbers are re-derivable: the ignored
	/// `lexer::scanner_bridge::tests::measure_authored_corpus_relation_causes` drives
	/// every authored rule through the deriving route's own machinery and prints
	/// exactly these figures. The count is deliberately not tied to
	/// `regular_expression_expansion`, which shares the value but measures an
	/// unrelated quantity: an expression that fits the expansion budget can still
	/// multiply into a quadratic relation, and that is exactly what this budget
	/// catches.
	pub position_relation_causes: usize,
}

impl Default for Limits {
	fn default() -> Self {
		Self {
			regex_nesting: 200,
			regular_expression_depth: 256,
			regular_expression_expansion: 100_000,
			nfa_size: 10 << 20,
			determinize_size: 20 << 20,
			dfa_size: 40 << 20,
			position_relation_causes: 100_000,
		}
	}
}

/// Analyzed+validated pattern for one lexical rule.
struct AnalyzedRule {
	rule: LexicalRuleId,
	hir: Hir,
}

/// Outcome of scanning a prefix with the participation-aware kernel.
///
/// `end` is the furthest accepted byte endpoint among the *participating*
/// rules; `rule_ids` are the participating rules accepting exactly at `end`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recognition {
	/// Furthest accepted byte endpoint among *participating* rules.
	pub end: usize,
	/// The participating lexical rules accepting exactly at `end`.
	pub rule_ids: Vec<LexicalRuleId>,
}

/// Global-policy recognition after static determinism validation has resolved
/// each accepting state to its unique authored rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GlobalRecognition {
	pub end: usize,
	pub rule_id: LexicalRuleId,
}

/// The bytes one recognition walk actually consulted, which is **not** the bytes of
/// the lexeme it selected.
///
/// Maximal munch selects an endpoint while the walk keeps running: the accepted
/// endpoint is only final once every longer candidate has either accepted farther
/// or died. A consumer that reuses a past selection after editing the input may
/// therefore be invalidating a region it never committed — the lookahead is part of
/// what the selection depended on, and a committed span is strictly smaller than
/// the read region whenever any candidate stayed live past the accepted endpoint.
///
/// The domain is the input buffer, not coordinates of any other revision: a record
/// from one buffer has no meaning in another, which is why the offsets are plain
/// byte offsets next to the buffer they name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReadRegion {
	/// Byte offset the walk started from — its committed start, always a scalar
	/// boundary because every caller starts a token at a committed boundary.
	pub start: usize,
	/// One past the furthest byte whose transition the walk took on a route that
	/// could still change the selection. Equal to [`Self::start`] for a walk that
	/// consulted no byte at all (an empty tail resolved by end-of-input alone).
	/// This is an upper bound on what the walk inspected, never a certificate that
	/// every byte up to it was examined: a live-but-never-accepting candidate makes
	/// the furthest inspected byte exactly this value, while a rule that cannot
	/// continue at all stops the walk at its first byte.
	pub end: usize,
	/// The selection depended on there being **no further input**: the walk reached
	/// the end of the buffer without dying and consulted the end-of-input transition
	/// as part of the route that decided the outcome (this is where the backend's
	/// one-byte match delay is resolved for a lexeme ending at the buffer end).
	///
	/// A walk that stopped in a dead state leaves this `false` even though the
	/// implementation still takes the end-of-input transition afterwards: a dead
	/// state is closed under every transition including end-of-input, so that
	/// transition cannot change the outcome and no byte beyond [`Self::end`] is
	/// part of the selection's dependency. That closure is a backend invariant this
	/// recording relies on — the same one the walk's dead-state early exit relies on
	/// — and if it ever failed, a recorded region would be too small.
	pub observed_eof: bool,
}

/// One global-policy recognition together with the region it read.
///
/// The two are produced by a single walk, so the read region cannot disagree with
/// the selection: it is the region *that walk* consulted, not a re-derivation.
pub(crate) struct GlobalScan {
	/// The selected winner, or `None` when no rule accepted any prefix from `start`.
	/// A failure is an observation too: it is evidence about the bytes the walk
	/// consulted, not a reset of them.
	pub recognition: Option<GlobalRecognition>,
	/// The region this walk consulted, including its lookahead.
	pub read: ReadRegion,
}

/// The compiled multi-pattern recognition artifact.
///
/// This is the semantic recognition layer, deliberately separate from any one
/// scanner policy. It compiles all rules' languages into one bounded anchored
/// dense DFA and exposes the participation-aware kernel. Backend coordinates
/// (the compiled DFA, its states, and the `PatternID` correspondence) are
/// crate-private: they are derived machinery, not a public Pyglot contract.
#[derive(Debug)]
pub(crate) struct RecognizerPlan {
	dfa: dense::DFA<Vec<u32>>,
	/// Backend pattern position -> authored lexical rule.
	pattern_to_rule: Vec<LexicalRuleId>,
	/// Universal anchored start state, captured once at construction.
	start: regex_automata::util::primitives::StateID,
	/// Bytes consumed by participation-aware recognition walks (test-only).
	#[cfg(test)]
	bytes_scanned: Cell<usize>,
	/// Bytes consumed by global fast-path recognition walks (test-only).
	#[cfg(test)]
	global_bytes_scanned: Cell<usize>,
	/// Number of participation-aware recognition invocations (test-only).
	#[cfg(test)]
	scan_at_calls: Cell<usize>,
	/// Number of global fast-path recognition invocations (test-only).
	#[cfg(test)]
	scan_global_at_calls: Cell<usize>,
	/// Backend-reported NFA heap size sampled before determinization.
	#[cfg(test)]
	nfa_memory_usage: usize,
}

/// Returns true when the AST contains any non-greedy repetition.
///
/// Non-greedy syntax (`a*?`, `a+?`, `a{2,4}?`) is rejected rather than silently
/// reinterpreted: the scanner's semantics are language membership + maximal
/// munch, and `MatchKind::All` deliberately does not preserve non-greedy
/// preference. The recursion covers every expression-bearing AST node
/// (repetition, group, concatenation, alternation); character classes cannot
/// contain repetitions.
fn ast_has_non_greedy(ast: &ast::Ast) -> bool {
	match ast {
		ast::Ast::Repetition(repetition) => !repetition.greedy || ast_has_non_greedy(&repetition.ast),
		ast::Ast::Group(group) => ast_has_non_greedy(&group.ast),
		ast::Ast::Concat(concat) => concat.asts.iter().any(ast_has_non_greedy),
		ast::Ast::Alternation(alt) => alt.asts.iter().any(ast_has_non_greedy),
		_ => false,
	}
}

/// Returns true when raw regex source uses the `U` swap-greediness flag.
///
/// Checking only `Repetition::greedy` in the source AST is insufficient: `U`
/// changes greediness during AST-to-HIR translation, so `(?U:a*)` otherwise
/// becomes non-greedy after passing the source-faithful check. The generated
/// scanner has no preference semantics, therefore enabling the flag is outside
/// the supported raw-regex subset.
fn ast_uses_swap_greed(ast: &ast::Ast) -> bool {
	let flags_use_swap = |flags: &ast::Flags| flags.flag_state(ast::Flag::SwapGreed) == Some(true);
	match ast {
		ast::Ast::Flags(set) => flags_use_swap(&set.flags),
		ast::Ast::Repetition(repetition) => ast_uses_swap_greed(&repetition.ast),
		ast::Ast::Group(group) => {
			let group_uses_swap = match &group.kind {
				ast::GroupKind::NonCapturing(flags) => flags_use_swap(flags),
				_ => false,
			};
			group_uses_swap || ast_uses_swap_greed(&group.ast)
		}
		ast::Ast::Concat(concat) => concat.asts.iter().any(ast_uses_swap_greed),
		ast::Ast::Alternation(alt) => alt.asts.iter().any(ast_uses_swap_greed),
		_ => false,
	}
}

/// Parses a regex into a source-faithful AST and rejects non-greedy repetition.
///
/// The AST (not HIR) is used for this check because HIR is normalized and cannot
/// reproduce the authored non-greedy spelling faithfully. A parse error retains
/// the original pattern and is reported as [`LexError::RegexParse`]; the
/// non-greedy case is a valid pattern that the language boundary rejects, so it
/// is reported as [`LexError::Unsupported`].
fn parse_regex_ast(
	regex: &str,
	nest_limit: u32,
	rule: LexicalRuleId,
	provenance: &Option<String>,
) -> Result<ast::Ast, LexError> {
	let parsed = regex_syntax::ast::parse::ParserBuilder::new()
		.nest_limit(nest_limit)
		.build()
		.parse(regex)
		.map_err(|error| LexError::RegexParse {
			rule,
			pattern: regex.to_string(),
			detail: error.to_string(),
			provenance: provenance.clone(),
		})?;
	if ast_uses_swap_greed(&parsed) {
		return Err(LexError::Unsupported(crate::lexer::error::RuleDiagnostic {
			rule,
			provenance: provenance.clone(),
			message: "the regex U (swap-greediness) flag is unsupported by the generated scanner".into(),
		}));
	}
	if ast_has_non_greedy(&parsed) {
		return Err(LexError::Unsupported(crate::lexer::error::RuleDiagnostic {
			rule,
			provenance: provenance.clone(),
			message: "non-greedy repetition is unsupported by the generated scanner".into(),
		}));
	}
	Ok(parsed)
}

/// Validates one HIR against the consuming-language boundary.
///
/// Nullability and emptiness are decided by the HIR's minimum length, so they
/// are the primary checks here. The regex-syntax parser already rejects
/// look-around and invalid-UTF-8 patterns at parse time, so the `look_set` and
/// `is_utf8` checks are defense-in-depth: they pin the semantic contract that a
/// [`Pattern::Literal`] path satisfies too, and keep the HIR-level contract
/// explicit independently of frontend parsing.
///
/// Crate-visible so the experimental scanner bridge enforces the identical
/// contract, in the identical order, on the same resolved HIR: a comparison
/// between construction routes must not diverge in *when* or *why* a rule is
/// refused.
pub(crate) fn validate_hir(
	rule: LexicalRuleId,
	provenance: &Option<String>,
	hir: &Hir,
) -> Result<(), LexError> {
	let props: &Properties = hir.properties();
	if props.minimum_len() == Some(0) {
		return Err(LexError::Unsupported(crate::lexer::error::RuleDiagnostic {
			rule,
			provenance: provenance.clone(),
			message: "rule is nullable (can match the empty string); the scanner requires progress"
				.into(),
		}));
	}
	if props.minimum_len().is_none() {
		return Err(LexError::EmptyLanguage(crate::lexer::error::RuleDiagnostic {
			rule,
			provenance: provenance.clone(),
			message: "rule matches no strings (empty language); it is useless in a global scanner".into(),
		}));
	}
	if props.look_set().iter().next().is_some() {
		return Err(LexError::Unsupported(crate::lexer::error::RuleDiagnostic {
			rule,
			provenance: provenance.clone(),
			message: "look-around assertions are unsupported by the generated scanner".into(),
		}));
	}
	if !props.is_utf8() {
		return Err(LexError::Unsupported(crate::lexer::error::RuleDiagnostic {
			rule,
			provenance: provenance.clone(),
			message: "pattern can match invalid UTF-8; the scanner consumes &str".into(),
		}));
	}
	Ok(())
}

/// Classifies a Thompson-NFA construction error as a resource limit only when a
/// representational limit was actually exceeded, other backend/invariant
/// failures as [`LexError::Backend`].
///
/// `size_limit()` is `Some` precisely when the NFA exceeded a configured heap
/// limit; other failures (syntax, capture invariants, too many states/patterns)
/// are not heap exhaustion and must not be labeled `ResourceLimit` merely
/// because they are plan-scoped.
///
/// Crate-visible so the experimental scanner bridge classifies its own
/// backend errors identically: a candidate route must report resource
/// exhaustion and backend failure with the same typed contract as production.
pub(crate) fn classify_nfa_error(error: regex_automata::nfa::thompson::BuildError) -> LexError {
	let message = format!("NFA construction failed: {error}");
	if error.size_limit().is_some() {
		LexError::ResourceLimit { message }
	} else {
		LexError::Backend { message }
	}
}

/// Classifies a dense-DFA construction error similarly, using the backend's own
/// size-limit predicate (`is_size_limit_exceeded`), which is false for NFA
/// precursor and unsupported-feature failures. Crate-visible for the same
/// shared-contract reason as [`classify_nfa_error`].
pub(crate) fn classify_dfa_error(error: regex_automata::dfa::dense::BuildError) -> LexError {
	let message = format!("DFA construction failed: {error}");
	if error.is_size_limit_exceeded() {
		LexError::ResourceLimit { message }
	} else {
		LexError::Backend { message }
	}
}

impl RecognizerPlan {
	/// Compiles every lexical rule's pattern into one bounded recognizer.
	///
	/// # Algorithm
	///
	/// ```text
	/// validate every named native definition (including unused definitions)
	/// for each rule:
	///     Literal -> HIR literal
	///     Regex   -> AST (bounded nesting) -> reject non-greedy -> translate to HIR
	///     Regular -> resolve names + exact algebra analysis + direct HIR lowering
	///     validate HIR (nullable / empty / look / UTF-8)
	/// combine all HIRs -> one Thompson NFA (bounded, no captures)
	///                  -> one anchored dense DFA (MatchKind::All, bounded)
	/// resolve the universal anchored start state once
	/// ```
	///
	/// Rule order in the spec becomes backend `PatternID` order. An explicit
	/// `pattern_to_rule` mapping is retained so backend coordinates are never
	/// treated as authored lexical identity.
	pub(crate) fn compile(spec: &LexicalSpec, limits: &Limits) -> Result<Self, LexError> {
		let regular = RegularResolver::new(spec, limits)?;
		if spec.rules().is_empty() {
			return Err(LexError::EmptySpecification);
		}

		let mut analyzed = Vec::with_capacity(spec.rules().len());
		for rule in spec.rules() {
			let hir = match &rule.pattern {
				Pattern::Literal(literal) => Hir::literal(literal.as_bytes().to_vec()),
				Pattern::Regex(regex) => {
					let parsed = parse_regex_ast(regex, limits.regex_nesting, rule.id, &rule.provenance)?;
					TranslatorBuilder::new().build().translate(regex, &parsed).map_err(|error| {
						LexError::RegexParse {
							rule: rule.id,
							pattern: regex.clone(),
							detail: error.to_string(),
							provenance: rule.provenance.clone(),
						}
					})?
				}
				Pattern::Regular(expression) => {
					let (hir, properties) = regular.lower_rule(rule.id, expression)?;
					if properties.nullable {
						return Err(LexError::Unsupported(crate::lexer::error::RuleDiagnostic {
							rule: rule.id,
							provenance: rule.provenance.clone(),
							message:
								"rule is nullable (can match the empty string); the scanner requires progress"
									.into(),
						}));
					}
					if properties.empty {
						return Err(LexError::EmptyLanguage(crate::lexer::error::RuleDiagnostic {
							rule: rule.id,
							provenance: rule.provenance.clone(),
							message:
								"rule matches no strings (empty language); it is useless in a global scanner".into(),
						}));
					}
					hir
				}
			};
			validate_hir(rule.id, &rule.provenance, &hir)?;
			analyzed.push(AnalyzedRule { rule: rule.id, hir });
		}

		let hirs: Vec<&Hir> = analyzed.iter().map(|a| &a.hir).collect();
		let nfa = Compiler::new()
			.configure(
				ThompsonConfig::new()
					.nfa_size_limit(Some(limits.nfa_size))
					.which_captures(WhichCaptures::None),
			)
			.build_many_from_hir(&hirs)
			.map_err(classify_nfa_error)?;

		#[cfg(test)]
		let nfa_memory_usage = nfa.memory_usage();
		let dfa = dense::Builder::new()
			.configure(
				dense::Config::new()
					.match_kind(MatchKind::All)
					.start_kind(StartKind::Anchored)
					.starts_for_each_pattern(false)
					.byte_classes(true)
					.dfa_size_limit(Some(limits.dfa_size))
					.determinize_size_limit(Some(limits.determinize_size)),
			)
			.build_from_nfa(&nfa)
			.map_err(classify_dfa_error)?;

		let start =
			dfa.start_state_forward(&Input::new(&[]).anchored(Anchored::Yes)).map_err(|error| {
				LexError::Backend { message: format!("DFA start-state resolution failed: {error}") }
			})?;

		let pattern_to_rule = analyzed.into_iter().map(|a| a.rule).collect();
		#[cfg(test)]
		let bytes_scanned = Cell::new(0);
		#[cfg(test)]
		let global_bytes_scanned = Cell::new(0);
		#[cfg(test)]
		let scan_at_calls = Cell::new(0);
		#[cfg(test)]
		let scan_global_at_calls = Cell::new(0);
		Ok(Self {
			dfa,
			pattern_to_rule,
			start,
			#[cfg(test)]
			bytes_scanned,
			#[cfg(test)]
			global_bytes_scanned,
			#[cfg(test)]
			scan_at_calls,
			#[cfg(test)]
			scan_global_at_calls,
			#[cfg(test)]
			nfa_memory_usage,
		})
	}

	/// Number of authored lexical rules (== backend pattern count).
	///
	/// Also bounds the fixed-width rule masks the suffix memo can represent;
	/// see [`ContextualSuffixMemo::memoization_supported`].
	pub(crate) fn rule_count(&self) -> usize { self.pattern_to_rule.len() }

	/// Backend `PatternID` -> authored `LexicalRuleId` mapping.
	///
	/// Backend coordinates are derived machinery and crate-private; used by the
	/// correspondence test to confirm the mapping is retained without freezing
	/// `PatternID` order as a public contract.
	#[cfg(test)]
	pub(crate) fn pattern_to_rule(&self) -> &[LexicalRuleId] { &self.pattern_to_rule }

	/// Maps a backend pattern position to its authored rule id.
	pub(crate) fn rule_of_pattern(
		&self,
		pattern: regex_automata::util::primitives::PatternID,
	) -> LexicalRuleId {
		self.pattern_to_rule[pattern.as_usize()]
	}

	/// The compiled DFA (used by plan validation and the scanner runtime).
	pub(crate) fn dfa(&self) -> &dense::DFA<Vec<u32>> { &self.dfa }

	/// The universal anchored start state.
	pub(crate) fn start_state(&self) -> regex_automata::util::primitives::StateID { self.start }

	/// Backend-reported retained automaton heap bytes for construction measurements.
	///
	/// The NFA value is sampled before determinization and then dropped; the DFA
	/// value describes the retained recognition artifact. Neither number is
	/// peak process memory or total plan memory.
	#[cfg(test)]
	pub(crate) fn automaton_memory_usage(&self) -> (usize, usize) {
		(self.nfa_memory_usage, self.dfa.memory_usage())
	}

	/// Bytes consumed by participation-aware recognition walks (test-only).
	#[cfg(test)]
	pub(crate) fn bytes_scanned(&self) -> usize { self.bytes_scanned.get() }

	/// Bytes consumed by global fast-path recognition walks (test-only).
	#[cfg(test)]
	pub(crate) fn global_bytes_scanned(&self) -> usize { self.global_bytes_scanned.get() }

	/// Participation-aware recognition invocations since construction (test-only).
	#[cfg(test)]
	pub(crate) fn scan_at_calls(&self) -> usize { self.scan_at_calls.get() }

	/// Global fast-path recognition invocations since construction (test-only).
	#[cfg(test)]
	pub(crate) fn scan_global_at_calls(&self) -> usize { self.scan_global_at_calls.get() }

	/// Participation-aware recognition from `offset`.
	///
	/// Walks the anchored DFA forward from `offset`, recording the **furthest
	/// accepting endpoint among the participating rules**. `participating` is
	/// tested at every accepting endpoint, not just at the globally longest
	/// match: an inactive rule may match farther than every active rule, so
	/// filtering only after the fact would select the wrong extent. Returns
	/// `None` when no participating rule accepts any prefix.
	///
	/// The walk relies on two backend facts:
	/// - matches are delayed by one byte, so the state after consuming byte at
	///   absolute index `offset + i` reports matches ending at that same offset;
	/// - a dead state can never lead to any further match (including via EOI),
	///   so the walk stops there (see the inline comment on the early exit).
	///
	/// Because endpoints only grow as the walk advances, overwriting `best` keeps
	/// the furthest participating endpoint by construction.
	///
	/// This plain walk is the differential oracle for
	/// `scan_at_memoized`: the memoized walk must
	/// return identical recognitions while reusing proven-negative suffix facts
	/// across restarts.
	pub(crate) fn scan_at(
		&self,
		source: &str,
		offset: usize,
		participating: &[LexicalRuleId],
	) -> Option<Recognition> {
		let bytes = source.as_bytes();
		// `offset` must be a valid start into the buffer. A start exactly at the
		// end is a valid empty tail (resolved via EOI to no-match for the
		// non-nullable rule set); a start past the end is rejected rather than
		// panicking on the slice.
		if offset > bytes.len() {
			return None;
		}
		#[cfg(test)]
		self.scan_at_calls.set(self.scan_at_calls.get() + 1);
		let mut state = self.start;
		let mut best: Option<(usize, Vec<LexicalRuleId>)> = None;
		for (i, &byte) in bytes[offset..].iter().enumerate() {
			state = self.dfa.next_state(state, byte);
			#[cfg(test)]
			self.bytes_scanned.set(self.bytes_scanned.get() + 1);
			if self.dfa.is_match_state(state) {
				// With MatchKind::All every match endpoint along the walk is
				// reported, so we retain the furthest participating one.
				//
				// `end` equals the just-consumed absolute byte index: matches
				// are delayed one byte, so this is deliberately NOT `offset + i
				// + 1`. Adding one here silently shifts every lexeme/span by a
				// byte.
				let end = offset + i;
				let rules = self.collect_participating(state, participating);
				if !rules.is_empty() {
					best = Some((end, rules));
				}
			}
			// Dead-state early exit: once the anchored DFA is in a dead state no
			// later byte or EOI transition can produce a match, so continuing to
			// walk the remaining input is wasted work that cannot affect the
			// selected endpoint. The single-token-at-EOF case is unaffected
			// because that state is not dead (EOI still confirms the delayed
			// match).
			//
			// This local early-exit is not by itself a proof of globally linear
			// maximal-munch tokenization: a longer candidate may remain live
			// past an earlier accept and fail only much later, requiring the
			// scanner to restart from the earlier accept. It only removes the
			// needless "scan the whole tail per token" work.
			if self.dfa.is_dead_state(state) {
				break;
			}
		}
		// At physical end-of-input the mandatory EOI transition confirms any
		// match ending exactly at the buffer end (matches are otherwise delayed
		// one byte past the last consumed byte).
		let eoi = self.dfa.next_eoi_state(state);
		if self.dfa.is_match_state(eoi) {
			let end = bytes.len();
			let rules = self.collect_participating(eoi, participating);
			if !rules.is_empty() {
				best = Some((end, rules));
			}
		}
		best.map(|(end, rule_ids)| Recognition { end, rule_ids })
	}

	/// Participation-aware recognition from `offset`, reusing proven-negative
	/// suffix facts held by `memo`.
	///
	/// Structurally identical to [`scan_at`] — same delayed-match endpoint
	/// observation, same furthest-participating-endpoint selection, same
	/// dead-state and EOI handling — so it must return identical
	/// recognitions for identical inputs. The only added work is the memo
	/// consultation at each `(state, offset)` position:
	///
	/// - A **covered** key proves that no rule of this walk's participation set
	///   accepts any endpoint at or after that position, so stopping here
	///   cannot change the result. A cache stop is a sound stop but **not**
	///   EOF: the walk must not run the physical-EOF output handling after a
	///   hit (see the `suffix_memo` module documentation for the full
	///   sound-stop argument).
	/// - Every failing endpoint pushes its key onto a trail, up to the memo's
	///   scratch-trail budget; the trail becomes stored facts only when the walk
	///   stops soundly (EOF, dead state, or a memo hit). Any participating match
	///   clears the trail, because matches invalidate the "no acceptance at or
	///   after" certificate of every key before them.
	///
	/// An empty participation set accepts nothing and returns `None` without
	/// consulting or storing facts, matching the plain walk's result while
	/// avoiding zero-mask entries.
	///
	/// When the memo does not support this plan's rule count (the participation
	/// mask exceeds the fixed width), or carries a zero trail budget, the method
	/// delegates directly to [`scan_at`]: such a memo runs ordinary recognition
	/// with no fact bookkeeping, so observational identity with the plain path
	/// holds by construction rather than by walking the memoized loop under a
	/// placeholder zero mask that could never hit or store.
	pub(crate) fn scan_at_memoized(
		&self,
		source: &str,
		offset: usize,
		participating: &[LexicalRuleId],
		memo: &mut ContextualSuffixMemo,
	) -> Option<Recognition> {
		if participating.is_empty() {
			// No rule can accept, and validated rules are non-nullable, so the
			// empty-lexeme endpoint cannot accept either. Identical outcome to
			// the plain walk, without touching the fact store.
			return None;
		}
		if !memo.memoization_supported() || memo.trail_limit() == 0 {
			// Two cases run ordinary recognition directly instead of the memoized
			// walk. (1) Unsupported mask: the plan names more rules than the fixed
			// mask width, so no participation mask is representable and no fact could
			// ever be stored or covered. (2) Zero trail budget: no scratch certificate
			// may ever be built. In both cases the memoized walk would pay trail
			// building and counter bookkeeping while never hitting or storing anything,
			// so invoke ordinary recognition directly: the result is the ordinary walk
			// itself, at exactly plain-recognition cost, with no memo counters advanced.
			return self.scan_at(source, offset, participating);
		}
		let bytes = source.as_bytes();
		if offset > bytes.len() {
			return None;
		}
		// The participation mask is the fact universe for this walk: recorded
		// facts are negative sets of rules, and later walks hit only when their
		// whole mask is covered (downward closure, never reinterpretation).
		let mask = ContextualSuffixMemo::participation_mask(participating);
		// Scratch-trail budget for this walk (`usize::MAX` = unbounded). Captured
		// once so the bounded pushes below do not re-query the memo per endpoint.
		let trail_limit = memo.trail_limit();
		let mut state = self.start;
		let mut best: Option<(usize, Vec<LexicalRuleId>)> = None;
		// Failing endpoints since the furthest acceptance seen so far. Each key
		// becomes a recorded fact only once the walk stops soundly; see the
		// `suffix_memo` module documentation for the certificate argument.
		let mut trail: Vec<(regex_automata::util::primitives::StateID, usize)> = Vec::new();
		let mut i = offset;
		loop {
			// Memo key: the state reached just *before* consuming the byte at
			// absolute offset `i`, paired with `i`.
			memo.note_check();
			if memo.covers((state, i), mask) {
				memo.note_hit();
				// Sound stop: the recorded certificate covers every endpoint
				// >= i, and this walk inspected every endpoint before it.
				break;
			}
			if i == bytes.len() {
				// Physical end-of-input: the mandatory EOI transition confirms
				// any match ending exactly at the buffer end (matches are
				// otherwise delayed one byte past the last consumed byte). EOF
				// is a sound stop: no endpoint exists beyond the buffer.
				let eoi = self.dfa.next_eoi_state(state);
				let accepted = self
					.dfa
					.is_match_state(eoi)
					.then(|| self.collect_participating(eoi, participating))
					.filter(|rules| !rules.is_empty());
				match accepted {
					Some(rules) => {
						best = Some((bytes.len(), rules));
						trail.clear();
					}
					None => {
						if trail.len() < trail_limit {
							trail.push((state, i));
						}
					}
				}
				break;
			}
			let output = self.dfa.next_state(state, bytes[i]);
			// Delayed-match observation: the state after consuming the byte at
			// absolute index `i` reports matches ending at that same index;
			// `end` is deliberately NOT `i + 1` (matches `scan_at` exactly).
			let accepted = self
				.dfa
				.is_match_state(output)
				.then(|| self.collect_participating(output, participating))
				.filter(|rules| !rules.is_empty());
			match accepted {
				Some(rules) => {
					best = Some((i, rules));
					// A match invalidates every earlier key's certificate.
					trail.clear();
				}
				None => {
					if trail.len() < trail_limit {
						trail.push((state, i));
					}
				}
			}
			if self.dfa.is_dead_state(output) {
				// Dead-state stop: mirror `scan_at`'s post-loop EOI
				// confirmation. Under the documented invariant that a dead
				// state never matches via EOI this cannot fire; keeping it
				// makes results identical even if the backend invariant ever
				// changed. The trail stays sound either way: a dead state
				// cannot produce any later match, so keys before it keep
				// their "no acceptance at or after" certificate.
				let eoi = self.dfa.next_eoi_state(output);
				let accepted = self
					.dfa
					.is_match_state(eoi)
					.then(|| self.collect_participating(eoi, participating))
					.filter(|rules| !rules.is_empty());
				if let Some(rules) = accepted {
					best = Some((bytes.len(), rules));
					trail.clear();
				}
				break;
			}
			state = output;
			i += 1;
		}
		memo.record_trail(&trail, mask);
		best.map(|(end, rule_ids)| Recognition { end, rule_ids })
	}

	/// Recognizes the global scanner's maximal endpoint without materializing
	/// candidate vectors. `arbitration` is derived during static validation and
	/// maps every reachable accepting DFA state to its unique authored winner.
	///
	/// This is the selection-only view of [`Self::scan_global_at_read`]: one walk
	/// computes both the winner and the region it read, and this route discards the
	/// region. There is deliberately no second walk.
	pub(crate) fn scan_global_at(
		&self,
		source: &str,
		offset: usize,
		arbitration: &std::collections::HashMap<
			regex_automata::util::primitives::StateID,
			LexicalRuleId,
		>,
	) -> Option<GlobalRecognition> {
		self.scan_global_at_read(source, offset, arbitration).recognition
	}

	/// One global-policy walk, reporting both its selection and the [`ReadRegion`] it
	/// consulted.
	///
	/// The read region costs no additional byte: it is computed at the walk's two
	/// stopping points from the loop position the walk already maintains, so a caller
	/// that ignores the field runs the same instruction sequence per byte. The region
	/// describes what this walk consulted, which is a fact of the walk and not of any
	/// caller's policy: the scanner route decides what to do with it.
	#[allow(clippy::allow_attributes, dead_code)] // consumed by the read-dependency scanner route, not by every feature build
	pub(crate) fn scan_global_at_read(
		&self,
		source: &str,
		offset: usize,
		arbitration: &std::collections::HashMap<
			regex_automata::util::primitives::StateID,
			LexicalRuleId,
		>,
	) -> GlobalScan {
		let bytes = source.as_bytes();
		if offset > bytes.len() {
			// Not a scan at all: no byte was consulted and no endpoint exists, so
			// nothing here is evidence about the buffer either.
			return GlobalScan {
				recognition: None,
				read: ReadRegion { start: offset, end: offset, observed_eof: false },
			};
		}
		#[cfg(test)]
		self.scan_global_at_calls.set(self.scan_global_at_calls.get() + 1);
		let mut state = self.start;
		let mut best = None;
		// Where the walk stopped because it died, if it did. Recording the absolute
		// offset one past the dead-transitioning byte is the only bookkeeping the read
		// region needs; a dead state is closed, so no later byte and no end-of-input
		// transition can change what was already selected.
		let mut dead_stop: Option<usize> = None;
		for (i, &byte) in bytes[offset..].iter().enumerate() {
			state = self.dfa.next_state(state, byte);
			#[cfg(test)]
			self.global_bytes_scanned.set(self.global_bytes_scanned.get() + 1);
			if self.dfa.is_match_state(state) {
				best = Some(GlobalRecognition {
					end: offset + i,
					rule_id: *arbitration
						.get(&state)
						.expect("validated accepting DFA state has an arbitration entry"),
				});
			}
			if self.dfa.is_dead_state(state) {
				dead_stop = Some(offset + i + 1);
				break;
			}
		}
		// The region is decided by *where the deciding route stopped*: a walk that
		// consumed the whole tail needed the end of input to resolve the backend's
		// one-byte match delay, while a dead stop depends on nothing beyond its last
		// byte. Computed after the loop and before the end-of-input confirmation so
		// the two cannot drift apart.
		let read = match dead_stop {
			Some(end) => ReadRegion { start: offset, end, observed_eof: false },
			None => ReadRegion { start: offset, end: bytes.len(), observed_eof: true },
		};
		let eoi = self.dfa.next_eoi_state(state);
		if self.dfa.is_match_state(eoi) {
			best = Some(GlobalRecognition {
				end: bytes.len(),
				rule_id: *arbitration
					.get(&eoi)
					.expect("validated accepting EOI state has an arbitration entry"),
			});
		}
		GlobalScan { recognition: best, read }
	}

	fn collect_participating(
		&self,
		state: regex_automata::util::primitives::StateID,
		participating: &[LexicalRuleId],
	) -> Vec<LexicalRuleId> {
		let mut rules = Vec::new();
		for index in 0..self.dfa.match_len(state) {
			let pattern = self.dfa.match_pattern(state, index);
			let rule = self.rule_of_pattern(pattern);
			if participating.contains(&rule) {
				rules.push(rule);
			}
		}
		rules
	}
}

/// Convenience: compile with default limits.
impl RecognizerPlan {
	#[cfg(test)]
	pub(crate) fn compile_default(spec: &LexicalSpec) -> Result<Self, LexError> {
		Self::compile(spec, &Limits::default())
	}

	/// Test-only artifact seam: wraps an externally constructed bounded
	/// anchored dense DFA in the production recognition artifact.
	///
	/// This exists so the experimental scanner bridge's candidate recognition
	/// backend can be exercised through the *production* participation-aware
	/// kernel, scanner policies and arbitration instead of a second scanner
	/// implementation: the candidate differs only in how its DFA was built,
	/// never in how it is scanned. It is not a production path — the bridge
	/// never replaces [`RecognizerPlan::compile`](Self::compile) — and it
	/// deliberately takes the already-built `dfa` so no construction contract
	/// (limits, pattern identity mapping, start resolution) is duplicated
	/// here.
	#[cfg(test)]
	pub(crate) fn from_backend_dfa(
		dfa: dense::DFA<Vec<u32>>,
		pattern_to_rule: Vec<LexicalRuleId>,
		start: regex_automata::util::primitives::StateID,
		nfa_memory_usage: usize,
	) -> Self {
		Self {
			dfa,
			pattern_to_rule,
			start,
			bytes_scanned: Cell::new(0),
			global_bytes_scanned: Cell::new(0),
			scan_at_calls: Cell::new(0),
			scan_global_at_calls: Cell::new(0),
			nfa_memory_usage,
		}
	}
}
