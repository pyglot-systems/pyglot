//! Negative suffix-fact memoization for participation-aware recognition.
//!
//! # The problem
//!
//! Contextual scanning repeatedly re-derives the same fact: from a known
//! committed offset, which token continuations *cannot* lead to a valid
//! acceptance. On inputs with long inactive prefixes (e.g. a run of a single
//! byte that no active rule can extend), every forward token request restarts
//! the anchored walk from its own cursor and re-walks the tail, so a forward
//! tokenization of `n` bytes can cost `O(n^2)` endpoint inspections even
//! though the recognizer's future behavior is identical across restarts.
//!
//! # What a suffix fact is
//!
//! A *suffix fact* is a negative fact about **recognizer reachability and
//! rule-specific future acceptance** — never about the arbitration winner
//! under a particular lexical context. It is keyed by
//! `(state, offset)`, where `state` is the anchored-DFA state reached just
//! *before* consuming the byte at absolute source offset `offset`, and its
//! value is a set of lexical rules proven **not** to accept any endpoint at or
//! after `offset` on any walk that starts in `state` at `offset`:
//!
//! ```text
//! N[(q, i)] ⊆ { r : no participating match of r exists at any endpoint >= i
//!                     on the walk from (q, i) }
//! ```
//!
//! The fact is a *lower bound* on the true dead set `D(q, i)`: it is only ever
//! extended by proofs, never weakened, so a recorded fact stays true for every
//! later query.
//!
//! # Why the key is context-free, and how cross-context reuse stays sound
//!
//! The key deliberately carries no context identity. Reuse across different
//! lexical contexts is allowed only through **downward closure on the negative
//! set**: a walk with participation set `P'` may stop at a recorded key only
//! when `P' ⊆ N[(q, i)]`, i.e. every rule of `P'` is individually proven dead
//! there. A fact that is negative under one participation set is never
//! reinterpreted as positive — or as a winner, a loser, or an extent — under
//! another; it only says "these specific rules cannot accept here", which is a
//! property of the recognizer's languages, not of any one context's
//! arbitration. Masks therefore accumulate across walks
//! (`N[(q, i)] |= P`), and a query hits only when its whole mask is covered.
//!
//! # Delayed-match observation
//!
//! The combined recognizer reports matches **delayed by one byte**: the state
//! reached after consuming the byte at absolute index `e` reports the matches
//! whose exclusive endpoint is `e` (the endpoint equal to the just-consumed
//! index, deliberately *not* `e + 1`). Physical end-of-input is confirmed by
//! the mandatory EOI transition, reporting endpoint `source.len()`. A memo key
//! `(q, i)` therefore certifies "no endpoint `>= i`" while the walk's own
//! inspections cover the endpoints strictly before the next key, one byte at a
//! time; the two together tile the whole suffix exactly once each.
//!
//! # Sound-stop certificates
//!
//! During a walk, every endpoint that fails to produce a participating match
//! pushes its `(state, offset)` key onto a *trail*. The trail becomes recorded
//! facts only when the walk stops **soundly**, because only then is the
//! certificate "no participating acceptance at or after this key's offset"
//! complete:
//!
//! - **Physical EOF** — no endpoint exists beyond the buffer.
//! - **Dead state** — no later byte or EOI transition can produce any match.
//! - **Memo hit** — the hit key's own recorded certificate covers all
//!   endpoints `>=` the hit offset, and this walk itself inspected every
//!   endpoint before it (that is why the trail entries were never cleared).
//!   A cache stop is a sound stop, but it is *not* EOF: the walk must not run
//!   the physical-EOF output handling after a hit.
//!
//! Any participating match found during the walk clears the trail: matches at
//! earlier endpoints invalidate the "no acceptance at or after" certificate of
//! every key before them, and a later match replaces the furthest endpoint
//! anyway. The recorded trail is thus always a set of true negative facts,
//! independent of which walk recorded it.
//!
//! # Amortized behavior and limits
//!
//! Facts accumulate for the lifetime of one memo (one input). When the
//! anchored DFA's run enters a repeated state on a long inactive stretch —
//! the common case for such stretches — later restarts inspect only the few
//! positions until their walk re-enters a recorded key, instead of re-walking
//! the whole tail; the total number of distinct keys is bounded by
//! `|Q| * (n + 1)`. The speedup is workload-dependent and is *measured*, not
//! assumed: diagnostic counters on [`ContextualSuffixMemo`] expose checks,
//! hits, and stored facts, and the differential tests pin that memoized
//! recognition returns exactly what the plain walk returns.
//!
//! Known limitations:
//! - The rule mask is fixed-width (`u128`), so plans with more than
//!   [`RULE_MASK_BITS`] rules fall back to plain recognition
//!   ([`ContextualSuffixMemo::memoization_supported`]).
//! - There is no eviction or cross-input sharing: a memo is per-input scratch
//!   owned by the caller and dropped when the input is done.
//! - Only negative facts are stored. Acceptance, maximal-munch extent, and
//!   dominance/arbitration are always re-derived per request; the memo never
//!   turns a negative fact into a positive one and never caches a winner.

