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

use crate::lexer::plan::GlobalScannerPlan;
use crate::lexer::spec::{Disposition, LexicalRuleId};
use crate::pilot::token::{TargetSpan, TerminalSymbol};
use crate::pilot::types::{NoTokenCause, TokenSource};

#[derive(Clone, Debug)]
enum ScanResult {
	// Cache rule identity and extent; project the parser terminal from the plan
	// only when `peek` must return it, rather than duplicating its owned spelling.
	Token(TargetSpan, LexicalRuleId),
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
	cache: RefCell<Option<ScanResult>>,
}

impl<'source> GlobalScanner<'source> {
	/// Creates a scanner over `source` using a validated global plan.
	///
	/// The plan must have been validated (via `GlobalScannerPlan::build`); an
	/// unvalidated plan cannot be obtained, so a constructed scanner is safe.
	pub fn new(source: &'source str, plan: &'source GlobalScannerPlan) -> Self {
		Self { source, at: 0, plan, cache: RefCell::new(None) }
	}

	/// Current committed byte offset. Lookahead and lexical failure do not move it.
	pub fn offset(&self) -> usize { self.at }

	/// Exact source spelling of the current token, if `peek` would return one.
	pub fn current_lexeme(&self) -> Option<&'source str> {
		self.with_scan(|result| match result {
			ScanResult::Token(span, _) => Some(&self.source[span.start..span.end]),
			ScanResult::Eof | ScanResult::NoMatch(_) => None,
		})
	}

	/// The authored lexical rule that produced the current token, if any.
	pub fn current_rule(&self) -> Option<LexicalRuleId> {
		self.with_scan(|result| match result {
			ScanResult::Token(_, rule) => Some(*rule),
			ScanResult::Eof | ScanResult::NoMatch(_) => None,
		})
	}

	fn with_scan<T>(&self, inspect: impl FnOnce(&ScanResult) -> T) -> T {
		let mut cache = self.cache.borrow_mut();
		if cache.is_none() {
			*cache = Some(self.scan_uncached());
		}
		inspect(cache.as_ref().expect("scan cache initialized"))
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
				self.plan.recognizer().scan_global_at(self.source, cursor, self.plan.arbitration())
			else {
				// No participating rule accepts any prefix: a structured no-match
				// covering the first unmatched Unicode scalar's full byte range,
				// so the failure span is always a valid slice boundary.
				let first = self.source[cursor..].chars().next().expect("cursor < len");
				return ScanResult::NoMatch(TargetSpan::new(cursor, cursor + first.len_utf8()));
			};
			// Length and the validated unique winner are already resolved by the
			// recognition plan; dispositions remain a scanner-policy decision.
			let winner = recognition.rule_id;
			let rule = self.plan.spec().rule(winner).expect("winner rule exists");
			match &rule.disposition {
				Disposition::Skip => cursor = recognition.end,
				Disposition::Emit(_) => {
					return ScanResult::Token(TargetSpan::new(cursor, recognition.end), winner);
				}
			}
		}
	}
}

impl TokenSource for GlobalScanner<'_> {
	fn peek(&self) -> Option<TerminalSymbol> {
		self.with_scan(|result| match result {
			ScanResult::Token(_, rule_id) => {
				let rule = self.plan.spec().rule(*rule_id).expect("cached rule id exists");
				match &rule.disposition {
					Disposition::Emit(symbol) => Some(symbol.clone()),
					Disposition::Skip => unreachable!("skipped rules are not exposed as tokens"),
				}
			}
			ScanResult::Eof | ScanResult::NoMatch(_) => None,
		})
	}

	fn bump(&mut self) {
		let end = self.with_scan(|result| match result {
			ScanResult::Token(span, _) => Some(span.end),
			ScanResult::Eof | ScanResult::NoMatch(_) => None,
		});
		if let Some(end) = end {
			self.at = end;
			*self.cache.get_mut() = None;
		}
	}

	fn token_span(&self) -> Option<TargetSpan> {
		self.with_scan(|result| match result {
			ScanResult::Token(span, _) => Some(*span),
			ScanResult::Eof | ScanResult::NoMatch(_) => None,
		})
	}

	fn eof_location(&self) -> Option<TargetSpan> { Some(TargetSpan::point(self.source.len())) }

	fn no_token_cause(&self) -> NoTokenCause {
		self.with_scan(|result| match result {
			ScanResult::NoMatch(span) => NoTokenCause::LexicalFailure { span: Some(*span) },
			// When a token is present, absence classification is irrelevant and
			// is reported as EndOfInput (mirroring the handwritten lexers).
			ScanResult::Eof | ScanResult::Token(_, _) => NoTokenCause::EndOfInput,
		})
	}
}
