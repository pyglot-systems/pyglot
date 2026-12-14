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
//! # Bounded storage (opt-in)
//!
//! By default a memo retains every fact a sound walk proves, so its memory
//! grows with the number of distinct `(state, offset)` keys one input visits
//! (up to `|Q| * (n + 1)`). [`ContextualScanner::suffix_memo_with_budget`]
//! instead takes explicit logical-entry budgets — a per-walk scratch-trail cap
//! and a retained-entry cap — that keep both bounded for inputs of untrusted
//! or unbounded length. Recording fewer proven-dead certificates is
//! monotone-safe (a fact is only ever a lower bound on the true dead set), so
//! a bounded memo still recognizes identically to an unbounded one; reaching a
//! budget only forfeits some amortization and can let the re-derivation cost
//! the memo exists to avoid return on adversarial runs. Already-retained
//! entries keep accumulating bits even after the retained-entry budget is
//! full; only *new* entries are dropped, and which K trail keys a bounded
//! walk keeps is a performance choice, not a semantic one. A zero trail
//! budget disables memoization and delegates to ordinary recognition. Ordinary
//! workloads should prefer the unbounded memo, which keeps the full
//! amortization.
//!
//! Known limitations:
//! - The rule mask is fixed-width (`u128`), so plans with more than
//!   [`RULE_MASK_BITS`] rules disable memoization
//!   ([`ContextualSuffixMemo::memoization_supported`]): the memoized request
//!   path then delegates directly to ordinary recognition, so an unsupported
//!   plan runs at exactly plain-recognition cost with no fact bookkeeping,
//!   rather than paying trail building and counter updates for a zero mask
//!   that could never hit or store.
//! - There is no eviction or cross-input sharing: a memo is per-input scratch
//!   owned by the caller and dropped when the input is done. A budgeted memo
//!   caps retention (see above) but facts still never leave the one memo that
//!   created them, and a bounded store may let the quadratic re-derivation
//!   case return rather than guaranteeing linear running time.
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
/// creating it, passing it to [`ContextualScanner::request_with`](crate::lex::ContextualScanner::request_with), and dropping
/// it are explicit caller actions. The scanner itself stays immutable and
/// `Sync`-capable; the memo adds no interior mutability and no global state.
///
/// Provenance is bound at creation: [`ContextualScanner::suffix_memo`](crate::lex::ContextualScanner::suffix_memo) stamps
/// the scanner's identity, and [`ContextualScanner::request_with`](crate::lex::ContextualScanner::request_with) rejects a
/// memo that did not originate from that exact scanner instance
/// ([`ContextualScanError::ForeignSuffixMemo`](crate::lex::ContextualScanError::ForeignSuffixMemo)). A memo is never shared across
/// sources, because a fact's certificate is relative to the fixed source the
/// recorded walk consumed.
///
/// Diagnostic counters ([`memo_checks`](Self::memo_checks), [`memo_hits`](Self::memo_hits), [`fact_entries`](Self::fact_entries),
/// [`new_rule_bits`](Self::new_rule_bits)) are plain observations for tests and benchmarks; they
/// never influence recognition results.
#[derive(Debug)]
pub struct ContextualSuffixMemo {
	/// Scanner instance identity this memo was created from (provenance).
	identity: Arc<()>,
	/// False when the plan's rule count exceeds the fixed mask width. The
	/// memoized walk then delegates directly to ordinary recognition (no
	/// lookups, no storage, no trail or counter bookkeeping).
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
	/// Maximum length of one walk's scratch trail. [`usize::MAX`] is
	/// unbounded and is the default from [`ContextualScanner::suffix_memo`].
	/// Capping it bounds the per-walk certificate scratch, so a single long
	/// inactive run cannot allocate a trail proportional to the whole input.
	trail_limit: usize,
	/// Maximum number of retained fact entries. [`usize::MAX`] is unbounded
	/// and is the default. A bounded store caps retained memory; recording
	/// fewer certificates never changes recognition (monotone-safe), it only
	/// forfeits some amortization once a budget is reached. A zero budget is
	/// representable yet retains nothing: the memoized walk still consults the
	/// memo — unlike a zero *trail* budget, which delegates to ordinary
	/// recognition before any consultation — but every new-fact insert is
	/// gated out, so no entry, hit, or rule bit is ever retained. What the
	/// budget can represent (a zero ceiling) is distinct from what it
	/// effectively amortizes (nothing).
	entry_limit: usize,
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
			trail_limit: usize::MAX,
			entry_limit: usize::MAX,
		}
	}

	/// Creates a memo with explicit logical-entry storage budgets.
	///
	/// `trail_limit` caps the length of one walk's scratch trail and
	/// `entry_limit` caps the number of retained fact entries. Both count
	/// logical entries, never HashMap capacity. [`usize::MAX`] disables a
	/// budget. A bounded memo still recognizes identically to an unbounded
	/// one — recording fewer certificates is monotone-safe — but may forfeit
	/// some amortization when a budget is reached, which can let the
	/// re-derivation cost the memo exists to avoid return on adversarial runs.
	///
	/// A zero `entry_limit` is a representable ceiling that retains no facts:
	/// the memoized walk still consults the memo but cannot store, so nothing
	/// is amortized. A zero `trail_limit` differs — it disables memoization
	/// before any consultation. See the `entry_limit` field.
	pub(crate) fn with_limits(
		identity: Arc<()>,
		rule_count: usize,
		trail_limit: usize,
		entry_limit: usize,
	) -> Self {
		Self { trail_limit, entry_limit, ..Self::new(identity, rule_count) }
	}

	/// Maximum scratch-trail length one walk may build (`usize::MAX` = unbounded).
	pub(crate) fn trail_limit(&self) -> usize { self.trail_limit }

	/// Whether this memo can store and reuse suffix facts for its plan.
	///
	/// When `false` — the plan's rule count exceeds the fixed-width mask — the
	/// memoized request path delegates directly to ordinary recognition: the
	/// walk runs the same ordinary-recognition kernel with no fact lookups,
	/// storage, trail building, or counter bookkeeping. It is not, however,
	/// byte-for-byte plain cost: a memoized request still performs the fixed
	/// wrapper checks before delegating — the scanner-provenance pointer
	/// comparison and the supported/trail-budget check — so a small fixed
	/// per-request dispatch remains. The unsupported-mask benchmark attributes
	/// its residual overhead to that dispatch, not to fact bookkeeping.
	pub fn memoization_supported(&self) -> bool { self.supported }

	/// Memo-key checks performed so far (walk iterations that consulted the
	/// memo, hits included).
	pub fn memo_checks(&self) -> usize { self.checks }

	/// Checks that covered the whole participation mask and stopped a walk.
	pub fn memo_hits(&self) -> usize { self.hits }

	/// Memo-key checks that did not hit an existing fact — the number of walk
	/// positions whose certificate the memo had to re-derive. This counts the
	/// memo's own consultations, not the recognizer's backend byte transitions:
	/// an ordinary walk that never touches the memo is invisible here, so this
	/// is never a claim that zero endpoints were inspected.
	///
	/// In unsupported mode (rule count beyond the fixed mask) and at a zero trail
	/// budget the request path delegates to ordinary recognition before any memo
	/// consultation, so every diagnostic counter — this one included — reads
	/// zero. That reflects the absence of memo work, not an absence of endpoint
	/// inspection: the delegated ordinary walk still inspects endpoints, which
	/// the memo's counters never tracked.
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
			debug_assert!(index < RULE_MASK_BITS, "participation mask requires a supported memo");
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
		self.facts.get(&key).is_some_and(|stored| mask & !stored == 0)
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
			// An existing entry accumulates bits unconditionally: a retained
			// certificate may still grow its proven-dead set even after the
			// retained-entry budget is full, because adding bits never weakens
			// a fact. Only *new* entries are gated by the budget.
			if let Some(stored) = self.facts.get_mut(key) {
				let fresh = mask & !*stored;
				*stored |= mask;
				self.new_rule_bits += fresh.count_ones() as usize;
				continue;
			}
			// A new entry is inserted only while the retained-entry budget has
			// room. Dropping a certificate past the budget is monotone-safe:
			// recording fewer proven-dead facts never changes a recognition
			// result, it only forfeits some future amortization.
			if self.facts.len() < self.entry_limit {
				self.facts.insert(*key, mask);
				self.new_rule_bits += mask.count_ones() as usize;
			}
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
		let participations: Vec<Vec<LexicalRuleId>> = vec![vec![a], vec![long], vec![a, long], vec![]];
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
		let participations: Vec<Vec<LexicalRuleId>> =
			vec![vec![kw], vec![id], vec![kw, id], vec![kw, id, ws], vec![]];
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

	/// A memo with tight logical-entry budgets must still recognize exactly like
	/// the plain walk. Recording fewer certificates is monotone-safe, so a budget
	/// only forfeits amortization, never correctness. Both bounds are exercised: a
	/// small trail cap truncates each walk's scratch certificate trail, and a small
	/// entry cap drops new facts past the ceiling while already-retained entries
	/// keep accumulating bits.
	#[test]
	fn bounded_memo_matches_plain_under_tight_budgets() {
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		let long = b.emit_regex("a+b", "LONG");
		let spec = b.build();
		let plan = plan_for(&spec);
		let participations: Vec<Vec<LexicalRuleId>> = vec![vec![a], vec![long], vec![a, long], vec![]];
		// Tight budgets: a two-key scratch trail and at most three retained entries.
		let trail_limit = 2;
		let entry_limit = 3;
		for source in all_strings(&['a', 'b'], 5) {
			for offset in 0..=source.len() + 1 {
				for participation in &participations {
					let expected = plan.scan_at(&source, offset, participation);
					let mut memo = ContextualSuffixMemo::with_limits(
						Arc::new(()),
						plan.rule_count(),
						trail_limit,
						entry_limit,
					);
					let got = plan.scan_at_memoized(&source, offset, participation, &mut memo);
					assert_eq!(
						got, expected,
						"bounded divergence: source={source:?} offset={offset} participation={participation:?}"
					);
					assert!(memo.fact_entries() <= entry_limit, "bounded memo exceeded its entry ceiling");
				}
			}
		}

		// One shared memo over a long inactive run: LONG="a+b" never accepts on an
		// all-'a' source, so every walk runs to end-of-input and would otherwise
		// build a trail and fact store proportional to the run. The caps keep both
		// bounded while forward tokenization stays identical to the plain walk.
		let source = "a".repeat(64);
		let p_long = vec![long];
		let mut memo =
			ContextualSuffixMemo::with_limits(Arc::new(()), plan.rule_count(), trail_limit, entry_limit);
		for offset in 0..=source.len() {
			let expected = plan.scan_at(&source, offset, &p_long);
			let got = plan.scan_at_memoized(&source, offset, &p_long, &mut memo);
			assert_eq!(got, expected, "long-run forward {offset}");
			assert!(memo.fact_entries() <= entry_limit, "entry ceiling breached at offset {offset}");
		}
	}

	/// Generous budgets must behave like the unbounded memo on the motivating
	/// workload: the fixed-point amortization engages (restarts hit shared facts,
	/// endpoint inspections stay linear) while the store respects the large
	/// ceiling. This pins that the caps are a resource policy, not a switch that
	/// changes how the memo amortizes; only genuinely binding budgets forfeit
	/// amortization (see the tight-budget test above).
	#[test]
	fn bounded_memo_with_generous_budgets_preserves_amortization() {
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		b.emit_regex("a+b", "LONG");
		let spec = b.build();
		let plan = plan_for(&spec);
		let n = 512usize;
		let source = "a".repeat(n);
		let participation = vec![a];
		let trail_limit = 4 * n;
		let entry_limit = 4 * n;
		let mut memo =
			ContextualSuffixMemo::with_limits(Arc::new(()), plan.rule_count(), trail_limit, entry_limit);
		for offset in 0..n {
			let recognition = plan.scan_at_memoized(&source, offset, &participation, &mut memo).unwrap();
			assert_eq!(recognition.end, offset + 1, "each 'a' is its own token at {offset}");
			assert!(memo.fact_entries() <= entry_limit, "ceiling breached at {offset}");
		}
		assert!(
			memo.endpoints_inspected() <= 8 * n,
			"generous budgets forfeited amortization: {} inspections",
			memo.endpoints_inspected()
		);
		assert!(memo.memo_hits() >= n / 2, "generous budgets forfeited hits: {}", memo.memo_hits());
	}

	/// A zero trail budget disables memoization: the request path delegates to
	/// ordinary recognition, so no memo counter advances, no fact is stored, and
	/// the result is exactly the plain walk.
	#[test]
	fn zero_trail_budget_runs_plain_without_memo_work() {
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		let long = b.emit_regex("a+b", "LONG");
		let spec = b.build();
		let plan = plan_for(&spec);
		let source = "a".repeat(16);
		let participations: Vec<Vec<LexicalRuleId>> = vec![vec![a], vec![long], vec![a, long], vec![]];
		for offset in 0..=source.len() {
			for participation in &participations {
				let expected = plan.scan_at(&source, offset, participation);
				let mut memo =
					ContextualSuffixMemo::with_limits(Arc::new(()), plan.rule_count(), 0, usize::MAX);
				let got = plan.scan_at_memoized(&source, offset, participation, &mut memo);
				assert_eq!(got, expected, "zero-budget {offset} {participation:?}");
				assert_eq!(memo.memo_checks(), 0, "zero budget advanced checks");
				assert_eq!(memo.memo_hits(), 0, "zero budget advanced hits");
				assert_eq!(memo.endpoints_inspected(), 0, "zero budget inspected endpoints");
				assert_eq!(memo.fact_entries(), 0, "zero budget stored facts");
				assert_eq!(memo.new_rule_bits(), 0, "zero budget recorded bits");
			}
		}
	}

	/// A zero retained-entry budget is a resource ceiling, not a disable switch.
	/// Unlike a zero trail budget — which delegates to ordinary recognition
	/// before any consultation, so every counter reads zero — the memoized walk
	/// still runs here: memo keys are consulted and checks advance, but the
	/// entry budget gates every new-fact insert, so no entry, hit, or rule bit
	/// is ever retained and recognition stays identical to the plain walk
	/// (recording fewer certificates is monotone-safe). This pins the boundary
	/// between what a zero ceiling can represent (a memo that retains nothing)
	/// and what it effectively amortizes (nothing).
	#[test]
	fn zero_entry_budget_retains_no_facts_but_still_consults_the_memo() {
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		let long = b.emit_regex("a+b", "LONG");
		let spec = b.build();
		let plan = plan_for(&spec);
		let source = "a".repeat(16);
		let participations: Vec<Vec<LexicalRuleId>> = vec![vec![a], vec![long], vec![a, long], vec![]];
		for offset in 0..=source.len() {
			for participation in &participations {
				let expected = plan.scan_at(&source, offset, participation);
				// Positive trail budget (memoization stays enabled), zero retained
				// entries: the walk consults the memo but may store nothing.
				let mut memo =
					ContextualSuffixMemo::with_limits(Arc::new(()), plan.rule_count(), usize::MAX, 0);
				let got = plan.scan_at_memoized(&source, offset, participation, &mut memo);
				assert_eq!(got, expected, "zero-entry {offset} {participation:?}");
				assert_eq!(memo.fact_entries(), 0, "zero-entry budget retained a fact");
				assert_eq!(memo.memo_hits(), 0, "zero-entry budget recorded a hit");
				assert_eq!(memo.new_rule_bits(), 0, "zero-entry budget recorded rule bits");
				if participation.is_empty() {
					// The empty set returns before any memo consultation.
					assert_eq!(memo.memo_checks(), 0, "empty participation consulted the memo");
				} else {
					// The memoized walk ran (a zero trail budget would have delegated
					// with no consultation), it just could not retain anything.
					assert!(memo.memo_checks() > 0, "zero-entry budget did not consult the memo");
				}
			}
		}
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
		// The unsupported fallback delegates directly to ordinary recognition,
		// so it must perform no memo consultation at all: no checks, no trail,
		// no rule-bit accounting. This pins the "plain-recognition cost"
		// contract of `memoization_supported == false` rather than merely
		// observing that a zero-mask walk happens to store nothing.
		assert_eq!(memo.memo_checks(), 0, "unsupported fallback must not consult the memo at all");
		assert_eq!(memo.new_rule_bits(), 0, "unsupported fallback must record no rule bits");
	}

	/// Bounded-storage evaluation under adversarial context counts: the entry
	/// count is bounded by the distinct `(state, offset)` keys any walk visits,
	/// independent of how many participation masks cycle through the memo. DFA
	/// transitions never depend on the mask, so cycling contexts over already
	/// visited keys can only widen stored masks (bounded by the rule count) or
	/// revisit keys already stored — it cannot make the store grow with the
	/// number of contexts. A capped store would degrade gracefully for the same
	/// reason: facts are purely additive optimizations, so evicting an entry
	/// forfeits only its amortization, never correctness.
	#[test]
	fn adversarial_context_cycling_does_not_grow_the_fact_store() {
		let mut b = LexicalSpec::builder();
		let a = b.emit_literal("a", "A");
		let long = b.emit_regex("a+b", "LONG");
		let spec = b.build();
		let plan = plan_for(&spec);
		let masks: Vec<Vec<LexicalRuleId>> = vec![vec![a], vec![long], vec![a, long]];
		// A run interrupted by the LONG-accepting byte and further runs: the
		// walks record failing-endpoint keys under several masks and exercise
		// mask discrimination at shared offsets.
		let source = "aaabaaaa";
		let mut memo = fresh_memo(&plan);

		// Phase 1: establish the store with every single-rule and the combined
		// context at every offset. These walks visit every `(state, offset)`
		// position any later walk can visit, because state transitions never
		// depend on the mask.
		for mask in &masks {
			for offset in 0..=source.len() {
				let expected = plan.scan_at(source, offset, mask);
				let got = plan.scan_at_memoized(source, offset, mask, &mut memo);
				assert_eq!(got, expected, "divergence at mask {mask:?} @{offset}");
			}
		}
		let entries_established = memo.fact_entries();
		let bits_established = memo.new_rule_bits();
		assert!(
			entries_established > 0,
			"the workload must record facts for the adversarial phase to mean anything"
		);

		// Phase 2: adversarial cycling — the same offsets under rotating,
		// repeated and interleaved masks. Entries and rule-bit accounting must
		// not grow: every visited key is already stored, and unioning
		// already-stored bits adds nothing. This is the entry-capacity bound
		// under an adversarial context count, observable directly.
		for round in 0..3 {
			for (i, mask) in masks.iter().enumerate() {
				let offset = (i + round) % (source.len() + 1);
				let expected = plan.scan_at(source, offset, mask);
				let got = plan.scan_at_memoized(source, offset, mask, &mut memo);
				assert_eq!(got, expected, "cycling divergence round {round} mask {mask:?} @{offset}");
			}
		}
		assert_eq!(
			memo.fact_entries(),
			entries_established,
			"adversarial cycling must not add fact entries beyond the visited keys"
		);
		assert_eq!(
			memo.new_rule_bits(),
			bits_established,
			"cycling already-stored masks must not add new rule bits"
		);
	}
}