use std::collections::HashMap;
use std::sync::Arc;

use regex_automata::util::primitives::StateID;

use super::spec::LexicalRuleId;

/// Maximum number of lexical rules one [`RuleMask`]-style bitmask can name.
///
/// The fixed width keeps fact storage allocation-free per entry. Plans with
/// more rules are recognized without memoization rather than with a silently
/// truncated mask.
pub(crate) const RULE_MASK_BITS: usize = 128;

/// Memo key: DFA state *before* consuming the byte at absolute offset `i`,
/// paired with `i`. See the module documentation for why the key is
/// context-free and what the recorded value certifies.
type MemoKey = (StateID, usize);

/// Per-input negative-suffix-fact scratch for contextual recognition.
///
/// One memo accumulates proven-negative suffix facts for **one scanner
/// instance** (and therefore one source). It is caller-owned mutable scratch:
/// creating it, passing it to [`ContextualScanner::request_with`], and dropping
/// it are explicit caller actions. The scanner itself stays immutable and
/// `Sync`-capable; the memo adds no interior mutability and no global state.
///
/// Provenance is bound at creation: [`ContextualScanner::suffix_memo`] stamps
/// the scanner's identity, and [`ContextualScanner::request_with`] rejects a
/// memo that did not originate from that exact scanner instance
/// ([`ContextualScanError::ForeignSuffixMemo`]). A memo is never shared across
/// sources, because a fact's certificate is relative to the fixed source the
/// recorded walk consumed.
///
/// Diagnostic counters ([`memo_checks`], [`memo_hits`], [`fact_entries`],
/// [`new_rule_bits`]) are plain observations for tests and benchmarks; they
/// never influence recognition results.
#[derive(Debug)]
pub struct ContextualSuffixMemo {
	/// Scanner instance identity this memo was created from (provenance).
	identity: Arc<()>,
	/// False when the plan's rule count exceeds the fixed mask width; the walk
	/// then behaves like the plain walk (no lookups, no storage).
	supported: bool,
	/// Accumulated negative facts: `(state, offset)` -> rules proven not to
	/// accept any endpoint at or after `offset` from that state.
	facts: HashMap<MemoKey, u128>,
	/// Memo-key checks performed (iterations that consulted the memo).
	checks: usize,
	/// Checks that covered the whole participation mask and stopped the walk.
	hits: usize,
	/// Rule bits newly proven absent since the memo was created.
	new_rule_bits: usize,
}

impl ContextualSuffixMemo {
	/// Creates an empty memo bound to `identity`, supporting memoization only
	/// when `rule_count` fits the fixed mask width.
	pub(crate) fn new(identity: Arc<()>, rule_count: usize) -> Self {
		Self {
			identity,
			supported: rule_count <= RULE_MASK_BITS,
			facts: HashMap::new(),
			checks: 0,
			hits: 0,
			new_rule_bits: 0,
		}
	}

