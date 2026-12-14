//! Experimental scanner recognition bridge (test-only candidate route).
//!
//! This module derives a scanner recognition plan from the *shared semantic
//! resolver's resolved output* by an **independent machine-construction
//! route**, so the candidate can be compared against the production HIR path
//! on identical authored rules. It is the bounded vertical slice of the
//! scanner-bridge design: common component construction -> normalized scalar
//! predicates -> UTF-8 byte routing -> the existing bounded anchored dense-DFA
//! backend.
//!
//! # Construction route
//!
//! ```text
//! LexicalSpec
//!     |  RegularResolver (shared semantic resolution: reference inlining,
//!     v   Unicode property expansion with its cache, exact nullable/empty
//!         language properties) — the resolver's resolved output, not a
//!         second resolution
//!     one resolved HIR per rule
//!     |  scalar component: an NFA whose consuming edges each consume
//!     v  exactly one Unicode scalar predicate (normalized, surrogate-free
//!         intervals); structural joins are epsilon links that never accept;
//!         acceptance is single-exit: only a fragment's end state is ever marked final
//!     one scalar component per rule
//!     |  UTF-8 routing: each scalar predicate interval is decomposed by
//!     v  regex-syntax's UTF-8 sequence iterator into byte-range chains;
//!         chain arrival states are the scalar position states, intermediate
//!         byte states are not scalar positions and cannot accept
//!     Thompson NFA (per-rule pattern, distinct match output per rule,
//!     combined anchored start by epsilon union of rule entries)
//!     |  the same bounded anchored dense-DFA configuration as production
//!     v
//!     candidate recognition artifact
//! ```
//!
//! # What is shared, what is independent
//!
//! Shared with the production path: one semantic resolver (references,
//! Unicode properties and their expansion cache, nullable/empty language
//! properties), one source frontend, one recognition backend (Thompson NFA +
//! dense DFA), the identical consuming-language validation contract
//! (`validate_hir`, in the identical order), and — through test-only artifact
//! seams — the production scanner kernel, scanner policies and global
//! arbitration. Independent: the machine construction from resolved HIR to
//! the scalar component and its UTF-8 byte routing. The production HIR path
//! (HIR -> Thompson directly) remains the production recognizer; the bridge is
//! a candidate that is never constructed on an ordinary build (this module is
//! `#[cfg(test)]`) and never replaces it.
//!
//! # Domain boundary (explicit, not silent)
//!
//! The bridge constructs [`Pattern::Regular`] (native semantic expressions)
//! and [`Pattern::Literal`] rules. [`Pattern::Regex`] rules are explicitly
//! refused with a typed diagnostic: their recognition stays on the production
//! HIR path, and a comparison must not silently recognize them by a different
//! route. HIR shapes that native lowering cannot produce (look-around
//! assertions, capture groups, non-empty byte classes) are likewise typed
//! refusals at the scalar-construction boundary.
//!
//! # Invariants carried from the design
//!
//! - Every consuming edge of a scalar component consumes exactly one Unicode
//!   scalar; structural joins are epsilon links that never accept.
//! - Scalar predicates are normalized intervals over the non-surrogate scalar
//!   domain (`0..=D7FF`, `E000..=10FFFF`): sorted, disjoint, non-adjacent,
//!   with the surrogate gap never encoded.
//! - Acceptance is single-exit: only a fragment's end state is ever marked
//!   final, and each construction arm maintains that every path epsilon-
//!   reaching the end consumes a word of the sublanguage and that every word
//!   of it has a path whose endpoint epsilon-reaches the end. A proper prefix
//!   outside the language (the opening quote of a JSON string, the digit
//!   prefix of a DECIMAL) can never become a spurious token, and a rule's
//!   accepting language is exactly its end state's epsilon-closure. An
//!   earlier experimental variant accumulated per-sublanguage accept
//!   positions compositionally; it was evaluated and removed as redundant —
//!   every accumulated position epsilon-reached the end — at Theta(n^2)
//!   copying on nullable operand chains (see the [`Fragment`] documentation).
//! - Intermediate UTF-8 byte states are not scalar positions and cannot
//!   accept; only the arrival state of a complete scalar sequence reaches a
//!   scalar position, and only rule-final positions epsilon-link to the
//!   rule's *distinct* match output. Rule identities are never merged across
//!   patterns: each rule owns its pattern and its match state.
//! - All state handles are allocated before any edge is joined, so cyclic
//!   edges (repetition back-edges) reference existing handles; a state with
//!   any successors is a backend union state (patching appends an alternate —
//!   never overwrites), and a state with no successors becomes a fail state.
//! - Counted repetition is handled differently by the two position routes, and the
//!   difference is a representation fact, not an open question. The scalar bridge
//!   expands it here, per occurrence: each occurrence is a fresh fragment
//!   construction, so a finite maximum creates the distinct consuming positions it
//!   requires; a single self-loop cannot stand in for a bounded count without a
//!   counter in the runtime. The shared-position route keeps the count as ONE
//!   authored `Repeat` node and lets the position algebra instantiate the copies
//!   (their identities, causes and charge are owned by
//!   [`crate::component`]'s "Counted repetition" section); what this module still
//!   does for that route is reserve the scalar positions the copies will need,
//!   because the route's local position budget is known only here.
//! - Existing limits are preserved: the shared resolver's depth/expansion
//!   budgets and the backend's own size limits apply unchanged, plus a
//!   checked scalar-state bound derived from `nfa_size` (see
//!   [`ScalarBuilder`]) as a bridge-local allocation backstop.
//!
//! # Limitations (recorded negative knowledge)
//!
//! - The bridge is a language-level construction: it preserves exact accepting
//!   rule sets, not match preference. Greediness is irrelevant to it because
//!   native lowering always lowers greedily and the scanner's selection is
//!   maximal-munch plus explicit dominance, not NFA preference order.
//! - The scalar-state bound is a bridge-local allocation backstop (see
//!   [`ScalarBuilder`]): refusing at `nfa_size / 8` scalar states implies the
//!   bridge's own Thompson build would exceed the heap limit the bridge
//!   enforces anyway (measured 32 bytes/state). It carries no claim about the
//!   production compiler's build — no inequality orders the two routes'
//!   resource envelopes — and a single-route refusal is a typed resource
//!   result, never an equivalence verdict. The budget sweep test measures
//!   the routes' verdict classes across construction families and limits.
//! - A bundled facade construction variant was evaluated during development
//!   and regressed; the verdict was "regressed, not revived," and it is
//!   recorded here only as a bounded negative result. The variant's exact
//!   identity, the regression axis it measured, and its evidence location are
//!   unrecoverable — no verbatim text of it survives in the implementation,
//!   the tests, or the change history. The rejection is real; the specifics
//!   are lost, and re-deriving them from vocabulary similarity to other
//!   recorded negative results would be invention, not recovery.
//! - Counted repetition stays expanded per occurrence in the scalar bridge because
//!   its construction unit is a fragment whose exits must be distinct per
//!   occurrence; the packed form (one node, copies generated by the position
//!   algebra) is implemented for the shared-position route and its per-depth
//!   behaviour is covered by the `nth_from_end_discriminators_*` family, which
//!   agrees across all three routes at every count depth. The former "no packed
//!   design input has ever been staged" supply state is retired: the design input
//!   arrived, was staged at the algebra that owns the semantics, and the bridge was
//!   deliberately left expanded.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use regex_automata::dfa::{Automaton, StartKind, dense};
use regex_automata::nfa::thompson::{Builder as ThompsonBuilder, Transition};
use regex_automata::util::primitives::StateID;
use regex_automata::{Anchored, Input, MatchKind};
use regex_syntax::hir::{Class, Hir, HirKind, Literal, Repetition};
use regex_syntax::utf8::Utf8Sequences;

use crate::component::{
	AuthoredPosition, PositionAlgebraError, PositionComponent, PositionRelations, construct,
	copy_count,
};
use crate::lexer::error::{LexError, RuleDiagnostic};
use crate::lexer::recognizer::{Limits, classify_dfa_error, classify_nfa_error, validate_hir};
use crate::lexer::regular::{RegularResolver, UnicodeScalarRange};
use crate::lexer::spec::{LexicalRuleId, LexicalSpec, Pattern};
use crate::source_expr::{OccurrenceId, SourceExpr, SourceExprKind};

/// The surrogate gap that is never encoded as a scalar predicate.
const SURROGATE_START: u32 = 0xD800;
const SURROGATE_END: u32 = 0xDFFF;

/// A normalized set of inclusive Unicode scalar intervals.
///
/// Normalization invariant: sorted by start, disjoint, non-adjacent (no
/// `next.start == prev.end + 1`), and disjoint from the surrogate interval.
/// An empty vec denotes the empty language.
type ScalarSet = Vec<UnicodeScalarRange>;

/// Intersects `ranges` with the non-surrogate scalar domain, then sorts and
/// merges them into the normalized form.
///
/// The merge computes the *union*: overlapping or adjacent pieces become the
/// single interval spanning both, so a piece contained in an already
/// accumulated one can never shrink it (the merged end is the maximum of the
/// two ends, not the later piece's end).
///
/// Trimming happens before merging, so the surrogate gap can never be closed
/// by an adjacency merge (`D7FF + 1 = D800` is never a piece start after
/// trimming). The bridge's inputs are char-based class ranges, which already
/// cannot name a surrogate; the trim is the invariant enforcement that keeps
/// the guarantee local to this module.
fn normalize_scalar_ranges(ranges: impl IntoIterator<Item = UnicodeScalarRange>) -> ScalarSet {
	let mut pieces: Vec<(u32, u32)> = Vec::new();
	for range in ranges {
		let (start, end) = (range.start as u32, range.end as u32);
		debug_assert!(start <= end, "resolver validates authored ranges");
		if end < SURROGATE_START || start > SURROGATE_END {
			pieces.push((start, end));
		} else {
			// A piece overlapping the surrogate gap contributes only its
			// non-surrogate part, split at the gap.
			if start < SURROGATE_START {
				pieces.push((start, SURROGATE_START - 1));
			}
			if end > SURROGATE_END {
				pieces.push((SURROGATE_END + 1, end));
			}
		}
	}
	pieces.sort_unstable();
	let mut normalized: ScalarSet = Vec::new();
	for (start, end) in pieces {
		match normalized.last_mut() {
			// Merge when overlapping or immediately adjacent. The merged end is
			// the maximum of both ends: pieces arrive sorted by start, but a
			// later piece may be *contained* in the accumulated one (e.g.
			// `[a,z]` then `[b,c]`), and assigning the later piece's end would
			// shrink the union to `[a,c]`.
			Some(last) if start <= u32::from(last.end).saturating_add(1) => {
				last.end = last.end.max(char::from_u32(end).expect("piece within scalar domain"));
			}
			_ => normalized.push(UnicodeScalarRange {
				start: char::from_u32(start).expect("piece within scalar domain"),
				end: char::from_u32(end).expect("piece within scalar domain"),
			}),
		}
	}
	normalized
}

/// One rule's scalar recognition skeleton, materialized before byte routing.
///
/// `entry` is the scalar state at which the rule's language begins. Consuming
/// transitions each consume exactly one Unicode scalar from their
/// (normalized, surrogate-free) set; `symbol: None` transitions are structural
/// epsilon joins that never accept. `finals` holds the single scalar position
/// at which the rule's language ends (acceptance is single-exit, see
/// [`Fragment`]); byte routing epsilon-links it to the rule's distinct match
/// output.
#[derive(Debug)]
struct ScalarComponent {
	entry: usize,
	state_count: usize,
	transitions: Vec<ScalarTransition>,
	finals: BTreeSet<usize>,
}

#[derive(Clone, Debug)]
struct ScalarTransition {
	from: usize,
	to: usize,
	/// `None` is a structural epsilon join; `Some(set)` consumes exactly one
	/// scalar from `set`.
	symbol: Option<ScalarSet>,
}

/// Accumulates one rule's scalar component under a checked state budget.
///
/// The budget is `limits.nfa_size` divided by 8 scalar states, and it
/// carries exactly one guarantee: routing allocates one Thompson state per
/// scalar state, and the measured Thompson state cost is 32 heap bytes
/// (regex-automata 0.4.19, `Builder::memory_usage` deltas over empty-state
/// allocations; the budget sweep test re-verifies the figure and fires if a
/// dependency change alters it), so refusing at `nfa_size / 8` scalar states
/// implies the bridge's *own* Thompson build would need at least
/// `4 * nfa_size` bytes and be refused by the heap limit the bridge enforces
/// anyway. The budget never refuses what the bridge's own build would have
/// accepted; the Thompson builder's configured heap limit remains the
/// authoritative bound for that build.
///
/// The budget makes no claim about the production compiler's build. The
/// production HIR-to-Thompson route is a different construction with its own
/// state encodings, and no inequality orders the two routes' resource
/// envelopes. The measured budget sweep (see the sweep test) shows every
/// observed divergence refusing bridge-first — the routed Thompson carries a
/// handle state per scalar state plus a chain state per UTF-8 range, roughly
/// 1.3-2.5x the production encoding on the tested families — while a
/// bridge-only success would require the routed build to be *smaller* than
/// production's, which no tested family exhibits. A refusal via the scalar
/// budget against an accepting production build would need >=4x state
/// divergence; observed bridge-first refusals at moderate limits come from
/// the bridge's own Thompson limit instead. A single-route refusal means no
/// artifact pair was produced: it is reported as a typed resource result,
/// never as a language mismatch or an equivalence verdict.
struct ScalarBuilder {
	transitions: Vec<ScalarTransition>,
	state_count: usize,
	state_limit: usize,
}

impl ScalarBuilder {
	fn new(limits: &Limits) -> Self {
		Self {
			transitions: Vec::new(),
			// The first allocated state is index 0; the component's entry is
			// whichever state the construction returns as its fragment start.
			state_count: 0,
			state_limit: limits.nfa_size / 8,
		}
	}

	fn alloc(&mut self) -> Result<usize, LexError> {
		if self.state_count >= self.state_limit {
			return Err(LexError::ResourceLimit {
				message: format!(
					"scanner bridge scalar component exceeded its state budget \
                     ({} states, derived from the nfa_size limit of {} bytes); \
                     the Thompson backend's heap limit is authoritative",
					self.state_limit,
					self.state_limit.saturating_mul(8),
				),
			});
		}
		let state = self.state_count;
		self.state_count += 1;
		Ok(state)
	}

	fn epsilon(&mut self, from: usize, to: usize) {
		self.transitions.push(ScalarTransition { from, to, symbol: None });
	}

	fn scalar(&mut self, from: usize, to: usize, set: ScalarSet) {
		debug_assert!(!set.is_empty(), "empty scalar sets are dead, not transitions");
		self.transitions.push(ScalarTransition { from, to, symbol: Some(set) });
	}

	/// Materializes the component. Acceptance is single-exit: the fragment's
	/// `end` is the one final position (see [`Fragment`]); `finals` keeps the
	/// set shape because byte routing iterates it.
	fn finalize(self, entry: usize, final_state: usize) -> ScalarComponent {
		ScalarComponent {
			entry,
			state_count: self.state_count,
			transitions: self.transitions,
			finals: [final_state].into_iter().collect(),
		}
	}
}

/// One fragment of the scalar component being assembled: the states at which
/// the sublanguage begins and ends, plus its exact language properties.
///
/// `empty` means the sublanguage contains no words at all; `start`/`end` are
/// then meaningless. This mirrors the resolver's `LanguageProperties` algebra
/// so the component carries the same nullability/emptiness facts the rule
/// contract is decided from.
///
/// Acceptance is single-exit: only `end` is ever marked final, and the
/// construction maintains two invariants per arm — every path from `start`
/// that epsilon-reaches `end` consumes a word of the sublanguage (soundness),
/// and every word of it has a path whose endpoint epsilon-reaches `end`
/// (completeness, with `nullable` guaranteeing the epsilon path `start` to
/// `end`). Together they make `end`'s epsilon-closure exactly the rule's
/// accepting language, so no intermediate position ever accepts: a proper
/// prefix outside the language (the opening quote of a JSON string, the digit
/// prefix of a DECIMAL) cannot become a spurious token, while a prefix inside
/// the language is a legitimate shorter match.
///
/// An earlier experimental variant accumulated `accepts: Vec<usize>` — the
/// positions where complete sublanguage words end — compositionally through
/// the algebra. It was evaluated and removed: every accumulated position
/// epsilon-reaches `end`, so the multi-position set marked only
/// epsilon-equivalent duplicates of the single exit, while a nullable
/// operand chain copied Theta(n^2) acceptance-vector entries through the
/// concatenations (measured: super-linear `build_component` growth from
/// n=1600, versus a strictly linear epsilon graph). The single exit accepts
/// exactly the same languages with linear accumulation; the differential and
/// scanner-parity suites verify the rule-output parity the removal must not
/// disturb.
#[derive(Clone, Debug)]
struct Fragment {
	start: usize,
	end: usize,
	/// The empty word is in the sublanguage.
	nullable: bool,
	/// The sublanguage is empty (no words at all).
	empty: bool,
}

impl Fragment {
	fn empty_language() -> Self { Self { start: 0, end: 0, nullable: false, empty: true } }
}

/// Typed refusal for a shape outside the bridge's scalar construction domain.
fn unsupported(rule: LexicalRuleId, provenance: &Option<String>, message: String) -> LexError {
	LexError::Unsupported(RuleDiagnostic { rule, provenance: provenance.clone(), message })
}

/// An epsilon fragment: a single state that is simultaneously entry, final.
fn epsilon_fragment(builder: &mut ScalarBuilder) -> Result<Fragment, LexError> {
	let state = builder.alloc()?;
	Ok(Fragment { start: state, end: state, nullable: true, empty: false })
}

/// Concatenates `prev` and `next` with a structural epsilon join.
///
/// The joined fragment ends at `next`'s end. Words of `next` reach it through
/// the join; when `next` is nullable the empty word also reaches it, because
/// `prev`'s end epsilon-links into `next`'s nullable start, and `next`'s own
/// epsilon path `start`-to-`end` carries the empty word through (the
/// single-exit invariant, see [`Fragment`]).
fn concat_fragment(
	builder: &mut ScalarBuilder,
	prev: Option<Fragment>,
	next: Fragment,
) -> Result<Fragment, LexError> {
	Ok(match prev {
		None => next,
		Some(prev) => {
			builder.epsilon(prev.end, next.start);
			Fragment {
				start: prev.start,
				end: next.end,
				nullable: prev.nullable && next.nullable,
				empty: false,
			}
		}
	})
}

/// Wraps `body` in an optional occurrence: `entry -> body -> exit` plus the
/// zero-occurrence bypass `entry -> exit`. Both `body`'s end and the bypass
/// epsilon-reach the exit, so every word of the optional language — including
/// the empty word — ends at the single exit (see [`Fragment`]).
fn optional_fragment(builder: &mut ScalarBuilder, body: Fragment) -> Result<Fragment, LexError> {
	debug_assert!(!body.empty);
	let entry = builder.alloc()?;
	let exit = builder.alloc()?;
	builder.epsilon(entry, body.start);
	builder.epsilon(entry, exit);
	builder.epsilon(body.end, exit);
	Ok(Fragment { start: entry, end: exit, nullable: true, empty: false })
}

/// Wraps `body` in a star: one fresh loop body, a back edge to a fresh entry,
/// and zero-iteration plus termination branches to a fresh exit. Every loop
/// exit and the zero-iteration path epsilon-reach the exit, so all words of
/// the star — including the empty word — end at the single exit (see
/// [`Fragment`]).
fn star_fragment(builder: &mut ScalarBuilder, body: Fragment) -> Result<Fragment, LexError> {
	debug_assert!(!body.empty);
	let entry = builder.alloc()?;
	let exit = builder.alloc()?;
	// First iteration and loop re-entry.
	builder.epsilon(entry, body.start);
	// Loop back edge: a cycle, joined only after every state handle exists.
	builder.epsilon(body.end, entry);
	// Zero iterations and termination.
	builder.epsilon(entry, exit);
	builder.epsilon(body.end, exit);
	Ok(Fragment { start: entry, end: exit, nullable: true, empty: false })
}

