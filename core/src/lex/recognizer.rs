//! Derived regular-recognition artifact (`RecognizerPlan`).
//!
//! `RecognizerPlan` is the derived recognition layer: it compiles the
//! [`LexicalSpec`](crate::lex::spec::LexicalSpec)'s consuming regular languages
//! into one bounded multi-pattern recognizer (`regex-syntax` AST/HIR analysis
//! plus a bounded anchored `regex-automata` dense DFA) and exposes a
//! **participation-aware** recognition kernel.
//!
//! It is deliberately separate from the scanner *policy*. It does not assert
//! that the whole lexical specification is globally deterministic; that is the
//! `GlobalScannerPlan`'s job. This separation keeps recognition reusable by a
//! future contextual scanner plan.
//!
//! The kernel is parameterized by an explicit set of **participating lexical
//! rules** even though the first global scanner participates all rules. This
//! preserves the seam that contextual scanning is *not* "scan globally then
//! filter": an inactive rule may match farther than every active rule, so the
//! walk tests participation at each accepting endpoint.

use regex_automata::dfa::{Automaton, StartKind, dense};
use regex_automata::nfa::thompson::{Compiler, Config as ThompsonConfig, WhichCaptures};
use regex_automata::util::primitives::PatternID;
use regex_automata::{Anchored, Input, MatchKind};
use regex_syntax::ast;
use regex_syntax::hir::translate::TranslatorBuilder;
use regex_syntax::hir::{Hir, Properties};

use crate::lex::error::LexError;
use crate::lex::spec::{LexicalRuleId, LexicalSpec, Pattern};

/// Default finite resource limits for the first recognition backend.
#[derive(Clone, Debug)]
pub struct Limits {
	/// Maximum AST parsing nesting depth.
	pub regex_nesting: u32,
	/// Maximum Thompson NFA heap size in bytes.
	pub nfa_size: usize,
	/// Maximum DFA determinization-work/storage limit in bytes.
	pub determinize_size: usize,
	/// Maximum final DFA storage size in bytes.
	pub dfa_size: usize,
}

impl Default for Limits {
	fn default() -> Self {
		Self { regex_nesting: 200, nfa_size: 10 << 20, determinize_size: 20 << 20, dfa_size: 40 << 20 }
	}
}

/// Analyzed+validated pattern for one lexical rule.
struct AnalyzedRule {
	rule: LexicalRuleId,
	hir: Hir,
}

/// Outcome of scanning a prefix with the participation-aware kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recognition {
	/// Furthest accepted byte endpoint among *participating* rules.
	pub end: usize,
	/// The participating lexical rules accepting exactly at `end`.
	pub rule_ids: Vec<LexicalRuleId>,
}

/// The compiled multi-pattern recognition artifact.
#[derive(Debug)]
pub struct RecognizerPlan {
	dfa: dense::DFA<Vec<u32>>,
	/// Backend pattern position -> authored lexical rule.
	pattern_to_rule: Vec<LexicalRuleId>,
	/// Universal anchored start state, captured once at construction.
	start: regex_automata::util::primitives::StateID,
	/// The resource limits that produced this plan (for diagnostics/measurement).
	limits: Limits,
}

/// Returns true when the AST contains any non-greedy repetition.
fn ast_has_non_greedy(ast: &ast::Ast) -> bool {
	match ast {
		ast::Ast::Repetition(repetition) => !repetition.greedy || ast_has_non_greedy(&repetition.ast),
		ast::Ast::Group(group) => ast_has_non_greedy(&group.ast),
		ast::Ast::Concat(concat) => concat.asts.iter().any(ast_has_non_greedy),
		ast::Ast::Alternation(alt) => alt.asts.iter().any(ast_has_non_greedy),
		_ => false,
	}
}

/// Validates one analyzed HIR against the first-scanner language boundary.
fn validate(rule: LexicalRuleId, pattern: &Pattern, hir: &Hir) -> Result<(), LexError> {
	let props: &Properties = hir.properties();
	let rule_id = rule;
	if props.minimum_len() == Some(0) {
		return Err(LexError::Unsupported(crate::lex::error::RegexDiagnostic {
			rule: rule_id,
			message: "rule is nullable (can match the empty string); first scanner requires progress"
				.into(),
		}));
	}
	if props.minimum_len().is_none() {
		return Err(LexError::EmptyLanguage(crate::lex::error::RegexDiagnostic {
			rule: rule_id,
			message: "rule matches no strings (empty language); it is useless in a global scanner".into(),
		}));
	}
	if props.look_set().iter().next().is_some() {
		return Err(LexError::Unsupported(crate::lex::error::RegexDiagnostic {
			rule: rule_id,
			message: "look-around assertions are unsupported in the first scanner".into(),
		}));
	}
	if !props.is_utf8() {
		return Err(LexError::Unsupported(crate::lex::error::RegexDiagnostic {
			rule: rule_id,
			message: "pattern can match invalid UTF-8; first scanner consumes &str".into(),
		}));
	}
	if let Pattern::Regex(regex) = pattern {
		let parsed =
			regex_syntax::ast::parse::ParserBuilder::new().build().parse(regex).map_err(|error| {
				LexError::RegexParse { rule: rule_id, pattern: regex.clone(), detail: error.to_string() }
			})?;
		if ast_has_non_greedy(&parsed) {
			return Err(LexError::Unsupported(crate::lex::error::RegexDiagnostic {
				rule: rule_id,
				message: "non-greedy repetition is unsupported in the first scanner".into(),
			}));
		}
	}
	Ok(())
}

