//! Transactional scanner runtime for a [`ContextualScannerPlan`].
//!
//! This layer returns proposals and exact byte spans without implementing the
//! parser's `TokenSource` protocol or choosing a context from parser state. A
//! request is pure lookahead; its proposal binds the plan, scanner, context,
//! selected rule/span, and origin cursor. Commit accepts only a proposal whose
//! origin equals the current cursor and advances to its saved endpoint without
//! rescanning. Foreign and stale proposals are typed errors. This explicit
//! scanner API is not parser integration or a PSLR implementation; see the
//! six-layer public boundary in `ARCHITECTURE.md#contextual-scanning-and-acquisition-boundaries`.

use std::error::Error;
use std::fmt;
use std::sync::Arc;

use super::contextual::{ContextHandle, ContextId, ContextualPlanError, ContextualScannerPlan};
use super::plan::undominated;
use super::spec::{Disposition, LexicalRuleId};
use super::suffix_memo::ContextualSuffixMemo;
use crate::pilot::token::TerminalSymbol;

/// Half-open byte range `[start, end)` into the scanner's UTF-8 source.
///
/// Spans produced by the scanner have UTF-8 character boundaries at both ends;
/// the offsets are bytes, not Unicode scalar indices or terminal identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LexicalSpan {
	/// Inclusive start byte offset.
	pub start: usize,
	/// Exclusive end byte offset.
	pub end: usize,
}

impl LexicalSpan {
	/// True when the byte range has no extent.
	pub fn is_empty(self) -> bool { self.start == self.end }
}

/// A lexical failure at the first unmatched Unicode scalar after any speculative
/// skip rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextualLexicalFailure {
	/// The unmatched scalar's complete UTF-8 byte range.
	pub span: LexicalSpan,
}

/// A selected emit-rule proposal awaiting an explicit commit.
///
/// Rule identity and emitted terminal identity are separate: two authored rules
/// may produce equal terminal symbols while remaining observably distinct here.
/// The proposal is opaque and bound to the scanner, plan, context, and origin
/// cursor passed to the request that produced it. Commit is valid only when that
/// origin cursor equals the scanner's current committed offset.
#[derive(Debug)]
pub struct TokenProposal {
	scanner_identity: Arc<()>,
	plan_identity: Arc<()>,
	requested_at: usize,
	context: ContextId,
	span: LexicalSpan,
	rule: LexicalRuleId,
	terminal: TerminalSymbol,
}

impl TokenProposal {
	/// The origin/requested byte cursor used to produce this proposal.
	///
	/// A request may inspect a valid cursor other than the scanner's current
	/// offset, but commit accepts this proposal only when these offsets are equal.
	pub fn requested_at(&self) -> usize { self.requested_at }

	/// The context under which this rule was selected.
	pub fn context(&self) -> ContextId { self.context }

	/// The selected authored lexical-rule identity.
	pub fn rule(&self) -> LexicalRuleId { self.rule }

	/// The emitted terminal identity, distinct from [`Self::rule`].
	pub fn terminal(&self) -> &TerminalSymbol { &self.terminal }

	/// The emitted token's exact source byte span (excluding preceding skips).
	pub fn span(&self) -> LexicalSpan { self.span }
}

/// Pure request result: a selected token proposal, physical EOF, or lexical
/// failure. EOF and failure are distinct and neither is implicitly committed.
#[derive(Debug)]
pub enum ContextualRequest {
	/// An emitted rule was selected; the caller decides whether to commit it.
	Token(TokenProposal),
	/// The remaining source contains no token (possibly after speculative skips).
	Eof,
	/// No participating rule matched at the first non-skipped scalar.
	Failure(ContextualLexicalFailure),
}

