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
//!
//! A second, crate-internal capability records the bytes one selection actually read
//! — lookahead included — so that a consumer can invalidate incremental reuse
//! honestly instead of reusing a token whose selection depended on bytes it never
//! committed. It is off unless a scanner is created for it, and its records are
//! crate-visible evidence, not a public API: the design notes, the counterexample
//! that fixes the format, the limitations and the literature standing are recorded on
//! the record types below (`ReadRegion`, `LexicalRecord`, `ReadObservation`), where
//! the mechanism actually lives.

use std::cell::RefCell;

use crate::lexer::plan::GlobalScannerPlan;
use crate::lexer::recognizer::ReadRegion;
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

/// What one selection attempt answered, in lexical terms.
///
/// The variants separate the outcomes a reuse decision treats differently: an
/// emitted token, a skip the route crossed speculatively (committed together with
/// the token that follows it, or not at all), the end of input, and a failure that
/// no participating rule accepts.
///
/// `Clone` but not `Copy`: the emitted variant holds a terminal identity, which is a
/// reference-counted handle rather than a scalar, so copying a record is a cheap
/// reference bump and not a bitwise copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LexicalOutcome {
	/// A rule was selected and its terminal emitted. The terminal identity is a
	/// cheap `Arc` handle, so the record names both the authored rule and the
	/// parser-control terminal without copying a spelling. An *output* change under
	/// the same rule and the same emitted name still requires a re-scan, which is
	/// why the rule id is recorded alongside the terminal rather than reconstructed
	/// from it.
	Emit { rule: LexicalRuleId, terminal: TerminalSymbol },
	/// A winning skip rule the route crossed while searching for the next token.
	/// It is not a token, and its bytes are not committed on their own.
	Skip { rule: LexicalRuleId },
	/// The walk started at the end of the buffer.
	Eof,
	/// No rule accepted any prefix; the span is the first unmatched scalar's full
	/// byte range.
	Failure { span: TargetSpan },
}

/// One selection attempt: what it committed (if anything) and what it read.
///
/// `span` and `read` are deliberately distinct fields with distinct meanings. A
/// consumer that reads only `span` reuses on a smaller region than the selection
/// depended on, which is the defect this two-field shape exists to prevent.
///
/// # The counterexample that fixes the format
///
/// Rules `A = "a"`, `B = "b"`, `C = "c"`, `LONG = "a" "b"* "c"` over `abbb`: the
/// first token is `A` with the committed span `[0,1)`, yet selecting it required
/// reading through byte 3 — the `b` run kept `LONG` alive, and end of input is what
/// killed it. Reusing `A` because a later edit lies at or after offset 1 is wrong:
/// on `abbbc` the same prefix produces one token, `LONG [0,5)`. A consumed-prefix
/// region calls that edit outside the dependency; the recorded read region is
/// `[0,4)` with `observed_eof = true`, and does not.
///
/// # Limitations
///
/// * The region is a conservative **upper bound** on what a selection consulted, not
///   a per-byte proof of dependence — the intended contract, because an
///   over-estimate costs one extra re-scan while an under-estimate silently reuses a
///   stale token.
/// * A lexical-failure record is evidence about the bytes that walk consulted; it is
///   not a proof of impossibility for another rule set or buffer.
/// * Only the global route records. The contextual scanner's memoized walk does not:
///   a memo stop rests on a certificate proven by an *earlier* walk, so the region
///   its selection depended on is nonlocal, and the global route's stateless
///   per-token argument does not transfer. Recording there means carrying the memo
///   hits' dependencies into the record; until that exists, a memoized route must
///   re-scan rather than reuse. The deployed scanner table
///   (`crate::recognizer::scanner`) is likewise not instrumented.
/// * Records are facts, not a policy. Nothing here decides what to invalidate, keeps
///   a history across `bump`, or maps offsets between text revisions; a record
///   belongs to the buffer it names, and the consumer holds both.
///
/// # Attribution
///
/// This is the scanner route's own conservative design for incremental reuse
/// invalidation. It is **not** an implementation of any published incremental
/// lexical-analysis algorithm, and no correspondence to one has been verified in
/// this repository. Ghezzi and Mandrioli (1979, *Incremental Parsing*, ACM TOPLAS
/// 1(1)) and Wagner and Graham (1997, *General Incremental Lexical Analysis*, author
/// manuscript; 1998, *Efficient and Flexible Incremental Parsing*, ACM TOPLAS 20(5)) are
/// named as **comparative reference only** — prior work on the same problem, cited from
/// bibliographic records; none of these texts has been read against this
/// implementation, and the lexical comparison belongs to the 1997 manuscript, not the two
/// parsing papers. The stable identifiers of the two refereed papers are
/// doi:`10.1145/357062.357066` and doi:`10.1145/293677.293678`; the 1997 lexical
/// manuscript is unpublished and has none. Moving that note from
/// comparative reference to adaptation requires reading those primary sources and
/// checking their assumptions and failure modes against this implementation entry by
/// entry; until then no stronger word applies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LexicalRecord {
	/// The committed raw rule extent for an emitted or skipped selection; `None`
	/// for the end-of-input and failure observations, which have no accepted lexeme.
	pub span: Option<TargetSpan>,
	/// The bytes this record's decision depended on: what the deciding walk consulted,
	/// lookahead included, widened for a failed selection to cover the scalar whose
	/// byte range the record publishes. The invariant a reuse key relies on is that
	/// this region contains `span` whenever `span` is present.
	pub read: ReadRegion,
	/// How the attempt ended.
	pub outcome: LexicalOutcome,
}