impl RecognizerPlan {
	/// Compiles every lexical rule's pattern into one bounded recognizer.
	///
	/// Rule order in the spec becomes backend `PatternID` order. An explicit
	/// `pattern_to_rule` mapping is retained so backend coordinates are never
	/// treated as authored lexical identity.
	pub fn compile(spec: &LexicalSpec, limits: &Limits) -> Result<Self, LexError> {
		if spec.rules().is_empty() {
			return Err(LexError::Unsupported(crate::lex::error::RegexDiagnostic {
				rule: LexicalRuleId(0),
				message: "lexical specification contains no rules".into(),
			}));
		}

		let mut analyzed = Vec::with_capacity(spec.rules().len());
		for rule in spec.rules() {
			let hir = match &rule.pattern {
				Pattern::Literal(literal) => Hir::literal(literal.as_bytes().to_vec()),
				Pattern::Regex(regex) => {
					let parsed = regex_syntax::ast::parse::ParserBuilder::new()
						.nest_limit(limits.regex_nesting)
						.build()
						.parse(regex)
						.map_err(|error| LexError::RegexParse {
							rule: rule.id,
							pattern: regex.clone(),
							detail: error.to_string(),
						})?;
					if ast_has_non_greedy(&parsed) {
						return Err(LexError::Unsupported(crate::lex::error::RegexDiagnostic {
							rule: rule.id,
							message: "non-greedy repetition is unsupported in the first scanner".into(),
						}));
					}
					TranslatorBuilder::new().build().translate(regex, &parsed).map_err(|error| {
						LexError::RegexParse {
							rule: rule.id,
							pattern: regex.clone(),
							detail: error.to_string(),
						}
					})?
				}
			};
			validate(rule.id, &rule.pattern, &hir)?;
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
			.map_err(|error| {
				LexError::ResourceLimit(crate::lex::error::RegexDiagnostic {
					rule: LexicalRuleId(0),
					message: format!("NFA construction failed: {error}"),
				})
			})?;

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
			.map_err(|error| {
				LexError::ResourceLimit(crate::lex::error::RegexDiagnostic {
					rule: LexicalRuleId(0),
					message: format!("DFA construction failed: {error}"),
				})
			})?;

		let start =
			dfa.start_state_forward(&Input::new(&[]).anchored(Anchored::Yes)).map_err(|error| {
				LexError::ResourceLimit(crate::lex::error::RegexDiagnostic {
					rule: LexicalRuleId(0),
					message: format!("DFA start-state resolution failed: {error}"),
				})
			})?;

		let pattern_to_rule = analyzed.into_iter().map(|a| a.rule).collect();
		Ok(Self { dfa, pattern_to_rule, start, limits: limits.clone() })
	}

	/// The configured resource limits.
	pub fn limits(&self) -> &Limits { &self.limits }

	/// Number of authored lexical rules (== backend pattern count).
	pub fn rule_count(&self) -> usize { self.pattern_to_rule.len() }

	/// Backend DFA memory usage in bytes (measurement evidence).
	pub fn dfa_memory_usage(&self) -> usize { self.dfa.memory_usage() }

	/// Backend `PatternID` -> authored `LexicalRuleId` mapping.
	pub fn pattern_to_rule(&self) -> &[LexicalRuleId] { &self.pattern_to_rule }

	/// Maps a backend pattern position to its authored rule id.
	pub fn rule_of_pattern(&self, pattern: PatternID) -> LexicalRuleId {
		self.pattern_to_rule[pattern.as_usize()]
	}

	/// The compiled DFA (used by plan validation and the scanner runtime).
	pub(crate) fn dfa(&self) -> &dense::DFA<Vec<u32>> { &self.dfa }

	/// The universal anchored start state.
	pub(crate) fn start_state(&self) -> regex_automata::util::primitives::StateID { self.start }

	/// Participation-aware recognition from `offset`.
	///
	/// Walks source bytes from `offset`, recording the furthest accepting
	/// endpoint among the participating rules. Returns `None` when no
	/// participating rule accepts any prefix.
	pub fn scan_at(
		&self,
		source: &str,
		offset: usize,
		participating: &[LexicalRuleId],
	) -> Option<Recognition> {
		let bytes = source.as_bytes();
		let mut state = self.start;
		let mut best: Option<(usize, Vec<LexicalRuleId>)> = None;
		for (i, &byte) in bytes[offset..].iter().enumerate() {
			state = self.dfa.next_state(state, byte);
			if self.dfa.is_match_state(state) {
				// Matches are delayed by one byte: the state reached after
				// consuming the byte at absolute index `offset + i` reports a
				// match ending at that same absolute offset. With MatchKind::All
				// every match endpoint along the walk is reported, so we retain
				// the furthest participating endpoint.
				let end = offset + i;
				let rules = self.collect_participating(state, participating);
				if !rules.is_empty() {
					best = Some((end, rules));
				}
			}
			// A dead state can never lead to any further match (including via
			// EOI), so walking the rest of the input would be wasted work. This
			// makes repeated per-token scans linear instead of quadratic. The
			// single-token-at-EOF case is unaffected: that state is not dead
			// because EOI still confirms the delayed match.
			if self.dfa.is_dead_state(state) {
				break;
			}
		}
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
	pub fn compile_default(spec: &LexicalSpec) -> Result<Self, LexError> {
		Self::compile(spec, &Limits::default())
	}
}