/// An error in request/commit protocol or an invariant already guaranteed by a
/// successfully validated contextual plan.
#[derive(Debug)]
pub enum ContextualScanError {
	/// The supplied context handle was invalid for the scanner's plan.
	Plan(ContextualPlanError),
	/// The requested byte offset is past the source or not a UTF-8 boundary.
	InvalidCursor { cursor: usize, source_len: usize },
	/// A recognizer match did not make positive byte progress.
	NonPositiveMatch { start: usize, end: usize },
	/// A purported match or proposal span is outside the source or splits UTF-8.
	InvalidSpan { span: LexicalSpan, source_len: usize },
	/// Static validation and runtime arbitration unexpectedly disagree.
	UnexpectedConflict {
		context: ContextId,
		candidates: Vec<LexicalRuleId>,
		undominated: Vec<LexicalRuleId>,
	},
	/// A proposal was produced by a different scanner instance.
	ForeignScannerProposal,
	/// A proposal's plan identity does not match this scanner's plan.
	ForeignPlanProposal,
	/// A suffix memo was created by a different scanner instance. Suffix facts
	/// are certificates relative to one fixed source, so a memo never migrates
	/// between scanners.
	ForeignSuffixMemo,
	/// The proposal's origin/requested cursor differs from this scanner's current
	/// committed offset. Commit requires exact cursor equality.
	StaleProposal { scanner_cursor: usize, proposal_cursor: usize },
}

impl fmt::Display for ContextualScanError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Plan(error) => write!(f, "contextual scan request rejected: {error}"),
			Self::InvalidCursor { cursor, source_len } => {
				write!(f, "cursor {cursor} is not a UTF-8 boundary within source length {source_len}")
			}
			Self::NonPositiveMatch { start, end } => {
				write!(f, "contextual match made no positive progress: {start}..{end}")
			}
			Self::InvalidSpan { span, source_len } => write!(
				f,
				"contextual span {}..{} is not a UTF-8 range within source length {source_len}",
				span.start, span.end
			),
			Self::UnexpectedConflict { context, candidates, undominated } => write!(
				f,
				"validated context {context:?} became ambiguous for {candidates:?}; undominated {undominated:?}"
			),
			Self::ForeignScannerProposal => {
				write!(f, "token proposal belongs to a different scanner instance")
			}
			Self::ForeignPlanProposal => {
				write!(f, "token proposal belongs to a different contextual plan")
			}
			Self::ForeignSuffixMemo => {
				write!(f, "suffix memo belongs to a different scanner instance")
			}
			Self::StaleProposal { scanner_cursor, proposal_cursor } => write!(
				f,
				"token proposal was requested at byte {proposal_cursor}, but scanner is at {scanner_cursor}"
			),
		}
	}
}

impl Error for ContextualScanError {
	fn source(&self) -> Option<&(dyn Error + 'static)> {
		match self {
			Self::Plan(error) => Some(error),
			_ => None,
		}
	}
}

/// A transactional scanner over one UTF-8 source and one validated contextual
/// plan.
///
/// The scanner has no current context and no result cache. Each request
/// receives an explicit admitted context, and a proposal records the winner
/// and endpoint selected under that context. Requesting under another context
/// at the same offset therefore performs fresh participation-aware recognition
/// rather than reusing a stale winner.
///
/// [`Self::request_with`] additionally accepts a caller-owned
/// [`ContextualSuffixMemo`] that reuses proven-negative suffix facts (which
/// continuations cannot lead to acceptance) across restarts. That is a
/// semantics-preserving accelerator: winners, maximal extents, dominance, skip
/// semantics, and EOF behavior are re-derived per request exactly as
/// [`Self::request`] derives them. The scanner itself stays immutable and
/// cache-free; a memo stores no arbitration outcome.
pub struct ContextualScanner<'source, 'plan> {
	source: &'source str,
	plan: &'plan ContextualScannerPlan,
	cursor: usize,
	scanner_identity: Arc<()>,
}

impl<'source, 'plan> ContextualScanner<'source, 'plan> {
	/// Creates a scanner at byte offset zero over `source`.
	pub fn new(source: &'source str, plan: &'plan ContextualScannerPlan) -> Self {
		Self { source, plan, cursor: 0, scanner_identity: Arc::new(()) }
	}

	/// Current committed byte cursor. Lookahead, EOF, and failure do not move it.
	pub fn offset(&self) -> usize { self.cursor }

	/// Creates caller-owned negative-fact scratch for [`Self::request_with`].
	///
	/// One memo is bound to this scanner instance (and therefore to its fixed
	/// source) by provenance, and accumulates suffix facts for the lifetime of
	/// one input. The intended use is to reuse a single memo across the
	/// restarts of one forward tokenization, so repeated requests do not
	/// re-derive positions an earlier sound walk already proved unaccepting.
	/// A memo created by a different scanner instance is rejected by
	/// [`Self::request_with`] with [`ContextualScanError::ForeignSuffixMemo`].
	pub fn suffix_memo(&self) -> ContextualSuffixMemo {
		ContextualSuffixMemo::new(
			Arc::clone(&self.scanner_identity),
			self.plan.recognizer().rule_count(),
		)
	}