/// Builds one rule's scalar component from its resolved HIR.
///
/// The walk mirrors the resolver's fragment algebra on the resolved HIR:
/// empty components are skipped in alternations and kill concatenations,
/// repetition expands per occurrence, and every Unicode property has already
/// been expanded into concrete scalar ranges by the resolver — the bridge
/// never re-expands properties. Structural joins are epsilon links; consuming
/// edges each consume exactly one scalar.
fn build_component(
	hir: &Hir,
	builder: &mut ScalarBuilder,
	rule: LexicalRuleId,
	provenance: &Option<String>,
) -> Result<Fragment, LexError> {
	match hir.kind() {
		HirKind::Empty => epsilon_fragment(builder),
		HirKind::Literal(Literal(bytes)) => {
			// A literal in the bridge's domain is authored as a Rust `String`,
			// so its bytes are valid UTF-8; decode to scalar positions so each
			// consuming edge consumes exactly one scalar. (`Hir::literal`
			// normalizes the empty literal to `Hir::empty`, so the empty case
			// is defensive.)
			if bytes.is_empty() {
				return epsilon_fragment(builder);
			}
			let text = std::str::from_utf8(bytes).map_err(|error| {
				unsupported(rule, provenance, format!("literal is not valid UTF-8: {error}"))
			})?;
			let start = builder.alloc()?;
			let mut prev = start;
			for ch in text.chars() {
				let next = builder.alloc()?;
				builder.scalar(prev, next, vec![UnicodeScalarRange { start: ch, end: ch }]);
				prev = next;
			}
			Ok(Fragment { start, end: prev, nullable: false, empty: false })
		}
		HirKind::Class(Class::Unicode(class)) => {
			// The resolver already expanded every Unicode property into
			// concrete scalar ranges (its cache is the single expansion
			// authority); the bridge only normalizes: trim the surrogate gap,
			// sort, merge.
			let set = normalize_scalar_ranges(
				class
					.ranges()
					.iter()
					.map(|range| UnicodeScalarRange { start: range.start(), end: range.end() }),
			);
			if set.is_empty() {
				// A class matching no scalar denotes the empty language.
				return Ok(Fragment::empty_language());
			}
			let start = builder.alloc()?;
			let end = builder.alloc()?;
			builder.scalar(start, end, set);
			Ok(Fragment { start, end, nullable: false, empty: false })
		}
		// `Hir::fail()` is represented as an empty byte class. Native semantic
		// lowering produces it only for empty-language components, which the
		// rule contract already refuses; handling it here keeps the walk total.
		HirKind::Class(Class::Bytes(class)) if class.ranges().is_empty() => {
			Ok(Fragment::empty_language())
		}
		HirKind::Class(Class::Bytes(_)) => Err(unsupported(
			rule,
			provenance,
			"byte classes are not scalar predicates; the scanner bridge consumes \
             Unicode scalars"
				.into(),
		)),
		HirKind::Concat(subs) => {
			let mut current: Option<Fragment> = None;
			for sub in subs {
				let fragment = build_component(sub, builder, rule, provenance)?;
				if fragment.empty {
					// A concatenation with an empty component matches nothing.
					return Ok(Fragment::empty_language());
				}
				current = Some(concat_fragment(builder, current.take(), fragment)?);
			}
			Ok(match current {
				Some(fragment) => fragment,
				// An empty concatenation denotes the empty word, matching
				// `Hir::concat([])`'s own result. Hir's smart constructor
				// guarantees at least two sub-expressions, so defensive.
				None => epsilon_fragment(builder)?,
			})
		}
		HirKind::Alternation(subs) => {
			// Union of branch fragments through a fresh entry and exit. Empty
			// branches contribute no words and are skipped, mirroring the
			// resolver's alternation algebra exactly.
			let mut branches: Vec<Fragment> = Vec::new();
			let mut nullable = false;
			for sub in subs {
				let fragment = build_component(sub, builder, rule, provenance)?;
				if fragment.empty {
					continue;
				}
				nullable |= fragment.nullable;
				branches.push(fragment);
			}
			if branches.is_empty() {
				return Ok(Fragment::empty_language());
			}
			let start = builder.alloc()?;
			let exit = builder.alloc()?;
			for fragment in &branches {
				builder.epsilon(start, fragment.start);
				builder.epsilon(fragment.end, exit);
			}
			Ok(Fragment { start, end: exit, nullable, empty: false })
		}
		HirKind::Repetition(Repetition { min, max, sub, .. }) => {
			// Counted repetition is expanded here, per occurrence. The
			// sub-expression's exact nullability/emptiness comes from its HIR
			// properties — the same authority `validate_hir` uses — so the
			// resolver's repeat algebra is mirrored without re-deriving it:
			// an empty sub denotes `min == 0 ? empty word : nothing`.
			let sub_props = sub.properties();
			let sub_empty = sub_props.minimum_len().is_none();
			let sub_nullable = sub_props.minimum_len() == Some(0);
			if sub_empty {
				return Ok(if *min == 0 { epsilon_fragment(builder)? } else { Fragment::empty_language() });
			}
			let nullable = *min == 0 || sub_nullable;
			// Mandatory occurrences: each a fresh construction.
			let mut current: Option<Fragment> = None;
			for _ in 0..*min {
				let copy = build_component(sub, builder, rule, provenance)?;
				debug_assert!(!copy.empty);
				current = Some(concat_fragment(builder, current.take(), copy)?);
			}
			match max {
				Some(max) => {
					// Bounded tail: `max - min` optional occurrences, each a
					// fresh construction at its own distinct position. A
					// single self-loop cannot stand in for a bounded count
					// without a counter in the runtime.
					for _ in *min..*max {
						let copy = build_component(sub, builder, rule, provenance)?;
						let optional = optional_fragment(builder, copy)?;
						current = Some(concat_fragment(builder, current.take(), optional)?);
					}
				}
				None => {
					// Unbounded tail: one fresh occurrence becomes the loop
					// body of the star. (When `min == 0` no copy was built
					// yet, so this construction is the first one.)
					let loop_body = build_component(sub, builder, rule, provenance)?;
					let star = star_fragment(builder, loop_body)?;
					current = Some(concat_fragment(builder, current.take(), star)?);
				}
			}
			Ok(match current {
				Some(fragment) => {
					Fragment { start: fragment.start, end: fragment.end, nullable, empty: false }
				}
				// `{0, 0}` denotes exactly the empty word.
				None => {
					debug_assert!(nullable);
					epsilon_fragment(builder)?
				}
			})
		}
		// Native semantic lowering cannot produce these; the contract is
		// enforced by `validate_hir` before this walk runs. The typed refusals
		// keep the boundary explicit should a future frontend change.
		HirKind::Look(_) => Err(unsupported(
			rule,
			provenance,
			"look-around assertions are unsupported by the scanner bridge's \
             scalar construction"
				.into(),
		)),
		HirKind::Capture(_) => Err(unsupported(
			rule,
			provenance,
			"capture structure is outside the scanner bridge's scalar \
             construction domain"
				.into(),
		)),
	}
}

/// Routes one normalized scalar set from `from` to `to` through regex-syntax's
/// UTF-8 sequence decomposition.
///
/// Per scalar interval, per UTF-8 byte-length shape, one byte-range chain is
/// built whose arrival state is `to`; the chain is linked backwards from the
/// arrival state and the byte ranges are visited in reverse encoding order, so
/// the committed path reads front to back (`as_slice` yields ranges in encoding
/// order: first byte, then continuation bytes). Intermediate byte states are
/// not scalar positions and cannot accept. This is the shared scalar-consumption
/// primitive: the scalar bridge's [`route_rule`] and the experimental
/// shared-position route's destination-factored routing both call it, so a
/// scalar set decodes identically on every route.
fn route_scalar_set(
	thompson: &mut ThompsonBuilder,
	from: StateID,
	to: StateID,
	set: &ScalarSet,
) -> Result<(), LexError> {
	for range in set {
		for sequence in Utf8Sequences::new(range.start, range.end) {
			let mut next = to;
			for byte_range in sequence.as_slice().iter().rev() {
				next = thompson
					.add_range(Transition { start: byte_range.start, end: byte_range.end, next })
					.map_err(classify_nfa_error)?;
			}
			thompson.patch(from, next).map_err(classify_nfa_error)?;
		}
	}
	Ok(())
}

/// Routes one rule's scalar component into the Thompson builder and finishes
/// its pattern, returning the rule's entry state.
///
/// Every scalar state becomes a backend union state with a stable handle
/// allocated *before* any edge is joined, so cyclic edges reference existing
/// handles and a state can accumulate any number of successors (patching
/// appends an alternate; it never overwrites). Each consuming transition is
/// routed through regex-syntax's UTF-8 sequence decomposition: per normalized
/// scalar interval, per UTF-8 byte-length shape, one byte-range chain whose
/// arrival state is the scalar position. Intermediate byte states are not
/// scalar positions and cannot accept. The rule's match output is a distinct
/// state, epsilon-linked from the rule's single final scalar position.
fn route_rule(
	thompson: &mut ThompsonBuilder,
	component: &ScalarComponent,
) -> Result<StateID, LexError> {
	let mut handles: Vec<StateID> = Vec::with_capacity(component.state_count);
	for _ in 0..component.state_count {
		handles.push(thompson.add_union(Vec::new()).map_err(classify_nfa_error)?);
	}
	for transition in &component.transitions {
		let from = handles[transition.from];
		match &transition.symbol {
			None => thompson.patch(from, handles[transition.to]).map_err(classify_nfa_error)?,
			Some(set) => {
				let to = handles[transition.to];
				route_scalar_set(thompson, from, to, set)?;
			}
		}
	}
	// Rule identity: a distinct match output per rule. Acceptance outputs are
	// never merged across rules; the backend reports which pattern matched at
	// this rule's match state only.
	let match_state = thompson.add_match().map_err(classify_nfa_error)?;
	for final_state in &component.finals {
		thompson.patch(handles[*final_state], match_state).map_err(classify_nfa_error)?;
	}
	thompson.finish_pattern(handles[component.entry]).map(|_| ()).map_err(classify_nfa_error)?;
	Ok(handles[component.entry])
}

/// The candidate recognition artifact derived by the bridge.
///
/// Mirrors the shape the production `RecognizerPlan` exposes to the scanner
/// kernel (one bounded anchored dense DFA, an explicit pattern-to-rule
/// mapping, a resolved universal anchored start), plus bridge-specific
/// construction measurements.
#[derive(Debug)]
pub(crate) struct BridgeRecognizerPlan {
	dfa: dense::DFA<Vec<u32>>,
	pattern_to_rule: Vec<LexicalRuleId>,
	start: StateID,
	/// Backend-reported Thompson NFA heap size (the same measurable the
	/// production plan samples before determinization).
	nfa_memory_usage: usize,
	/// Scalar component state counts per rule, in rule order.
	scalar_state_counts: Vec<usize>,
}

impl BridgeRecognizerPlan {
	/// The candidate DFA.
	pub(crate) fn dfa(&self) -> &dense::DFA<Vec<u32>> { &self.dfa }

	/// The universal anchored start state.
	pub(crate) fn start_state(&self) -> StateID { self.start }

	/// Backend `PatternID` position -> authored rule id.
	pub(crate) fn pattern_to_rule(&self) -> &[LexicalRuleId] { &self.pattern_to_rule }

	/// Backend-reported NFA heap bytes and DFA heap bytes.
	pub(crate) fn automaton_memory_usage(&self) -> (usize, usize) {
		(self.nfa_memory_usage, self.dfa.memory_usage())
	}

	/// Scalar component state counts per rule (bridge construction figure).
	pub(crate) fn scalar_state_counts(&self) -> &[usize] { &self.scalar_state_counts }

	/// Test seam: consumes the candidate artifact and wraps it in a validated
	/// production scanner plan, exactly as the production path validates a
	/// recognizer it just built. The bridge never replaces the production
	/// plan; this exists so differential tests can drive the production
	/// scanner kernel over the candidate and compare committed spans,
	/// arbitration, skip policy and end-of-input behaviour on identical rules.
	#[cfg(test)]
	pub(crate) fn into_scanner_plan(
		self,
		spec: &LexicalSpec,
	) -> Result<crate::lexer::plan::GlobalScannerPlan, LexError> {
		crate::lexer::plan::GlobalScannerPlan::from_backend_dfa(
			spec,
			self.dfa,
			self.pattern_to_rule,
			self.start,
			self.nfa_memory_usage,
		)
	}
}

/// Derives the bridge's candidate recognition plan for `spec`.
///
/// The semantic resolution is the shared resolver's: every definition is
/// validated (including unused ones), references are inlined per occurrence,
/// Unicode properties are expanded through the resolver's cache, and the
/// exact nullable/empty language properties come from the resolver's own
/// algebra — the same facts the production path refuses rules on, with the
/// same typed diagnostics in the same order. The bridge's independence begins
/// at the resolved HIR: scalar component construction, UTF-8 byte routing,
/// and the per-rule pattern assembly are this module's own.
///
/// The backend configuration is the production one: `MatchKind::All`,
/// anchored start, no per-pattern starts, byte classes, and the same DFA and
/// determinization size limits. Rule order becomes pattern order, and the
/// explicit `pattern_to_rule` mapping keeps backend coordinates from ever
/// being treated as authored lexical identity.
pub(crate) fn compile(
	spec: &LexicalSpec,
	limits: &Limits,
) -> Result<BridgeRecognizerPlan, LexError> {
	let regular = RegularResolver::new(spec, limits)?;
	if spec.rules().is_empty() {
		return Err(LexError::EmptySpecification);
	}

	let mut thompson = ThompsonBuilder::new();
	// The scanner consumes `&str`; the production HIR compile runs in UTF-8
	// mode (its compiler defaults to UTF-8), and the bridge matches it so
	// both artifacts report the same observation domain.
	thompson.set_utf8(true);
	thompson.set_size_limit(Some(limits.nfa_size)).map_err(classify_nfa_error)?;

	let mut pattern_to_rule = Vec::with_capacity(spec.rules().len());
	let mut entries = Vec::with_capacity(spec.rules().len());
	let mut scalar_state_counts = Vec::with_capacity(spec.rules().len());
	for rule in spec.rules() {
		// Begin this rule's pattern context; `route_rule` finishes it. The
		// backend pattern id equals the rule's position, which is the order
		// `pattern_to_rule` records below.
		thompson.start_pattern().map_err(classify_nfa_error)?;
		// 1. Shared semantic resolution: the resolver's resolved output.
		let hir = match &rule.pattern {
			Pattern::Literal(literal) => Hir::literal(literal.as_bytes().to_vec()),
			Pattern::Regular(expression) => {
				let (hir, properties) = regular.lower_rule(rule.id, expression)?;
				// The scanner contract's exact nullable/empty refusals, from
				// the shared resolver's properties — same checks, same order,
				// same diagnostics as the production path.
				if properties.nullable {
					return Err(LexError::Unsupported(RuleDiagnostic {
						rule: rule.id,
						provenance: rule.provenance.clone(),
						message: "rule is nullable (can match the empty string); \
                                  the scanner requires progress"
							.into(),
					}));
				}
				if properties.empty {
					return Err(LexError::EmptyLanguage(RuleDiagnostic {
						rule: rule.id,
						provenance: rule.provenance.clone(),
						message: "rule matches no strings (empty language); it is \
                                  useless in a global scanner"
							.into(),
					}));
				}
				hir
			}
			Pattern::Regex(_) => {
				return Err(unsupported(
					rule.id,
					&rule.provenance,
					"raw regex rules are outside the scanner bridge's scalar \
                     construction domain; the production HIR path remains \
                     authoritative for them"
						.into(),
				));
			}
		};
		// 2. The identical consuming-language contract, in the identical
		//    order, on the same resolved HIR.
		validate_hir(rule.id, &rule.provenance, &hir)?;
		// 3. Scalar component from the resolved HIR.
		let mut scalar = ScalarBuilder::new(limits);
		let fragment = build_component(&hir, &mut scalar, rule.id, &rule.provenance)?;
		if fragment.empty {
			// Unreachable after `validate_hir` (a non-empty language cannot
			// build an empty component); kept typed rather than panicked.
			return Err(LexError::EmptyLanguage(RuleDiagnostic {
				rule: rule.id,
				provenance: rule.provenance.clone(),
				message: "rule matches no strings (empty language); it is \
                          useless in a global scanner"
					.into(),
			}));
		}
		let component = {
			scalar_state_counts.push(scalar.state_count);
			scalar.finalize(fragment.start, fragment.end)
		};
		// 4. Byte routing into the shared Thompson backend.
		let entry = route_rule(&mut thompson, &component)?;
		entries.push(entry);
		pattern_to_rule.push(rule.id);
	}

	// Combined anchored start: epsilon union of every rule's entry (common
	// start), mirroring the production compile's alternation of per-pattern
	// starts. Rule identities remain distinct — each rule keeps its own
	// pattern and match output.
	let start = thompson.add_union(entries).map_err(classify_nfa_error)?;
	// Unanchored prefix, mirroring the production compile's shape: an
	// any-byte star whose exit epsilon-links to the combined start, so the
	// unanchored start reaches any pattern after any number of bytes,
	// including none. The anchored dense DFA never consults this start; the
	// builder requires one, and keeping the production shape keeps the NFA
	// measurement comparable.
	let unanchored = thompson.add_empty().map_err(classify_nfa_error)?;
	let exit = thompson.add_empty().map_err(classify_nfa_error)?;
	let hub = thompson.add_empty().map_err(classify_nfa_error)?;
	let any_byte =
		thompson.add_range(Transition { start: 0, end: 255, next: hub }).map_err(classify_nfa_error)?;
	// Zero-iteration branch and loop re-entry through the hub.
	thompson.patch(unanchored, any_byte).map_err(classify_nfa_error)?;
	thompson.patch(unanchored, exit).map_err(classify_nfa_error)?;
	thompson.patch(hub, any_byte).map_err(classify_nfa_error)?;
	thompson.patch(hub, exit).map_err(classify_nfa_error)?;
	thompson.patch(exit, start).map_err(classify_nfa_error)?;

	let nfa = thompson.build(start, unanchored).map_err(classify_nfa_error)?;
	let nfa_memory_usage = nfa.memory_usage();
	// The same bounded anchored dense configuration as production.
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
	let start_state =
		dfa.start_state_forward(&Input::new(&[]).anchored(Anchored::Yes)).map_err(|error| {
			LexError::Backend { message: format!("DFA start-state resolution failed: {error}") }
		})?;

	Ok(BridgeRecognizerPlan {
		dfa,
		pattern_to_rule,
		start: start_state,
		nfa_memory_usage,
		scalar_state_counts,
	})
}
// ===================================================================================
// Experimental shared-position route (recognition-only construction experiment)
//
// The genuinely shared position-route experiment from the design package §3,
// measured against BOTH existing routes: the production HIR→Thompson→DFA path
// and the experimental scalar epsilon bridge above. It is a recognition-only
// construction experiment — not a production API, not a migration. The
// production path, the old independent oracle and all public behavior stay
// exactly as they are until an actual migration has passed correctness,
// Unicode, arbitration, resource and deployment checks; nothing here selects
// the new route before measurements.
//
// Route-identity caution (§1.3): despite the name this is NOT a Glushkov /
// shared-position automaton in the literature sense, and it is not the
// construction in `component.rs` either. It is a scalar epsilon-NFA whose
// positions are destination-factored: each destination position that receives
// at least one incoming edge is given ONE byte-routing entry shared by all of
// its incoming edges, so a scalar set is routed once per destination rather
// than once per edge. The component algebra (`derive`/`construct`) supplies the
// positions, their scalar labels and the edge structure; `route_scalar_set`
// (shared with the scalar bridge) decodes each label identically. Sharing is
// keyed by destination position WITHIN a rule, never by scalar spelling: the
// crosstalk control below (`xab | yac`) shows that merging the two `a`
// positions by spelling would wrongly accept `xac`/`yab`.
//
// The equivalence obligation (§3) is that every accepting byte path expands to
// a scalar path and vice versa, preserving the exact accepting rule-output set
// at every byte prefix, with malformed partial UTF-8 encodings excluded. The
// HIR is bridged (§5) as a recognition-only starting point: literals expand to
// scalar sequences, non-empty classes to scalar positions, epsilon to an empty
// sequence, the empty language to an empty alternation, and counted repetition
// is expanded with fresh occurrence IDs BEFORE the position algebra (which
// refuses `Repeat` outright). No source spans are invented for the generated
// nodes — the span type is `()`, so spanless programmatic input stays
// spanless — and generated operators/leaves are counted independently of the
// source-expansion budget under checked arithmetic. Native lexical feature
// migration remains a prerequisite for any production use; this route rejects
// raw regex just as the scalar bridge does.
// ===================================================================================