	/// Whether this memo can store and reuse suffix facts for its plan.
	///
	/// When `false`, memoized requests still return identical recognitions but
	/// run at plain-recognition cost (no fact lookups or storage), because the
	/// plan's rule count exceeds the fixed-width mask.
	pub fn memoization_supported(&self) -> bool { self.supported }

	/// Memo-key checks performed so far (walk iterations that consulted the
	/// memo, hits included).
	pub fn memo_checks(&self) -> usize { self.checks }

	/// Checks that covered the whole participation mask and stopped a walk.
	pub fn memo_hits(&self) -> usize { self.hits }

	/// Endpoints actually inspected by the recognizer: checks that did not hit
	/// the memo. This is the counter that distinguishes memoized work from the
	/// plain walk's per-restart re-derivation.
	pub fn endpoints_inspected(&self) -> usize { self.checks - self.hits }

	/// Number of distinct `(state, offset)` fact keys stored so far.
	pub fn fact_entries(&self) -> usize { self.facts.len() }

	/// Rule bits newly proven absent since the memo was created (the growth of
	/// stored knowledge, as opposed to repeated re-recording of the same bits).
	pub fn new_rule_bits(&self) -> usize { self.new_rule_bits }

	/// The provenance identity this memo was created with.
	pub(crate) fn identity(&self) -> &Arc<()> { &self.identity }

	/// Builds the participation mask for one walk.
	///
	/// Callers must only invoke this when [`memoization_supported`] holds, so
	/// every rule index fits the fixed mask width; the debug assertion pins
	/// that invariant.
	pub(crate) fn participation_mask(rules: &[LexicalRuleId]) -> u128 {
		let mut mask = 0u128;
		for rule in rules {
			let index = rule.index();
			debug_assert!(
				index < RULE_MASK_BITS,
				"participation mask requires a supported memo"
			);
			mask |= 1u128 << index;
		}
		mask
	}

	/// Whether the stored negative set at `key` covers the whole mask `mask`,
	/// i.e. every rule named by `mask` is proven not to accept any endpoint at
	/// or after `key`'s offset. Unsupported memos never cover.
	pub(crate) fn covers(&self, key: MemoKey, mask: u128) -> bool {
		if !self.supported {
			return false;
		}
		self.facts
			.get(&key)
			.is_some_and(|stored| mask & !stored == 0)
	}

	/// Records one memo-key check.
	pub(crate) fn note_check(&mut self) { self.checks += 1; }

	/// Records one covering hit (the walk stops at this key).
	pub(crate) fn note_hit(&mut self) { self.hits += 1; }