/// The read observation of one transactional lookahead: every selection attempt the
/// route made since the last commit, in scan order.
///
/// Several attempts belong to one lookahead because winning skip rules are crossed
/// speculatively; they commit together with the token that follows them or not at
/// all, so the observation is a sequence rather than a single record, and it is
/// stable across repeated `peek` calls because the underlying scan is cached.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReadObservation {
	records: Vec<LexicalRecord>,
}

impl ReadObservation {
	/// The attempts in scan order: the winning skips crossed before the token, the
	/// selected token, and the closing end-of-input or failure observation when there
	/// is no token.
	pub(crate) fn records(&self) -> &[LexicalRecord] { &self.records }

	/// The union of the transaction's read regions: the conservative region whose
	/// bytes, or whose end-of-input observation, the pending lookahead depended on.
	///
	/// This is what a prefix-reuse decision consumes, and the consumption rule lives
	/// here because the union exists only to serve it: after an edit at offset `p`, a
	/// committed prefix may be reused only up to the first record whose read reaches
	/// past `p` (`read.end > p`) or whose observed end of input reaches it
	/// (`observed_eof && read.end == p`); from that record on, the lookahead must be
	/// recomputed. Applying it is the consumer's policy — these records stay facts — so
	/// its status is stated as such: the per-record region is a proven conservative
	/// upper bound (see [`LexicalRecord`]), while soundness under arbitrary edits is a
	/// hypothesis this repository has not yet pinned exhaustively.
	///
	/// The scan order makes the union cheap and exact as a bound: starts only advance,
	/// and a walk that observed end of input read to the end of the buffer, so the
	/// union's `end` is the buffer end whenever some attempt needed that fact. A walk
	/// that died on the buffer's final byte reaches the same offset *without* observing
	/// end of input, which is why the offset and the flag are not redundant.
	pub(crate) fn read_region(&self) -> Option<ReadRegion> {
		let first = self.records.first()?;
		Some(ReadRegion {
			start: first.read.start,
			end: self.records.iter().map(|record| record.read.end).max().unwrap_or(first.read.end),
			observed_eof: self.records.iter().any(|record| record.read.observed_eof),
		})
	}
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
/// Read-dependency recording is opt-in (`GlobalScanner::with_read_dependencies`) and
/// lives beside the scan cache rather than inside it: the cache decides *what* the
/// next token is, the observation records *what it took* to decide. Both are produced
/// by the same single uncached scan, so they cannot disagree, and both are cleared by
/// the same commit, so a committed token's transaction is never read back as the
/// pending one. The records are crate-internal evidence, not a public surface.
///
/// [`current_lexeme`]: Self::current_lexeme
/// [`current_rule`]: Self::current_rule
pub struct GlobalScanner<'source> {
	source: &'source str,
	at: usize,
	plan: &'source GlobalScannerPlan,
	cache: RefCell<Option<ScanResult>>,
	/// Whether this scanner records read dependencies. A plain field, not a flag
	/// inside the record vector, so the recording route's clearing discipline can
	/// stay a no-op on the ordinary route instead of touching a `RefCell` per token.
	track_reads: bool,
	/// The pending lookahead's read observation, valid exactly while a lookahead is
	/// pending (`cache` armed) — `bump` clears both together.
	records: RefCell<Vec<LexicalRecord>>,
}

impl<'source> GlobalScanner<'source> {
	/// Creates a scanner over `source` using a validated global plan.
	///
	/// The plan must have been validated (via `GlobalScannerPlan::build`); an
	/// unvalidated plan cannot be obtained, so a constructed scanner is safe.
	/// Read dependencies are not recorded by this constructor: recording is a separate
	/// opt-in route, and this is the ordinary deployment path with no ledger allocated.
	pub fn new(source: &'source str, plan: &'source GlobalScannerPlan) -> Self {
		Self::build(source, plan, false)
	}

	/// Creates a scanner that additionally records, for each pending lookahead, the
	/// region each selection attempt read.
	///
	/// Recognition work is unchanged: the same single walk runs per attempt and the
	/// read region is computed at the walk's stopping points, so recording adds no
	/// byte of scanning and no automaton consultation. What it adds is one record per
	/// attempt into a vector that the scan itself owns, plus the terminal handle
	/// clone — retained observation, not additional recognition. The token stream,
	/// spans, EOF and failure classification are identical to [`Self::new`].
	pub(crate) fn with_read_dependencies(
		source: &'source str,
		plan: &'source GlobalScannerPlan,
	) -> Self {
		Self::build(source, plan, true)
	}