/// Recognition-only generated expression. The span type is `()`: this route
/// builds expressions from resolved HIR, not from authored source, so there is
/// no source span to carry and none is invented. The atom payload is `()`
/// because the position algebra treats atoms opaquely — the scalar label lives
/// in the [`AuthoredPosition`] sidecar, keyed by occurrence. The annotation is
/// `()`.
type GenExpr = SourceExpr<(), ()>;

/// Why a generated state exists. The synthetic component entry and the
/// scalar-consuming positions are distinguished so the reason field is honest
/// rather than a placeholder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GenReason {
	SyntheticEntry,
	ScalarPosition,
}

/// One adapted subexpression: the structural tree plus the two language facts
/// the lexical normalization needs, mirroring the scalar bridge's [`Fragment`]
/// nullability/emptiness so the same composition rules apply on both routes.
/// `empty` means the sublanguage contains no words at all; no live position is
/// ever created for it.
struct Adapted {
	expr: GenExpr,
	/// The empty word is in the sublanguage.
	nullable: bool,
	/// The sublanguage is empty (no words at all).
	empty: bool,
}

/// Adapter state: a fresh-occurrence counter, the local position budget that
/// bounds expansion before any unbounded allocation, the accumulated
/// scalar-labelled positions, and the rule identity used for typed diagnostics.
struct AdapterCtx {
	next_id: usize,
	max_positions: usize,
	positions: Vec<AuthoredPosition<(), ScalarSet, GenReason>>,
	rule: LexicalRuleId,
	provenance: Option<String>,
}

impl AdapterCtx {
	fn new(limits: &Limits, rule: LexicalRuleId, provenance: Option<String>) -> Self {
		Self {
			next_id: 0,
			// A local allocation backstop for the derive/construct expansion,
			// mirroring the scalar bridge's `nfa_size / 8` formula so the two
			// routes' refusal tests are comparable. It carries no cross-route
			// resource claim — the routes' envelopes are not ordered — and the
			// Thompson builder's configured heap limit stays authoritative for
			// the routed build.
			max_positions: limits.nfa_size / 8,
			positions: Vec::new(),
			rule,
			provenance,
		}
	}

	fn fresh_id(&mut self) -> Result<OccurrenceId, LexError> {
		self.next_id = self.next_id.checked_add(1).ok_or_else(|| LexError::ResourceLimit {
			message: "shared-position route: occurrence counter overflow".to_string(),
		})?;
		Ok(OccurrenceId(self.next_id - 1))
	}

	fn unsupported(&self, message: String) -> LexError {
		unsupported(self.rule, &self.provenance, message)
	}

	fn node(&mut self, kind: SourceExprKind<(), ()>) -> Result<GenExpr, LexError> {
		let id = self.fresh_id()?;
		Ok(SourceExpr { id, span: (), annotation: None, kind })
	}

	/// A scalar-consuming leaf position, charged against the route's position
	/// budget before it is recorded.
	fn leaf(&mut self, set: ScalarSet) -> Result<GenExpr, LexError> {
		self.reserve_positions(1)?;
		let id = self.fresh_id()?;
		self.positions.push(AuthoredPosition {
			occurrence: id,
			span: (),
			symbol: set,
			reason: GenReason::ScalarPosition,
		});
		Ok(SourceExpr { id, span: (), annotation: None, kind: SourceExprKind::Atom(()) })
	}

	/// Refuses unless `additional` more scalar positions still fit the route's
	/// local position budget, checked BEFORE any of them exists.
	///
	/// Every consumer of the budget uses this one check, so a counted repetition's
	/// copies — which the position algebra materialises later, from the authored
	/// count, nested counts included — are bounded by the same limit as the authored
	/// positions and a rule that would overshoot refuses instead of allocating. The
	/// caller passes what [`materialised_position_count`] says the copies will need,
	/// which makes the running total equal the eventual materialisation rather than
	/// an under-count of it.
	fn reserve_positions(&self, additional: usize) -> Result<(), LexError> {
		if self.positions.len().saturating_add(additional) > self.max_positions {
			return Err(LexError::ResourceLimit {
				message: format!(
					"shared-position route: rule exceeded its local position budget \
                     ({} positions, derived from the nfa_size limit of {} bytes); \
                     the Thompson backend's heap limit is authoritative",
					self.max_positions,
					self.max_positions.saturating_mul(8),
				),
			});
		}
		Ok(())
	}
}

fn singleton_scalar_set(ch: char) -> ScalarSet { vec![UnicodeScalarRange { start: ch, end: ch }] }

/// Epsilon as an empty sequence: no positions, nullable, not empty.
fn epsilon_expr(ctx: &mut AdapterCtx) -> Result<GenExpr, LexError> {
	ctx.node(SourceExprKind::Sequence(Vec::new()))
}

/// The empty language as an empty alternation: no positions, not nullable,
/// empty. No empty scalar predicate is ever encoded as a live position (§5).
fn empty_language_expr(ctx: &mut AdapterCtx) -> Result<GenExpr, LexError> {
	ctx.node(SourceExprKind::Alternation(Vec::new()))
}

/// Builds one FLAT sequence over `parts`. Concatenation is associative, and a
/// flat `Sequence` keeps the generated tree shallow. Folding operands with a
/// binary `Sequence[left, right]` instead would make the tree (and therefore
/// `derive`/`construct` recursion) depth proportional to the literal or
/// repetition length, which overflows the small test-thread stack on long
/// inputs; `derive`'s rolling-follow frontier is designed for the flat form.
/// Zero parts collapse to epsilon; a single part is returned unwrapped.
fn sequence_expr(ctx: &mut AdapterCtx, mut parts: Vec<GenExpr>) -> Result<GenExpr, LexError> {
	if parts.len() == 1 {
		return Ok(parts.pop().expect("a single-part sequence has its element"));
	}
	Ok(ctx.node(SourceExprKind::Sequence(parts))?)
}

/// Counts the scalar positions one generated subtree will MATERIALISE, counted
/// copies included.
///
/// The adapter creates exactly one [`SourceExprKind::Atom`] leaf per authored scalar
/// position (§5 normalization leaves no empty predicate live), and the position
/// algebra materialises one instantiation of a count's operand per copy — so a
/// counted subtree needs `copies · operand` positions, with `copies = max(m, n)` for
/// a bounded count and `m + 1` for an unbounded one, exactly the model the algebra's
/// `copy_count` uses. Counting only the authored leaves under-counts a NESTED count,
/// because each outer copy re-instantiates the inner count's copies as well
/// (`(a{1,100}){1,100}` holds 100 authored positions and materialises 10 000), and
/// then this route's budget would be the one that never fires.
///
/// The arithmetic is exact rather than conservative: a subtree adapted once has
/// already reserved its own `materialised` total (authored leaves at `leaf`, inner
/// counts at their own `Repeat` arm), so the enclosing `Repeat` arm charges
/// `materialised · (copies − 1)` and the running reservation equals the eventual
/// materialisation at every nesting depth.
fn materialised_position_count(expr: &GenExpr) -> usize {
	match &expr.kind {
		SourceExprKind::Atom(()) => 1,
		SourceExprKind::Literal(_) | SourceExprKind::Reference { .. } => 0,
		SourceExprKind::Group(inner)
		| SourceExprKind::Optional(inner)
		| SourceExprKind::ZeroOrMore(inner)
		| SourceExprKind::OneOrMore(inner) => materialised_position_count(inner),
		SourceExprKind::Repeat { expression, min, max } => {
			materialised_position_count(expression).saturating_mul(copy_count(*min, *max))
		}
		SourceExprKind::Sequence(parts) | SourceExprKind::Alternation(parts) => {
			parts.iter().map(materialised_position_count).sum()
		}
	}
}

/// Bridges one resolved HIR node into a generated [`GenExpr`] plus its scalar
/// position labels, applying the design package §5 normalization: empty
/// language and nullable operators are normalized at this lexical semantic
/// stage (`seq(a, empty, b) = empty`, `star(empty) = epsilon`), and no empty
/// scalar predicate is encoded as a live position. The composition rules mirror
/// [`build_component`] arm for arm so the two routes decide nullability and
/// emptiness identically.
fn adapt_hir(hir: &Hir, ctx: &mut AdapterCtx) -> Result<Adapted, LexError> {
	match hir.kind() {
		HirKind::Empty => Ok(Adapted { expr: epsilon_expr(ctx)?, nullable: true, empty: false }),
		HirKind::Literal(Literal(bytes)) => {
			if bytes.is_empty() {
				return Ok(Adapted { expr: epsilon_expr(ctx)?, nullable: true, empty: false });
			}
			let text = std::str::from_utf8(bytes).map_err(|error| {
				ctx.unsupported(format!("shared-position route: literal is not valid UTF-8: {error}"))
			})?;
			let mut parts: Vec<GenExpr> = Vec::new();
			for ch in text.chars() {
				parts.push(ctx.leaf(singleton_scalar_set(ch))?);
			}
			let expr = sequence_expr(ctx, parts)?;
			Ok(Adapted { expr, nullable: false, empty: false })
		}
		HirKind::Class(Class::Unicode(class)) => {
			let set = normalize_scalar_ranges(
				class
					.ranges()
					.iter()
					.map(|range| UnicodeScalarRange { start: range.start(), end: range.end() }),
			);
			if set.is_empty() {
				return Ok(Adapted { expr: empty_language_expr(ctx)?, nullable: false, empty: true });
			}
			Ok(Adapted { expr: ctx.leaf(set)?, nullable: false, empty: false })
		}
		HirKind::Class(Class::Bytes(class)) if class.ranges().is_empty() => {
			Ok(Adapted { expr: empty_language_expr(ctx)?, nullable: false, empty: true })
		}
		HirKind::Class(Class::Bytes(_)) => Err(
			ctx.unsupported(
				"shared-position route: byte classes are outside the scalar domain; the \
             production HIR path remains authoritative"
					.to_string(),
			),
		),
		HirKind::Concat(subs) => {
			let mut parts: Vec<GenExpr> = Vec::new();
			let mut nullable = true;
			for sub in subs {
				let adapted = adapt_hir(sub, ctx)?;
				if adapted.empty {
					return Ok(Adapted { expr: empty_language_expr(ctx)?, nullable: false, empty: true });
				}
				nullable &= adapted.nullable;
				parts.push(adapted.expr);
			}
			if parts.is_empty() {
				return Ok(Adapted { expr: epsilon_expr(ctx)?, nullable: true, empty: false });
			}
			let expr = sequence_expr(ctx, parts)?;
			Ok(Adapted { expr, nullable, empty: false })
		}
		HirKind::Alternation(subs) => {
			let mut branches: Vec<GenExpr> = Vec::new();
			let mut nullable = false;
			for sub in subs {
				let adapted = adapt_hir(sub, ctx)?;
				if adapted.empty {
					continue;
				}
				nullable |= adapted.nullable;
				branches.push(adapted.expr);
			}
			if branches.is_empty() {
				return Ok(Adapted { expr: empty_language_expr(ctx)?, nullable: false, empty: true });
			}
			Ok(Adapted { expr: ctx.node(SourceExprKind::Alternation(branches))?, nullable, empty: false })
		}
		HirKind::Repetition(Repetition { min, max, sub, .. }) => {
			let sub_props = sub.properties();
			let sub_empty = sub_props.minimum_len().is_none();
			if sub_empty {
				return Ok(Adapted {
					expr: if *min == 0 { epsilon_expr(ctx)? } else { empty_language_expr(ctx)? },
					nullable: *min == 0,
					empty: *min != 0,
				});
			}
			// A counted repetition stays ONE authored node. The position algebra
			// owns the copies (`component::derive_node` generates their positions
			// and publishes their authored origins), so the adapter neither
			// instantiates a subtree per count nor desugars the skippable copies
			// into `Optional` children. That desugaring was the divergence's
			// mechanism: a flat run of optional children is exactly the shape the
			// algebra must transitively close to be correct for *authored* optionals,
			// which priced `a{1,500}` at 124 750 relation-cause memberships — a rule
			// the production recognizer and the scalar bridge both build in linear
			// space.
			let operand = adapt_hir(sub, ctx)?;
			debug_assert!(!operand.empty);
			let nullable = *min == 0 || operand.nullable;
			// `min = max = 0` denotes the empty word and needs no operand at all.
			// (`max` is `None` for an unbounded count, which is NOT this case.)
			if *min == 0 && *max == Some(0) {
				return Ok(Adapted { expr: epsilon_expr(ctx)?, nullable: true, empty: false });
			}
			// The route's position budget counts materialised scalar positions, and a
			// count materialises one instantiation of the operand per copy: the
			// algebra allocates the identities, but this route is where the budget is
			// known, so the copies are reserved here — before any of them exists,
			// exactly as `AdapterCtx::leaf` does for an authored position.
			let copies = copy_count(*min, *max);
			let operand_positions = materialised_position_count(&operand.expr);
			ctx.reserve_positions(operand_positions.saturating_mul(copies.saturating_sub(1)))?;
			let expr = ctx.node(SourceExprKind::Repeat {
				expression: Box::new(operand.expr),
				min: *min,
				max: *max,
			})?;
			Ok(Adapted { expr, nullable, empty: false })
		}
		HirKind::Look(_) | HirKind::Capture(_) => Err(
			ctx.unsupported(
				"shared-position route: look-around assertions and capture structure are \
             outside the scalar construction domain"
					.to_string(),
			),
		),
	}
}

/// Routes a constructed position component into the Thompson builder using
/// destination-factored byte routing (§3).
///
/// For each destination position with at least one incoming edge, ONE
/// byte-routing entry is allocated and shared by all of its incoming edges, so
/// the scalar set `C(q) = states[q].symbol` is routed once per destination
/// rather than once per edge; each edge `(p, q)` becomes an epsilon join from
/// p's post-consumption handle to q's routing entry. Finals attach ONLY to
/// post-consumption handles; the routing entry is not a post-consumption
/// position, so it can never carry a final and no epsilon path crosses a scalar
/// route entry→exit. All post-consumption handles are allocated BEFORE any edge
/// is joined, so cyclic edges reference existing handles.
fn route_shared_position(
	thompson: &mut ThompsonBuilder,
	component: &PositionComponent<ScalarSet, (), GenReason>,
) -> Result<StateID, LexError> {
	let state_count = component.states.len();
	let mut out: Vec<StateID> = Vec::with_capacity(state_count);
	for _ in 0..state_count {
		out.push(thompson.add_union(Vec::new()).map_err(classify_nfa_error)?);
	}
	let mut routing_entry: Vec<Option<StateID>> = vec![None; state_count];
	for edge in &component.transitions {
		let q = edge.to;
		let label = component.states[q].symbol.as_ref().ok_or_else(|| LexError::Backend {
			message: format!("shared-position route: transition destination {q} has no scalar label"),
		})?;
		// The invariant the factoring depends on: an edge's label is exactly its
		// destination's symbol, checked here at the bridge boundary rather than
		// assumed from the construction.
		debug_assert_eq!(edge.symbol, *label, "edge label must equal its destination's symbol");
		let head = match routing_entry[q] {
			Some(head) => head,
			None => {
				let head = thompson.add_union(Vec::new()).map_err(classify_nfa_error)?;
				route_scalar_set(thompson, head, out[q], label)?;
				routing_entry[q] = Some(head);
				head
			}
		};
		thompson.patch(out[edge.from], head).map_err(classify_nfa_error)?;
	}
	let output = thompson.add_match().map_err(classify_nfa_error)?;
	for &q in &component.finals {
		thompson.patch(out[q], output).map_err(classify_nfa_error)?;
	}
	thompson.finish_pattern(out[0]).map(|_| ()).map_err(classify_nfa_error)?;
	Ok(out[0])
}

/// Derives the experimental shared-position route's scanner plan for `spec`.
///
/// Mirrors [`compile`] step for step — the same shared resolver, the same
/// nullable/empty/raw-regex refusals in the same order, the same backend
/// configuration — and swaps only the component construction (position algebra
/// plus destination-factored routing instead of the scalar epsilon bridge) and
/// the plan wrapper (the validated production plan directly, since this route
/// has no bridge-specific scalar-state metric to report). It returns the plan
/// the differential tests drive the production scanner kernel over; it never
/// replaces the production plan.
///
/// Resource bounds it consults: the shared resolver's expansion budget, the
/// route-local generated-position backstop derived from `nfa_size`, and
/// `position_relation_causes`, which caps the derived structural FOLLOW relation
/// before any pair is materialised (the same budget the authored component stage
/// enforces). The production [`RecognizerPlan`](super::recognizer::RecognizerPlan)
/// route builds automata from the HIR directly and derives no position relations,
/// so it does not consult that field.
pub(crate) fn compile_shared_position(
	spec: &LexicalSpec,
	limits: &Limits,
) -> Result<crate::lexer::plan::GlobalScannerPlan, LexError> {
	let regular = RegularResolver::new(spec, limits)?;
	if spec.rules().is_empty() {
		return Err(LexError::EmptySpecification);
	}

	let mut thompson = ThompsonBuilder::new();
	thompson.set_utf8(true);
	thompson.set_size_limit(Some(limits.nfa_size)).map_err(classify_nfa_error)?;

	let mut pattern_to_rule = Vec::with_capacity(spec.rules().len());
	let mut entries = Vec::with_capacity(spec.rules().len());
	for rule in spec.rules() {
		thompson.start_pattern().map_err(classify_nfa_error)?;
		// The identical semantic resolution and consuming-language contract as
		// `compile`, with the identical typed diagnostics in the identical order.
		let hir = match &rule.pattern {
			Pattern::Literal(literal) => Hir::literal(literal.as_bytes().to_vec()),
			Pattern::Regular(expression) => {
				let (hir, properties) = regular.lower_rule(rule.id, expression)?;
				if properties.nullable {
					return Err(LexError::Unsupported(RuleDiagnostic {
						rule: rule.id,
						provenance: rule.provenance.clone(),
						message: "rule is nullable (can match the empty string); \
                                  the scanner requires progress"
							.into(),
					}));
				}
				if properties.empty {
					return Err(LexError::EmptyLanguage(RuleDiagnostic {
						rule: rule.id,
						provenance: rule.provenance.clone(),
						message: "rule matches no strings (empty language); it is \
                                  useless in a global scanner"
							.into(),
					}));
				}
				hir
			}
			Pattern::Regex(_) => {
				return Err(unsupported(
					rule.id,
					&rule.provenance,
					"raw regex rules are outside the shared-position route's scalar \
                     construction domain; the production HIR path remains \
                     authoritative for them"
						.into(),
				));
			}
		};
		validate_hir(rule.id, &rule.provenance, &hir)?;
		// The shared-position construction: bridge the resolved HIR into a
		// generated expression, derive the position relations, construct the
		// component, and route it with destination-factored byte routing.
		let mut ctx = AdapterCtx::new(limits, rule.id, rule.provenance.clone());
		let adapted = adapt_hir(&hir, &mut ctx)?;
		if adapted.empty {
			// Unreachable after `validate_hir` (a non-empty language cannot adapt
			// to an empty expression); kept typed rather than panicked.
			return Err(LexError::EmptyLanguage(RuleDiagnostic {
				rule: rule.id,
				provenance: rule.provenance.clone(),
				message: "rule matches no strings (empty language); it is \
                          useless in a global scanner"
					.into(),
			}));
		}
		let occurrence_count = ctx.next_id;
		// The relation-cause budget governs this route exactly as it governs the
		// authored component stage: both derive the same structural FOLLOW relation,
		// and a rule whose relation is quadratic in its optional positions must be
		// refused before the first pair, cause map entry or component state exists
		// rather than after the relation is built. The uncapped `derive` stays for
		// routes that thread no limits object.
		let relations = PositionRelations::derive_bounded(
			&adapted.expr,
			occurrence_count,
			limits.position_relation_causes,
		)
		.map_err(|error| match &error {
			// Reachable, and the reason for the budget: the rule's structural FOLLOW
			// cause memberships exceed `Limits::position_relation_causes`. Reported
			// through the derive call's existing plan-scoped `Backend` family with
			// the rule and the typed cause named in the text, rather than
			// `ResourceLimit`, whose contract is exhaustion positively identified
			// through the *backend* automaton API. A dedicated typed `LexError`
			// variant mirroring `ExpressionExpansionLimit` is the identified upgrade
			// if this class ever needs machine classification rather than wording.
			PositionAlgebraError::RelationCauseLimitExceeded { causes, limit } => {
				let rule_id = rule.id;
				let provenance = rule.provenance.clone();
				LexError::Backend {
					message: format!(
						"shared-position route: rule {rule_id:?}{provenance_suffix} exceeded the \
                         relation-cause budget (RelationCauseLimitExceeded {{ causes: {causes}, \
                         limit: {limit} }}): its structural FOLLOW relation is too wide, so it is \
                         refused before any position pair is materialised — split the rule or \
                         narrow its optional and repeated groups",
						provenance_suffix =
							provenance.as_deref().map(|name| format!(" {name:?}")).unwrap_or_default(),
					),
				}
			}
		})?;
		// The algebra generated one fresh occurrence per counted copy. Each is
		// labelled with its authored origin's scalar symbol — a copy consumes exactly
		// what the operand it copies consumes, so only the identity is new, never the
		// language fact the position stands for. Appending in `relations.generated`
		// order keeps the component's state numbering reproducible.
		let mut positions = std::mem::take(&mut ctx.positions);
		if !relations.generated.is_empty() {
			let labelled: BTreeMap<OccurrenceId, &AuthoredPosition<(), ScalarSet, GenReason>> =
				positions.iter().map(|position| (position.occurrence, position)).collect();
			let mut copies = Vec::with_capacity(relations.generated.len());
			for (generated, origin) in &relations.generated {
				// A copy of an operator node (a group, an alternation) is part of the
				// copied *structure* but not a position: only a copy whose origin was
				// itself a labelled position consumes a scalar. Skipping the rest is
				// what keeps the generated states and the relation's endpoints in
				// lockstep.
				let Some(origin) = labelled.get(origin) else { continue };
				copies.push((*generated, origin.symbol.clone()));
			}
			for (generated, symbol) in copies {
				positions.push(AuthoredPosition {
					occurrence: generated,
					span: (),
					symbol,
					reason: GenReason::ScalarPosition,
				});
			}
		}
		let component =
			construct((), GenReason::SyntheticEntry, positions, &relations).map_err(|error| {
				LexError::Backend {
					message: format!(
						"shared-position route: position component construction failed ({error:?})"
					),
				}
			})?;
		let entry = route_shared_position(&mut thompson, &component)?;
		entries.push(entry);
		pattern_to_rule.push(rule.id);
	}

	// Combined anchored start and unanchored prefix, mirroring `compile`'s tail
	// exactly so the two candidate artifacts present the same observation shape.
	let start = thompson.add_union(entries).map_err(classify_nfa_error)?;
	let unanchored = thompson.add_empty().map_err(classify_nfa_error)?;
	let exit = thompson.add_empty().map_err(classify_nfa_error)?;
	let hub = thompson.add_empty().map_err(classify_nfa_error)?;
	let any_byte =
		thompson.add_range(Transition { start: 0, end: 255, next: hub }).map_err(classify_nfa_error)?;
	thompson.patch(unanchored, any_byte).map_err(classify_nfa_error)?;
	thompson.patch(unanchored, exit).map_err(classify_nfa_error)?;
	thompson.patch(hub, any_byte).map_err(classify_nfa_error)?;
	thompson.patch(hub, exit).map_err(classify_nfa_error)?;
	thompson.patch(exit, start).map_err(classify_nfa_error)?;

	let nfa = thompson.build(start, unanchored).map_err(classify_nfa_error)?;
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
	let start_state =
		dfa.start_state_forward(&Input::new(&[]).anchored(Anchored::Yes)).map_err(|error| {
			LexError::Backend { message: format!("DFA start-state resolution failed: {error}") }
		})?;

	crate::lexer::plan::GlobalScannerPlan::from_backend_dfa(
		spec,
		dfa,
		pattern_to_rule,
		start_state,
		nfa_memory_usage,
	)
}
// ===================================================================================
// Differential test harness
//
// The tests below are the executable evidence for the bridge design: the
// candidate route and the production HIR route are built from identical
// authored rules through the shared resolver, and compared at three levels —
// exact accepting rule sets at every endpoint (scalar and byte), the
// production scanner kernel's committed spans/skip/EOF behaviour, and typed
// refusal parity. Non-equivalence tests run in the ordinary suite; the
// machine-comparison tests require the `lex-equivalence` feature and reuse the
// existing symbolic comparator rather than any hash equality.
// ===================================================================================
#[cfg(test)]
mod tests {
	use std::collections::BTreeSet;
	use std::time::Instant;