	/// Extends the stored negative facts with every trail key, under `mask`.
	///
	/// Each entry's certificate is relative to the walk that recorded it and to
	/// `mask`: no rule of `mask` accepts any endpoint at or after that key's
	/// offset on that walk, and the walk stopped soundly. Later walks may build
	/// on the union (downward closure); they never reinterpret a negative fact.
	pub(crate) fn record_trail(&mut self, trail: &[MemoKey], mask: u128) {
		if !self.supported || trail.is_empty() {
			return;
		}
		for key in trail {
			let entry = self.facts.entry(*key).or_insert(0);
			let fresh = mask & !*entry;
			*entry |= mask;
			self.new_rule_bits += fresh.count_ones() as usize;
		}
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	use crate::lex::recognizer::RecognizerPlan;
	use crate::lex::spec::LexicalSpec;

	fn plan_for(spec: &LexicalSpec) -> RecognizerPlan {
		RecognizerPlan::compile_default(spec).unwrap()
	}

	fn fresh_memo(plan: &RecognizerPlan) -> ContextualSuffixMemo {
		ContextualSuffixMemo::new(Arc::new(()), plan.rule_count())
	}

	/// Every string of length `<= max_len` over `alphabet`, in length order.
	fn all_strings(alphabet: &[char], max_len: usize) -> Vec<String> {
		let mut out = vec![String::new()];
		let mut frontier = vec![String::new()];
		for _ in 0..max_len {
			let mut next = Vec::new();
			for s in &frontier {
				for c in alphabet {
					let mut t = s.clone();
					t.push(*c);
					next.push(t);
				}
			}
			out.extend(next.iter().cloned());
			frontier = next;
		}
		out
	}

	/// The memoized walk must return exactly what the plain walk returns, for
	/// every source/offset/participation combination of small corpora, with the
	/// memo starting empty (each call is then equivalent to a plain walk plus
	/// fact recording).
	#[test]
	fn memoized_walk_matches_plain_walk_exhaustively() {
		// Maximal-munch competition: A="a" vs LONG="a+b".
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		let long = b.emit_regex("a+b", "LONG");
		let spec = b.build();
		let plan = plan_for(&spec);
		let participations: Vec<Vec<LexicalRuleId>> =
			vec![vec![a], vec![long], vec![a, long], vec![]];
		for source in all_strings(&['a', 'b'], 6) {
			// One past the end exercises the rejected-offset path on both walks.
			for offset in 0..=source.len() + 1 {
				for participation in &participations {
					let expected = plan.scan_at(&source, offset, participation);
					let mut memo = fresh_memo(&plan);
					let got = plan.scan_at_memoized(&source, offset, participation, &mut memo);
					assert_eq!(
						got, expected,
						"isolated divergence: source={source:?} offset={offset} participation={participation:?}"
					);
				}
			}
		}

		// Skip semantics and prefix competition: KW="if", ID="[a-z]+", skip=" ".
		let mut b = LexicalSpec::builder();
		let kw = b.emit_literal("if", "KW");
		let id = b.emit_regex("[a-z]+", "ID");
		b.skip_literal(" ");
		let spec = b.build();
		let plan = plan_for(&spec);
		let ws = spec.rules()[2].id;
		let participations: Vec<Vec<LexicalRuleId>> = vec![
			vec![kw],
			vec![id],
			vec![kw, id],
			vec![kw, id, ws],
			vec![],
		];
		for source in all_strings(&['i', 'f', 'x', ' '], 5) {
			for offset in 0..=source.len() + 1 {
				for participation in &participations {
					let expected = plan.scan_at(&source, offset, participation);
					let mut memo = fresh_memo(&plan);
					let got = plan.scan_at_memoized(&source, offset, participation, &mut memo);
					assert_eq!(
						got, expected,
						"isolated divergence: source={source:?} offset={offset} participation={participation:?}"
					);
				}
			}
		}
	}

	/// A single shared memo across restarts, reverse-order walks, and
	/// same-offset context switches must never diverge from the plain walk.
	/// This is the cross-walk fact-reuse stress: facts recorded by one walk are
	/// consulted by later walks with different participation sets.
	#[test]
	fn shared_memo_reuses_facts_across_restarts_without_divergence() {
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		let long = b.emit_regex("a+b", "LONG");
		let spec = b.build();
		let plan = plan_for(&spec);
		let source = format!("{}b", "a".repeat(32));
		let p_a = vec![a];
		let p_long = vec![long];
		let p_both = vec![a, long];

		let mut memo = fresh_memo(&plan);
		// Forward tokenization order under one context.
		for offset in 0..=source.len() {
			let expected = plan.scan_at(&source, offset, &p_a);
			let got = plan.scan_at_memoized(&source, offset, &p_a, &mut memo);
			assert_eq!(got, expected, "forward {offset}");
		}
		// Reverse order: facts recorded at larger offsets are consulted by
		// earlier-offset walks (and must never stop them incorrectly).
		for offset in (0..=source.len()).rev() {
			let expected = plan.scan_at(&source, offset, &p_a);
			let got = plan.scan_at_memoized(&source, offset, &p_a, &mut memo);
			assert_eq!(got, expected, "reverse {offset}");
		}
		// Same-offset context switches with incomparable participation sets.
		for offset in 0..=source.len() {
			let expected_a = plan.scan_at(&source, offset, &p_a);
			let expected_long = plan.scan_at(&source, offset, &p_long);
			let expected_both = plan.scan_at(&source, offset, &p_both);
			let got_a = plan.scan_at_memoized(&source, offset, &p_a, &mut memo);
			let got_long = plan.scan_at_memoized(&source, offset, &p_long, &mut memo);
			let got_both = plan.scan_at_memoized(&source, offset, &p_both, &mut memo);
			assert_eq!(got_a, expected_a, "switch a {offset}");
			assert_eq!(got_long, expected_long, "switch long {offset}");
			assert_eq!(got_both, expected_both, "switch both {offset}");
		}
		assert!(memo.memo_hits() > 0, "shared memo never hit");
	}

	/// The design's motivating workload: a forward tokenization over a long
	/// inactive prefix. The plain walk re-walks the tail per restart
	/// (quadratic); the shared memo must inspect a linear number of endpoints.
	#[test]
	fn forward_tokenization_inspects_linearly_with_shared_memo() {
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		b.emit_regex("a+b", "LONG");
		let spec = b.build();
		let plan = plan_for(&spec);
		let n = 512usize;
		let source = "a".repeat(n);
		let participation = vec![a];

		// Plain reference: per-restart tail re-derivation.
		let mut plain_bytes = 0usize;
		let mut plain_tokens = Vec::new();
		for offset in 0..n {
			let recognition = plan.scan_at(&source, offset, &participation).unwrap();
			plain_bytes += n - offset;
			plain_tokens.push((offset, recognition.end));
		}
		assert_eq!(plain_bytes, n * (n + 1) / 2, "quadratic reference workload");

		// Memoized: one shared memo across the whole forward tokenization.
		let mut memo = fresh_memo(&plan);
		let mut memo_tokens = Vec::new();
		for offset in 0..n {
			let recognition = plan.scan_at_memoized(&source, offset, &participation, &mut memo).unwrap();
			memo_tokens.push((offset, recognition.end));
		}
		assert_eq!(memo_tokens, plain_tokens, "token endpoints must be identical");

		// Measured evidence: linear endpoint inspections, not the quadratic
		// plain count; the memo actually engaged.
		assert!(
			memo.endpoints_inspected() <= 8 * n,
			"memoized inspections {} exceed linear bound for n={n}",
			memo.endpoints_inspected()
		);
		assert!(
			memo.endpoints_inspected() * 16 < plain_bytes,
			"memoized inspections {} not clearly below plain {plain_bytes}",
			memo.endpoints_inspected()
		);
		assert!(memo.memo_hits() >= n / 2, "memo hits {} too few", memo.memo_hits());
		assert_eq!(memo.memo_checks(), memo.endpoints_inspected() + memo.memo_hits());
		// The recognizer's own byte counters stay untouched by the memoized
		// walk (the plain reference loop above advanced them; the memoized
		// loop must not).
		let bytes_before = plan.bytes_scanned();
		for offset in 0..n {
			let _ = plan.scan_at_memoized(&source, offset, &participation, &mut memo);
		}
		assert_eq!(plan.bytes_scanned(), bytes_before);
	}

	/// Negative facts are context-free but context-reused only by downward
	/// closure: a walk hits a key only when its whole participation mask is
	/// covered by the stored negative set. Incomparable contexts accumulate
	/// unions at keys both walks proved; a failed short-only context must
	/// never stop a long-only one.
	#[test]
	fn negative_facts_unite_across_incomparable_participation_sets() {
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		let long = b.emit_regex("a+b", "LONG");
		let spec = b.build();
		let plan = plan_for(&spec);
		let bit_a = 1u128 << a.index();
		let bit_long = 1u128 << long.index();

		// Mask discriminator: facts recorded by a short-only context must not
		// stop a long-only walk that accepts farther. On "aaab" the {A}-only
		// walk proves interior keys negative for {A}; the {LONG}-only walk at
		// the same offset passes those keys (their mask does not cover {LONG})
		// and must still reach the EOI-confirmed LONG extent. A walk that
		// stopped at any stored fact would miss the LONG and return None.
		let source = "aaab";
		let mut memo = fresh_memo(&plan);
		let short_only = plan.scan_at_memoized(source, 0, &[a], &mut memo);
		assert_eq!(short_only, plan.scan_at(source, 0, &[a]));
		assert_eq!(short_only.as_ref().map(|r| r.end), Some(1));
		let long_only = plan.scan_at_memoized(source, 0, &[long], &mut memo);
		assert_eq!(long_only, plan.scan_at(source, 0, &[long]));
		assert_eq!(
			long_only.as_ref().map(|r| r.end),
			Some(source.len()),
			"long-only walk was stopped by short-only facts"
		);
		assert_eq!(memo.memo_hits(), 0, "no fact may cover a mask it does not contain");

		// Union + subset reuse: on "aa" neither rule accepts at or after the
		// shared interior key, so both walks stop soundly there and their
		// negative facts unite at the same context-free key. A later {A}-only
		// walk reuses the union by subset coverage (downward closure).
		let source = "aa";
		let mut memo = fresh_memo(&plan);
		let short_only = plan.scan_at_memoized(source, 0, &[a], &mut memo);
		assert_eq!(short_only, plan.scan_at(source, 0, &[a]));
		let long_only = plan.scan_at_memoized(source, 0, &[long], &mut memo);
		assert_eq!(long_only, plan.scan_at(source, 0, &[long]));
		assert!(
			memo.facts.values().any(|mask| *mask & (bit_a | bit_long) == bit_a | bit_long),
			"expected a united negative fact, got {:?}",
			memo.facts.values().collect::<Vec<_>>()
		);
		let hits_before = memo.memo_hits();
		let short_again = plan.scan_at_memoized(source, 0, &[a], &mut memo);
		assert_eq!(short_again, plan.scan_at(source, 0, &[a]));
		assert!(memo.memo_hits() > hits_before, "union fact was never reused");
		// The combined context still selects the same result as the plain walk.
		let both = plan.scan_at_memoized(source, 0, &[a, long], &mut memo);
		assert_eq!(both, plan.scan_at(source, 0, &[a, long]));
	}

	/// The fixed-width mask bounds representable rules; larger plans fall back
	/// to plain recognition with identical results, and the boundary itself is
	/// supported.
	#[test]
	fn plans_larger_than_the_fixed_mask_fall_back_without_divergence() {
		let build_with_rules = |count: usize| {
			let mut b = LexicalSpec::builder();
			for i in 0..count {
				b.emit_literal(&format!("k{i}"), &format!("K{i}"));
			}
			b.build()
		};

		// Boundary: exactly RULE_MASK_BITS rules is supported.
		let spec = build_with_rules(RULE_MASK_BITS);
		let plan = plan_for(&spec);
		let memo = fresh_memo(&plan);
		assert!(memo.memoization_supported());
		let all: Vec<LexicalRuleId> = spec.rules().iter().map(|r| r.id).collect();
		for source in ["k0", "k127k0", "kk"] {
			for offset in 0..=source.len() {
				let expected = plan.scan_at(source, offset, &all);
				let mut memo = fresh_memo(&plan);
				let got = plan.scan_at_memoized(source, offset, &all, &mut memo);
				assert_eq!(got, expected, "boundary divergence: {source:?} @{offset}");
			}
		}

		// One rule past the boundary: unsupported, plain-equivalent, no hits.
		let spec = build_with_rules(RULE_MASK_BITS + 1);
		let plan = plan_for(&spec);
		assert_eq!(plan.rule_count(), RULE_MASK_BITS + 1);
		let mut memo = fresh_memo(&plan);
		assert!(!memo.memoization_supported());
		let all: Vec<LexicalRuleId> = spec.rules().iter().map(|r| r.id).collect();
		for source in ["k0", "k128k127", "k128", "kk0"] {
			for offset in 0..=source.len() {
				let expected = plan.scan_at(source, offset, &all);
				let got = plan.scan_at_memoized(source, offset, &all, &mut memo);
				assert_eq!(got, expected, "fallback divergence: {source:?} @{offset}");
			}
		}
		assert_eq!(memo.memo_hits(), 0, "unsupported memo must never hit");
		assert_eq!(memo.fact_entries(), 0, "unsupported memo must store nothing");
	}
}