	fn build(source: &'source str, plan: &'source GlobalScannerPlan, track_reads: bool) -> Self {
		Self {
			source,
			at: 0,
			plan,
			cache: RefCell::new(None),
			track_reads,
			records: RefCell::new(Vec::new()),
		}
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

	/// The pending lookahead's read observation, computing the lookahead if needed.
	///
	/// Empty on a scanner that was not created with
	/// [`Self::with_read_dependencies`]. Cleared by a commit, so after `bump` this
	/// describes the *next* lookahead once it has been computed, never the committed
	/// token.
	pub(crate) fn read_observation(&self) -> ReadObservation {
		self.with_scan(|_| ());
		if !self.track_reads {
			return ReadObservation::default();
		}
		ReadObservation { records: self.records.borrow().clone() }
	}

	fn with_scan<T>(&self, inspect: impl FnOnce(&ScanResult) -> T) -> T {
		let mut cache = self.cache.borrow_mut();
		if cache.is_none() {
			*cache = Some(self.scan_uncached());
		}
		inspect(cache.as_ref().expect("scan cache initialized"))
	}

	/// The single uncached scan: the speculative skip loop over winning selections.
	///
	/// When recording is enabled it also rebuilds this transaction's read
	/// observation, one record per selection attempt. The loop below is the only
	/// place the attempts exist, so recording there is the only place the regions can
	/// come from — a second walk would be a second authority over what was read.
	///
	/// The `RefCell` borrow of `records` is taken once for the whole loop rather than
	/// per attempt, and never overlaps the `cache` borrow held by [`Self::with_scan`]
	/// while this runs: the two guard different state and only the append site needs
	/// one.
	fn scan_uncached(&self) -> ScanResult {
		if self.track_reads {
			self.records.borrow_mut().clear();
		}
		// The skip loop is speculative: it advances a local `cursor`, never the
		// committed `self.at`. Only `bump` commits. Progress is guaranteed
		// because every rule is validated non-nullable, so a winning skip rule
		// always consumes at least one byte.
		let mut cursor = self.at;
		let mut records = self.track_reads.then(|| self.records.borrow_mut());
		loop {
			if cursor >= self.source.len() {
				// No byte is left to consult: the observation is the empty region at
				// the cursor plus the fact of end of input, which the walk reached
				// rather than inferred.
				if let Some(records) = records.as_deref_mut() {
					records.push(LexicalRecord {
						span: None,
						read: ReadRegion { start: cursor, end: cursor, observed_eof: true },
						outcome: LexicalOutcome::Eof,
					});
				}
				return ScanResult::Eof;
			}
			let scan =
				self.plan.recognizer().scan_global_at_read(self.source, cursor, self.plan.arbitration());
			let Some(recognition) = scan.recognition else {
				// No participating rule accepts any prefix: a structured no-match
				// covering the first unmatched Unicode scalar's full byte range, so
				// the failure span is always a valid slice boundary.
				let first = self.source[cursor..].chars().next().expect("cursor < len");
				let span = TargetSpan::new(cursor, cursor + first.len_utf8());
				// A selection that starts inside the buffer always consumes at least
				// one byte before it can decide, because zero-width acceptance is
				// refused at construction, so the walk's region is never empty here.
				// For this outcome the region is then widened to cover the span the
				// record publishes: naming the unmatched scalar means decoding it, so
				// every byte of that scalar was read by this record even though the
				// automaton died on the first of them. The widening is what keeps the
				// one ordering a caller can rely on true for every outcome kind — the
				// record's region contains the record's span — and without it an edit
				// inside a failed selection's scalar could change the reported span
				// while staying outside the recorded dependency.
				let read = ReadRegion { end: scan.read.end.max(span.end), ..scan.read };
				if let Some(records) = records.as_deref_mut() {
					records.push(LexicalRecord {
						span: Some(span),
						read,
						outcome: LexicalOutcome::Failure { span },
					});
				}
				return ScanResult::NoMatch(span);
			};
			// Length and the validated unique winner are already resolved by the
			// recognition plan; dispositions remain a scanner-policy decision.
			let winner = recognition.rule_id;
			let rule = self.plan.spec().rule(winner).expect("winner rule exists");
			match &rule.disposition {
				Disposition::Skip => {
					if let Some(records) = records.as_deref_mut() {
						records.push(LexicalRecord {
							span: Some(TargetSpan::new(cursor, recognition.end)),
							read: scan.read,
							outcome: LexicalOutcome::Skip { rule: winner },
						});
					}
					cursor = recognition.end;
				}
				Disposition::Emit(terminal) => {
					if let Some(records) = records.as_deref_mut() {
						records.push(LexicalRecord {
							span: Some(TargetSpan::new(cursor, recognition.end)),
							read: scan.read,
							outcome: LexicalOutcome::Emit { rule: winner, terminal: terminal.clone() },
						});
					}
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
			// The transaction is committed: its observation was consumed with it. A
			// failed or end-of-input `bump` commits nothing and clears nothing, so the
			// pending observation still describes the lookahead the consumer sees.
			if self.track_reads {
				self.records.get_mut().clear();
			}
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