	use regex_syntax::hir::Hir;

	use crate::component::{AuthoredPosition, PositionRelations};
	use crate::lexer::error::{ExpressionOwner, LexError};
	use crate::lexer::plan::GlobalScannerPlan;
	use crate::lexer::regular::{RegularExpression, RegularResolver, UnicodePropertyQuery};
	use crate::lexer::scanner::GlobalScanner;
	use crate::lexer::spec::{Disposition, LexicalRuleId, Pattern};
	use crate::lexer::{LexicalSpec, Limits, UnicodeScalarRange};
	use crate::pilot::token::{TargetSpan, TerminalSymbol};
	use crate::pilot::types::{NoTokenCause, TokenSource};
	use crate::source_expr::OccurrenceId;

	use super::{
		AdapterCtx, GenReason, ScalarBuilder, ScalarSet, adapt_hir, build_component, compile,
		compile_shared_position, materialised_position_count, normalize_scalar_ranges,
	};

	// ---------------------------------------------------------------------
	// Helpers
	// ---------------------------------------------------------------------

	/// Builds a spec from `(provenance/terminal, expression, skip)` triples.
	/// The name is generic over `AsRef<str>` so parameterized families (the
	/// nth-from-end discriminators) can name each rule with an owned string.
	fn spec_from<S: AsRef<str>>(rules: &[(S, RegularExpression, bool)]) -> LexicalSpec {
		let mut builder = LexicalSpec::builder();
		for (name, expression, skip) in rules {
			let name = name.as_ref();
			let disposition =
				if *skip { Disposition::Skip } else { Disposition::Emit(TerminalSymbol::terminal(name)) };
			builder.rule_with_provenance(Pattern::Regular(expression.clone()), disposition, name);
		}
		builder.build()
	}

	/// The states this route builds for one adapted rule: the authored positions plus
	/// every generated copy whose ORIGIN was itself a position. A copy of an operator
	/// node is copied structure, not a position — `compile_shared_position` skips it
	/// for exactly that reason — so counting `generated.len()` would overstate the
	/// route's position need and any budget measured against it.
	fn route_position_count(
		authored: &[AuthoredPosition<(), ScalarSet, GenReason>],
		generated: &[(OccurrenceId, OccurrenceId)],
	) -> usize {
		let authored_ids: BTreeSet<OccurrenceId> =
			authored.iter().map(|position| position.occurrence).collect();
		authored.len() + generated.iter().filter(|(_, origin)| authored_ids.contains(origin)).count()
	}

	/// Lowers one expression through the shared resolver to its resolved HIR.
	fn lower_hir(expression: &RegularExpression) -> Hir {
		let spec = spec_from(&[("probe", expression.clone(), false)]);
		let limits = Limits::default();
		let resolver = RegularResolver::new(&spec, &limits).unwrap();
		let (hir, _) = resolver.lower_rule(spec.rules()[0].id, expression).unwrap();
		hir
	}

	/// A real rule id for diagnostics-only parameters. `LexicalRuleId` has no
	/// public constructor, so the probe takes one from a throwaway spec.
	fn probe_rule_id() -> LexicalRuleId {
		let spec = spec_from(&[("probe", RegularExpression::literal("x"), false)]);
		spec.rules()[0].id
	}

	/// Everything a scanner observes over a full source: committed tokens with
	/// spans, and the end-of-source classification with its location.
	struct ScanResult {
		tokens: Vec<(String, TargetSpan)>,
		cause: NoTokenCause,
		eof_location: Option<TargetSpan>,
	}

	fn scan_all(source: &str, plan: &GlobalScannerPlan) -> ScanResult {
		let mut scanner = GlobalScanner::new(source, plan);
		let mut tokens = Vec::new();
		while let Some(symbol) = scanner.peek() {
			let span = scanner.token_span().expect("peek returned a token");
			tokens.push((symbol.name().to_string(), span));
			scanner.bump();
		}
		ScanResult { tokens, cause: scanner.no_token_cause(), eof_location: scanner.eof_location() }
	}

	/// Re-measures the authored language corpus on this route and prints the
	/// per-language and total structural FOLLOW cause memberships, so the pinned
	/// [`MEASURED_AUTHORED_MAXIMUM_RELATION_CAUSES`] bound can be re-derived instead
	/// of re-guessed whenever the charging owner changes.
	///
	/// Each authored rule is driven through this route's own machinery (`.lex` text
	/// → [`crate::syntax::lexer::parse`] → the shared resolver (so named fragments
	/// resolve) → adapter →
	/// [`PositionRelations::derive_bounded`](crate::component::PositionRelations::derive_bounded)
	/// at `usize::MAX`), and the constructed relation's `follow_causes` memberships
	/// are summed. Raw-regex rules are translated to HIR the way the production
	/// recognizer route translates them; this route refuses them earlier, so their
	/// numbers bound a future adaptation of that domain rather than a charge taken
	/// today.
	///
	/// Ignored because it reads an external corpus checkout. Run explicitly:
	///
	/// ```text
	/// PYGLOT_LANGUAGE_CORPUS=<languages dir> \
	///   cargo test -p pyglot --lib measure_authored_corpus_relation_causes -- --ignored --nocapture
	/// ```
	#[test]
	#[ignore = "reads the external authored language corpus"]
	fn measure_authored_corpus_relation_causes() {
		use crate::component::PositionRelations;

		let root = std::env::var("PYGLOT_LANGUAGE_CORPUS")
			.expect("set PYGLOT_LANGUAGE_CORPUS to the authored language corpus directory");
		let limits = Limits::default();
		let mut total_rules = 0usize;
		let mut total_causes = 0usize;
		let mut total_skipped = 0usize;
		let mut languages: Vec<std::path::PathBuf> = std::fs::read_dir(&root)
			.expect("corpus directory")
			.filter_map(|entry| entry.ok().map(|entry| entry.path()))
			.filter(|path| path.join("lexer.lex").is_file())
			.map(|path| path.file_name().expect("language directory name").into())
			.collect();
		languages.sort();
		for language in languages {
			let text =
				std::fs::read_to_string(std::path::Path::new(&root).join(&language).join("lexer.lex"))
					.expect("lexer.lex");
			let spec = crate::syntax::lexer::parse(&text)
				.unwrap_or_else(|error| panic!("{language:?}: authored source does not parse: {error:?}"));
			let resolver = RegularResolver::new(&spec, &limits).expect("resolver");
			let mut rules = 0usize;
			let mut causes = 0usize;
			// Rules this route refuses to adapt at all (a shape outside the scalar
			// construction domain, or a position-budget refusal). They are counted
			// explicitly: a total that silently SHRANK would otherwise look identical
			// to one that legitimately changed size.
			let mut skipped = 0usize;
			let mut widest: (usize, String, usize) = (0, String::new(), 0);
			for rule in spec.rules() {
				let hir = match &rule.pattern {
					Pattern::Regular(expression) => {
						resolver.lower_rule(rule.id, expression).expect("rule lowers").0
					}
					Pattern::Literal(literal) => Hir::literal(literal.as_bytes().to_vec()),
					Pattern::Regex(regex) => {
						let parsed = regex_syntax::ast::parse::Parser::new()
							.parse(regex)
							.unwrap_or_else(|error| panic!("{language:?}: raw regex: {error}"));
						regex_syntax::hir::translate::TranslatorBuilder::new()
							.build()
							.translate(regex, &parsed)
							.expect("raw regex translates")
					}
				};
				let mut ctx = AdapterCtx::new(&limits, rule.id, rule.provenance.clone());
				let Ok(adapted) = adapt_hir(&hir, &mut ctx) else {
					skipped += 1;
					continue;
				};
				let relations = PositionRelations::derive_bounded(&adapted.expr, ctx.next_id, usize::MAX)
					.expect("an uncapped budget measures the corpus");
				let memberships: usize = relations.follow_causes.values().map(|causes| causes.len()).sum();
				rules += 1;
				causes += memberships;
				if memberships > widest.0 {
					widest = (
						memberships,
						rule.provenance.clone().unwrap_or_default(),
						route_position_count(&ctx.positions, &relations.generated),
					);
				}
			}
			println!(
				"{language}: rules={rules} causes={causes} skipped={skipped} widest={widest:?}",
				language = language.display()
			);
			total_rules += rules;
			total_causes += causes;
			total_skipped += skipped;
		}
		println!("TOTAL rules={total_rules} causes={total_causes} skipped={total_skipped}");
	}

	// ---------------------------------------------------------------------
	// A. Scalar predicate normalization
	// ---------------------------------------------------------------------

	#[test]
	fn normalization_splits_and_never_closes_the_surrogate_gap() {
		// A char range that spans the surrogate gap contributes only its
		// non-surrogate halves; the gap is never encoded.
		let gap_spanning = UnicodeScalarRange {
			start: char::from_u32(0xD7FF).unwrap(),
			end: char::from_u32(0xE000).unwrap(),
		};
		let normalized = normalize_scalar_ranges([gap_spanning]);
		assert_eq!(normalized.len(), 2, "gap must split the range into two pieces");
		assert_eq!((normalized[0].start as u32, normalized[0].end as u32), (0xD7FF, 0xD7FF));
		assert_eq!((normalized[1].start as u32, normalized[1].end as u32), (0xE000, 0xE000));
		// D7FF and E000 are not adjacent (D7FF+1 = D800 is a surrogate), so
		// they must NOT merge.
		assert_ne!(normalized[0].end, normalized[1].start);
	}

	#[test]
	fn normalization_sorts_merges_overlap_and_adjacency() {
		let ranges = [
			UnicodeScalarRange { start: 'x', end: 'z' },
			UnicodeScalarRange { start: 'a', end: 'c' },
			UnicodeScalarRange { start: 'b', end: 'y' }, // overlaps both
		];
		let normalized = normalize_scalar_ranges(ranges);
		assert_eq!(normalized.len(), 1, "overlapping ranges merge into one");
		assert_eq!(normalized[0].start, 'a');
		assert_eq!(normalized[0].end, 'z');

		// Immediately adjacent ranges merge; the merge respects the scalar
		// domain (saturating add cannot overflow into a surrogate).
		let adjacent =
			[UnicodeScalarRange { start: 'a', end: 'c' }, UnicodeScalarRange { start: 'd', end: 'f' }];
		let normalized = normalize_scalar_ranges(adjacent);
		assert_eq!(normalized.len(), 1);
		assert_eq!((normalized[0].start, normalized[0].end), ('a', 'f'));
	}

	#[test]
	fn normalization_merge_never_shrinks_an_enclosing_interval() {
		// A contained piece must not shrink the enclosing interval: the merge
		// computes the union, so `[a,z]` followed by `[b,c]` stays `[a,z]`.
		// Latent contract defect, not producible misrecognition: the sole
		// production call site feeds it canonical regex-syntax `IntervalSet`
		// input (sorted, disjoint, non-adjacent), where the merge branch never
		// fires — this test pins the helper's own normalization contract.
		let ranges =
			[UnicodeScalarRange { start: 'a', end: 'z' }, UnicodeScalarRange { start: 'b', end: 'c' }];
		let got = normalize_scalar_ranges(ranges);
		assert_eq!(got, vec![UnicodeScalarRange { start: 'a', end: 'z' }]);
	}

	#[test]
	fn normalization_matches_an_independent_bitset_union_oracle() {
		// Independent union oracle over a small surrogate-free scalar domain
		// (0..=63): membership is computed by direct bit setting — no sorting,
		// no merging, no shared code path with the helper — and the normalized
		// output is expanded back into the same bitset. The family covers the
		// discriminating interval shapes (contained, equal-start, duplicated,
		// adjacent, gap-spanning, whole-domain, reversed-order singletons)
		// plus deterministic pseudo-random cases.
		const DOMAIN: u32 = 64;
		let bit = |scalar: u32| 1u64 << scalar;
		let mut cases: Vec<Vec<(u32, u32)>> = vec![
			vec![(0x10, 0x30), (0x20, 0x25)], // contained in the first piece
			vec![(0x20, 0x25), (0x20, 0x30)], // equal start, growing end
			vec![(0x20, 0x25), (0x20, 0x25)], // duplicated piece
			vec![(0x10, 0x1F), (0x20, 0x30)], // adjacent pieces
			vec![(0x10, 0x14), (0x20, 0x30)], // gap between pieces
			vec![(0x00, 0x3F)],               // the whole domain
			vec![(0x3F, 0x3F), (0x00, 0x00)], // reversed-order singletons
			vec![(0x05, 0x0A), (0x0B, 0x0F), (0x10, 0x14), (0x07, 0x08)], // overlapping run + contained
		];
		// Deterministic pseudo-random family (splitmix64-style LCG).
		let mut state = 0x9E37_79B9_7F4A_7C15u64;
		let mut next_scalar = move || {
			state = state.wrapping_mul(6364_1362_2384_6793_005).wrapping_add(1442_6950_4088_8963_407);
			((state >> 33) as u32) % DOMAIN
		};
		for _ in 0..50 {
			let count = 1 + (next_scalar() % 8) as usize;
			let mut intervals = Vec::with_capacity(count);
			for _ in 0..count {
				let a = next_scalar();
				let b = next_scalar();
				intervals.push((a.min(b), a.max(b)));
			}
			cases.push(intervals);
		}
		for case in &cases {
			let mut oracle = 0u64;
			for &(start, end) in case {
				for scalar in start..=end {
					oracle |= bit(scalar);
				}
			}
			let ranges: Vec<UnicodeScalarRange> = case
				.iter()
				.map(|&(start, end)| UnicodeScalarRange {
					start: char::from_u32(start).unwrap(),
					end: char::from_u32(end).unwrap(),
				})
				.collect();
			let normalized = normalize_scalar_ranges(ranges);
			// Expand the normalized output and pin the normalization contract:
			// sorted, disjoint, non-adjacent pieces covering exactly the union.
			let mut got = 0u64;
			let mut previous_end: Option<u32> = None;
			for range in &normalized {
				let (start, end) = (range.start as u32, range.end as u32);
				assert!(start <= end && end < DOMAIN, "piece within domain: {range:?}");
				if let Some(prev) = previous_end {
					assert!(start > prev.saturating_add(1), "pieces are non-adjacent: {range:?}");
				}
				previous_end = Some(end);
				for scalar in start..=end {
					got |= bit(scalar);
				}
			}
			assert_eq!(got, oracle, "normalization must equal the independent union for {case:?}");
		}
	}

	// ---------------------------------------------------------------------
	// B. Scalar component construction
	// ---------------------------------------------------------------------

	#[test]
	fn literal_component_is_a_chain_of_single_scalar_positions() {
		let hir = Hir::literal(b"ab".to_vec());
		let mut builder = ScalarBuilder::new(&Limits::default());
		let fragment = build_component(&hir, &mut builder, probe_rule_id(), &None).unwrap();
		let component = builder.finalize(fragment.start, fragment.end);
		// "ab" is two scalar positions: entry -> a -> b(final).
		assert_eq!(component.state_count, 3);
		assert_eq!(fragment.start, 0);
		assert_eq!(fragment.end, 2);
		assert!(!fragment.nullable && !fragment.empty);
		assert_eq!(component.finals.len(), 1);
		assert!(component.finals.contains(&2));
		// Every consuming transition consumes exactly one scalar.
		let consuming = component.transitions.iter().filter(|t| t.symbol.is_some()).count();
		assert_eq!(consuming, 2);
		for transition in &component.transitions {
			if let Some(set) = &transition.symbol {
				assert!(!set.is_empty());
				for range in set {
					assert!(range.start <= range.end);
					let start = range.start as u32;
					assert!(start < 0xD800 || start > 0xDFFF, "no surrogate scalar");
				}
			}
		}
	}

	#[test]
	fn class_component_normalizes_resolver_expanded_ranges() {
		// The resolver expands the property and the class into concrete scalar
		// ranges; the bridge only normalizes. A union of an explicit class and a
		// property lowers to an alternation whose class branch the bridge
		// normalizes into a single sorted, disjoint predicate.
		let expression = RegularExpression::alternation([
			RegularExpression::range('a', 'c'),
			RegularExpression::unicode_property(UnicodePropertyQuery::property("L")),
		]);
		let hir = lower_hir(&expression);
		let mut builder = ScalarBuilder::new(&Limits::default());
		let fragment = build_component(&hir, &mut builder, probe_rule_id(), &None).unwrap();
		let component = builder.finalize(fragment.start, fragment.end);
		assert!(!fragment.empty && !fragment.nullable);
		// Every consuming transition in the component is normalized.
		for transition in &component.transitions {
			if let Some(set) = &transition.symbol {
				let mut previous_end: Option<u32> = None;
				for range in set {
					let start = range.start as u32;
					let end = range.end as u32;
					assert!(start <= end);
					assert!(start < 0xD800 || start > 0xDFFF, "no surrogate scalar");
					if let Some(prev) = previous_end {
						assert!(start > prev.saturating_add(1), "pieces are non-adjacent");
					}
					previous_end = Some(end);
				}
			}
		}
	}