	/// Creates caller-owned negative-fact scratch with explicit storage budgets.
	///
	/// This is [`Self::suffix_memo`] with a memory ceiling: `trail_limit` caps the
	/// scratch trail one walk may build and `entry_limit` caps the number of
	/// retained fact entries (both logical-entry counts, not HashMap capacity;
	/// [`usize::MAX`] disables a budget). Recognition is identical to an unbounded
	/// memo — recording fewer certificates is monotone-safe — but a budget reached
	/// on an adversarial run forfeits some amortization and can let the
	/// re-derivation cost the memo exists to avoid return. Use it when processing
	/// input of untrusted or unbounded length where the memo's memory must stay
	/// bounded; prefer the unbounded [`Self::suffix_memo`] for ordinary workloads,
	/// which keeps the full amortization.
	///
	/// A zero `entry_limit` retains no facts (the memo still runs but
	/// amortizes nothing); a zero `trail_limit` disables memoization outright.
	pub fn suffix_memo_with_budget(
		&self,
		trail_limit: usize,
		entry_limit: usize,
	) -> ContextualSuffixMemo {
		ContextualSuffixMemo::with_limits(
			Arc::clone(&self.scanner_identity),
			self.plan.recognizer().rule_count(),
			trail_limit,
			entry_limit,
		)
	}

	/// Requests a token/EOF/failure under `context` at the explicit byte `cursor`.
	///
	/// The request does not mutate scanner state. It validates that the cursor is
	/// within `source` and on a UTF-8 boundary, then repeatedly selects in the
	/// same context while treating winning skip rules as speculative. A lexical
	/// failure after skips reports the unmatched scalar but leaves the committed
	/// cursor unchanged. The returned proposal records `cursor` as its origin and
	/// can be committed only if it equals the scanner's current committed offset;
	/// requests at other valid offsets are lookahead only. Invalid/foreign
	/// contexts and invalid cursors are errors.
	///
	/// No offset-only cache is used: participation can change both the winning
	/// rule and its maximal extent at the same byte position.
	pub fn request(
		&self,
		context: &ContextHandle,
		cursor: usize,
	) -> Result<ContextualRequest, ContextualScanError> {
		self.request_inner(context, cursor, None)
	}

	/// Like [`Self::request`], but recognition reuses the negative suffix facts
	/// held by `memo`.
	///
	/// The semantics are identical to [`Self::request`]: same context
	/// resolution, same speculative skip loop, same maximal munch, same direct
	/// dominance at the selected endpoint, same EOF/failure behavior, same
	/// proposal binding. The memo only accelerates participation-aware
	/// recognition by proving that certain rules cannot accept at positions an
	/// earlier sound walk already proved unaccepting; it never stores or reuses
	/// winners, extents, or arbitration outcomes, and facts negative under one
	/// participation set are never reinterpreted under another (see the
	/// `suffix_memo` module documentation for the certificate argument).
	///
	/// `memo` must have been created by this scanner instance via
	/// [`Self::suffix_memo`]; otherwise this is
	/// [`ContextualScanError::ForeignSuffixMemo`]. The memo is caller-owned
	/// mutable scratch: the scanner stays immutable, and the request mutates no
	/// scanner state.
	pub fn request_with(
		&self,
		context: &ContextHandle,
		cursor: usize,
		memo: &mut ContextualSuffixMemo,
	) -> Result<ContextualRequest, ContextualScanError> {
		if !Arc::ptr_eq(&self.scanner_identity, memo.identity()) {
			return Err(ContextualScanError::ForeignSuffixMemo);
		}
		self.request_inner(context, cursor, Some(memo))
	}

