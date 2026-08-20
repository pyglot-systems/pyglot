//! Runtime global scanner ([`GlobalScanner`]) and its parser adapter.
//!
//! [`GlobalScanner`] instantiates a validated [`GlobalScannerPlan`] over one
//! UTF-8 `&str` target. It provides:
//!
//! - byte-accurate [`TargetSpan`]s;
//! - a skip loop (skip rules participate normally in selection, then consume);
//! - an exact EOF versus structured no-match distinction;
//! - transactional lookahead/commit semantics (`peek` does not commit; `bump`
//!   does);
//! - an adapter to the current parser [`TokenSource`] protocol.
//!
//! The committed state is the byte cursor. Scanning may speculatively cross any
//! number of winning skip rules before the next emitted token, but none of that
//! is committed until `bump`.

use std::cell::RefCell;

use crate::lex::plan::{GlobalScannerPlan, select_winner};
use crate::lex::spec::{Disposition, LexicalRuleId};
use crate::pilot::token::{TargetSpan, TerminalSymbol};
use crate::pilot::types::{NoTokenCause, TokenSource};

#[derive(Clone, Debug)]
enum ScanResult {
	Token(TerminalSymbol, TargetSpan, LexicalRuleId),
	Eof,
	NoMatch(TargetSpan),
}

/// A transactional global scanner over one target-input buffer.
///
/// The scanner exposes parser-control terminal identity plus exact spans, and —
/// as **evidence only** — the exact source lexeme ([`current_lexeme`]) and the
/// selected authored rule ([`current_rule`]). It deliberately does **not** carry
/// language-specific decoded values (e.g. grammar-source identifier text or
/// decoded string contents, or JSON's decoded UTF-16 units): those are derived
/// downstream from the original source plus each token's span at the language
/// layer, keeping the generic scanner value-free and parser control unchanged.
/// A caller that wants such values must reconstruct them from `source`/`span`.
///
/// [`current_lexeme`]: Self::current_lexeme
/// [`current_rule`]: Self::current_rule
pub struct GlobalScanner<'source> {
	source: &'source str,
	at: usize,
	plan: &'source GlobalScannerPlan,
	participating: Vec<LexicalRuleId>,
	cache: RefCell<Option<ScanResult>>,
}

impl<'source> GlobalScanner<'source> {
	/// Creates a scanner over `source` using a validated global plan.
	///
	/// The plan must have been validated (via `GlobalScannerPlan::build`); an
	/// unvalidated plan cannot be obtained, so a constructed scanner is safe.
	pub fn new(source: &'source str, plan: &'source GlobalScannerPlan) -> Self {
		Self { source, at: 0, plan, participating: plan.all_rule_ids(), cache: RefCell::new(None) }
	}

	/// Current committed byte offset. Lookahead and lexical failure do not move it.
	pub fn offset(&self) -> usize { self.at }

	/// Exact source spelling of the current token, if `peek` would return one.
	pub fn current_lexeme(&self) -> Option<&'source str> {
		match self.scan() {
			ScanResult::Token(_, span, _) => Some(&self.source[span.start..span.end]),
			ScanResult::Eof | ScanResult::NoMatch(_) => None,
		}
	}

	/// The authored lexical rule that produced the current token, if any.
	pub fn current_rule(&self) -> Option<LexicalRuleId> {
		match self.scan() {
			ScanResult::Token(_, _, rule) => Some(rule),
			ScanResult::Eof | ScanResult::NoMatch(_) => None,
		}
	}

	fn scan(&self) -> ScanResult {
		if let Some(cached) = self.cache.borrow().as_ref() {
			return cached.clone();
		}
		let result = self.scan_uncached();
		*self.cache.borrow_mut() = Some(result.clone());
		result
	}

	fn scan_uncached(&self) -> ScanResult {
		// The skip loop is speculative: it advances a local `cursor`, never the
		// committed `self.at`. Only `bump` commits. Progress is guaranteed
		// because every rule is validated non-nullable, so a winning skip rule
		// always consumes at least one byte.
		let mut cursor = self.at;
		loop {
			if cursor >= self.source.len() {
				return ScanResult::Eof;
			}
			let Some(recognition) =
				self.plan.recognizer().scan_at(self.source, cursor, &self.participating)
			else {
				// No participating rule accepts any prefix: a structured no-match
				// covering the first unmatched Unicode scalar's full byte range,
				// so the failure span is always a valid slice boundary.
				let first = self.source[cursor..].chars().next().expect("cursor < len");
				return ScanResult::NoMatch(TargetSpan::new(cursor, cursor + first.len_utf8()));
			};
			// Length is decided inside scan_at (the furthest endpoint); here we
			// arbitrate among the rules accepting at that endpoint. A validated
			// plan selects exactly one.
			let winner = select_winner(&recognition.rule_ids, self.plan.spec());
			let rule = self.plan.spec().rule(winner).expect("winner rule exists");
			match &rule.disposition {
				Disposition::Skip => cursor = recognition.end,
				Disposition::Emit(terminal) => {
					return ScanResult::Token(
						terminal.clone(),
						TargetSpan::new(cursor, recognition.end),
						winner,
					);
				}
			}
		}
	}
}

impl TokenSource for GlobalScanner<'_> {
	fn peek(&self) -> Option<TerminalSymbol> {
		match self.scan() {
			ScanResult::Token(symbol, _, _) => Some(symbol),
			ScanResult::Eof | ScanResult::NoMatch(_) => None,
		}
	}

	fn bump(&mut self) {
		if let ScanResult::Token(_, span, _) = self.scan() {
			self.at = span.end;
			*self.cache.get_mut() = None;
		}
	}

	fn token_span(&self) -> Option<TargetSpan> {
		match self.scan() {
			ScanResult::Token(_, span, _) => Some(span),
			ScanResult::Eof | ScanResult::NoMatch(_) => None,
		}
	}

	fn eof_location(&self) -> Option<TargetSpan> { Some(TargetSpan::point(self.source.len())) }

	fn no_token_cause(&self) -> NoTokenCause {
		match self.scan() {
			ScanResult::NoMatch(span) => NoTokenCause::LexicalFailure { span: Some(span) },
			// When a token is present, absence classification is irrelevant and
			// is reported as EndOfInput (mirroring the handwritten lexers).
			ScanResult::Eof | ScanResult::Token(_, _, _) => NoTokenCause::EndOfInput,
		}
	}
}