	#[test]
	fn repetition_expands_per_occurrence_without_sharing_state() {
		// "ab"{2,3}: two mandatory copies plus one optional copy, each a fresh
		// construction. A bounded count needs distinct consuming positions, so
		// no two occurrences may share a scalar state.
		let expression =
			RegularExpression::sequence([RegularExpression::literal("ab")]).repeat(2, Some(3));
		let hir = lower_hir(&expression);
		let mut builder = ScalarBuilder::new(&Limits::default());
		let fragment = build_component(&hir, &mut builder, probe_rule_id(), &None).unwrap();
		let component = builder.finalize(fragment.start, fragment.end);
		assert!(!fragment.nullable, "min=2 over a non-nullable body is not nullable");
		// Each "ab" copy is 3 states (entry + 2 scalar positions); the optional
		// wrapper adds entry+exit. 2 mandatory + 1 optional(3+2) = 6 + 5 = 11.
		assert_eq!(component.state_count, 11);
		// Distinct consuming positions: the literal 'a' transitions appear in
		// three different `from` states (one per occurrence), proving no sharing.
		let a_froms: std::collections::BTreeSet<usize> = component
			.transitions
			.iter()
			.filter(|t| {
				t.symbol
					.as_ref()
					.is_some_and(|set| set.len() == 1 && set[0].start == 'a' && set[0].end == 'a')
			})
			.map(|t| t.from)
			.collect();
		assert_eq!(a_froms.len(), 3, "each occurrence has its own 'a' position");
	}

	#[test]
	fn empty_child_repetition_mirrors_the_resolver_algebra() {
		// The resolver replaces a repetition whose child denotes the empty
		// language (`Hir::fail()`) with `min == 0 ? empty word : nothing`. The
		// component walk is total over that shape too, carrying the same algebra
		// in its language properties. (The resolver normalizes this away before
		// lowering, so the walk meets it only as a defensive totality case.)
		let fail_sub = Hir::fail();
		let zero = Hir::repetition(regex_syntax::hir::Repetition {
			min: 0,
			max: Some(0),
			greedy: true,
			sub: Box::new(fail_sub.clone()),
		});
		let mut builder = ScalarBuilder::new(&Limits::default());
		let fragment = build_component(&zero, &mut builder, probe_rule_id(), &None).unwrap();
		assert!(fragment.nullable && !fragment.empty, "{{0,0}} denotes the empty word");

		let positive = Hir::repetition(regex_syntax::hir::Repetition {
			min: 2,
			max: Some(2),
			greedy: true,
			sub: Box::new(fail_sub),
		});
		let mut builder = ScalarBuilder::new(&Limits::default());
		let fragment = build_component(&positive, &mut builder, probe_rule_id(), &None).unwrap();
		assert!(fragment.empty, "a positive count over an empty-language body matches nothing");
	}

	// ---------------------------------------------------------------------
	// C. Typed refusals and shared-contract parity
	// ---------------------------------------------------------------------