	fn request_inner(
		&self,
		context: &ContextHandle,
		cursor: usize,
		mut memo: Option<&mut ContextualSuffixMemo>,
	) -> Result<ContextualRequest, ContextualScanError> {
		let (context_id, participating) =
			self.plan.resolve_context(context).map_err(ContextualScanError::Plan)?;
		if cursor > self.source.len() || !self.source.is_char_boundary(cursor) {
			return Err(ContextualScanError::InvalidCursor { cursor, source_len: self.source.len() });
		}

		// `scan_cursor` may pass through any number of selected skip rules, but
		// remains local to this request. The one resolved context is held constant
		// throughout the speculative loop and no skipped prefix commits on EOF or
		// lexical failure.
		let mut scan_cursor = cursor;
		loop {
			if scan_cursor == self.source.len() {
				return Ok(ContextualRequest::Eof);
			}
			let recognition = if let Some(m) = memo.as_mut() {
				self.plan.recognizer().scan_at_memoized(self.source, scan_cursor, participating, m)
			} else {
				self.plan.recognizer().scan_at(self.source, scan_cursor, participating)
			};
			let Some(recognition) = recognition else {
				let first = self.source[scan_cursor..].chars().next().expect("cursor is before EOF");
				return Ok(ContextualRequest::Failure(ContextualLexicalFailure {
					span: LexicalSpan { start: scan_cursor, end: scan_cursor + first.len_utf8() },
				}));
			};

			if recognition.end <= scan_cursor {
				return Err(ContextualScanError::NonPositiveMatch {
					start: scan_cursor,
					end: recognition.end,
				});
			}
			let span = LexicalSpan { start: scan_cursor, end: recognition.end };
			if recognition.end > self.source.len() || !self.source.is_char_boundary(recognition.end) {
				return Err(ContextualScanError::InvalidSpan { span, source_len: self.source.len() });
			}

			// Participation-aware recognition has already chosen the greatest
			// accepted endpoint for this context. Apply direct dominance only to
			// candidates at that endpoint; filtering a global winner first would be
			// incorrect when this context changes the maximal extent.
			let winners = undominated(&recognition.rule_ids, self.plan.spec());
			if winners.len() != 1 {
				return Err(ContextualScanError::UnexpectedConflict {
					context: context_id,
					candidates: recognition.rule_ids,
					undominated: winners,
				});
			}
			let winner = winners[0];
			let rule = self.plan.spec().rule(winner).expect("validated winner rule exists");
			match &rule.disposition {
				Disposition::Skip => scan_cursor = recognition.end,
				Disposition::Emit(terminal) => {
					return Ok(ContextualRequest::Token(TokenProposal {
						scanner_identity: Arc::clone(&self.scanner_identity),
						plan_identity: Arc::clone(self.plan.identity()),
						requested_at: cursor,
						context: context_id,
						span,
						rule: winner,
						terminal: terminal.clone(),
					}));
				}
			}
		}
	}

	/// Pure lookahead at the current committed cursor. Repeated calls are
	/// idempotent and do not cache results across contexts.
	pub fn peek(&self, context: &ContextHandle) -> Result<ContextualRequest, ContextualScanError> {
		self.request(context, self.cursor)
	}

	/// Pure lookahead at the current committed cursor, reusing the negative
	/// suffix facts held by `memo`. Same contract as [`Self::peek`], plus the
	/// [`Self::request_with`] memo-provenance requirement.
	pub fn peek_with(
		&self,
		context: &ContextHandle,
		memo: &mut ContextualSuffixMemo,
	) -> Result<ContextualRequest, ContextualScanError> {
		self.request_with(context, self.cursor, memo)
	}

	/// Commits exactly the selected proposal, advancing through its preceding
	/// speculative skips and emitted span without re-running recognition.
	///
	/// A proposal from another scanner/plan or from an older cursor is rejected;
	/// successful commit advances to the proposal's recorded end. EOF and lexical
	/// failure have no proposal and therefore cannot mutate the cursor.
	pub fn commit(&mut self, proposal: TokenProposal) -> Result<(), ContextualScanError> {
		if !Arc::ptr_eq(&self.scanner_identity, &proposal.scanner_identity) {
			return Err(ContextualScanError::ForeignScannerProposal);
		}
		if !Arc::ptr_eq(self.plan.identity(), &proposal.plan_identity) {
			return Err(ContextualScanError::ForeignPlanProposal);
		}
		if proposal.requested_at != self.cursor {
			return Err(ContextualScanError::StaleProposal {
				scanner_cursor: self.cursor,
				proposal_cursor: proposal.requested_at,
			});
		}
		if proposal.span.start < proposal.requested_at
			|| proposal.span.end <= proposal.span.start
			|| proposal.span.end > self.source.len()
			|| !self.source.is_char_boundary(proposal.span.start)
			|| !self.source.is_char_boundary(proposal.span.end)
		{
			return Err(ContextualScanError::InvalidSpan {
				span: proposal.span,
				source_len: self.source.len(),
			});
		}
		self.cursor = proposal.span.end;
		Ok(())
	}
}