	/// A named candidate route reduced to the shape a refusal comparison needs.
	/// The routes return different artifact types (the scalar bridge returns a
	/// candidate recognizer plan, the shared-position route a production-shaped
	/// scanner plan); a refusal comparison only observes *whether* a route
	/// refused and with which typed error, so every route reduces to the same
	/// `Result<(), LexError>` shape — including production itself.
	type RefusalRoute = (&'static str, fn(&LexicalSpec, &Limits) -> Result<(), LexError>);

	fn production_route(spec: &LexicalSpec, limits: &Limits) -> Result<(), LexError> {
		GlobalScannerPlan::build(spec, limits).map(|_| ())
	}

	fn bridge_route(spec: &LexicalSpec, limits: &Limits) -> Result<(), LexError> {
		compile(spec, limits).map(|_| ())
	}

	fn shared_position_route(spec: &LexicalSpec, limits: &Limits) -> Result<(), LexError> {
		compile_shared_position(spec, limits).map(|_| ())
	}

	/// The candidate routes the shared contract is pinned against: the scalar
	/// epsilon bridge and the experimental shared-position route, both against
	/// production.
	const SHARED_CONTRACT_ROUTES: &[RefusalRoute] =
		&[("bridge", bridge_route), ("shared-position", shared_position_route)];

	/// Every route under comparison must refuse a malformed spec with the
	/// identical typed error.
	///
	/// Two claims per route. (1) Exact diagnostic equality against production:
	/// same `LexError` variant, rule identity and message. This is the strong
	/// form of the mirror claim — a *shared-contract* refusal is not merely
	/// classified alike by every route, it is the byte-identical diagnostic,
	/// because it is produced by shared code (the shared resolver, the shared
	/// `validate_hir` contract, the shared nullable/empty checks). (2) The
	/// [`refusal_cause`] classification is additionally compared across all
	/// routes; the classification claim is the one that survives where
	/// deliberate route-specific wording prevents exact equality (the raw-regex
	/// domain boundary, route-local budget backstops).
	fn assert_same_refusal(spec: &LexicalSpec, label: &str, routes: &[RefusalRoute]) {
		assert_same_refusal_with_limits(spec, label, routes, &Limits::default())
	}

	/// [`assert_same_refusal`] with explicit limits, for refusal classes that
	/// are budgets (the shared resolver expansion budget fires identically on
	/// every route only once the shared budget is configured to bind).
	fn assert_same_refusal_with_limits(
		spec: &LexicalSpec,
		label: &str,
		routes: &[RefusalRoute],
		limits: &Limits,
	) {
		let production = production_route(spec, limits);
		let production_cause = production.as_ref().err().map(refusal_cause);
		let mut causes: Vec<(&str, String)> = Vec::new();
		for (route, build) in routes {
			match (&production, build(spec, limits)) {
				(Ok(_), Ok(())) => panic!("{label}: both routes unexpectedly accepted"),
				(Err(production_error), Err(candidate_error)) => {
					assert_eq!(
						format!("{production_error:?}"),
						format!("{candidate_error:?}"),
						"{label}: the {route} route's typed refusal must match production exactly"
					);
					causes.push((route, refusal_cause(&candidate_error)));
				}
				(Ok(_), Err(candidate_error)) => {
					panic!("{label}: {route} refused but production accepted: {candidate_error:?}")
				}
				(Err(production_error), Ok(())) => {
					panic!("{label}: production refused but {route} accepted: {production_error:?}")
				}
			}
		}
		if let Some(production_cause) = &production_cause {
			for (route, cause) in &causes {
				assert_eq!(
					cause, production_cause,
					"{label}: the {route} route and production must classify the refusal identically"
				);
			}
		}
	}

	#[test]
	fn shared_contract_refusals_are_identical_across_routes() {
		// Nullable rule: the scanner requires progress.
		assert_same_refusal(
			&spec_from(&[("nullable", RegularExpression::Epsilon, false)]),
			"nullable",
			SHARED_CONTRACT_ROUTES,
		);
		// Empty language: useless in a global scanner.
		assert_same_refusal(
			&spec_from(&[("empty", RegularExpression::Never, false)]),
			"empty language",
			SHARED_CONTRACT_ROUTES,
		);
		// Reversed character range: the shared resolver refuses it identically.
		assert_same_refusal(
			&spec_from(&[("reversed", RegularExpression::range('z', 'a'), false)]),
			"reversed range",
			SHARED_CONTRACT_ROUTES,
		);
		// Unknown definition reference.
		assert_same_refusal(
			&spec_from(&[("unknown", RegularExpression::reference("nope"), false)]),
			"unknown definition",
			SHARED_CONTRACT_ROUTES,
		);
		// Empty specification.
		assert_same_refusal(
			&LexicalSpec::builder().build(),
			"empty specification",
			SHARED_CONTRACT_ROUTES,
		);
	}

	#[test]
	fn definition_cycles_and_duplicates_are_identical_across_routes() {
		let mut builder = LexicalSpec::builder();
		builder.define("A", RegularExpression::reference("B"));
		builder.define("B", RegularExpression::reference("A"));
		builder.rule_with_provenance(
			Pattern::Regular(RegularExpression::reference("A")),
			Disposition::Emit(TerminalSymbol::terminal("cyclic")),
			"cyclic",
		);
		assert_same_refusal(&builder.build(), "definition cycle", SHARED_CONTRACT_ROUTES);

		let mut builder = LexicalSpec::builder();
		builder.define("D", RegularExpression::literal("x"));
		builder.define("D", RegularExpression::literal("y"));
		builder.rule_with_provenance(
			Pattern::Regular(RegularExpression::reference("D")),
			Disposition::Emit(TerminalSymbol::terminal("dup")),
			"dup",
		);
		assert_same_refusal(&builder.build(), "duplicate definition", SHARED_CONTRACT_ROUTES);
	}

	#[test]
	fn shared_resolver_expansion_budget_refusal_is_identical_across_routes() {
		// The regular-expression expansion budget is charged inside the shared
		// resolver, BEFORE any route-specific construction runs, so a refusal
		// through it is a shared typed resource class: every route must report
		// the identical `ExpressionExpansionLimit` diagnostic (owner, limit).
		// This distinguishes the shared budget from the route-local backstops
		// (`scalar-budget` / `shared-position-budget`), which are deliberately
		// route-specific by construction — see
		// route_local_budget_refusals_classify_as_distinct_resource_causes.
		// A 16-range class is charged 16 nodes against a limit of 8 on all
		// three routes; no class merging happens before the charge.
		let ranges: Vec<UnicodeScalarRange> = (0..16u32)
			.map(|k| {
				UnicodeScalarRange::new(
					char::from_u32(0x41 + 3 * k).expect("valid scalar"),
					char::from_u32(0x41 + 3 * k + 1).expect("valid scalar"),
				)
			})
			.collect();
		let spec = spec_from(&[("class", RegularExpression::character_class(ranges), false)]);
		let limits = Limits { regular_expression_expansion: 8, ..Limits::default() };
		assert_same_refusal_with_limits(
			&spec,
			"shared resolver expansion budget",
			SHARED_CONTRACT_ROUTES,
			&limits,
		);
	}

	#[test]
	fn raw_regex_rules_are_an_explicit_bridge_domain_boundary() {
		// The production HIR path remains authoritative for raw regex rules; the
		// bridge refuses them with a typed diagnostic rather than silently
		// recognizing them by a different route.
		let mut builder = LexicalSpec::builder();
		builder.emit_regex("[a-z]+", "lower");
		let spec = builder.build();
		assert!(GlobalScannerPlan::build_default(&spec).is_ok(), "production accepts the regex rule");
		let error = compile(&spec, &Limits::default()).expect_err("bridge must refuse");
		match error {
			LexError::Unsupported(diagnostic) => {
				assert!(
					diagnostic.message.contains("outside the scanner bridge's scalar construction domain"),
					"refusal must name the domain boundary: {}",
					diagnostic.message
				);
			}
			other => panic!("expected a typed Unsupported refusal, got {other:?}"),
		}
	}

	#[test]
	fn shared_position_route_refuses_raw_regex_with_the_same_classification_as_the_bridge() {
		// The shared-position route's documented mirror claim covers the raw-regex
		// refusal class: a raw regex rule is outside its scalar construction
		// domain exactly as it is outside the bridge's. The refusal messages name
		// their own route on purpose (see
		// raw_regex_refusal_wording_is_deliberately_route_specific), so exact
		// diagnostic equality cannot hold between the two candidate routes; the
		// shared classification is the claim that can. Production stays
		// authoritative for raw regex and accepts the same spec.
		let spec = regex_fixture_spec();
		assert!(
			GlobalScannerPlan::build_default(&spec).is_ok(),
			"production remains authoritative for raw regex rules"
		);
		let bridge_error = compile(&spec, &Limits::default())
			.expect_err("the scalar bridge must refuse a raw regex rule");
		let shared_error = compile_shared_position(&spec, &Limits::default())
			.expect_err("the shared-position route must refuse a raw regex rule");
		let bridge_diag = match &bridge_error {
			LexError::Unsupported(diagnostic) => diagnostic,
			other => panic!("bridge: expected a typed Unsupported refusal, got {other:?}"),
		};
		let shared_diag = match &shared_error {
			LexError::Unsupported(diagnostic) => diagnostic,
			other => panic!("shared-position: expected a typed Unsupported refusal, got {other:?}"),
		};
		// Same authored rule refused, with the same rule identity fields; only
		// the domain sentence of the message differs, by route (pinned by
		// raw_regex_refusal_wording_is_deliberately_route_specific).
		assert_eq!(
			bridge_diag.rule, shared_diag.rule,
			"both candidate routes must refuse the same authored rule"
		);
		assert_eq!(bridge_diag.provenance, shared_diag.provenance);
		assert_eq!(
			refusal_cause(&bridge_error),
			refusal_cause(&shared_error),
			"both candidate routes must classify the raw-regex refusal identically"
		);
	}

	#[test]
	fn raw_regex_refusal_wording_is_deliberately_route_specific() {
		// The raw-regex refusal messages name their own route on purpose: each
		// message tells a maintainer *which* construction domain refused, while
		// production remains the authoritative HIR path for the pattern itself.
		// This test pins the per-route wording so that an accidental unification
		// of the two messages (or a silent rewording) fails here rather than
		// quietly erasing the route attribution in diagnostics.
		let spec = regex_fixture_spec();
		let message = |route: &str, error: LexError| match error {
			LexError::Unsupported(diagnostic) => diagnostic.message,
			other => panic!("{route}: expected a typed Unsupported refusal, got {other:?}"),
		};
		let bridge =
			message("bridge", compile(&spec, &Limits::default()).expect_err("bridge must refuse"));
		let shared = message(
			"shared-position",
			compile_shared_position(&spec, &Limits::default())
				.expect_err("shared-position route must refuse"),
		);
		assert!(
			bridge
				.contains("raw regex rules are outside the scanner bridge's scalar construction domain"),
			"the bridge message must name the scanner bridge domain: {bridge}"
		);
		assert!(
			shared.contains(
				"raw regex rules are outside the shared-position route's scalar construction domain"
			),
			"the shared-position message must name the shared-position domain: {shared}"
		);
		assert_ne!(
			bridge, shared,
			"the two refusal messages are deliberately route-specific; unifying them is a \
			 diagnostics change that must be a deliberate, reviewed decision"
		);
	}

	/// The raw-regex domain-boundary fixture: production accepts it, both
	/// candidate routes refuse it with a route-attributing diagnostic.
	fn regex_fixture_spec() -> LexicalSpec {
		let mut builder = LexicalSpec::builder();
		builder.emit_regex("[a-z]+", "lower");
		builder.build()
	}

	#[test]
	fn scalar_state_budget_is_a_typed_resource_refusal() {
		// A large bounded repetition exceeds the bridge's scalar state budget.
		// min=1 keeps the rule non-nullable so the shared contract admits it and
		// the bridge-local budget backstop is what refuses. The budget must fail
		// typed (never panic or silently succeed), and the Thompson heap limit
		// stays authoritative.
		let spec =
			spec_from(&[("big", RegularExpression::range('a', 'a').repeat(1, Some(500)), false)]);
		let limits = Limits { nfa_size: 8 * 64, ..Limits::default() };
		let error = compile(&spec, &limits).expect_err("scalar budget must refuse");
		match error {
			LexError::ResourceLimit { message } => {
				assert!(message.contains("state budget"), "refusal must name the budget: {message}")
			}
			other => panic!("expected ResourceLimit, got {other:?}"),
		}
	}

	#[test]
	fn route_local_budget_refusals_classify_as_distinct_resource_causes() {
		// The two candidate routes' local budget backstops are distinct typed
		// resource classes: the scalar bridge counts scalar component states
		// (`scalar-budget`), the shared-position route counts generated authored
		// positions (`shared-position-budget`). Both are derived from the same
		// `nfa_size / 8` formula, but they measure different quantities, so the
		// refusal causes are deliberately NOT a shared class. This test pins
		// that boundary: each route fires on its own class, neither fires on the
		// other's fixture, and the `refusal_cause` classification reports the
		// two backstops apart. It is the resource-side counterpart of the
		// raw-regex wording pin: parity claims bind where a class is shared and
		// must not be stretched over classes that differ by construction.
		let spec =
			spec_from(&[("big", RegularExpression::range('a', 'a').repeat(1, Some(500)), false)]);
		let limits = Limits { nfa_size: 8 * 64, ..Limits::default() };
		let bridge_error =
			refusal_cause(&compile(&spec, &limits).expect_err("scalar budget must refuse"));
		let shared_error = refusal_cause(
			&compile_shared_position(&spec, &limits)
				.expect_err("shared-position position budget must refuse"),
		);
		assert_eq!(bridge_error, "scalar-budget");
		assert_eq!(shared_error, "shared-position-budget");
		assert_ne!(
			bridge_error, shared_error,
			"the two route-local backstops measure different quantities and must stay distinct classes"
		);

		// The shared resolver expansion budget is likewise NOT one of the
		// route-local classes: at the same tight `nfa_size` the class fixture is
		// non-nullable and well inside the expansion budget, so the bridge
		// refuses only through its own state backstop. (The shared-position
		// route's class-fixture behavior is pinned by the shared resolver
		// expansion-budget parity test, not here.)
		let ranges: Vec<UnicodeScalarRange> = (0..16u32)
			.map(|k| {
				UnicodeScalarRange::new(
					char::from_u32(0x41 + 3 * k).expect("valid scalar"),
					char::from_u32(0x41 + 3 * k + 1).expect("valid scalar"),
				)
			})
			.collect();
		let class_spec = spec_from(&[("class", RegularExpression::character_class(ranges), false)]);
		let class_cause =
			refusal_cause(&compile(&class_spec, &limits).expect_err("scalar budget must refuse"));
		assert_ne!(
			class_cause, "shared-position-budget",
			"a class fixture must not report the shared-position route's budget"
		);
	}

	// ---------------------------------------------------------------------
	// C2. Resource budget sweep
	// ---------------------------------------------------------------------

	/// A one-line cause for a refusal: which limit fired, not the full message.
	/// Two refusal families deliberately carry route-specific message wording
	/// (the raw-regex domain boundary names its route; each route-local budget
	/// backstop names what it measures) while remaining ONE shared class; they
	/// are classified here by the invariant part of their wording so parity
	/// claims can be made at the classification level. Classes whose wording
	/// difference is the claim (the two budget backstops) keep their distinct
	/// classes; the raw-regex family shares the `raw-regex-domain` class across
	/// the routes that refuse it.
	fn refusal_cause(error: &LexError) -> String {
		match error {
			LexError::ResourceLimit { message } => {
				if message.contains("state budget") {
					"scalar-budget".to_string()
				} else if message.contains("position budget") {
					"shared-position-budget".to_string()
				} else if message.contains("NFA construction failed") {
					"thompson-limit".to_string()
				} else if message.contains("DFA construction failed") {
					"dfa-limit".to_string()
				} else {
					format!("resource({message})")
				}
			}
			LexError::Unsupported(diagnostic)
				if diagnostic.message.starts_with("raw regex rules are outside the") =>
			{
				"raw-regex-domain".to_string()
			}
			other => format!("{other:?}"),
		}
	}

	/// Builds `rungs` optional single-scalar positions behind one mandatory
	/// position. Its sequence-frontier charge is the triangular number
	/// `rungs·(rungs+1)/2`: the mandatory position raises the frontier height to
	/// 1, and each optional rung charges the height above it before adding its own
	/// last position. Every rung is the same scalar because the charge counts
	/// position *occurrences*, not distinct scalars.
	fn optional_ladder(rungs: usize) -> RegularExpression {
		RegularExpression::sequence(
			std::iter::once(RegularExpression::range('x', 'x'))
				.chain((0..rungs).map(|_| RegularExpression::range('a', 'a').optional())),
		)
	}

	/// The shared-position route derives the same structural FOLLOW relation as
	/// the authored component stage, so `Limits::position_relation_causes` governs
	/// it as well: a rule of 30 optional positions behind one mandatory position
	/// charges 30·31/2 = 465 cause memberships and must be refused before the first
	/// pair exists, not after the relation is built.
	///
	/// The refusal stays in the derive call's existing plan-scoped `Backend` family
	/// (see the call site for why not `ResourceLimit`), is rule-scoped, and names
	/// the typed cause with its saturated count in the text. It is deliberately
	/// *not* one of the two route-local allocation-backstop classes pinned above:
	/// those count scalar states and generated positions, this counts cause
	/// memberships.
	#[test]
	fn relation_cause_budget_refuses_a_wide_rule_on_the_shared_position_route() {
		let exact = 465usize;
		let spec = spec_from(&[("wide", optional_ladder(30), false)]);

		let error = compile_shared_position(
			&spec,
			&Limits { position_relation_causes: exact - 1, ..Limits::default() },
		)
		.expect_err("one membership below the exact count must refuse");
		let LexError::Backend { message } = &error else {
			panic!("the refusal must stay in the derive route's Backend family, got {error:?}");
		};
		for expected in
			["RelationCauseLimitExceeded", "causes: 465", "limit: 464", "\"wide\"", "relation-cause"]
		{
			assert!(
				message.contains(expected),
				"the refusal text must carry {expected:?}; got: {message}"
			);
		}
		let cause = refusal_cause(&error);
		assert_ne!(cause, "scalar-budget", "not the scalar bridge's state backstop");
		assert_ne!(cause, "shared-position-budget", "not the adapter's position backstop");

		compile_shared_position(
			&spec,
			&Limits { position_relation_causes: exact, ..Limits::default() },
		)
		.expect("the exact membership count must admit");
		compile_shared_position(&spec, &Limits::default())
			.expect("the default budget admits this rule");
	}

	/// Upper bound measured across the authored language corpus on this route, in
	/// structural FOLLOW cause memberships of one rule: 169 (`csharp` `REAL`, 72
	/// route positions), then `lua-5.4-expanded` `STRING` 114, `json` `STRING`
	/// 22 and `pyglot-query` `EMPTY_CATEGORY` 17 — 213 rules and 1 129 memberships
	/// in total, every one of them admitted at an uncapped budget — the run also
	/// reports `skipped=0`, so a total that moves is a changed charge and never a rule
	/// that silently stopped adapting (the position figure counts only position
	/// copies: a copied operator is structure, not a state).
	///
	/// Measured by driving each authored rule through this route's own machinery
	/// (`.lex` source → [`crate::syntax::lexer::parse`] → shared resolver → adapter →
	/// [`PositionRelations::derive_bounded`](crate::component::PositionRelations::derive_bounded)
	/// at a `usize::MAX` budget) and summing the constructed relation's
	/// `follow_causes` memberships — executable as the ignored
	/// [`measure_authored_corpus_relation_causes`] below, which prints these figures
	/// per language. Raw-regex rules were included by translating them to HIR the way
	/// the production recognizer route does; the shared-position route itself refuses
	/// them earlier, so their numbers bound a future adaptation of that domain rather
	/// than a charge taken today. The authority for real authored files stays the
	/// language repository's own end-to-end suite: this constant is only the pinned
	/// headroom bound a future default change has to clear.
	///
	/// Counted repetitions are charged as counted repetitions (one boundary per copy
	/// beyond the first, [`component::derive_node`](crate::component::derive_node)),
	/// which is what moved these figures when the charge moved to the algebra: the
	/// `lua-5.4-expanded` `STRING` rule fell 116 → 114 and the corpus total
	/// 1 137 → 1 129, while the widest rule (`csharp` `REAL`) held at 169 because its
	/// memberships come from authored optional groups and loops, not from counts.
	/// Runs of two copies or fewer charge identically either way; only runs of three
	/// or more were being over-priced.
	const MEASURED_AUTHORED_MAXIMUM_RELATION_CAUSES: usize = 169;

	/// The default relation-cause budget keeps roughly 590× the widest measured
	/// authored rule, and its bite is still observable at that size: a ladder ten
	/// times past the corpus maximum admits, while the first ladder whose
	/// triangular charge passes the default is refused with the saturated count.
	/// The refusing case is the cheap one precisely because the gate runs before
	/// any pair is materialised.
	#[test]
	fn relation_cause_budget_default_keeps_measured_authored_headroom() {
		let default = Limits::default().position_relation_causes;
		assert!(
			default >= 100 * MEASURED_AUTHORED_MAXIMUM_RELATION_CAUSES,
			"the default must keep at least two orders of magnitude over the widest measured \
			 authored rule ({MEASURED_AUTHORED_MAXIMUM_RELATION_CAUSES}), got {default}"
		);

		// Ten times the measured maximum: 58 rungs charge 58·59/2 = 1 711.
		let ten_times = spec_from(&[("tenfold", optional_ladder(58), false)]);
		compile_shared_position(&ten_times, &Limits::default())
			.expect("a rule ten times past the widest measured authored rule must admit");

		// The first triangular charge above the default, refused before
		// construction: 447 rungs charge 447·448/2 = 100 128, reported saturated
		// at limit + 1.
		let over = spec_from(&[("pathological", optional_ladder(447), false)]);
		let error = compile_shared_position(&over, &Limits::default())
			.expect_err("a rule whose charge passes the default must refuse");
		let LexError::Backend { message } = &error else {
			panic!("expected the relation-cause Backend refusal, got {error:?}");
		};
		for expected in ["RelationCauseLimitExceeded", "causes: 100001", "limit: 100000"] {
			assert!(
				message.contains(expected),
				"the refusal must report the saturated count {expected:?}, got: {message}"
			);
		}
	}

	/// Measures one expression through this route's own construction machinery:
	/// the structural FOLLOW cause memberships `Limits::position_relation_causes`
	/// bounds, and the number of component states (one per position, including the
	/// copies the algebra generated for counted repetitions).
	///
	/// Pinned numbers in this module are measured, not derived from the formula: the
	/// formula and the construction agreeing on a shape is the evidence that the
	/// gate charges what the construction materialises.
	fn measured_relation_shape(expression: &RegularExpression) -> (usize, usize) {
		use crate::component::PositionRelations;

		let hir = lower_hir(expression);
		let limits = Limits::default();
		let mut ctx = AdapterCtx::new(&limits, probe_rule_id(), None);
		let adapted = adapt_hir(&hir, &mut ctx).expect("the fixture adapts");
		let relations = PositionRelations::derive_bounded(&adapted.expr, ctx.next_id, usize::MAX)
			.expect("an uncapped budget measures the true size");
		let memberships = relations.follow_causes.values().map(|causes| causes.len()).sum();
		(memberships, route_position_count(&ctx.positions, &relations.generated))
	}

	/// Counted repetition charges its copies, not the transitive closure of a
	/// desugaring — and all three routes agree on the shape at the default budget.
	///
	/// `x{1,n}` used to reach the position algebra as `x x? x? …`. A run of
	/// *authored* optional children really does have to be closed transitively (any
	/// subset can be skipped), so the sequence frontier priced that desugaring at
	/// `n(n+1)/2` memberships: `a{1,500}` cost 124 750 and the default budget of
	/// 100 000 refused it while the production recognizer and the scalar bridge both
	/// built the rule. The count is now handed to the algebra as a count, so the
	/// relation carries `n-1` consecutive copy boundaries instead — and the two
	/// ladder sizes that straddled the old refusal point (`{1,447}`, whose triangular
	/// charge of 100 128 was the first above the default, and `{1,448}`) are admitted.
	#[test]
	fn wide_counted_repetition_charges_its_true_size_and_agrees() {
		for (rungs, charge) in [(447usize, 446usize), (448, 447), (500, 499)] {
			let expression = RegularExpression::range('a', 'a').repeat(1, Some(rungs as u32));
			let (memberships, positions) = measured_relation_shape(&expression);
			assert_eq!(
				(memberships, positions),
				(charge, rungs),
				"a counted run carries one boundary per copy beyond the first, and one \
                 state per copy"
			);
			// Agreement, not just admission: all three routes are built at the policy
			// default and must commit the same tokens on the words that separate the
			// language (`a`, a short run, exactly `max` copies, one past, a non-match).
			let spec = spec_from(&[(format!("ladder{rungs}"), expression, false)]);
			let full = "a".repeat(rungs);
			let witnesses = ["a", "aa", full.as_str(), &format!("{full}a"), "b"];
			assert_shared_position_parity(&spec, &format!("ladder(a{{1,{rungs}}})"), &witnesses);
			compile_shared_position(&spec, &Limits::default())
				.unwrap_or_else(|error| panic!("a{{1,{rungs}}} must admit at the default: {error:?}"));
		}

		// Agreement on the witnesses that separate the languages: one copy, exactly
		// `max` copies, one past `max`, and a non-matching byte.
		let (label, spec, witnesses) = counted_repeat_family();
		let witnesses: Vec<&str> = witnesses.iter().map(String::as_str).collect();
		assert_shared_position_parity(&spec, label, &witnesses);

		// The gate keeps its bite in the other direction, and stays pessimistic: it
		// refuses from the true size, reported saturated at `limit + 1`, and it is
		// still the relation-cause refusal rather than either allocation backstop.
		let (_, spec, _) = counted_repeat_family();
		let tight = Limits { position_relation_causes: 498, ..Limits::default() };
		let error = compile_shared_position(&spec, &tight)
			.expect_err("499 memberships do not fit a budget of 498");
		let LexError::Backend { message } = &error else {
			panic!("expected the relation-cause Backend refusal, got {error:?}");
		};
		for expected in ["RelationCauseLimitExceeded", "causes: 499", "limit: 498"] {
			assert!(message.contains(expected), "the refusal must report {expected:?}, got: {message}");
		}
		assert_ne!(refusal_cause(&error), "scalar-budget", "not the scalar bridge's backstop");
		assert_ne!(
			refusal_cause(&error),
			"shared-position-budget",
			"not the adapter's position backstop: the copies are charged against the \
             relation budget, and the positions against theirs"
		);
	}

	/// A nested count reserves what it will actually materialise, so this route's
	/// own position budget is the refusal that fires — typed and before any
	/// allocation — rather than a later backstop that names the wrong resource.
	///
	/// `(a{1,100}){1,100}` holds 100 authored scalar positions and materialises
	/// 10 000: every outer copy re-instantiates the inner count's copies too. An
	/// earlier form of [`materialised_position_count`] priced an operand at its
	/// authored leaves only, so this shape reserved 100, passed the reserve and the
	/// derive, and was refused downstream by the fragment builder's heap limit — a
	/// refusal message naming a budget that never governed it.
	#[test]
	fn nested_counts_reserve_their_materialised_positions_before_deriving() {
		let nested = RegularExpression::range('a', 'a').repeat(1, Some(100)).repeat(1, Some(100));
		let spec = spec_from(&[("nested", nested, false)]);
		// 500 positions: room for the authored positions and the inner count's
		// copies, far below the 10 000 the outer count instantiates.
		let tight = Limits { nfa_size: 500 * 8, ..Limits::default() };
		let error = compile_shared_position(&spec, &tight)
			.expect_err("a nested count must reserve the positions its copies materialise");
		assert_eq!(
			refusal_cause(&error),
			"shared-position-budget",
			"the position budget must be the refusal that fires, not a downstream backstop: \
             {error:?}"
		);
		let LexError::ResourceLimit { message } = &error else {
			panic!("expected the route's typed position-budget refusal, got {error:?}");
		};
		for expected in ["position budget", "4000 bytes"] {
			assert!(
				message.contains(expected),
				"the refusal must name the position budget and its origin ({expected:?}): {message}"
			);
		}

		// Exactness, not merely "some bound": the reserved quantity IS the eventual
		// materialisation, because an outer copy re-instantiates everything the operand
		// materialises — its own copies included. The authored leaves of the nested
		// shapes below are 3 and 100, so an authored-only reserve under-counts both.
		for (expression, expected) in [
			(RegularExpression::range('a', 'a').repeat(1, Some(4)), 4),
			(RegularExpression::range('a', 'a').repeat(2, None), 3),
			(RegularExpression::range('a', 'a').repeat(1, Some(3)).repeat(1, Some(3)), 9),
			(RegularExpression::range('a', 'a').repeat(1, Some(100)).repeat(1, Some(100)), 10_000),
		] {
			let hir = lower_hir(&expression);
			let mut ctx = AdapterCtx::new(&Limits::default(), probe_rule_id(), None);
			let adapted = adapt_hir(&hir, &mut ctx).expect("the fixture adapts");
			assert_eq!(
				materialised_position_count(&adapted.expr),
				expected,
				"the reserve must equal the positions the algebra will materialise"
			);
		}

		// And the two numbers are the same quantity: what the reserve charges is what
		// the route builds states for. `(a|b){1,3}` copies a two-branch alternation,
		// whose copies are structure rather than positions, so this also pins that the
		// reserve does not over-count copied operators.
		let copied_operands = RegularExpression::alternation([
			RegularExpression::range('a', 'a'),
			RegularExpression::range('b', 'b'),
		])
		.repeat(1, Some(3));
		let hir = lower_hir(&copied_operands);
		let mut ctx = AdapterCtx::new(&Limits::default(), probe_rule_id(), None);
		let adapted = adapt_hir(&hir, &mut ctx).expect("the fixture adapts");
		let relations = PositionRelations::derive_bounded(&adapted.expr, ctx.next_id, usize::MAX)
			.expect("an uncapped budget measures the true size");
		let built = route_position_count(&ctx.positions, &relations.generated);
		assert_eq!(
			materialised_position_count(&adapted.expr),
			built,
			"(a|b){{1,3}} materialises three positions and builds three states; the copied \
             alternation adds structure, not positions"
		);
	}

	/// Scans `witnesses` through two already-built plans and asserts the
	/// committed token streams, end cause and end location agree. Equivalence
	/// is only ever claimed where both routes produced an artifact: a
	/// single-route refusal yields no pair to compare, so it is reported as a
	/// typed resource result, never as a language mismatch.
	fn assert_plan_agreement(
		label: &str,
		production: &GlobalScannerPlan,
		bridge_plan: &GlobalScannerPlan,
		witnesses: &[String],
	) {
		for witness in witnesses {
			let production_result = scan_all(witness, production);
			let bridge_result = scan_all(witness, bridge_plan);
			assert_eq!(
				bridge_result.tokens, production_result.tokens,
				"{label}: committed token streams differ for {witness:?}"
			);
			assert_eq!(
				bridge_result.cause, production_result.cause,
				"{label}: end-of-source cause differs for {witness:?}"
			);
			assert_eq!(
				bridge_result.eof_location, production_result.eof_location,
				"{label}: end-of-input location differs for {witness:?}"
			);
		}
	}

	/// A long single-scalar literal: scalar states grow linearly with length
	/// and both routes encode it as one byte-range state per character.
	fn long_literal_family() -> (&'static str, LexicalSpec, Vec<String>) {
		let expr = RegularExpression::literal("a".repeat(200));
		let spec = spec_from(&[("long", expr, false)]);
		("long_literal(200)", spec, vec!["a".repeat(200), "a".repeat(199), "b".to_string()])
	}

	/// A counted repetition expanded per occurrence on both routes; the
	/// bridge's scalar component grows ~3 states per occurrence.
	fn counted_repeat_family() -> (&'static str, LexicalSpec, Vec<String>) {
		let expr = RegularExpression::range('a', 'a').repeat(1, Some(500));
		let spec = spec_from(&[("repeat", expr, false)]);
		(
			"counted_repeat(a{1,500})",
			spec,
			vec!["a".to_string(), "a".repeat(500), "a".repeat(501), "b".to_string()],
		)
	}

	/// A large Unicode class: 64 disjoint two-scalar ranges. The bridge's
	/// scalar component stays flat (two states, one K-range predicate) while
	/// its UTF-8 routing and the production class encoding carry the ranges —
	/// the family where the two routes' construction costs can diverge most.
	fn large_class_family() -> (&'static str, LexicalSpec, Vec<String>) {
		let ranges: Vec<UnicodeScalarRange> = (0..64u32)
			.map(|k| {
				UnicodeScalarRange::new(
					char::from_u32(0x41 + 3 * k).expect("valid scalar"),
					char::from_u32(0x41 + 3 * k + 1).expect("valid scalar"),
				)
			})
			.collect();
		let expr = RegularExpression::character_class(ranges);
		let spec = spec_from(&[("class", expr, false)]);
		// First range member, a gap scalar between the first two ranges, and
		// the last range's end.
		("large_class(64 ranges)", spec, vec!["A".to_string(), "C".to_string(), "\u{FF}".to_string()])
	}

	/// An optional chain: 64 optional operands over distinct scalars and a
	/// mandatory suffix, so the top-level rule is non-nullable. The bridge
	/// allocates an entry/exit wrapper pair per optional operand; the
	/// production compiler encodes the same language with fewer wrapper
	/// states, which is where a single-route refusal can emerge at moderate
	/// limits without any ≥4× state divergence.
	fn optional_chain_family() -> (&'static str, LexicalSpec, Vec<String>) {
		let mut operands: Vec<RegularExpression> = (0..64u32)
			.map(|i| {
				let c = char::from_u32(0x100 + i).expect("valid scalar");
				RegularExpression::range(c, c).optional()
			})
			.collect();
		let suffix = char::from_u32(0x140).expect("valid scalar");
		operands.push(RegularExpression::range(suffix, suffix));
		let expr = RegularExpression::sequence(operands);
		let spec = spec_from(&[("chain", expr, false)]);
		let first = char::from_u32(0x100).expect("valid scalar");
		let fifth = char::from_u32(0x104).expect("valid scalar");
		let all: String =
			(0..64u32).map(|i| char::from_u32(0x100 + i).expect("valid scalar")).collect();
		(
			"optional_chain(64+suffix)",
			spec,
			vec![
				suffix.to_string(),
				format!("{first}{suffix}"),
				format!("{fifth}{suffix}"),
				format!("{all}{suffix}"),
				"\u{175}".to_string(),
			],
		)
	}

	/// A dense-FOLLOW family: `(c1|...|c40)+` over distinct four-byte
	/// scalars. The position relation stays quadratic in the number of
	/// branches; the construction itself stays near-linear on both routes.
	fn dense_follow_family() -> (&'static str, LexicalSpec, Vec<String>) {
		let branches: Vec<RegularExpression> = (0..40u32)
			.map(|i| {
				let c = char::from_u32(0x10000 + i).expect("valid scalar");
				RegularExpression::range(c, c)
			})
			.collect();
		let expr = RegularExpression::alternation(branches).one_or_more();
		let spec = spec_from(&[("dense", expr, false)]);
		let c0 = char::from_u32(0x10000).expect("valid scalar");
		let c1 = char::from_u32(0x10001).expect("valid scalar");
		let c39 = char::from_u32(0x10027).expect("valid scalar");
		(
			"dense_follow(40 branches+)",
			spec,
			vec![
				c0.to_string(),
				format!("{c0}{c1}"),
				format!("{c39}{c0}{c39}"),
				"\u{20000}".to_string(),
				"a".to_string(),
			],
		)
	}

	#[test]
	fn resource_budget_sweep_reports_verdict_classes_independently() {
		// Independent re-verification of the reviewer's measurement: the
		// Thompson builder's per-state heap cost. `memory_usage()` is
		// `states.len() * size_of::<State>() + transition heap`; deltas over
		// empty-state allocations isolate the per-state cost. The corrected
		// bridge-local backstop guarantee rests on this figure: refusing at
		// `nfa_size / 8` scalar states implies the bridge's *own* Thompson
		// build would need at least `4 * nfa_size` bytes and be refused by the
		// heap limit the bridge enforces anyway. If a dependency update changes
		// the `State` layout this assertion fires, and the backstop margin has
		// to be re-derived before the claim in [`ScalarBuilder`] is reused.
		let mut probe = regex_automata::nfa::thompson::Builder::new();
		let base = probe.memory_usage();
		for _ in 0..64 {
			probe.add_empty().expect("empty state allocation");
		}
		let per_state = (probe.memory_usage() - base) / 64;
		assert_eq!(
			per_state, 32,
			"measured Thompson state cost changed; re-derive the backstop margin"
		);

		// The sweep: five construction families across a spread of `nfa_size`
		// limits. Each cell classifies the two routes *independently*:
		// - both-success+equivalence: both produced artifacts and agree on the
		//   family's witnesses (the only cell where equivalence is claimed);
		// - production-only-success / bridge-only-success: one route produced
		//   an artifact and the other refused — a typed resource result with no
		//   artifact pair, never a language verdict;
		// - both-refused: both routes refused (possibly via different limits —
		//   the cause is recorded per route).
		//
		// The grid is a spread, not a tuning: no limit is chosen to force a
		// particular verdict. The structural expectations it measures against:
		// the scalar budget (nfa_size/8 states) can only be the first refusal
		// when the scalar component alone exceeds it; the bridge's own
		// Thompson limit (nfa_size bytes, ~32 per state) fires earlier for
		// ASCII-shaped families, so a bridge refusal with production success
		// needs only the wrapper-overhead ratio (~1.3-2x), while a refusal
		// *via the scalar budget* against an accepting production build would
		// need >=4x state divergence, which no honest family here exhibits.
		// A bridge-only success needs the bridge's routed Thompson to be
		// *smaller* than production's encoding of the same HIR (the large
		// class family is the candidate).
		let families: Vec<(&'static str, LexicalSpec, Vec<String>)> = vec![
			long_literal_family(),
			counted_repeat_family(),
			large_class_family(),
			optional_chain_family(),
			dense_follow_family(),
		];
		let default_nfa = Limits::default().nfa_size;
		let grid = [64, 512, 2048, 4096, 8192, 65536, default_nfa];
		for (family, spec, witnesses) in &families {
			for &nfa_size in &grid {
				let limits = Limits { nfa_size, ..Limits::default() };
				let production = GlobalScannerPlan::build(spec, &limits);
				let bridge = compile(spec, &limits);
				let verdict = match (production, bridge) {
					(Ok(production), Ok(bridge)) => {
						let bridge_plan = bridge
							.into_scanner_plan(spec)
							.unwrap_or_else(|e| panic!("{family} @ {nfa_size}: bridge plan validation: {e:?}"));
						assert_plan_agreement(family, &production, &bridge_plan, witnesses);
						"both-success+equivalence".to_string()
					}
					(Ok(_), Err(bridge_error)) => {
						format!("production-only-success (bridge refused: {})", refusal_cause(&bridge_error))
					}
					(Err(production_error), Ok(bridge)) => {
						let _ = bridge; // no artifact pair: nothing to compare
						format!(
							"bridge-only-success (production refused: {})",
							refusal_cause(&production_error)
						)
					}
					(Err(production_error), Err(bridge_error)) => format!(
						"both-refused (bridge: {}, production: {})",
						refusal_cause(&bridge_error),
						refusal_cause(&production_error),
					),
				};
				eprintln!("[budget-sweep] {family} @ nfa_size={nfa_size}: {verdict}");
			}
		}

		// Boundary anchors. At the extreme every family needs more Thompson
		// states than 64 bytes can hold, so both routes must refuse typed —
		// never panic, never silently succeed. At default limits every family
		// is far below both routes' envelopes, so both must produce artifacts
		// and agree on witnesses; any refusal there would be a construction
		// regression, not a budget effect.
		for (family, spec, witnesses) in &families {
			let extreme = Limits { nfa_size: 64, ..Limits::default() };
			let production = GlobalScannerPlan::build(spec, &extreme);
			let bridge = compile(spec, &extreme);
			assert!(
				production.is_err() && bridge.is_err(),
				"{family} @ nfa_size=64: both routes must refuse, got production={:?} bridge={:?}",
				production.is_ok(),
				bridge.is_ok()
			);

			let default_limits = Limits::default();
			let production = GlobalScannerPlan::build(spec, &default_limits)
				.unwrap_or_else(|e| panic!("{family}: default-limit production build: {e:?}"));
			let bridge = compile(spec, &default_limits)
				.unwrap_or_else(|e| panic!("{family}: default-limit bridge build: {e:?}"));
			let bridge_plan = bridge
				.into_scanner_plan(spec)
				.unwrap_or_else(|e| panic!("{family}: default-limit bridge plan validation: {e:?}"));
			assert_plan_agreement(family, &production, &bridge_plan, witnesses);
		}
	}

	// ---------------------------------------------------------------------
	// D. Scanner-level parity (ordinary suite)
	// ---------------------------------------------------------------------

	const CALCULATOR_SOURCE: &str = "fragment Digit = [0-9]\n\
	 NUMBER = Digit+ -> NUMBER\n\
	 group Op \"+\" \"-\" \"*\" \"/\"\n\
	 group Punctuation \"(\" \")\"\n\
	 WS = [\\x20\\t]+ -> skip\n";

	fn calculator_spec() -> LexicalSpec {
		crate::syntax::lexer::parse(CALCULATOR_SOURCE).expect("calculator lexer source is well formed")
	}

	/// The nth-from-end discriminator R_n = (a|b)* a (a|b)^(n-1): accepts
	/// exactly the words whose n-th symbol from the end is 'a'. The tail is
	/// an exact count, so recognizing R_n forces the machine to retain the
	/// last n-1 symbols — the family discriminates construction routes that
	/// share state between repetition occurrences (a single self-loop cannot
	/// tell depth-k memory from depth-(k+1) memory).
	fn nth_from_end_rule(n: usize) -> RegularExpression {
		let tail = RegularExpression::alternation([
			RegularExpression::literal("a"),
			RegularExpression::literal("b"),
		]);
		RegularExpression::sequence([
			tail.clone().zero_or_more(),
			RegularExpression::literal("a"),
			RegularExpression::repeat(tail, (n - 1) as u32, Some((n - 1) as u32)),
		])
	}

	fn assert_scanner_parity(spec: &LexicalSpec, label: &str, inputs: &[&str]) {
		let production = GlobalScannerPlan::build_default(spec)
			.unwrap_or_else(|e| panic!("{label}: production: {e:?}"));
		let bridge = compile(spec, &Limits::default())
			.unwrap_or_else(|e| panic!("{label}: bridge compile: {e:?}"));
		let bridge_plan = bridge
			.into_scanner_plan(spec)
			.unwrap_or_else(|e| panic!("{label}: bridge plan validation: {e:?}"));
		for input in inputs {
			let production_result = scan_all(input, &production);
			let bridge_result = scan_all(input, &bridge_plan);
			assert_eq!(
				bridge_result.tokens, production_result.tokens,
				"{label}: committed token streams differ for {input:?}"
			);
			assert_eq!(
				bridge_result.cause, production_result.cause,
				"{label}: end-of-source cause differs for {input:?}"
			);
			assert_eq!(
				bridge_result.eof_location, production_result.eof_location,
				"{label}: end-of-input location differs for {input:?}"
			);
			// Scan progress: every committed token spans at least one byte.
			for (_, span) in &bridge_result.tokens {
				assert!(span.end > span.start, "{label}: zero-width token in {input:?}");
			}
		}
	}

	#[test]
	fn calculator_fixture_token_streams_agree() {
		let spec = calculator_spec();
		assert_scanner_parity(
			&spec,
			"calculator",
			&["(1 + 2) * 34 - 4 / 2", "((2+3)*4)", "42", "(1 + 2", "2 / 0", "", "   \t  ", "1 $ 2"],
		);
	}

	#[test]
	fn json_fixture_token_streams_agree() {
		let spec = crate::lexer::json::json_lexical_spec();
		assert_scanner_parity(
			&spec,
			"json",
			&[
				"[]",
				"{}",
				"[1, 2, 3]",
				"[true, null, []]",
				"[{\"a\": 1}, [1, 2], \"s\"]",
				"{\"a\": 1, \"b\": [1, 2], \"c\": {\"d\": null}}",
				"\"ünïcödé 😀\"",
				"  {  \"k\" : [ ]  }  ",
				"[1, 2",
				"{\"a\": }",
			],
		);
	}

	#[test]
	fn integer_decimal_competition_agrees() {
		// INTEGER and DECIMAL compete on a shared digit prefix; the scanner's
		// maximal-munch selection and the bridge's language must agree on every
		// committed span, including the `1.` prefix case.
		let spec = spec_from(&[
			(
				"DECIMAL",
				RegularExpression::sequence([
					RegularExpression::range('0', '9').one_or_more(),
					RegularExpression::literal("."),
					RegularExpression::range('0', '9').one_or_more(),
				]),
				false,
			),
			("INTEGER", RegularExpression::range('0', '9').one_or_more(), false),
			("DOT", RegularExpression::literal("."), false),
			("WS", RegularExpression::range('\x20', '\x20').one_or_more(), true),
		]);
		assert_scanner_parity(&spec, "integer/decimal", &["1.2 1. 42", "0.5", "7", "1.2.3"]);
	}

	#[test]
	fn named_eof_terminal_is_never_confused_with_physical_end_of_input() {
		// A rule whose terminal is literally named "EOF" must fire only on the
		// text "EOF", never at the physical end of input. Both routes must agree
		// that physical end-of-input is genuine EndOfInput, not a token.
		let mut builder = LexicalSpec::builder();
		let eof = builder.rule_with_provenance(
			Pattern::Regular(RegularExpression::literal("EOF")),
			Disposition::Emit(TerminalSymbol::terminal("EOF")),
			"EOF",
		);
		let word = builder.rule_with_provenance(
			Pattern::Regular(RegularExpression::range('a', 'z').one_or_more()),
			Disposition::Emit(TerminalSymbol::terminal("WORD")),
			"WORD",
		);
		builder.dominates(eof, word);
		let spec = builder.build();
		assert_scanner_parity(&spec, "named EOF", &["EOF", "EOF word EOF", "eof", "", "EOFx"]);
		// The physical end of input is never emitted as a token, on either route.
		let production = GlobalScannerPlan::build_default(&spec).unwrap();
		let result = scan_all("EOF", &production);
		assert_eq!(result.tokens.len(), 1, "only the literal EOF text is a token");
		assert_eq!(result.cause, NoTokenCause::EndOfInput);
		assert!(result.eof_location.is_some(), "physical EOF has a zero-width location");
	}

	#[test]
	fn rules_emitting_the_same_terminal_keep_distinct_identities() {
		// Two rules emit the same terminal name but are distinct rules with
		// distinct spans; identities must not be merged across patterns.
		let spec = spec_from(&[
			("T", RegularExpression::literal("abc"), false),
			("T", RegularExpression::literal("ab"), false),
		]);
		// Both emit terminal "T"; provenance differs so identities stay distinct.
		let bridge = compile(&spec, &Limits::default()).unwrap();
		assert_eq!(bridge.pattern_to_rule().len(), 2);
		assert_ne!(bridge.pattern_to_rule()[0], bridge.pattern_to_rule()[1]);
		assert_scanner_parity(&spec, "same terminal", &["abc ab abc", "ab", "abc"]);
	}

	#[test]
	fn crosstalk_negative_and_positive_cases_agree() {
		// Negative: rules sharing no structure must not cross-attribute.
		// Positive: rules sharing fragment shapes must attribute by exact rule.
		let spec = spec_from(&[
			("XAC", RegularExpression::literal("xac"), false),
			("YAB", RegularExpression::literal("yab"), false),
			("XAB", RegularExpression::literal("xab"), false),
			("YAC", RegularExpression::literal("yac"), false),
		]);
		assert_scanner_parity(
			&spec,
			"crosstalk",
			&["xac yab xab yac", "yac xab", "xac", "zab", "xacx"],
		);
	}

	#[test]
	fn skip_policy_agrees_on_whitespace_consumption() {
		let spec = spec_from(&[
			(
				"IDENT",
				RegularExpression::sequence([
					RegularExpression::range('a', 'z'),
					RegularExpression::range('a', 'z').zero_or_more(),
				]),
				false,
			),
			(
				"WS",
				RegularExpression::alternation([
					RegularExpression::literal(" "),
					RegularExpression::literal("\t"),
				])
				.one_or_more(),
				true,
			),
		]);
		assert_scanner_parity(&spec, "skip", &[" a\tb  ", "abc", "  ", "a b c"]);
	}

	#[test]
	fn first_unmatched_scalar_is_reported_identically() {
		// The first scalar no rule matches must fail the scan at the same byte
		// span on both routes, for one-byte, three-byte and four-byte scalars.
		let spec = spec_from(&[("LETTERS", RegularExpression::range('a', 'z').one_or_more(), false)]);
		for input in ["ab\u{0}cd", "ab\u{D7FF}cd", "ab\u{E000}cd", "ab\u{10FFFF}cd"] {
			let production = GlobalScannerPlan::build_default(&spec).unwrap();
			let bridge = compile(&spec, &Limits::default()).unwrap();
			let bridge_plan = bridge.into_scanner_plan(&spec).unwrap();
			let production_result = scan_all(input, &production);
			let bridge_result = scan_all(input, &bridge_plan);
			assert_eq!(
				bridge_result.tokens, production_result.tokens,
				"tokens before the unmatched scalar differ for {input:?}"
			);
			assert_eq!(
				bridge_result.cause, production_result.cause,
				"unmatched-scalar cause differs for {input:?}"
			);
			assert!(
				matches!(bridge_result.cause, NoTokenCause::LexicalFailure { .. }),
				"expected a lexical failure for {input:?}"
			);
		}
	}

	#[test]
	fn delayed_match_resolves_at_end_of_input_identically() {
		// Delayed match output: the scanner holds a candidate until the next
		// token or end-of-input is known. A maximal munch at EOI must commit the
		// same rule on both routes.
		let spec = spec_from(&[
			("LONG", RegularExpression::literal("abc"), false),
			("SHORT", RegularExpression::literal("ab"), false),
		]);
		assert_scanner_parity(&spec, "delayed match", &["abc", "ab", "abcx", "abc abc"]);
	}

	#[test]
	fn nth_from_end_discriminators_agree_at_every_depth() {
		// R_n = (a|b)* a (a|b)^(n-1) accepts exactly the words whose n-th
		// symbol from the end is 'a' (see [`nth_from_end_rule`]). Each n is
		// a single-rule spec — the R_n languages overlap pairwise, so
		// bundling several depths into one spec would create arbitration
		// conflicts that say nothing about the construction route.
		for n in 1..=12usize {
			let spec = spec_from(&[(format!("R{n}"), nth_from_end_rule(n), false)]);

			// Witness design: in_exact has length n with 'a' at the n-th
			// position from the end; in_with_prefix keeps that property on a
			// longer word; not_in_wrong has the right length but 'b' at the
			// discriminating position; not_in_short is too short to have an
			// n-th symbol from the end at all.
			let in_exact = format!("a{}", "b".repeat(n - 1));
			let in_with_prefix = format!("bba{}", "b".repeat(n - 1));
			let not_in_wrong = "b".repeat(n);
			let mut inputs = vec![in_exact.as_str(), in_with_prefix.as_str(), not_in_wrong.as_str()];
			let not_in_short = "a".repeat(n - 1);
			if n >= 2 {
				inputs.push(not_in_short.as_str());
			}
			assert_scanner_parity(&spec, &format!("R{n}"), &inputs);

			// Parity alone would pass vacuously if both routes rejected every
			// input, so the exact-length witness must actually be recognized:
			// one token covering the whole word.
			let bridge_plan =
				compile(&spec, &Limits::default()).unwrap().into_scanner_plan(&spec).unwrap();
			let result = scan_all(&in_exact, &bridge_plan);
			assert_eq!(result.tokens.len(), 1, "R{n} must recognize its exact-length witness");
			assert_eq!(result.tokens[0].1.start, 0);
			assert_eq!(result.tokens[0].1.end, in_exact.len());
		}
	}

	// ---------------------------------------------------------------------
	// F. Measurement report (construction figures for the bridge candidate)
	// ---------------------------------------------------------------------

	#[test]
	fn measurement_report_for_the_json_fixture() {
		let spec = crate::lexer::json::json_lexical_spec();

		let start = Instant::now();
		let production = GlobalScannerPlan::build_default(&spec).expect("production builds");
		let production_time = start.elapsed();
		let (production_nfa, production_dfa) = production.recognizer().automaton_memory_usage();

		let start = Instant::now();
		let bridge = compile(&spec, &Limits::default()).expect("bridge compiles");
		let bridge_time = start.elapsed();
		let (bridge_nfa, bridge_dfa) = bridge.automaton_memory_usage();
		let scalar_counts: Vec<usize> = bridge.scalar_state_counts().to_vec();

		eprintln!("=== scanner bridge measurement (JSON fixture) ===");
		eprintln!(
			"production: build {:?}, nfa {} bytes, dfa {} bytes",
			production_time, production_nfa, production_dfa
		);
		eprintln!(
			"bridge:     compile {:?}, nfa {} bytes, dfa {} bytes",
			bridge_time, bridge_nfa, bridge_dfa
		);
		eprintln!("bridge scalar component states per rule: {scalar_counts:?}");
		eprintln!(
			"patterns: production {} / bridge {}",
			production.recognizer().pattern_to_rule().len(),
			bridge.pattern_to_rule().len()
		);

		assert_eq!(
			production.recognizer().pattern_to_rule().len(),
			bridge.pattern_to_rule().len(),
			"both routes must keep one pattern per rule"
		);
		assert!(!scalar_counts.is_empty());
		assert!(scalar_counts.iter().all(|&count| count >= 1));
	}

	#[test]
	fn single_exit_acceptance_preserves_rule_languages() {
		// Language-shape coverage for the single-exit acceptance invariant
		// (the simplification that removed the compositional accepts
		// accumulation). Each shape is exactly where a multi-position accept
		// set could diverge from the end state's epsilon-closure: nullable
		// bodies through a star's epsilon loop, a long optional chain,
		// overlapping alternatives sharing prefixes, and proper prefixes
		// outside the language. Rule-level empty and epsilon languages are
		// refused by the shared contract (see the shared-contract refusal
		// tests); these are their accepting-side counterparts.
		//
		// Nullable-body star: `(a?)* b`, language `a*b` — the epsilon loop
		// through a nullable body. "bb" applies the rule twice (each `b` is
		// a maximal match); "cb" matches nothing at the first position.
		let star_rule = RegularExpression::sequence([
			RegularExpression::zero_or_more(RegularExpression::range('a', 'a').optional()),
			RegularExpression::range('b', 'b'),
		]);
		assert_scanner_parity(
			&spec_from(&[("star", star_rule, false)]),
			"nullable-body star",
			&["b", "ab", "aab", "aaab", "bb", "cb"],
		);

		// Optional chain: 64 optional operands over distinct scalars and a
		// mandatory suffix (top-level non-nullable) — the family whose accept
		// accumulation was quadratic.
		let (family, chain_spec, witnesses) = optional_chain_family();
		let chain_witnesses: Vec<&str> = witnesses.iter().map(String::as_str).collect();
		assert_scanner_parity(&chain_spec, family, &chain_witnesses);

		// Overlapping alternatives: `(ab|abc|abd)` — branches sharing
		// prefixes; maximal-munch selection and per-position acceptance must
		// agree on every prefix overlap.
		let a = RegularExpression::range('a', 'a');
		let b = RegularExpression::range('b', 'b');
		let overlap_rule = RegularExpression::alternation([
			RegularExpression::sequence([a.clone(), b.clone()]),
			RegularExpression::sequence([a.clone(), b.clone(), RegularExpression::range('c', 'c')]),
			RegularExpression::sequence([a, b, RegularExpression::range('d', 'd')]),
		]);
		assert_scanner_parity(
			&spec_from(&[("overlap", overlap_rule, false)]),
			"overlapping alternatives",
			&["ab", "abc", "abd", "abcd", "abab", "a", "b"],
		);

		// Positive proper-prefix control: literal `abc`. The prefixes `a` and
		// `ab` are proper prefixes outside the language and must not become
		// tokens (the spurious-token guard the single exit preserves); the
		// full word must, and `abcd` leaves `d` unmatched.
		assert_scanner_parity(
			&spec_from(&[("prefix", RegularExpression::literal("abc"), false)]),
			"proper-prefix control",
			&["a", "ab", "abc", "abcd"],
		);
	}

	// ---------------------------------------------------------------------
	// Shared-position route experiment (Unit 2)
	//
	// The experimental destination-factored shared-position route is measured
	// against BOTH existing routes on identical rules: the production
	// HIR→Thompson→DFA path and the scalar epsilon bridge. Equivalence is only
	// claimed where all three routes produced an artifact; a typed refusal is a
	// resource result, never a language mismatch. Nothing here selects the new
	// route — the production path, the old independent oracle and public
	// behavior are untouched.
	// ---------------------------------------------------------------------

	/// Limits for the three-route agreement driver: every knob at its default
	/// except an uncapped relation-cause budget.
	///
	/// Builds all three routes at the policy default and asserts the shared-position
	/// route commits the identical token stream, end cause and end location as
	/// BOTH the production route and the scalar bridge, over every input.
	///
	/// Running at `Limits::default()` is the point of this driver, not an incidental
	/// choice. This family previously had to raise `position_relation_causes` to
	/// `usize::MAX`: the adapter desugared counted repetition into optional children,
	/// and only this route priced their transitive closure, so the default refused
	/// shapes both other routes accepted. That uncapping worked around the charging
	/// owner instead of fixing it; the position algebra now charges a count its true
	/// size and the driver needs no exception. A reappearing need to relax a limit
	/// here is evidence of a new divergence — fix the owner that charges it, never
	/// re-uncap the driver. A genuine single-route refusal stays a typed resource
	/// result (`relation_cause_budget_*`), never an equivalence verdict.
	fn assert_shared_position_parity(spec: &LexicalSpec, label: &str, inputs: &[&str]) {
		let production = GlobalScannerPlan::build_default(spec)
			.unwrap_or_else(|error| panic!("{label}: production: {error:?}"));
		let limits = &Limits::default();
		let bridge =
			compile(spec, limits).unwrap_or_else(|error| panic!("{label}: bridge compile: {error:?}"));
		let bridge_plan = bridge
			.into_scanner_plan(spec)
			.unwrap_or_else(|error| panic!("{label}: bridge plan validation: {error:?}"));
		let shared = compile_shared_position(spec, limits)
			.unwrap_or_else(|error| panic!("{label}: shared-position compile: {error:?}"));
		for input in inputs {
			let production_result = scan_all(input, &production);
			let bridge_result = scan_all(input, &bridge_plan);
			let shared_result = scan_all(input, &shared);
			assert_eq!(
				shared_result.tokens, production_result.tokens,
				"{label}: shared-position vs production token streams differ for {input:?}"
			);
			assert_eq!(
				shared_result.tokens, bridge_result.tokens,
				"{label}: shared-position vs bridge token streams differ for {input:?}"
			);
			assert_eq!(
				shared_result.cause, production_result.cause,
				"{label}: shared-position vs production end cause differs for {input:?}"
			);
			assert_eq!(
				shared_result.eof_location, production_result.eof_location,
				"{label}: shared-position vs production end location differs for {input:?}"
			);
			for (_, span) in &shared_result.tokens {
				assert!(span.end > span.start, "{label}: zero-width shared-position token in {input:?}");
			}
		}
	}

	#[test]
	fn shared_position_agrees_with_both_routes_on_construction_families() {
		// One spec per supported construction shape, including the dense-FOLLOW
		// family whose position relation is quadratic in the branch count and
		// whose four-byte scalars exercise the shared UTF-8 routing.
		for (label, spec, witnesses) in [
			long_literal_family(),
			counted_repeat_family(),
			large_class_family(),
			optional_chain_family(),
			dense_follow_family(),
		] {
			let inputs: Vec<&str> = witnesses.iter().map(String::as_str).collect();
			assert_shared_position_parity(&spec, label, &inputs);
		}
	}

	#[test]
	fn shared_position_agrees_with_both_routes_on_fixtures() {
		assert_shared_position_parity(
			&calculator_spec(),
			"calculator",
			&["(1 + 2) * 34 - 4 / 2", "42", "(1 + 2", "2 / 0", "", "   \t  ", "1 $ 2"],
		);
		assert_shared_position_parity(
			&crate::lexer::json::json_lexical_spec(),
			"json",
			&["[]", "{}", "[1, 2, 3]", "[{\"a\": 1}, [1, 2], \"s\"]", "\"ünïcödé 😀\"", "[1, 2", "  "],
		);
		// INTEGER and DECIMAL compete on a shared digit prefix; the scanner's
		// maximal-munch selection and all three routes' languages must agree on
		// every committed span, including the `1.` prefix case.
		assert_shared_position_parity(
			&spec_from(&[
				(
					"DECIMAL",
					RegularExpression::sequence([
						RegularExpression::range('0', '9').one_or_more(),
						RegularExpression::literal("."),
						RegularExpression::range('0', '9').one_or_more(),
					]),
					false,
				),
				("INTEGER", RegularExpression::range('0', '9').one_or_more(), false),
				("DOT", RegularExpression::literal("."), false),
				("WS", RegularExpression::range('\x20', '\x20').one_or_more(), true),
			]),
			"integer/decimal",
			&["1.2 1. 42", "0.5", "7", "1.2.3"],
		);
	}

	#[test]
	fn shared_position_rejects_cross_rule_spelling_crosstalk() {
		// Negative control (design package §3; reference.py reproduces the
		// witness `xac`). The two rules share the scalar `a` at different
		// destinations: in `xab` the `a` continues to `b`, in `yac` it continues
		// to `c`. A construction that merged positions by scalar spelling would
		// route `a` once and union the continuations, wrongly committing `xac`
		// and `yab`. Destination-factored routing keys by destination position
		// within each rule (and each rule keeps its own pattern), so every `a`
		// retains its own continuation and the witnesses are rejected. All three
		// routes must agree on the witnesses.
		let spec = spec_from(&[
			(
				"XAB",
				RegularExpression::sequence([
					RegularExpression::literal("x"),
					RegularExpression::literal("a"),
					RegularExpression::literal("b"),
				]),
				false,
			),
			(
				"YAC",
				RegularExpression::sequence([
					RegularExpression::literal("y"),
					RegularExpression::literal("a"),
					RegularExpression::literal("c"),
				]),
				false,
			),
		]);
		assert_shared_position_parity(
			&spec,
			"crosstalk",
			&["xab", "yac", "xac", "yab", "xa", "ya", ""],
		);
		let shared =
			compile_shared_position(&spec, &Limits::default()).expect("shared-position compiles");
		for witness in ["xac", "yab"] {
			let result = scan_all(witness, &shared);
			assert!(
				result.tokens.is_empty(),
				"crosstalk witness {witness:?} must not commit a token; got {} tokens",
				result.tokens.len()
			);
		}
	}

	#[test]
	fn shared_position_position_budget_is_a_typed_resource_refusal() {
		// The route-local position backstop refuses a large bounded repetition
		// before any unbounded derive/construct allocation. min=1 keeps the rule
		// non-nullable so the shared contract admits it and the budget is what
		// refuses. The refusal must be typed (never a panic or a silent success),
		// and the Thompson heap limit stays authoritative.
		let spec =
			spec_from(&[("big", RegularExpression::range('a', 'a').repeat(1, Some(500)), false)]);
		let limits = Limits { nfa_size: 8 * 64, ..Limits::default() };
		let error = compile_shared_position(&spec, &limits)
			.expect_err("the shared-position position budget must refuse");
		match &error {
			LexError::ResourceLimit { message } => {
				assert!(message.contains("position budget"), "refusal must name the budget: {message}")
			}
			other => panic!("expected ResourceLimit, got {other:?}"),
		}
		// Cross-route expectation pinned here: this backstop is deliberately NOT
		// a shared-contract refusal. At these limits all three routes refuse the
		// same fixture, each for its own deterministic reason — production
		// through the shared Thompson backend's heap limit (`thompson-limit`),
		// the scalar bridge through its own scalar state-count backstop
		// (`scalar-budget`), and the shared-position route through its own
		// authored-position-count backstop (`shared-position-budget`): two
		// distinct route-local classes over the same `nfa_size / 8` formula,
		// pinned apart by
		// route_local_budget_refusals_classify_as_distinct_resource_causes, and
		// neither equal to the backend class production reports.
		assert_eq!(refusal_cause(&error), "shared-position-budget");
		let production_cause = refusal_cause(
			&GlobalScannerPlan::build(&spec, &limits)
				.expect_err("the tight heap limit must refuse on production at these limits"),
		);
		assert_eq!(production_cause, "thompson-limit");
		let bridge_cause = refusal_cause(
			&compile(&spec, &limits).expect_err("the scalar bridge budget must refuse too"),
		);
		assert_eq!(bridge_cause, "scalar-budget");
	}

	// ---------------------------------------------------------------------
	// E. Machine-level differential corpus (`lex-equivalence` feature)
	//
	// The scanner-level tests above compare committed token streams through the
	// production scanner kernel. The tests here compare the machines themselves:
	// the exact accepting rule set at every endpoint, resolved at end of input,
	// first over all valid scalar sequences (the authoritative domain a `&str`
	// scanner can observe) and then over all byte strings (the strictly stronger
	// claim). Every machine is extracted from plans the same production kernel
	// walks, and the comparison is the established symbolic product traversal —
	// never a hash equality.
	//
	// Every corpus spec is arbitration-clean by construction (rules start at
	// pairwise disjoint scalars), so all three routes pass the identical
	// `validate_global` gate before comparison. Typed-refusal parity is a
	// separate concern, verified in section C.
	// ---------------------------------------------------------------------
	#[cfg(feature = "lex-equivalence")]
	mod differential {
		use std::time::Instant;

		use crate::lexer::equivalence::{TraversalLimits, machine_of_plan};
		use crate::lexer::json::json_lexical_spec;
		use crate::lexer::plan::GlobalScannerPlan;
		use crate::lexer::regular::{RegularExpression, UnicodePropertyQuery};
		use crate::lexer::spec::{Disposition, Pattern};
		use crate::lexer::{LexicalSpec, Limits};
		use crate::pilot::token::TerminalSymbol;

		use super::super::{compile, compile_shared_position};
		use super::{calculator_spec, nth_from_end_rule, spec_from};

		/// Builds all three routes from one spec and asserts machine equivalence.
		///
		/// The production route is `GlobalScannerPlan::build_default`. The
		/// candidate route compiles the identical authored rules through the
		/// bridge's scalar component into the same Thompson backend and passes
		/// the identical `validate_global` arbitration gate. The experimental
		/// shared-position route (Unit 2) is measured against the same baseline.
		/// Rule identities must survive every route: the pattern-to-rule mapping is
		/// compared before machine extraction, so two rules emitting the same
		/// terminal still keep distinct identities in the comparison.
		fn assert_equivalent(spec: &LexicalSpec, label: &str) {
			let production = GlobalScannerPlan::build_default(spec)
				.unwrap_or_else(|error| panic!("{label}: production plan: {error:?}"));
			let limits = Limits::default();
			let bridge =
				compile(spec, &limits).unwrap_or_else(|error| panic!("{label}: bridge compile: {error:?}"));
			let candidate = bridge
				.into_scanner_plan(spec)
				.unwrap_or_else(|error| panic!("{label}: bridge plan validation: {error:?}"));
			assert_eq!(
				production.recognizer().pattern_to_rule(),
				candidate.recognizer().pattern_to_rule(),
				"{label}: bridge must retain the authored rule identities in rule order",
			);
			let left = machine_of_plan(spec, &production)
				.unwrap_or_else(|reason| panic!("{label}: production machine: {}", reason.describe()));
			let right = machine_of_plan(spec, &candidate)
				.unwrap_or_else(|reason| panic!("{label}: bridge machine: {}", reason.describe()));
			let report = left.compare_with(&right, &TraversalLimits::default());
			assert!(
				report.scalar_boundary.is_equivalent(),
				"{label}: scalar boundary: {}",
				report.scalar_boundary.describe(),
			);
			// The stronger byte-level claim: both routes are UTF-8 conditioned
			// (production through the Thompson compiler's default, the bridge
			// through its explicit `set_utf8(true)`), so malformed UTF-8 must be
			// refused identically, not merely agree on valid scalar sequences.
			assert!(
				report.byte_level.is_equivalent(),
				"{label}: byte level: {}",
				report.byte_level.describe(),
			);
			// The experimental shared-position route is the third route under
			// measurement. It must retain the same authored rule identities and be
			// machine-equivalent to production at both the scalar boundary and the
			// byte level. It reuses the bridge's UTF-8 scalar routing, so the
			// byte-level claim is the same one the bridge already satisfies; the
			// destination-factored routing changes only how positions share byte
			// entries, not the accepted language.
			let shared = compile_shared_position(spec, &limits)
				.unwrap_or_else(|error| panic!("{label}: shared-position compile: {error:?}"));
			assert_eq!(
				production.recognizer().pattern_to_rule(),
				shared.recognizer().pattern_to_rule(),
				"{label}: shared-position route must retain the authored rule identities in rule order",
			);
			let shared_machine = machine_of_plan(spec, &shared)
				.unwrap_or_else(|reason| panic!("{label}: shared-position machine: {}", reason.describe()));
			let shared_report = left.compare_with(&shared_machine, &TraversalLimits::default());
			assert!(
				shared_report.scalar_boundary.is_equivalent(),
				"{label}: shared-position scalar boundary: {}",
				shared_report.scalar_boundary.describe(),
			);
			assert!(
				shared_report.byte_level.is_equivalent(),
				"{label}: shared-position byte level: {}",
				shared_report.byte_level.describe(),
			);
		}

		#[test]
		fn supported_forms_agree_on_the_machine() {
			// One spec per supported shape family. First scalars are pairwise
			// disjoint, so no rule's language is a prefix of another's and
			// arbitration is clean on both routes.
			assert_equivalent(
				&spec_from(&[
					("LIT", RegularExpression::literal("abc"), false),
					("CLASS", RegularExpression::range('b', 'l').one_or_more(), false),
					(
						"ALT",
						RegularExpression::alternation([
							RegularExpression::literal("x"),
							RegularExpression::literal("y"),
						]),
						false,
					),
					("BOUNDED", RegularExpression::range('m', 'n').repeat(2, Some(3)), false),
					("UNBOUNDED_MIN", RegularExpression::range('p', 'q').repeat(2, None), false),
					(
						"OPT_THEN_REQ",
						RegularExpression::sequence([
							RegularExpression::literal("s").optional(),
							RegularExpression::literal("t"),
						]),
						false,
					),
					(
						"STAR_THEN_REQ",
						RegularExpression::sequence([
							RegularExpression::alternation([
								RegularExpression::literal("u"),
								RegularExpression::literal("v"),
							])
							.zero_or_more(),
							RegularExpression::literal("w"),
						]),
						false,
					),
				]),
				"supported forms",
			);
		}

		#[test]
		fn negated_class_complement_agrees() {
			// A negated class is the resolver's complement expansion; the bridge
			// consumes that expansion as-is, so the complement ranges — including
			// their multi-byte pieces — must route identically to production.
			assert_equivalent(
				&spec_from(&[(
					"NEG",
					RegularExpression::negated_character_class([('a', 'c')]).one_or_more(),
					false,
				)]),
				"negated class",
			);
		}

		#[test]
		fn unicode_property_expansion_agrees() {
			// Property expansion happens exactly once, in the shared resolver:
			// both routes lower the same expanded class. The test proves the
			// bridge neither re-expands nor diverges on the expanded ranges.
			assert_equivalent(
				&spec_from(&[(
					"LETTER",
					RegularExpression::unicode_property(UnicodePropertyQuery::property("L")).one_or_more(),
					false,
				)]),
				"unicode property",
			);
		}

		#[test]
		fn utf8_scalar_shape_classes_agree() {
			// Disjoint classes covering each UTF-8 byte shape: two-byte, three-byte
			// below and above the surrogate gap, and four-byte sequences.
			assert_equivalent(
				&spec_from(&[
					("TWO", RegularExpression::range('\u{80}', '\u{7ff}').one_or_more(), false),
					("THREE_LOW", RegularExpression::range('\u{800}', '\u{d7ff}').one_or_more(), false),
					("THREE_HIGH", RegularExpression::range('\u{e000}', '\u{ffff}').one_or_more(), false),
					("FOUR", RegularExpression::range('\u{10000}', '\u{10ffff}').one_or_more(), false),
				]),
				"utf8 shape classes",
			);
		}

		#[test]
		fn utf8_encoding_boundaries_agree() {
			// Exact scalars at every encoding transition: 0x7F/0x80 (one to two
			// bytes), 0x7FF/0x800 (two to three), 0xD7FF/0xE000 (the surrogate
			// gap), 0xFFFF/0x10000 (three to four) and the maximal scalar
			// 0x10FFFF. The GAP rule's range spans the surrogate gap, so its
			// language is exactly {D7FF, E000}: the gap is never encoded by
			// either route.
			assert_equivalent(
				&spec_from(&[
					("B7F", RegularExpression::literal("\u{7f}"), false),
					("B80", RegularExpression::literal("\u{80}"), false),
					("B7FF", RegularExpression::literal("\u{7ff}"), false),
					("B800", RegularExpression::literal("\u{800}"), false),
					("GAP", RegularExpression::range('\u{d7ff}', '\u{e000}'), false),
					("BFFFF", RegularExpression::literal("\u{ffff}"), false),
					("B10000", RegularExpression::literal("\u{10000}"), false),
					("B10FFFF", RegularExpression::literal("\u{10ffff}"), false),
				]),
				"utf8 boundaries",
			);
		}

		#[test]
		fn same_terminal_rules_keep_distinct_machine_identities() {
			// Two rules emit the same terminal symbol. Machine comparison is
			// keyed by authored identity (provenance), so both routes must retain
			// two distinct pattern identities for the pair.
			let mut builder = LexicalSpec::builder();
			builder.rule_with_provenance(
				Pattern::Regular(RegularExpression::literal("aa")),
				Disposition::Emit(TerminalSymbol::terminal("SAME")),
				"FIRST",
			);
			builder.rule_with_provenance(
				Pattern::Regular(RegularExpression::literal("bb")),
				Disposition::Emit(TerminalSymbol::terminal("SAME")),
				"SECOND",
			);
			assert_equivalent(&builder.build(), "same-terminal identities");
		}

		#[test]
		fn shared_fragment_definitions_agree() {
			// Two rules reference fragment definitions. Resolution happens once in
			// the shared resolver; each route builds its own component from the
			// same resolved HIR.
			let spec = crate::syntax::lexer::parse(
				"fragment Letter = [a-c]\n\
				 fragment Digit = [0-9]\n\
				 WORD = Letter+ -> WORD\n\
				 NUM = Digit+ -> NUM\n",
			)
			.expect("definitions fixture is well formed");
			assert_equivalent(&spec, "shared fragments");
		}

		#[test]
		fn integer_decimal_competition_machines_agree() {
			// The classic prefix competition: INTEGER's language is a proper
			// prefix of DECIMAL's. Both routes must produce the same accepting
			// rule sets at every endpoint, including the digit-prefix state where
			// the delayed match is still open.
			assert_equivalent(
				&spec_from(&[
					(
						"DECIMAL",
						RegularExpression::sequence([
							RegularExpression::range('0', '9').one_or_more(),
							RegularExpression::literal("."),
							RegularExpression::range('0', '9').one_or_more(),
						]),
						false,
					),
					("INTEGER", RegularExpression::range('0', '9').one_or_more(), false),
					("DOT", RegularExpression::literal("."), false),
					("WS", RegularExpression::range('\x20', '\x20').one_or_more(), true),
				]),
				"integer/decimal",
			);
		}

		#[test]
		fn json_fixture_machines_agree() {
			// The real JSON lexical fixture: strings with escapes and \u sequences,
			// numbers, structural punctuation and skip policy.
			assert_equivalent(&json_lexical_spec(), "json fixture");
		}

		#[test]
		fn calculator_fixture_machines_agree() {
			// The real calculator lexer source fixture: fragment definitions,
			// groups, emits and skip policy.
			assert_equivalent(&calculator_spec(), "calculator fixture");
		}

		#[test]
		fn nth_from_end_discriminators_machines_agree() {
			// Machine-level counterpart of the scanner-stream discriminator
			// family: for every depth n = 1..=12 both routes must agree on the
			// exact accepting rule sets at every endpoint. The test also
			// prints the per-depth construction measurement matrix — the
			// per-occurrence repetition expansion makes the bridge's scalar
			// component grow with n, while the production route's Thompson
			// build grows with its own HIR node count, so the matrix records
			// both cost curves. Debug-profile wall times; not a release
			// benchmark.
			eprintln!("=== nth-from-end discriminator matrix (debug profile) ===");
			eprintln!(
				"n  scalar_states  prod_nfa_B  prod_dfa_B  bridge_nfa_B  bridge_dfa_B  \
				 prod_build  bridge_compile"
			);
			for n in 1..=12usize {
				let spec = spec_from(&[(format!("R{n}"), nth_from_end_rule(n), false)]);
				assert_equivalent(&spec, &format!("R{n} machines"));

				let start = Instant::now();
				let production = GlobalScannerPlan::build_default(&spec).expect("production builds");
				let production_time = start.elapsed();
				let (production_nfa, production_dfa) = production.recognizer().automaton_memory_usage();

				let start = Instant::now();
				let bridge = compile(&spec, &Limits::default()).expect("bridge compiles");
				let bridge_time = start.elapsed();
				let (bridge_nfa, bridge_dfa) = bridge.automaton_memory_usage();
				let scalar_states = bridge.scalar_state_counts()[0];

				eprintln!(
					"{n:<2}  {scalar_states:<13}  {production_nfa:<10}  {production_dfa:<11}  \
					 {bridge_nfa:<12}  {bridge_dfa:<13}  {production_time:?}  {bridge_time:?}"
				);
			}
		}
	}
}
