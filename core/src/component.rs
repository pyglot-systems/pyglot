//! Shared source-position component construction.
//!
//! This module is the common finite-component stage of the two authoring
//! frontends: it turns a structural expression tree into a canonically ordered
//! position component whose states, labelled transitions and final records each
//! carry the source-position causes that justify them. It is deliberately a
//! *construction* stage and not an execution stage — after construction the
//! domains link and execute through their own machinery (grammar components
//! feed the parser pipeline; lexical components will feed scanner-side
//! consumption), and this module makes no claim about either.
//!
//! # What is shared and what is domain-owned
//!
//! The shared part is the position algebra and the machine construction that
//! follows from it:
//!
//! * [`RelationCause`] and [`PositionRelations`] — nullable/FIRST/LAST/FOLLOW
//!   over authored occurrence identities, with every relation backed by an
//!   ordered, source-derived cause. Literal, reference and atom leaves are
//!   atomic positions: the algebra never looks inside a leaf, so a leaf's
//!   resolved meaning is a domain decision, not an algebra one.
//! * [`construct`] — one synthetic entry state, one state per authored
//!   position, entry edges into FIRST, labelled edges across FOLLOW, final
//!   records for LAST plus the nullable entry, in canonical order.
//!
//! The domain-owned parts are the label of a position (`L`), the source span
//! type (`S`) and the state-generation reason (`R`). The grammar instantiation
//! labels positions with terminal-or-call identities; a lexical instantiation
//! labels them with scalar-set atoms. The two label domains must not be
//! conflated: a grammar reference is an atomic recursive call whose callee
//! nullability belongs to parser analysis, while a lexical atom consumes one
//! scalar and a lexical fragment reference is an acyclic inlining, not a call.
//! Sharing the construction does not share those semantics.
//!
//! # Identity discipline
//!
//! [`OccurrenceId`] is authored source identity inside one source snapshot.
//! State numbering, transition order and final indices are snapshot-local
//! machine identities derived from it; they are not source identity and carry
//! no persistence across edits. A domain that generates additional positions
//! from one authored occurrence (scalar decomposition, per-occurrence fragment
//! instantiation) allocates its own generated occurrence identities and keeps
//! the origin/causes sidecar; the counted copies this stage generates are the
//! one in-stage case, published as [`PositionRelations::generated`]. Either way,
//! by the time [`construct`] runs, every position it receives is one position
//! with one identity, exactly as an authored leaf would be.
//!
//! # Cardinality preflight
//!
//! Relation construction is eager and its output can be quadratic — a sequence
//! of `n` optional positions carries `n(n-1)/2` `SequenceBoundary` cause
//! memberships (a counted `a{1,n}` carries `n-1`, because its copies are
//! counting structure and are bridged consecutively) — so an unbudgeted
//! construction orders component-generation memory with no resource gate. [`PositionRelations::derive_bounded`] therefore
//! runs a linear-size postorder preflight that summarises each node as
//! `(nullable, |FIRST|, |LAST|, cause memberships)` and refuses with the typed
//! [`PositionAlgebraError::RelationCauseLimitExceeded`] *before* the first pair
//! or map entry exists.
//!
//! Two limits of that bound are part of the contract, not implementation detail.
//! It counts cause *memberships* rather than distinct endpoint pairs, because
//! construction publishes one cause per pair *and* operator: `(a*)+` has a single
//! `(a, a)` pair with two causes (`RepeatLoop` and `OneOrMoreLoop`), and counting
//! unique endpoints would under-charge while discarding provenance. And it bounds
//! cause memberships only — `construct`'s duplicated per-edge cause vectors, its
//! states vector and the `follow_positions` rows are separate charges, not
//! covered by this budget, so no byte bound is claimed anywhere.
//!
//! The preflight's nullability is structural, exactly as the construction's: it
//! is never a language or emptiness claim. A sequence whose child is the empty
//! language, `a (|) z`, has `FIRST = {a}`, `LAST = {z}` and no bridging pair, so
//! it charges nothing and admits under any budget — refusing it would smuggle a
//! productivity decision into a resource gate. The neighbouring shape `a () z`,
//! whose child is the empty *nullable* sequence, is not dead: the frontier crosses
//! it and charges one boundary membership. Structural nullability and lexical
//! empty-language normalisation stay distinct questions, and the gate answers
//! neither.
//!
//! # Counted repetition
//!
//! Counted repetition (`X{m,n}`) *is* part of this stage: it materialises its
//! copies here, in [`derive_node`], and no domain desugars it before the
//! algebra. A count needs one consuming position per copy, so copies after the
//! first are *generated* positions — the algebra allocates them, keeps their
//! authored origin in [`PositionRelations::generated`], and every position
//! [`construct`] later receives is still one position with one identity.
//!
//! The copies of one count are that operator's counting structure, not a run of
//! independently authored optional children, so the sequence frontier's
//! transitive crossing deliberately does not apply inside them: consecutive
//! copies are bridged by [`RelationCause::CountedCopyBoundary`] only. Skipping a
//! copy never needs a `LAST(i) → FIRST(j)` pair with `j > i + 1` inside the run,
//! because a word that uses `k` copies has a chain path through copies `1..=k`
//! (all copies accept the same operand), and every way of *leaving* the run is
//! already covered by the node's `LAST`, which is the suffix through the skippable
//! copies and the last mandatory one. Restricting the run to consecutive bridges
//! is therefore what makes a bounded count cost what it is worth: `a{1,n}`
//! materialises `n-1` copy boundaries, while desugaring the same rule into `n-1`
//! optional children made the algebra close them transitively into `n(n-1)/2`
//! memberships — a rule that every other route builds in linear space.
//!
//! An unbounded count (`X{m,}`) materialises its `m` mandatory copies plus one
//! ordinary [`SourceExprKind::ZeroOrMore`] copy, so unbounded iteration keeps the
//! loop cause and cost model it already had. Domain atoms are ordinary atomic
//! positions here; what a domain atom means (scalar set, terminal, …) is the
//! label domain's business.
//!
//! The preflight charge for a count is the sum of what its copies hold and the
//! bridges between them: `copies · operand.causes + (copies − 1) · |LAST| ·
//! |FIRST|`, plus one further `|LAST| · |FIRST|` loop family when the count is
//! unbounded (identical to the family the equivalent `X^m X*` already cost). The
//! gate stays pessimistic in the same direction as every other arm: the copies are
//! counted disjointly, which is exact for the distinct identities this node
//! allocates, so the materialised relation is never smaller than what was charged.

use crate::source_expr::{OccurrenceId, SourceExpr, SourceExprKind};
use std::collections::{BTreeMap, BTreeSet};

/// A local, ordered explanation for a source-position relation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RelationCause<S> {
	RootFirst { occurrence: OccurrenceId, span: S },
	SequenceBoundary { operator: OccurrenceId, span: S, from: OccurrenceId, to: OccurrenceId },
	RepeatLoop { operator: OccurrenceId, span: S, from: OccurrenceId, to: OccurrenceId },
	OneOrMoreLoop { operator: OccurrenceId, span: S, from: OccurrenceId, to: OccurrenceId },
	// One copy of a counted repetition is followed by the next copy. A count is one
	// operator's counting structure, so the bridge is emitted between *consecutive*
	// copies only: see the "Counted repetition" section of the module documentation
	// for why a skipped copy needs no pair here. (Plain comments, not `///`: a doc
	// comment on a struct-like variant forces this whole enum's fields multi-line
	// under the configured style edition, and each cause's full contract is stated
	// in the module documentation with the emission site that produces it.)
	CountedCopyBoundary { operator: OccurrenceId, span: S, from: OccurrenceId, to: OccurrenceId },
	RootLast { occurrence: OccurrenceId, span: S },
	RootNullable { occurrence: OccurrenceId, span: S },
	AlternativeBranch { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
	OptionalEnclosure { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
	GroupEnclosure { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
	RepeatEnclosure { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
	OneOrMoreEnclosure { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
	// A counted repetition carries this position in its FIRST or LAST set.
	CountedRepetitionEnclosure { operator: OccurrenceId, span: S, occurrence: OccurrenceId },
}

/// Typed refusal of the position algebra's construction for one expression.
///
/// This is a resource refusal, not an input error and not a staging boundary:
/// every expression shape the source domains express — including counted
/// repetition, whose copies are generated here — has a position algebra in this
/// stage, so a refusal never means "not supported yet".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PositionAlgebraError {
	/// Cardinality preflight refusal: the expression's structural FOLLOW cause
	/// memberships exceed the configured budget, so the relation maps are never
	/// materialised. `causes` is the saturated membership count carried by the
	/// refusal — `min(exact, limit + 1)`, saturating at [`usize::MAX`] so a
	/// budget of `usize::MAX` needs no sentinel — and `limit` the budget.
	///
	/// This is a resource refusal and nothing else: it says nothing about the
	/// expression's language, productivity or emptiness. An over-budget dead
	/// sequence and an over-budget productive one refuse identically, and an
	/// under-budget dead sequence is constructed like any other (see
	/// [`PositionRelations::derive_bounded`]).
	RelationCauseLimitExceeded { causes: usize, limit: usize },
}

/// Linear-size cardinality summary of one expression node, computed by the
/// postorder preflight before any relation pair is materialised.
///
/// The summary keeps the *sizes* of the derived sets, never their elements, and
/// is deliberately not an approximate relation: the construction path continues
/// to materialise the exact sets after admission. What it does keep exact are
/// the algebra's set semantics, because the relation memory is driven by them:
/// a sum of counts equals a set union only while the counted sets are disjoint
/// (see [`PositionRelations::derive_bounded`]'s occurrence-identity contract),
/// and sequence FIRST/LAST are prefixes and suffixes through nullable children,
/// not unions over all children.
///
/// # The `causes` field counts memberships, not distinct pairs
///
/// `causes` is the number of structural FOLLOW cause *memberships* — one per
/// (loop or sequence-boundary operator, endpoint pair) — i.e.
/// `Σ_(from, to) |follow_causes[(from, to)]|` over the relation this expression
/// denotes. The distinction is load-bearing: `(a*)+` has one endpoint pair
/// `(a, a)` but two cause memberships, because the star's `RepeatLoop` and the
/// plus's `OneOrMoreLoop` are different causes for the same self-pair, and
/// `construct` publishes both as edge provenance. A budget defined over unique
/// endpoints would under-charge exactly where provenance is richest, so it is
/// not what this gate bounds.
///
/// # What is and is not bounded
///
/// The preflight bounds cause memberships of the structural FOLLOW relation
/// only. It is not a byte or allocation bound: `construct`'s duplicated
/// per-edge cause vectors, the `follow_positions` rows, the FIRST/LAST cause
/// maps' own overhead, and the states vector are separate charges and are not
/// covered here. Node and pair counts are not charged separately either. Distinct
/// endpoint pairs never exceed memberships, because every pair carries at least
/// one cause, so a pair budget would add no discriminating power.
///
/// # The FIRST/LAST evidence dimension is a separate, unpriced budget
///
/// An expression with zero FOLLOW memberships still materializes its
/// FIRST/LAST/nullable witness sets, and the size of those sets is *not*
/// bounded by the cause budget: every operator that carries FIRST/LAST sets
/// (group, optional, loop, count, alternation, and the root) adds one witness
/// membership to the FIRST cause set and one to the LAST cause set of **every**
/// position surviving in them, so an alternation of `n` distinct leaves under
/// `d` nested groups retains `2·n·(d + O(1))` FIRST/LAST witness memberships
/// with **zero** FOLLOW pairs (an alternation crosses no sequence frontier and
/// closes no loop). The preflight summary carries `first` and `last` per node
/// and could price `Σ_operators (|FIRST| + |LAST|)` exactly — the charge is
/// deliberately not folded into this budget, because the budget's published
/// semantics (`Limits::position_relation_causes`, corpus-calibrated for the
/// relation both lexical routes and the grammar route derive) is FOLLOW cause
/// memberships, and fusing two allocation dimensions into one knob would
/// silently re-admit or re-refuse lexical corpora calibrated against the old
/// meaning. The dimension's admitted ceiling is measured, not implied: nothing
/// in either frontend caps source size or expression depth, so the binding
/// bound for the grammar route is where parse-and-resolve recursion stops —
/// today a stack-exhaustion abort, not a typed refusal. Measured with the
/// ignored probe `syntax::grammar::tests::publish::parse_recursion_depth_boundary_probe`
/// (pinned 8 MiB thread stack, debug build, x86_64, 2026-12-13): 768 nested
/// groups parse, 1024 abort, so a surviving expression bounds enclosure depth
/// at `O(10²)` per 8 MiB of caller stack while its leaf count is bounded only
/// by source size. The allocation dimension itself is pinned natively by
/// `syntax::grammar::tests::publish::first_last_evidence_scales_with_enclosure_depth_at_zero_follow_charge`
/// (64 leaves under 9 groups: 768 FIRST witnesses, 768 LAST witnesses, zero
/// FOLLOW memberships, admitted even at a budget of zero). The recursion
/// ceiling is a derived upper bound from a crash-level runtime limit, not a
/// resource policy; this is the known open resource-policy surface it is,
/// recorded rather than argued away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RelationSummary {
	/// Structural nullability of the subexpression. Never a language claim: an
	/// alternation with no alternatives is non-nullable with empty FIRST/LAST,
	/// and an empty sequence is nullable with empty FIRST/LAST.
	nullable: bool,
	/// `|FIRST|`, the number of distinct consuming positions that can start the
	/// subexpression.
	first: usize,
	/// `|LAST|`, the number of distinct consuming positions that can end it.
	last: usize,
	/// Structural FOLLOW cause memberships, as defined above.
	causes: usize,
}

/// Cause-membership budget of one preflight pass.
///
/// Charges are taken against the *remaining* budget in factorised form with a
/// division guard, so a product is refused exactly when it does not fit and is
/// never evaluated: the accounting cannot overflow, and a budget of
/// [`usize::MAX`] works without a `limit + 1` sentinel because
/// `b > remaining / a` (for `a != 0`) is exactly `a * b > remaining` over
/// `usize`.
struct CauseBudget {
	limit: usize,
	remaining: usize,
	/// Set by the first charge that did not fit. The walk continues afterwards
	/// (it performs no allocation and its cost is independent of the relation's
	/// size) so the refusal still reports an exact count while that count is
	/// below the budget.
	exceeded: bool,
}

impl CauseBudget {
	fn new(limit: usize) -> Self { Self { limit, remaining: limit, exceeded: false } }

	/// Charges `a * b` against the remaining budget and returns the charged
	/// amount (zero once the budget is exceeded). A zero factor always fits: a
	/// zero family or an empty operator contributes no cause to any pair.
	fn charge(&mut self, a: usize, b: usize) -> usize {
		if self.exceeded {
			return 0;
		}
		if a != 0 && b > self.remaining / a {
			self.exceeded = true;
			return 0;
		}
		let product = a * b;
		self.remaining -= product;
		product
	}

	/// The membership count to report: exact while the budget holds, and
	/// `min(exact, limit + 1)` beyond it.
	fn reported(&self) -> usize {
		if self.exceeded { self.limit.saturating_add(1) } else { self.limit - self.remaining }
	}
}

/// Runs the cardinality preflight over `root` and returns its summary.
///
/// The walk is postorder, visits every node exactly once, and allocates nothing
/// but one `Vec` of child summaries per sequence node (the LAST suffix needs
/// the children in reverse, and re-walking them would double the walk for no
/// additional information). Per-node work is a constant number of saturating
/// arithmetic steps, so the preflight's cost is linear in the tree and
/// independent of the relation it predicts — which is the point: it runs before
/// the first pair or map entry exists.
///
/// Occurrence identities must be dense and unique per node, the same contract
/// [`PositionRelations::derive_bounded`] states for the construction.
fn preflight_relation_cardinality<S, A, N>(
	root: &SourceExpr<S, A, N>,
	cause_budget: usize,
) -> Result<RelationSummary, PositionAlgebraError>
where
	S: Copy,
{
	let mut budget = CauseBudget::new(cause_budget);
	#[cfg(test)]
	PREFLIGHT_GATE_BUDGET.with(|latched| latched.set(cause_budget));
	let summary = preflight_node(root, &mut budget)?;
	if budget.exceeded {
		return Err(PositionAlgebraError::RelationCauseLimitExceeded {
			causes: budget.reported(),
			limit: budget.limit,
		});
	}
	// Below the budget the budget's accounting is exact: every charge it fitted
	// was subtracted from `remaining`, so `reported()` equals the count the
	// per-node summation already reached. The two are computed independently — one
	// by saturating propagation through the summary, one by consuming a shared
	// budget — so the equality is an invariant of the walk, checked wherever
	// assertions run.
	debug_assert_eq!(budget.reported(), summary.causes);
	Ok(RelationSummary { causes: budget.reported(), ..summary })
}

// Test-only observation point for the cardinality preflight's walk.
//
// Counts every node the postorder summary visits, so "the refusal happened at
// the walk and nowhere else" is a deterministic operation-count assertion
// instead of a timing inference: a refusal whose visit count equals the tree's
// node count shows the gate ran exactly once over the authored tree and the
// eager construction never began. Same discipline as
// `SEQUENCE_FRONTIER_CHILD_VISITS` below — `cfg(test)` only, thread-local, so
// each test thread's count stays hermetic. Cross-module consumers read these
// counters through [`probes`].
#[cfg(test)]
thread_local! {
	static PREFLIGHT_GATE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
	// The cause budget the most recent preflight was asked to enforce. The
	// visit count alone cannot distinguish a budgeted derivation from the
	// uncapped delegation (`derive` is `derive_bounded` at `usize::MAX`, so
	// the walk runs either way); a budget-governed route pins its per-site
	// limit through this latch.
	static PREFLIGHT_GATE_BUDGET: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Test-only cross-module view of the algebra's operation counters.
///
/// A budget-governed derive site is one that calls the bounded entry point
/// with its own budget value. The refusal result alone cannot prove that:
/// [`PositionRelations::derive`] is `derive_bounded` at `usize::MAX`, so an
/// uncapped derivation walks the same tree and raises the identical typed
/// error as soon as a later capped site consults the real limit — on a route
/// whose stages derive the same relation, the first stage's refusal hides a
/// single later stage's revert, and the later site's refusal hides a single
/// earlier stage's revert (which only materialised more first). These probes
/// make each site's requested limit and the eager-construction cost of a
/// refusal observable, so a route's tests can pin every derive site
/// independently. `cfg(test)` only, like the counters themselves.
#[cfg(test)]
pub(crate) mod probes {
	/// Zero all observation counters on this thread.
	pub(crate) fn reset() {
		super::PREFLIGHT_GATE_VISITS.with(|visits| visits.set(0));
		super::PREFLIGHT_GATE_BUDGET.with(|budget| budget.set(0));
		super::SEQUENCE_FRONTIER_CHILD_VISITS.with(|visits| visits.set(0));
		super::DENSE_FOLLOW_ROWS_INITIALIZED.with(|rows| rows.set(0));
	}

	/// `(postorder visits, requested cause budget)` over the preflight walks
	/// since the last [`reset`]: the visit count sums across walks (a tree of
	/// `n` nodes walked twice reports `2n`), the budget is the value the most
	/// recent walk was asked to enforce.
	pub(crate) fn preflight() -> (usize, usize) {
		(
			super::PREFLIGHT_GATE_VISITS.with(|visits| visits.get()),
			super::PREFLIGHT_GATE_BUDGET.with(|budget| budget.get()),
		)
	}

	/// Child visits of the eager Sequence frontier since the last [`reset`]:
	/// zero on any route segment that refused before materialising a pair.
	pub(crate) fn frontier_children() -> usize {
		super::SEQUENCE_FRONTIER_CHILD_VISITS.with(|visits| visits.get())
	}

	/// Cumulative `follow_positions` rows allocated by admitted derivations
	/// since the last [`reset`]. `derive_bounded` sizes this dense index from
	/// the caller's occurrence space (authored count plus generated copies),
	/// not from the relation's non-empty rows, so a route that derives once per
	/// rule against a snapshot-wide occurrence count pays snapshot-sized row
	/// initialization per derivation regardless of rule size. The grammar
	/// route's many-rule tests pin that dimension with this counter; the
	/// refusal path never moves it, because the preflight stops the
	/// derivation before the row vector exists.
	pub(crate) fn dense_rows() -> usize {
		super::DENSE_FOLLOW_ROWS_INITIALIZED.with(|rows| rows.get())
	}
}

/// How many operand instantiations one authored counted repetition materialises.
///
/// A bounded `X{m,n}` materialises `max(m, n)` copies: `m` mandatory ones plus
/// `n - m` skippable ones. An unbounded `X{m,}` materialises its `m` mandatory
/// copies plus one loop copy, so unbounded iteration is the same construction
/// the `ZeroOrMore` operator already gets. `X{0,0}` materialises none: it denotes
/// the empty word, which the algebra carries as a nullable node with no positions.
///
/// The lexical shared-position adapter counts with this same function: it owns the
/// route's position budget, so it reserves exactly what this stage will allocate,
/// at every nesting depth. Keeping one definition is what makes those two numbers
/// agree — a second copy of the arithmetic would drift on the first model change.
pub(crate) fn copy_count(min: u32, max: Option<u32>) -> usize {
	match max {
		Some(max) => min.max(max) as usize,
		None => min.saturating_add(1) as usize,
	}
}

/// Postorder summary of one node; see [`preflight_relation_cardinality`].
fn preflight_node<S, A, N>(
	expr: &SourceExpr<S, A, N>,
	budget: &mut CauseBudget,
) -> Result<RelationSummary, PositionAlgebraError>
where
	S: Copy,
{
	#[cfg(test)]
	PREFLIGHT_GATE_VISITS.with(|visits| visits.set(visits.get() + 1));
	Ok(match &expr.kind {
		// An atomic position: one FIRST, one LAST, and no cause of its own.
		SourceExprKind::Literal(_) | SourceExprKind::Reference { .. } | SourceExprKind::Atom(_) => {
			RelationSummary { nullable: false, first: 1, last: 1, causes: 0 }
		}
		// Enclosures contribute no FOLLOW pair of their own, so nothing is
		// charged here. What each enclosure does add — one FIRST and one LAST
		// witness membership for every position surviving in its sets — is the
		// separately unpriced evidence dimension documented on
		// [`RelationSummary`]; treating "no FOLLOW charge" as "no resource
		// dimension" was the invalid inference that comment corrects.
		SourceExprKind::Group(inner) => preflight_node(inner, budget)?,
		SourceExprKind::Optional(inner) => {
			RelationSummary { nullable: true, ..preflight_node(inner, budget)? }
		}
		// A loop closes every LAST position onto every FIRST position: one cause
		// per operator-and-endpoint pair, so `|LAST| · |FIRST|` memberships.
		SourceExprKind::ZeroOrMore(inner) => {
			let operand = preflight_node(inner, budget)?;
			let closed = budget.charge(operand.last, operand.first);
			RelationSummary { nullable: true, causes: operand.causes.saturating_add(closed), ..operand }
		}
		SourceExprKind::OneOrMore(inner) => {
			let operand = preflight_node(inner, budget)?;
			let closed = budget.charge(operand.last, operand.first);
			RelationSummary { causes: operand.causes.saturating_add(closed), ..operand }
		}
		// Child occurrence sets are disjoint, so the union is a sum and the
		// children's cause sets are disjoint as well — every cause is
		// attributed to the operator that created it.
		SourceExprKind::Alternation(parts) => {
			let mut out = RelationSummary::default();
			for part in parts {
				let d = preflight_node(part, budget)?;
				out.nullable |= d.nullable;
				out.first = out.first.saturating_add(d.first);
				out.last = out.last.saturating_add(d.last);
				out.causes = out.causes.saturating_add(d.causes);
			}
			out
		}
		SourceExprKind::Sequence(parts) => {
			let children =
				parts.iter().map(|part| preflight_node(part, budget)).collect::<Result<Vec<_>, _>>()?;
			let mut out = RelationSummary { nullable: true, ..RelationSummary::default() };
			// `frontier` is the rolling LAST set *size* of exactly the positions
			// the construction's frontier carries: the LAST positions of the
			// longest nullable suffix among the earlier children. A non-nullable
			// child severs it (a boundary through it cannot exist), and every
			// child's LAST is added because the consecutive boundary always
			// exists. Charging `frontier × FIRST(j)` per child therefore mirrors
			// the materialised `SequenceBoundary` cause count pairwise, and it
			// does not stop at the first non-nullable child for the same reason
			// the construction's scan does not.
			let mut frontier = 0usize;
			for d in &children {
				// FIRST is a prefix through the first non-nullable child; the
				// flag still holds exactly while every child scanned so far is
				// nullable.
				if out.nullable {
					out.first = out.first.saturating_add(d.first);
				}
				out.nullable &= d.nullable;
				// The summary's own propagation carries exactly what the budget
				// consumed, including this sequence's boundary charges, so the two
				// independent computations of the same count agree at the root.
				let boundary = budget.charge(frontier, d.first);
				out.causes = out.causes.saturating_add(boundary).saturating_add(d.causes);
				frontier = (if d.nullable { frontier } else { 0 }).saturating_add(d.last);
			}
			// LAST is the symmetric suffix, scanned from the right.
			for d in children.iter().rev() {
				out.last = out.last.saturating_add(d.last);
				if !d.nullable {
					break;
				}
			}
			out
		}
		// Counted repetition: `copies` re-instantiations of one operand, bridged
		// consecutively (see the module documentation's counted-repetition
		// section). The summary prices exactly what the construction materialises
		// and enumerates no copy pair:
		//
		// * the operand's own internal memberships, once per copy;
		// * one copy-boundary family `|LAST| · |FIRST|` per consecutive pair, so
		//   `n-1` families for `n` copies — the unbounded tail copy's loop closure
		//   is charged exactly as a `ZeroOrMore` charges it, because the tail copy
		//   *is* a `ZeroOrMore`, which is one family more than the boundaries;
		// * FIRST/LAST spread: every copy is nullable exactly when the operand is
		//   nullable or the copy is skippable (`index >= min`, and all of them when
		//   `min == 0`), so FIRST spreads over all copies only when the first copy
		//   is skippable or nullable, and LAST over the skippable suffix plus the
		//   last mandatory copy.
		SourceExprKind::Repeat { expression, min, max } => {
			let operand = preflight_node(expression, budget)?;
			let unbounded = max.is_none();
			let copies = copy_count(*min, *max);
			let skippable = copies.saturating_sub((*min).min(copies as u32) as usize);
			// Copies 2..n re-charge the operand's internal relation.
			let internal = budget.charge(operand.causes, copies.saturating_sub(1));
			// One `|LAST| · |FIRST|` family per consecutive copy boundary.
			let boundaries =
				budget.charge(operand.last, operand.first.saturating_mul(copies.saturating_sub(1)));
			let looped = if unbounded { budget.charge(operand.last, operand.first) } else { 0 };
			let causes =
				operand.causes.saturating_add(internal).saturating_add(boundaries).saturating_add(looped);
			let first_spread = if operand.nullable || *min == 0 { copies } else { 1 };
			let last_spread = if operand.nullable {
				copies
			} else {
				skippable.saturating_add(if *min > 0 { 1 } else { 0 })
			};
			RelationSummary {
				nullable: *min == 0 || operand.nullable,
				first: operand.first.saturating_mul(first_spread),
				last: operand.last.saturating_mul(last_spread),
				causes,
			}
		}
	})
}

/// Structural source-position relations with all deterministic causes.
///
/// Literal, reference and atom leaves are atomic positions. A reference remains atomic even when its
/// resolved callee is language-nullable; recursive call/return nullability belongs to parser
/// analysis and never bypasses the caller's authored reference position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PositionRelations<S> {
	/// Occurrences this derivation generated for counted-repetition copies, each
	/// paired with the authored occurrence it instantiates, in generation order.
	///
	/// A generated occurrence is not source identity: it is a construction-local
	/// position that the *domain* must label with its origin's symbol before
	/// [`construct`] can build a state for it. Empty unless a counted repetition
	/// materialised copies, and ordered so a domain that appends positions in this
	/// order gets a deterministic component for identical input.
	///
	/// The list covers every copied node, operator nodes included, because the
	/// algebra does not know which node kinds their domain turns into positions. A
	/// domain appends a state exactly for the copies whose origin was itself a
	/// position, and skips the rest — the relation's endpoints only ever name those,
	/// so the skipped ids hold no memberships, and building states for them would
	/// fabricate positions the language does not consume.
	pub(crate) generated: Vec<(OccurrenceId, OccurrenceId)>,
	pub(crate) position_nullable: bool,
	pub(crate) first_positions: BTreeSet<OccurrenceId>,
	pub(crate) last_positions: BTreeSet<OccurrenceId>,
	pub(crate) follow_positions: Vec<BTreeSet<OccurrenceId>>,
	pub(crate) first_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	pub(crate) last_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	pub(crate) follow_causes: BTreeMap<(OccurrenceId, OccurrenceId), BTreeSet<RelationCause<S>>>,
	pub(crate) nullable_causes: BTreeSet<RelationCause<S>>,
}

impl<S> PositionRelations<S> {
	/// Derives the full relation set for one authored expression tree without a
	/// cardinality budget.
	///
	/// Equivalent to [`PositionRelations::derive_bounded`] with a budget of
	/// [`usize::MAX`], which admits every tree that could plausibly be built: the
	/// membership count of a tree is bounded by a small multiple of the cube of
	/// its node count, so passing `usize::MAX` would take millions of positions in
	/// one relation family — a relation with more entries than addressable memory,
	/// which no construction can materialise. Should a count ever really pass
	/// `usize::MAX`, the budget's division guard refuses instead of overflowing,
	/// which is the only sound outcome for a relation that cannot be built at all.
	/// Every user-facing relation-construction route — the two lexical component
	/// stages and the grammar publication path — enters through the bounded entry
	/// point today (the first two with a threaded `Limits`, the grammar route with
	/// the shared default), so an oversized expression is refused before any pair
	/// is materialised rather than after the relation is built.
	///
	/// `cfg(test)` gates this entry point because it states that contract from
	/// the only side that uses it now: the grammar route's repeat validation
	/// stopped deriving relations at all once its check became the structural
	/// fold in [`super::syntax::grammar::lowering`], so no production route
	/// requests an uncapped derivation, and what remains is the differential
	/// control — the budgeted-versus-uncapped agreement checks in this module
	/// and in `syntax::grammar::tests::publish`. A future genuinely budgetless
	/// production route must re-admit this entry deliberately, owning the
	/// unbounded generation the doc above describes; it must not reappear as a
	/// silent validation shortcut.
	#[cfg(test)]
	pub(crate) fn derive<A, N>(
		root: &SourceExpr<S, A, N>,
		occurrence_count: usize,
	) -> Result<Self, PositionAlgebraError>
	where
		S: Copy + Ord + Clone,
		A: Clone,
		N: Clone,
	{
		Self::derive_bounded(root, occurrence_count, usize::MAX)
	}

	/// Derives the full relation set under a structural FOLLOW cause-membership
	/// budget.
	///
	/// The cardinality preflight ([`preflight_relation_cardinality`]) runs on
	/// the summary algebra *before* any position set, cause map entry or
	/// follow-position row exists. If the expression's cause memberships exceed
	/// `cause_budget`, the derivation refuses with
	/// [`PositionAlgebraError::RelationCauseLimitExceeded`] and the eager
	/// construction below never begins; for an admitted expression the preflight
	/// adds no per-pair work to the construction path, only its linear walk.
	///
	/// # The refusal is about resources only
	///
	/// The gate never concludes anything about the language an expression
	/// denotes. Structural nullability and lexical empty-language normalisation
	/// stay distinct: `a (|) z`, whose middle child is the empty language, is
	/// structurally non-nullable, has `FIRST = {a}`, `LAST = {z}` and no bridging
	/// pair, charges no membership, and is therefore admitted and constructed like
	/// any other expression even under a budget of zero — while `a () z`, whose
	/// middle child is the empty *nullable* sequence, crosses the frontier and
	/// charges one. A refusal is never an emptiness or productivity claim, and
	/// admission is never a productivity proof.
	///
	/// # Input contract the cardinality arithmetic relies on
	///
	/// Occurrence identities must be dense and unique per node — the same
	/// requirement the eager construction already states. The summary adds
	/// cardinalities where the construction unions sets, and those agree exactly
	/// when the children's position sets are disjoint. A tree that reuses one
	/// [`OccurrenceId`] for two nodes additionally violates the construction:
	/// `follow_positions` rows are indexed by occurrence number and the
	/// relation maps key positions by identity, so the reuse corrupts those sets
	/// rather than merely mis-counting them.
	pub(crate) fn derive_bounded<A, N>(
		root: &SourceExpr<S, A, N>,
		occurrence_count: usize,
		cause_budget: usize,
	) -> Result<Self, PositionAlgebraError>
	where
		S: Copy + Ord + Clone,
		A: Clone,
		N: Clone,
	{
		preflight_relation_cardinality(root, cause_budget)?;
		// Counted copies are generated from this point on: every generated identity
		// is above every authored one, so the derived occurrence space stays dense
		// and `follow_positions` can be indexed by occurrence directly.
		let mut allocator = CopyAllocator::new(occurrence_count);
		let mut relation = derive_node(root, occurrence_count, &mut allocator)?;
		for position in &relation.first {
			relation
				.first_causes
				.entry(*position)
				.or_default()
				.insert(RelationCause::RootFirst { occurrence: *position, span: root.span });
		}
		for position in &relation.last {
			relation
				.last_causes
				.entry(*position)
				.or_default()
				.insert(RelationCause::RootLast { occurrence: *position, span: root.span });
		}
		if relation.nullable {
			relation
				.nullable_causes
				.insert(RelationCause::RootNullable { occurrence: root.id, span: root.span });
		}
		let occurrence_space = occurrence_count.saturating_add(allocator.origins.len());
		#[cfg(test)]
		DENSE_FOLLOW_ROWS_INITIALIZED
			.with(|rows| rows.set(rows.get().saturating_add(occurrence_space)));
		let mut follow_positions = vec![BTreeSet::new(); occurrence_space];
		for &(from, to) in relation.follow_causes.keys() {
			if let Some(destinations) = follow_positions.get_mut(from.0) {
				destinations.insert(to);
			}
		}
		Ok(Self {
			generated: allocator.origins,
			position_nullable: relation.nullable,
			first_positions: relation.first,
			last_positions: relation.last,
			follow_positions,
			first_causes: relation.first_causes,
			last_causes: relation.last_causes,
			follow_causes: relation.follow_causes,
			nullable_causes: relation.nullable_causes,
		})
	}
}

/// Allocator for the occurrence identities a counted repetition generates.
///
/// Generated identities start at the caller's authored occurrence count and grow
/// monotonically, so they stay distinct from every authored identity, distinct
/// from each other, and dense — which is the contract
/// [`PositionRelations::derive_bounded`] states for indexing `follow_positions`.
/// Each allocation records the authored occurrence it copies; a copy of a copy
/// resolves through this table to its *authored* origin, because provenance names
/// source, never an intermediate generated position. The shared expression domain
/// deliberately holds a count as authored counts rather than a desugared copy run
/// (see [`SourceExprKind::Repeat`]), so this is where the copies and their
/// identities come into existence.
struct CopyAllocator {
	next: usize,
	/// `(generated, authored origin)` pairs in generation order, published to the
	/// domain so it can label each generated position with its origin's symbol.
	origins: Vec<(OccurrenceId, OccurrenceId)>,
	origin_of: BTreeMap<OccurrenceId, OccurrenceId>,
}

impl CopyAllocator {
	fn new(authored_count: usize) -> Self {
		Self { next: authored_count, origins: Vec::new(), origin_of: BTreeMap::new() }
	}

	/// Allocates one fresh identity for a node copied from `from`.
	fn allocate(&mut self, from: OccurrenceId) -> OccurrenceId {
		let origin = self.origin_of.get(&from).copied().unwrap_or(from);
		let generated = OccurrenceId(self.next);
		self.next = self.next.saturating_add(1);
		self.origin_of.insert(generated, origin);
		self.origins.push((generated, origin));
		generated
	}
}

/// One fresh instantiation of `expr`: a structural clone with a newly allocated
/// identity per node.
///
/// Ids are allocated in a pre-order walk, so the copy's ids are ordered the same
/// way the copy's states will be numbered, and a nested counted repetition inside
/// the clone still resolves its origins to the authored operand it copies.
fn copy_of<S, A, N>(
	expr: &SourceExpr<S, A, N>,
	allocator: &mut CopyAllocator,
) -> SourceExpr<S, A, N>
where
	S: Clone,
	A: Clone,
	N: Clone,
{
	let id = allocator.allocate(expr.id);
	let kind = match &expr.kind {
		SourceExprKind::Literal(value) => SourceExprKind::Literal(value.clone()),
		SourceExprKind::Reference { name } => SourceExprKind::Reference { name: name.clone() },
		SourceExprKind::Atom(atom) => SourceExprKind::Atom(atom.clone()),
		SourceExprKind::Group(inner) => SourceExprKind::Group(Box::new(copy_of(inner, allocator))),
		SourceExprKind::Optional(inner) => {
			SourceExprKind::Optional(Box::new(copy_of(inner, allocator)))
		}
		SourceExprKind::ZeroOrMore(inner) => {
			SourceExprKind::ZeroOrMore(Box::new(copy_of(inner, allocator)))
		}
		SourceExprKind::OneOrMore(inner) => {
			SourceExprKind::OneOrMore(Box::new(copy_of(inner, allocator)))
		}
		SourceExprKind::Repeat { expression, min, max } => SourceExprKind::Repeat {
			expression: Box::new(copy_of(expression, allocator)),
			min: *min,
			max: *max,
		},
		SourceExprKind::Alternation(parts) => {
			SourceExprKind::Alternation(parts.iter().map(|part| copy_of(part, allocator)).collect())
		}
		SourceExprKind::Sequence(parts) => {
			SourceExprKind::Sequence(parts.iter().map(|part| copy_of(part, allocator)).collect())
		}
	};
	SourceExpr { id, span: expr.span.clone(), annotation: expr.annotation.clone(), kind }
}

struct Derived<S> {
	nullable: bool,
	first: BTreeSet<OccurrenceId>,
	last: BTreeSet<OccurrenceId>,
	first_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	last_causes: BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	follow_causes: BTreeMap<(OccurrenceId, OccurrenceId), BTreeSet<RelationCause<S>>>,
	nullable_causes: BTreeSet<RelationCause<S>>,
}
/// Manual `Default`: the derived version would bound `S: Default`, which no
/// span type in either frontend implements and the empty relation set does not
/// need.
impl<S> Default for Derived<S> {
	fn default() -> Self {
		Self {
			nullable: false,
			first: BTreeSet::new(),
			last: BTreeSet::new(),
			first_causes: BTreeMap::new(),
			last_causes: BTreeMap::new(),
			follow_causes: BTreeMap::new(),
			nullable_causes: BTreeSet::new(),
		}
	}
}
fn add_enclosure<S>(
	causes: &mut BTreeMap<OccurrenceId, BTreeSet<RelationCause<S>>>,
	operator: OccurrenceId,
	span: S,
	kind: fn(OccurrenceId, S, OccurrenceId) -> RelationCause<S>,
) where
	S: Copy + Ord,
{
	for (&position, causes) in causes.iter_mut() {
		causes.insert(kind(operator, span, position));
	}
}
#[allow(clippy::only_used_in_recursion)]
fn derive_node<S, A, N>(
	expr: &SourceExpr<S, A, N>,
	count: usize,
	allocator: &mut CopyAllocator,
) -> Result<Derived<S>, PositionAlgebraError>
where
	S: Copy + Ord + Clone,
	A: Clone,
	N: Clone,
{
	Ok(match &expr.kind {
		SourceExprKind::Literal(_) | SourceExprKind::Reference { .. } | SourceExprKind::Atom(_) => {
			Derived {
				nullable: false,
				first: BTreeSet::from([expr.id]),
				last: BTreeSet::from([expr.id]),
				..Derived::default()
			}
		}
		SourceExprKind::Group(inner) => {
			let mut d = derive_node(inner, count, allocator)?;
			// Atomic leaves contribute positions even though their local cause maps start empty.
			// Seed first/last entries before attaching enclosure provenance.
			for &position in &d.first {
				d.first_causes.entry(position).or_default();
			}
			for &position in &d.last {
				d.last_causes.entry(position).or_default();
			}
			add_enclosure(&mut d.first_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::GroupEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::GroupEnclosure { operator, span, occurrence }
			});
			d
		}
		SourceExprKind::Optional(inner) => {
			let mut d = derive_node(inner, count, allocator)?;
			for &position in &d.first {
				d.first_causes.entry(position).or_default();
			}
			for &position in &d.last {
				d.last_causes.entry(position).or_default();
			}
			d.nullable = true;
			d.nullable_causes.insert(RelationCause::OptionalEnclosure {
				operator: expr.id,
				span: expr.span,
				occurrence: expr.id,
			});
			add_enclosure(&mut d.first_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::OptionalEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::OptionalEnclosure { operator, span, occurrence }
			});
			d
		}
		SourceExprKind::ZeroOrMore(inner) => {
			let mut d = derive_node(inner, count, allocator)?;
			for &position in &d.first {
				d.first_causes.entry(position).or_default();
			}
			for &position in &d.last {
				d.last_causes.entry(position).or_default();
			}
			for &from in &d.last {
				for &to in &d.first {
					d.follow_causes.entry((from, to)).or_default().insert(RelationCause::RepeatLoop {
						operator: expr.id,
						span: expr.span,
						from,
						to,
					});
				}
			}
			d.nullable = true;
			d.nullable_causes.insert(RelationCause::RepeatEnclosure {
				operator: expr.id,
				span: expr.span,
				occurrence: expr.id,
			});
			add_enclosure(&mut d.first_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::RepeatEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::RepeatEnclosure { operator, span, occurrence }
			});
			d
		}
		SourceExprKind::OneOrMore(inner) => {
			let mut d = derive_node(inner, count, allocator)?;
			for &position in &d.first {
				d.first_causes.entry(position).or_default();
			}
			for &position in &d.last {
				d.last_causes.entry(position).or_default();
			}
			for &from in &d.last {
				for &to in &d.first {
					d.follow_causes.entry((from, to)).or_default().insert(RelationCause::OneOrMoreLoop {
						operator: expr.id,
						span: expr.span,
						from,
						to,
					});
				}
			}
			// Nullability is inherited from the operand; one-or-more never forces
			// the empty word on its own.
			add_enclosure(&mut d.first_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::OneOrMoreEnclosure { operator, span, occurrence }
			});
			add_enclosure(&mut d.last_causes, expr.id, expr.span, |operator, span, occurrence| {
				RelationCause::OneOrMoreEnclosure { operator, span, occurrence }
			});
			d
		}
		SourceExprKind::Alternation(parts) => {
			let mut out = Derived::default();
			for part in parts {
				let mut d = derive_node(part, count, allocator)?;
				for &p in &d.first {
					d.first_causes.entry(p).or_default().insert(RelationCause::AlternativeBranch {
						operator: expr.id,
						span: expr.span,
						occurrence: p,
					});
				}
				for &p in &d.last {
					d.last_causes.entry(p).or_default().insert(RelationCause::AlternativeBranch {
						operator: expr.id,
						span: expr.span,
						occurrence: p,
					});
				}
				out.nullable |= d.nullable;
				out.first.append(&mut d.first);
				out.last.append(&mut d.last);
				for (position, causes) in d.first_causes {
					out.first_causes.entry(position).or_default().extend(causes);
				}
				for (position, causes) in d.last_causes {
					out.last_causes.entry(position).or_default().extend(causes);
				}
				for (key, causes) in d.follow_causes {
					out.follow_causes.entry(key).or_default().extend(causes);
				}
				out.nullable_causes.extend(d.nullable_causes);
			}
			out
		}
		SourceExprKind::Sequence(parts) => {
			let mut ds = Vec::with_capacity(parts.len());
			for part in parts {
				ds.push(derive_node(part, count, allocator)?);
			}
			let mut out = Derived { nullable: ds.iter().all(|d| d.nullable), ..Derived::default() };
			for d in &ds {
				out.first.extend(&d.first);
				if !d.nullable {
					break;
				}
			}
			for d in ds.iter().rev() {
				out.last.extend(&d.last);
				if !d.nullable {
					break;
				}
			}
			for d in &ds {
				for (p, causes) in &d.first_causes {
					if out.first.contains(p) {
						out.first_causes.entry(*p).or_default().extend(causes.iter().cloned());
					}
				}
				for (p, causes) in &d.last_causes {
					if out.last.contains(p) {
						out.last_causes.entry(*p).or_default().extend(causes.iter().cloned());
					}
				}
				for (key, causes) in &d.follow_causes {
					out.follow_causes.entry(*key).or_default().extend(causes.iter().cloned());
				}
				out.nullable_causes.extend(d.nullable_causes.iter().cloned());
			}
			// Rolling FOLLOW frontier over the child operands, replacing the
			// quadratic nested child-pair loop.
			//
			// Invariant at child j: `frontier` is exactly the union of LAST(i)
			// over every earlier child i < j whose operands up to j are all
			// nullable — the positions that can occur immediately before a
			// FIRST(j) position inside this sequence. The product
			// `frontier × FIRST(j)` emitted for child j is therefore exactly
			// the old child-pair edge set: the transitive closure of
			// consecutive operand pairs through nullable intermediates, with
			// identical SequenceBoundary cause fields (same sequence operator,
			// same span, same endpoints).
			//
			// Crossing a child: a non-nullable child cannot be passed through,
			// so every earlier LAST position leaves the frontier; LAST(j) is
			// then added in both cases, because the consecutive pair (j, j+1)
			// exists unconditionally. Stopping the scan at the first
			// non-nullable child would be the wrong simplification: it drops
			// exactly those consecutive boundaries that still exist after it.
			//
			// The frontier is a set of positions, never a list of pairs, so a
			// run of empty nullable carriers costs one O(1)-work step per
			// child instead of one scan per child pair. The set representation
			// is the same BTreeSet domain as the children's own FIRST/LAST
			// sets; the algebra only needs ordered, duplicate-free positions.
			let mut frontier = BTreeSet::new();
			for d in &ds {
				#[cfg(test)]
				record_frontier_child_visit();
				if !d.first.is_empty() {
					for &from in &frontier {
						for &to in &d.first {
							out.follow_causes.entry((from, to)).or_default().insert(
								RelationCause::SequenceBoundary { operator: expr.id, span: expr.span, from, to },
							);
						}
					}
				}
				if !d.nullable {
					frontier.clear();
				}
				frontier.extend(d.last.iter().copied());
			}
			out
		}
		// Counted repetition: the copies exist here and nowhere earlier. Copy 1
		// keeps the operand's authored occurrences; every later copy is a fresh
		// instantiation with generated identities ([`CopyAllocator`]); and an
		// unbounded count's last copy is an ordinary `ZeroOrMore` over its copy,
		// attributed to the count operator, so unbounded iteration keeps the loop
		// cause and cost model it already had.
		//
		// Consecutive copies are bridged by `CountedCopyBoundary` causes and
		// nothing else. A count is one operator's counting structure, not a run of
		// independently authored optional children, so the transitive crossing the
		// Sequence frontier performs below deliberately does not apply here: a word
		// that uses `k` copies has a chain path through copies `1..=k` (every copy
		// accepts the same operand), and every way of leaving the run is already a
		// `LAST` position of this node, because `LAST` is the suffix through the
		// skippable copies plus the last mandatory one. A `LAST(i) -> FIRST(j)` pair
		// with `j > i + 1` inside the run would therefore add no word — and it would
		// cost `n(n-1)/2` memberships for a rule the rest of the system builds in
		// linear space.
		SourceExprKind::Repeat { expression, min, max } => {
			let copies = copy_count(*min, *max);
			let unbounded = max.is_none();
			let mut out = Derived { nullable: true, ..Derived::default() };
			// Rolling `LAST` set of the copies a continuation may follow. Unlike
			// the Sequence frontier this never accumulates across a skippable copy
			// into a later one: the boundary is consecutive by construction.
			let mut frontier: BTreeSet<OccurrenceId> = BTreeSet::new();
			for index in 0..copies {
				let mut operand =
					if index == 0 { (*expression).as_ref().clone() } else { copy_of(expression, allocator) };
				if unbounded && index + 1 == copies {
					let (id, span, annotation) = (expr.id, expr.span, operand.annotation.clone());
					operand = SourceExpr {
						id,
						span,
						annotation,
						kind: SourceExprKind::ZeroOrMore(Box::new(operand)),
					};
				}
				let mut d = derive_node(&operand, count, allocator)?;
				// A copy is transparent to FIRST/LAST propagation when it is
				// nullable or skippable; that is also exactly when it can be
				// entered without the earlier copies consuming anything.
				let transparent = d.nullable || (index as u32) >= *min;
				// FIRST is the prefix through transparent copies and LAST the suffix
				// through the transparent ones — the Sequence arm's prefix/suffix rule
				// with `transparent` standing in for child nullability, which yields
				// LAST = the skippable copies plus the last mandatory copy.
				if out.nullable {
					out.first.extend(&d.first);
				}
				out.nullable &= transparent;
				if transparent {
					out.last.extend(&d.last);
				} else {
					out.last.clone_from(&d.last);
				}
				// The count is an enclosure over its copies: a copy's FIRST/LAST
				// positions are FIRST/LAST positions *of the count*, so the copy's
				// causes carry the count's enclosure alongside their own. The entries
				// are seeded first, exactly as the enclosure arms do, because a leaf
				// copy arrives with no cause entry of its own.
				for &position in &d.first {
					d.first_causes.entry(position).or_default();
				}
				for &position in &d.last {
					d.last_causes.entry(position).or_default();
				}
				add_enclosure(&mut d.first_causes, expr.id, expr.span, |operator, span, occurrence| {
					RelationCause::CountedRepetitionEnclosure { operator, span, occurrence }
				});
				add_enclosure(&mut d.last_causes, expr.id, expr.span, |operator, span, occurrence| {
					RelationCause::CountedRepetitionEnclosure { operator, span, occurrence }
				});
				// Cause maps are merged position-filtered, exactly as the Sequence
				// arm merges its children's, so a key never outlives the position it
				// explains (a mandatory copy's FIRST disappears once a later copy
				// cannot be skipped; its LAST only once a later mandatory copy lands).
				for (position, causes) in &d.first_causes {
					if out.first.contains(position) {
						out.first_causes.entry(*position).or_default().extend(causes.iter().cloned());
					}
				}
				for (position, causes) in &d.last_causes {
					if out.last.contains(position) {
						out.last_causes.entry(*position).or_default().extend(causes.iter().cloned());
					}
				}
				for (key, causes) in &d.follow_causes {
					out.follow_causes.entry(*key).or_default().extend(causes.iter().cloned());
				}
				out.nullable_causes.extend(d.nullable_causes.iter().cloned());
				// The consecutive copy boundary, emitted into the relation
				// unconditionally (the enclosing sequence would emit the same
				// boundary between two of its own children) and attributed to the
				// count operator.
				for &from in &frontier {
					for &to in &d.first {
						out.follow_causes.entry((from, to)).or_default().insert(
							RelationCause::CountedCopyBoundary { operator: expr.id, span: expr.span, from, to },
						);
					}
				}
				frontier = d.last.clone();
			}
			// A `min == 0` count accepts nothing between its copies as well.
			out.nullable |= *min == 0;
			if out.nullable {
				out.nullable_causes.insert(RelationCause::CountedRepetitionEnclosure {
					operator: expr.id,
					span: expr.span,
					occurrence: expr.id,
				});
			}
			out
		}
	})
}

// Test-only observation point for the rolling frontier's child scan.
//
// Counts the children the Sequence case's frontier loop processes, so the
// linear-scan property is a deterministic operation-count assertion rather
// than a timing inference. The replaced nested pair loop had no external
// cost signal, and a run of empty carriers produces no output whose size
// would expose the scan cost, so this counter is the direct observable.
// Compiled only under `cfg(test)` — production builds contain neither the
// counter nor its increment — and thread-local, so each test thread's count
// is hermetic.
#[cfg(test)]
thread_local! {
	static SEQUENCE_FRONTIER_CHILD_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
	// Cumulative `follow_positions` rows allocated by admitted derivations
	// since the last probe reset (see `probes::dense_rows`): the observable
	// behind the dense-index audit in the grammar route's many-rule tests.
	static DENSE_FOLLOW_ROWS_INITIALIZED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Test-only: records one child visit of the frontier loop.
#[cfg(test)]
fn record_frontier_child_visit() {
	SEQUENCE_FRONTIER_CHILD_VISITS.set(SEQUENCE_FRONTIER_CHILD_VISITS.get() + 1);
}

/// Source-position reason why a candidate state accepts the authored RHS.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FinalKind {
	/// An authored position belongs to LAST(root).
	PositionLast,
	/// The synthetic entry accepts because the complete RHS is structurally nullable.
	NullableEntry,
}
/// One final marker with its complete authored last-position or nullable-entry witness set.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FinalRecord<S> {
	pub(crate) state: usize,
	pub(crate) kind: FinalKind,
	pub(crate) occurrence: Option<OccurrenceId>,
	pub(crate) span: S,
	pub(crate) causes: Vec<RelationCause<S>>,
}
/// One state for each authored position, plus the unlabelled entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PositionState<S, L, R> {
	pub(crate) occurrence: Option<OccurrenceId>,
	pub(crate) span: S,
	pub(crate) symbol: Option<L>,
	pub(crate) reason: R,
}
/// Edge labelled by its destination position's semantic symbol.
///
/// `occurrence` is the authored destination occurrence, while `causes` are the complete
/// source-position first/follow witnesses that explain why the edge exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PositionTransition<S, L> {
	pub(crate) from: usize,
	pub(crate) to: usize,
	pub(crate) occurrence: OccurrenceId,
	pub(crate) symbol: L,
	pub(crate) causes: Vec<RelationCause<S>>,
}
/// Source identity carried by one non-entry component state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AuthoredPosition<S, L, R> {
	pub(crate) occurrence: OccurrenceId,
	pub(crate) span: S,
	pub(crate) symbol: L,
	pub(crate) reason: R,
}
/// Canonically ordered source-position component with dedicated entry state zero.
///
/// Same-symbol branching may still require a separate domain determinism gate;
/// canonical reproducibility and machine determinism are different invariants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PositionComponent<L, S, R> {
	pub(crate) states: Vec<PositionState<S, L, R>>,
	pub(crate) transitions: Vec<PositionTransition<S, L>>,
	pub(crate) finals: BTreeSet<usize>,
	pub(crate) final_records: Vec<FinalRecord<S>>,
}
/// Typed construction failure of [`construct`]. Candidate identities are snapshot-local.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConstructError {
	MissingState { occurrence: OccurrenceId },
	MissingSymbol { index: usize },
	MissingFinalCause { index: usize },
}
/// Returns the semantic label of a position state.
///
/// The dedicated entry intentionally has no symbol, so it cannot supply an edge label.
pub(crate) fn state_symbol<S, L, R>(
	states: &[PositionState<S, L, R>],
	index: usize,
) -> Result<L, ConstructError>
where
	L: Clone,
{
	states
		.get(index)
		.and_then(|state| state.symbol.clone())
		.ok_or(ConstructError::MissingSymbol { index })
}

/// Constructs the canonically ordered position component from derived relations
/// and one position descriptor per consuming occurrence.
///
/// The position order inside `positions` is irrelevant: construction sorts by
/// occurrence identity, so domains that generate positions during expansion
/// (scalar decomposition, per-occurrence fragment instantiation) may hand them
/// over in generation order. Every relation's endpoint must have a position
/// here; a relation referencing an unknown occurrence is a typed construction
/// failure, never a skipped edge.
///
/// The vector order of `transitions` is only the canonical publication and
/// construction order; it is not source-language meaning. It makes generated
/// snapshot-local identities and witnesses reproducible for identical
/// source/configuration.
pub(crate) fn construct<L, S, R>(
	entry_span: S,
	entry_reason: R,
	positions: Vec<AuthoredPosition<S, L, R>>,
	relations: &PositionRelations<S>,
) -> Result<PositionComponent<L, S, R>, ConstructError>
where
	L: Clone + Ord,
	S: Copy,
{
	let mut positions = positions;
	// Canonical occurrence order is used only to assign reproducible snapshot-local
	// state positions; the numeric order itself is not source-language semantics.
	positions.sort_by_key(|position| position.occurrence);
	let occurrences: Vec<OccurrenceId> =
		positions.iter().map(|position| position.occurrence).collect();

	// State zero is the synthetic component entry. Every subsequent state is
	// the snapshot-local machine representative of exactly one position, in
	// the canonical occurrence order used for reproducible construction.
	let mut states =
		vec![PositionState { occurrence: None, span: entry_span, symbol: None, reason: entry_reason }];
	states.extend(positions.into_iter().map(|position| PositionState {
		occurrence: Some(position.occurrence),
		span: position.span,
		symbol: Some(position.symbol),
		reason: position.reason,
	}));

	// OccurrenceId is source identity, not machine-state identity. This bridge
	// maps a position into this component's snapshot-local state numbering;
	// +1 accounts for the synthetic entry at state zero.
	let state_of = |id| {
		occurrences
			.binary_search(&id)
			.map(|x| x + 1)
			.map_err(|_| ConstructError::MissingState { occurrence: id })
	};

	// The position automaton has exactly two edge sources:
	//   entry -> every FIRST position
	//   position p -> every FOLLOW(p) position
	// Each edge is labelled by its destination position's semantic symbol and
	// carries the source relation causes that justify that edge.
	let mut transitions = Vec::new();
	for position in &relations.first_positions {
		let to = state_of(*position)?;
		let symbol = state_symbol(&states, to)?;
		transitions.push(PositionTransition {
			from: 0,
			to,
			occurrence: *position,
			symbol,
			causes: relations
				.first_causes
				.get(position)
				.into_iter()
				.flat_map(|causes| causes.iter().cloned())
				.collect(),
		});
	}
	for (from, destinations) in relations.follow_positions.iter().enumerate() {
		for destination in destinations {
			let to = state_of(*destination)?;
			let symbol = state_symbol(&states, to)?;
			transitions.push(PositionTransition {
				from: state_of(OccurrenceId(from))?,
				to,
				occurrence: *destination,
				symbol,
				causes: relations
					.follow_causes
					.get(&(OccurrenceId(from), *destination))
					.into_iter()
					.flat_map(|causes| causes.iter().cloned())
					.collect(),
			});
		}
	}

	// The vector order is only the canonical publication/construction order;
	// it is not source-language meaning. It makes generated snapshot-local
	// identities and witnesses reproducible for identical source/configuration.
	transitions.sort_by_key(|edge| (edge.from, edge.symbol.clone(), edge.to, edge.occurrence));

	// Acceptance is the source-position dual of transition construction:
	// every LAST position is final, and the synthetic entry is additionally
	// final exactly when the complete authored RHS is structurally nullable.
	let mut finals = BTreeSet::new();
	let mut final_records = Vec::new();
	for position in &relations.last_positions {
		let state = state_of(*position)?;
		let causes: Vec<_> = relations
			.last_causes
			.get(position)
			.into_iter()
			.flat_map(|causes| causes.iter().cloned())
			.collect();
		if causes.is_empty() {
			return Err(ConstructError::MissingFinalCause { index: state });
		}
		finals.insert(state);
		final_records.push(FinalRecord {
			state,
			kind: FinalKind::PositionLast,
			occurrence: Some(*position),
			span: states.get(state).ok_or(ConstructError::MissingState { occurrence: *position })?.span,
			causes,
		});
	}
	if relations.position_nullable {
		let causes: Vec<_> = relations.nullable_causes.iter().cloned().collect();
		if causes.is_empty() {
			return Err(ConstructError::MissingFinalCause { index: 0 });
		}
		finals.insert(0);
		final_records.push(FinalRecord {
			state: 0,
			kind: FinalKind::NullableEntry,
			occurrence: None,
			span: entry_span,
			causes,
		});
	}
	Ok(PositionComponent { states, transitions, finals, final_records })
}

#[cfg(test)]
mod tests {
	//! Differential and complexity evidence for the Sequence case's rolling
	//! FOLLOW frontier.
	//!
	//! The oracle below encodes the exact semantics of the replaced nested
	//! child-pair loop: for every ordered child pair (i, j) with i < j, every
	//! LAST(i) position is followed by every FIRST(j) position, and the right
	//! scan stops after the first non-nullable child — equivalently, a
	//! boundary edge (i, j) exists iff every child strictly between i and j is
	//! nullable. The frontier must reproduce that edge set and the exact cause
	//! fields: it is a construction-internal optimization, and the relation
	//! semantics are the contract these tests pin.

	use super::*;

	/// Ordered span stand-in. Cause equality is asserted on these values, so
	/// every node gets its own span.
	#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
	struct TestSpan(usize);

	type TestExpr = SourceExpr<TestSpan, (), ()>;

	/// One boundary witness: the (from, to) follow key together with the full
	/// cause value, so operator id, span and endpoints are all pinned.
	type Witness = (OccurrenceId, OccurrenceId, RelationCause<TestSpan>);

	/// Id allocator for hand-crafted trees.
	///
	/// The algebra treats [`OccurrenceId`] as opaque source identity and only
	/// needs dense, unique ids, so allocation order carries no meaning; each
	/// node records its own id as its span, keeping cause fields
	/// distinguishable.
	struct Builder {
		next: usize,
	}

	impl Builder {
		fn new() -> Self { Self { next: 0 } }

		fn node(&mut self, kind: SourceExprKind<TestSpan, (), ()>) -> TestExpr {
			let expr =
				TestExpr { id: OccurrenceId(self.next), span: TestSpan(self.next), annotation: None, kind };
			self.next += 1;
			expr
		}

		/// Consuming atomic leaf: first = last = {id}, non-nullable.
		fn leaf(&mut self) -> TestExpr { self.node(SourceExprKind::Literal("x".to_owned())) }

		/// Empty nullable carrier: nullable with empty FIRST/LAST — the shape
		/// an empty literal expands to in the lexical instantiation, and the
		/// shape that made the nested pair loop quadratic.
		fn empty_nullable(&mut self) -> TestExpr { self.node(SourceExprKind::Sequence(Vec::new())) }

		/// Non-nullable with empty FIRST/LAST: an alternation with no
		/// alternatives denotes the empty language. Both frontends' parsers
		/// reject empty alternatives, so this shape is unreachable from
		/// authored source — but the algebra accepts it, and it is a boundary
		/// the frontier must cut (a non-nullable child severs every earlier
		/// boundary) rather than pass through.
		fn empty_language(&mut self) -> TestExpr { self.node(SourceExprKind::Alternation(Vec::new())) }

		/// Optional consuming position: nullable, first = last = {inner}.
		/// Returns the Optional node together with its consuming position —
		/// the position that participates in FIRST/LAST is the inner leaf's,
		/// not the Optional wrapper's.
		fn optional_leaf(&mut self) -> (TestExpr, OccurrenceId) {
			let inner = self.leaf();
			let position = inner.id;
			let node = self.node(SourceExprKind::Optional(Box::new(inner)));
			(node, position)
		}

		/// Two-position non-nullable sequence: first = {first}, last = {second}.
		fn pair(&mut self) -> TestExpr {
			let (a, b) = (self.leaf(), self.leaf());
			self.node(SourceExprKind::Sequence(vec![a, b]))
		}

		/// Optional two-position sequence: nullable, first = {first},
		/// last = {second} — distinct FIRST/LAST with nullable.
		fn optional_pair(&mut self) -> TestExpr {
			let inner = self.pair();
			self.node(SourceExprKind::Optional(Box::new(inner)))
		}
	}

	/// The replaced nested child-pair loop, as a test oracle.
	///
	/// Returns the exact set of boundary witnesses the old control flow
	/// produced — (from, to, cause) with the sequence operator's own identity
	/// fields — plus the number of child-pair visits it made, the complexity
	/// metric the rolling frontier replaces. The input is the per-child
	/// derived relations: the same input the production loop consumed.
	fn nested_pair_oracle(seq: &TestExpr, ds: &[Derived<TestSpan>]) -> (BTreeSet<Witness>, usize) {
		let mut edges = BTreeSet::new();
		let mut visits = 0usize;
		for left in 0..ds.len() {
			for right in left + 1..ds.len() {
				visits += 1;
				for &from in &ds[left].last {
					for &to in &ds[right].first {
						edges.insert((
							from,
							to,
							RelationCause::SequenceBoundary { operator: seq.id, span: seq.span, from, to },
						));
					}
				}
				if !ds[right].nullable {
					break;
				}
			}
		}
		(edges, visits)
	}

	/// All SequenceBoundary witnesses of one sequence operator inside a
	/// derived relation, as (from, to, cause).
	///
	/// Nested sequences contribute their own boundary causes with their own
	/// operator ids; filtering by operator is what isolates this sequence's
	/// contribution (a child's internal RepeatLoop causes sharing a key are
	/// skipped by the same filter). The key/cause agreement asserted here is
	/// the invariant machine construction relies on: `construct` attributes
	/// edges by the follow_causes key, so a cause's endpoints must equal its
	/// key.
	fn sequence_boundary_witnesses(
		d: &Derived<TestSpan>,
		operator: OccurrenceId,
	) -> BTreeSet<Witness> {
		let mut witnesses = BTreeSet::new();
		for (&(from, to), causes) in &d.follow_causes {
			for cause in causes {
				let RelationCause::SequenceBoundary {
					operator: cause_operator,
					from: cause_from,
					to: cause_to,
					..
				} = cause
				else {
					continue;
				};
				if *cause_operator != operator {
					continue;
				}
				assert_eq!(
					(from, to),
					(*cause_from, *cause_to),
					"boundary cause endpoints must match their follow_causes key"
				);
				witnesses.insert((from, to, cause.clone()));
			}
		}
		witnesses
	}

	/// One differential fixture: derive one sequence over the given children
	/// and assert its boundary witnesses equal the nested-pair oracle's.
	/// Returns the sequence node and the witnesses so callers can also pin
	/// hand-computed expectations.
	fn check_frontier(
		builder: &mut Builder,
		children: Vec<TestExpr>,
	) -> (TestExpr, BTreeSet<Witness>) {
		let seq = builder.node(SourceExprKind::Sequence(children));
		let count = builder.next;
		let derived =
			derive_fixture(&seq, count).expect("hand-crafted fixtures carry no counted repetition");
		// The oracle's input: each child's derived relations, derived
		// independently — the same per-child relations the production loop
		// consumed.
		let parts = match &seq.kind {
			SourceExprKind::Sequence(parts) => parts,
			_ => unreachable!("fixture is a sequence node"),
		};
		let ds: Vec<Derived<TestSpan>> = parts
			.iter()
			.map(|part| derive_fixture(part, count))
			.collect::<Result<_, PositionAlgebraError>>()
			.expect("hand-crafted fixtures carry no counted repetition");
		let (expected, _old_visits) = nested_pair_oracle(&seq, &ds);
		let actual = sequence_boundary_witnesses(&derived, seq.id);
		assert_eq!(actual, expected, "rolling frontier must equal the nested-pair relation");
		(seq, actual)
	}

	fn boundary(seq: &TestExpr, from: OccurrenceId, to: OccurrenceId) -> Witness {
		(from, to, RelationCause::SequenceBoundary { operator: seq.id, span: seq.span, from, to })
	}

	#[test]
	fn focused_cases_match_hand_computed_and_oracle_relations() {
		// The oracle is pinned against hand-computed expectations on
		// discriminating shapes first, so it cannot drift as an unnoticed
		// reference.

		// [leaf, optional leaf, leaf] — nullable middle position. The old
		// scan passes the optional and reaches the far leaf: boundaries
		// a->o, a->c, o->c, and nothing else.
		let mut b = Builder::new();
		let a = b.leaf();
		let (opt, opt_id) = b.optional_leaf();
		let c = b.leaf();
		let (a_id, c_id) = (a.id, c.id);
		let (seq, witnesses) = check_frontier(&mut b, vec![a, opt, c]);
		assert_eq!(
			witnesses,
			BTreeSet::from([
				boundary(&seq, a_id, opt_id),
				boundary(&seq, a_id, c_id),
				boundary(&seq, opt_id, c_id),
			])
		);

		// [leaf, empty nullable carrier, leaf] — the frontier carries the
		// boundary across the empty carrier; the carrier has empty FIRST/LAST
		// and contributes no witness of its own.
		let mut b = Builder::new();
		let (a, empty, c) = (b.leaf(), b.empty_nullable(), b.leaf());
		let (a_id, c_id) = (a.id, c.id);
		let (seq, witnesses) = check_frontier(&mut b, vec![a, empty, c]);
		assert_eq!(witnesses, BTreeSet::from([boundary(&seq, a_id, c_id)]));

		// [leaf, empty-language alternation, leaf] — a non-nullable child with
		// empty FIRST severs the boundary: the sequence denotes the empty
		// language, no accepting run exists, and no witness remains.
		let mut b = Builder::new();
		let (a, never, c) = (b.leaf(), b.empty_language(), b.leaf());
		let (_seq, witnesses) = check_frontier(&mut b, vec![a, never, c]);
		assert!(witnesses.is_empty());

		// All-nullable run [optional, empty carrier, optional] — every earlier
		// LAST is kept: exactly one boundary between the two consuming
		// positions, across the empty carrier.
		let mut b = Builder::new();
		let (o1, o1_id) = b.optional_leaf();
		let empty = b.empty_nullable();
		let (o2, o2_id) = b.optional_leaf();
		let (seq, witnesses) = check_frontier(&mut b, vec![o1, empty, o2]);
		assert_eq!(witnesses, BTreeSet::from([boundary(&seq, o1_id, o2_id)]));

		// Multi-position children — [pair, optional pair, pair]: FIRST/LAST
		// are proper sets and the old cross-products must appear in full:
		// p1b->p2a, p1b->p3a, p2b->p3a.
		let mut b = Builder::new();
		let p1 = b.pair();
		let p2 = b.optional_pair();
		let p3 = b.pair();
		// Endpoint positions of the children, read from the built subtrees:
		// a pair's last is its second leaf, its first its first leaf.
		let (p1b, p2a, p2b, p3a) = match (&p1.kind, &p2.kind, &p3.kind) {
			(
				SourceExprKind::Sequence(p1parts),
				SourceExprKind::Optional(inner),
				SourceExprKind::Sequence(p3parts),
			) => {
				let SourceExprKind::Sequence(p2parts) = &inner.kind else { panic!() };
				(p1parts[1].id, p2parts[0].id, p2parts[1].id, p3parts[0].id)
			}
			_ => panic!(),
		};
		let (seq, witnesses) = check_frontier(&mut b, vec![p1, p2, p3]);
		assert_eq!(
			witnesses,
			BTreeSet::from([
				boundary(&seq, p1b, p2a),
				boundary(&seq, p1b, p3a),
				boundary(&seq, p2b, p3a),
			])
		);

		// Nested sequences attribute their own operator: the inner boundary
		// carries the inner sequence's id/span, the outer boundaries the
		// outer's — the identity domain of SequenceBoundary causes.
		let mut b = Builder::new();
		let outer_left = b.leaf();
		let outer_left_id = outer_left.id;
		let i1 = b.leaf();
		let i1_id = i1.id;
		let (i2, i2_id) = b.optional_leaf();
		let inner = b.node(SourceExprKind::Sequence(vec![i1, i2]));
		let inner_id = inner.id;
		let inner_derived = derive_fixture(&inner, b.next).expect("no counted repetition");
		let inner_witnesses = sequence_boundary_witnesses(&inner_derived, inner_id);
		assert_eq!(
			inner_witnesses,
			BTreeSet::from([boundary(&inner, i1_id, i2_id)]),
			"the inner sequence owns its own boundary cause"
		);
		let outer_right = b.leaf();
		let outer_right_id = outer_right.id;
		let (seq, witnesses) = check_frontier(&mut b, vec![outer_left, inner, outer_right]);
		// The inner sequence consumes i1, so it is non-nullable and cuts the
		// scan: the outer-left boundary stops at the inner sequence's FIRST
		// and never reaches outer-right. The outer boundaries carry the outer
		// operator; the inner witness stays attributed to the inner sequence.
		assert_eq!(
			witnesses,
			BTreeSet::from([
				boundary(&seq, outer_left_id, i1_id),
				boundary(&seq, i1_id, outer_right_id),
				boundary(&seq, i2_id, outer_right_id),
			]),
			"outer boundaries carry the outer operator; the inner witness stays attributed to the inner sequence"
		);
	}

	#[test]
	fn degenerate_sequence_shapes_have_no_boundaries() {
		// A sequence with no children is nullable and carries no boundary; a
		// one-child sequence has no ordered pair to emit.
		let mut b = Builder::new();
		let (_seq, witnesses) = check_frontier(&mut b, vec![]);
		assert!(witnesses.is_empty());

		let mut b = Builder::new();
		let only = b.leaf();
		let (_seq, witnesses) = check_frontier(&mut b, vec![only]);
		assert!(witnesses.is_empty());
	}

	#[test]
	fn public_derive_wrapper_carries_the_frontier_relation() {
		// End-to-end through the public wrapper: follow_positions rows are
		// built from the cause map, so the frontier's boundary must appear
		// there with the same endpoints, and FIRST/LAST/nullable must be the
		// sequence semantics over the operands.
		let mut b = Builder::new();
		let (a, empty, c) = (b.leaf(), b.empty_nullable(), b.leaf());
		let (a_id, c_id) = (a.id, c.id);
		let seq = b.node(SourceExprKind::Sequence(vec![a, empty, c]));
		let relations =
			PositionRelations::derive(&seq, b.next).expect("fixture carries no counted repetition");
		assert!(!relations.position_nullable);
		assert_eq!(relations.first_positions, BTreeSet::from([a_id]));
		assert_eq!(relations.last_positions, BTreeSet::from([c_id]));
		// follow_positions rows are indexed by occurrence number.
		assert!(relations.follow_positions[a_id.0].contains(&c_id));
		assert!(relations.follow_causes.get(&(a_id, c_id)).is_some_and(|causes| causes.iter().any(
			|cause| matches!(cause, RelationCause::SequenceBoundary { operator, .. } if *operator == seq.id)
		)));
	}

	/// Deterministic splitmix64: the differential evidence must be
	/// reproducible across runs and machines, never a random flake source.
	struct Rng(u64);

	impl Rng {
		fn next(&mut self) -> u64 {
			self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
			let mut z = self.0;
			z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
			z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
			z ^ (z >> 31)
		}

		fn below(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize }
	}

	#[test]
	fn randomized_differential_matches_the_nested_pair_semantics() {
		// Mirrors the executed Python reference (10,000 random set/nullable
		// comparisons with exact edge-set equality): random children drawn
		// from shapes covering every discriminating combination — nullable
		// and empty carriers, a non-nullable empty-language child, optional
		// and repeated positions, multi-position children with distinct
		// FIRST/LAST, and nested sequences.
		let mut rng = Rng(0x67);
		for _ in 0..10_000 {
			let mut b = Builder::new();
			let child_count = rng.below(10);
			let children: Vec<TestExpr> = (0..child_count)
				.map(|_| match rng.below(8) {
					0 => b.leaf(),
					1 => b.optional_leaf().0,
					2 => b.empty_nullable(),
					3 => b.empty_language(),
					4 => b.pair(),
					5 => b.optional_pair(),
					6 => {
						let inner = b.leaf();
						b.node(SourceExprKind::ZeroOrMore(Box::new(inner)))
					}
					_ => {
						// Optional leaf followed by leaf: non-nullable with a
						// two-position FIRST and a single-position LAST.
						let (head, _head_position) = b.optional_leaf();
						let tail = b.leaf();
						b.node(SourceExprKind::Sequence(vec![head, tail]))
					}
				})
				.collect();
			check_frontier(&mut b, children);
		}
	}

	#[test]
	fn long_run_of_empty_operands_stays_linear_in_children() {
		// Mirrors the executed Python reference fixture: one consuming
		// operand, a long run of empty nullable carriers, one consuming
		// operand. The old nested loop's child-pair visits grow quadratically
		// with the run — (k+1) + k(k+1)/2, exactly the Python evidence's
		// 8,394,753 pair visits at k = 4096 — while the rolling frontier
		// visits each child once and still produces the single boundary edge
		// across the run.
		//
		// The visit counter is test-only instrumentation: a cfg(test)
		// thread-local incremented once per child of the frontier loop (see
		// SEQUENCE_FRONTIER_CHILD_VISITS). The replaced pair loop had no
		// external cost signal and the empty-carrier run produces no output
		// whose size would expose the scan cost, so the counter is the direct
		// observable for the linear-scan claim.
		const CARRIERS: usize = 4_096;
		let mut b = Builder::new();
		let left = b.leaf();
		let left_id = left.id;
		let mut children = vec![left];
		children.extend((0..CARRIERS).map(|_| b.empty_nullable()));
		let right = b.leaf();
		let right_id = right.id;
		children.push(right);
		let seq = b.node(SourceExprKind::Sequence(children));
		let count = b.next;

		SEQUENCE_FRONTIER_CHILD_VISITS.with(|visits| visits.set(0));
		let derived = derive_fixture(&seq, count).expect("fixture carries no counted repetition");
		let visits = SEQUENCE_FRONTIER_CHILD_VISITS.with(|visits| visits.get());
		assert_eq!(visits, CARRIERS + 2, "the frontier visits each child exactly once");

		// The single boundary edge across the whole run, with the sequence
		// operator's own identity fields.
		assert_eq!(
			sequence_boundary_witnesses(&derived, seq.id),
			BTreeSet::from([boundary(&seq, left_id, right_id)])
		);

		// Contrast: the old pair loop's visit count on the same shape, from
		// the oracle encoding of its control flow — quadratic, and exactly
		// the Python evidence's number at this run length.
		let ds: Vec<Derived<TestSpan>> = match &seq.kind {
			SourceExprKind::Sequence(parts) => parts
				.iter()
				.map(|part| derive_fixture(part, count))
				.collect::<Result<_, PositionAlgebraError>>()
				.expect("fixture carries no counted repetition"),
			_ => unreachable!("fixture is a sequence node"),
		};
		let (edges, old_visits) = nested_pair_oracle(&seq, &ds);
		assert_eq!(old_visits, (CARRIERS + 1) + CARRIERS * (CARRIERS + 1) / 2);
		assert_eq!(old_visits, 8_394_753, "parity with the executed Python reference");
		assert_eq!(edges.len(), 1);
	}

	// ---- cardinality preflight evidence ----
	//
	// The preflight's claim is that a four-number linear summary predicts the
	// materialised relation's cause-membership count exactly, and that its
	// budget therefore refuses exactly the expressions whose relation is too
	// large. That claim is checked three ways below: against an explicit
	// bottom-up cause-set oracle (differential), against the derived relation's
	// own cause maps (end-to-end), and at the budget boundary (exact versus
	// exact-minus-one).

	/// Structural cause memberships projected to `(kind, operator, from, to)` so
	/// the oracle's enumeration and the production cause maps can be compared
	/// without either depending on the other's data layout.
	type CauseTriple = (u8, usize, usize, usize);

	const SEQ: u8 = 0;
	const STAR: u8 = 1;
	const PLUS: u8 = 2;

	#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
	enum OracleCause {
		Sequence { operator: usize, from: usize, to: usize },
		Star { operator: usize, from: usize, to: usize },
		Plus { operator: usize, from: usize, to: usize },
	}

	/// Explicit cause-set oracle for the differential evidence.
	///
	/// The naive bottom-up enumeration: every structural cause is built as a
	/// value inside a set, with no counting shortcut anywhere. It is written
	/// independently of `derive_node` (sequence boundaries by the ordered
	/// child-pair definition the rolling frontier is proved against above, loops
	/// by a full LAST×FIRST product), which is what gives the differential its
	/// discriminating power — the summary replaces all of this with four
	/// numbers.
	struct Oracle {
		nullable: bool,
		first: BTreeSet<usize>,
		last: BTreeSet<usize>,
		follow: BTreeMap<(usize, usize), BTreeSet<OracleCause>>,
	}

	fn oracle(expr: &TestExpr) -> Oracle {
		match &expr.kind {
			SourceExprKind::Literal(_) | SourceExprKind::Reference { .. } | SourceExprKind::Atom(_) => {
				Oracle {
					nullable: false,
					first: BTreeSet::from([expr.id.0]),
					last: BTreeSet::from([expr.id.0]),
					follow: BTreeMap::new(),
				}
			}
			SourceExprKind::Group(inner) => oracle(inner),
			SourceExprKind::Optional(inner) => Oracle { nullable: true, ..oracle(inner) },
			SourceExprKind::ZeroOrMore(inner) | SourceExprKind::OneOrMore(inner) => {
				let star = matches!(expr.kind, SourceExprKind::ZeroOrMore(_));
				let mut d = oracle(inner);
				let first: Vec<usize> = d.first.iter().copied().collect();
				for &from in &d.last {
					for &to in &first {
						let cause = if star {
							OracleCause::Star { operator: expr.id.0, from, to }
						} else {
							OracleCause::Plus { operator: expr.id.0, from, to }
						};
						d.follow.entry((from, to)).or_default().insert(cause);
					}
				}
				d.nullable |= star;
				d
			}
			SourceExprKind::Alternation(parts) => {
				let mut out = Oracle {
					nullable: false,
					first: BTreeSet::new(),
					last: BTreeSet::new(),
					follow: BTreeMap::new(),
				};
				for part in parts {
					let mut d = oracle(part);
					out.nullable |= d.nullable;
					out.first.append(&mut d.first);
					out.last.append(&mut d.last);
					for (key, causes) in d.follow {
						out.follow.entry(key).or_default().extend(causes);
					}
				}
				out
			}
			SourceExprKind::Sequence(parts) => {
				let ds: Vec<Oracle> = parts.iter().map(oracle).collect();
				let mut first = BTreeSet::new();
				for d in &ds {
					first.extend(d.first.iter().copied());
					if !d.nullable {
						break;
					}
				}
				let mut last = BTreeSet::new();
				for d in ds.iter().rev() {
					last.extend(d.last.iter().copied());
					if !d.nullable {
						break;
					}
				}
				let mut follow: BTreeMap<(usize, usize), BTreeSet<OracleCause>> = BTreeMap::new();
				for d in &ds {
					for (key, causes) in &d.follow {
						follow.entry(*key).or_default().extend(causes.iter().copied());
					}
				}
				// The ordered child-pair definition, verbatim: a boundary exists
				// between children `i < j` exactly when every child strictly
				// between them is nullable, and then relates every LAST(i) to
				// every FIRST(j).
				for i in 0..ds.len() {
					for j in i + 1..ds.len() {
						if ds[i + 1..j].iter().all(|d| d.nullable) {
							for &from in &ds[i].last {
								for &to in &ds[j].first {
									follow.entry((from, to)).or_default().insert(OracleCause::Sequence {
										operator: expr.id.0,
										from,
										to,
									});
								}
							}
						}
					}
				}
				Oracle { nullable: ds.iter().all(|d| d.nullable), first, last, follow }
			}
			SourceExprKind::Repeat { .. } => {
				unreachable!("generated fixtures carry no counted repetition")
			}
		}
	}

	/// The oracle's cause memberships, projected and counted.
	fn oracle_triples(oracle: &Oracle) -> BTreeSet<CauseTriple> {
		oracle
			.follow
			.values()
			.flatten()
			.map(|cause| match *cause {
				OracleCause::Sequence { operator, from, to } => (SEQ, operator, from, to),
				OracleCause::Star { operator, from, to } => (STAR, operator, from, to),
				OracleCause::Plus { operator, from, to } => (PLUS, operator, from, to),
			})
			.collect()
	}

	/// The production relation's cause memberships in the same projection.
	fn production_triples(derived: &Derived<TestSpan>) -> BTreeSet<CauseTriple> {
		let mut triples = BTreeSet::new();
		for causes in derived.follow_causes.values() {
			for cause in causes {
				let triple = match cause {
					RelationCause::SequenceBoundary { operator, from, to, .. } => {
						(SEQ, operator.0, from.0, to.0)
					}
					RelationCause::RepeatLoop { operator, from, to, .. } => (STAR, operator.0, from.0, to.0),
					RelationCause::OneOrMoreLoop { operator, from, to, .. } => {
						(PLUS, operator.0, from.0, to.0)
					}
					// FIRST/LAST/nullable witnesses ride on already-counted edges
					// and finals; they are not relation pairs and are not charged.
					_ => continue,
				};
				triples.insert(triple);
			}
		}
		triples
	}

	/// Cause memberships in the production relation: `Σ |causes(pair)|`, the
	/// exact quantity the preflight's `causes` field claims to predict.
	fn production_membership_count(derived: &Derived<TestSpan>) -> usize {
		derived.follow_causes.values().map(BTreeSet::len).sum()
	}

	/// Tree shapes for the differential: bounded depth and branching, dense
	/// post-order identities (children are built before their parent), and every
	/// discriminating operator — including the nullable empty carrier and the
	/// non-nullable empty language as sequence children, the pair that makes a
	/// sequence structurally dead while keeping both endpoints in FIRST/LAST.
	fn generate(b: &mut Builder, rng: &mut Rng, depth: usize) -> TestExpr {
		if depth == 0 {
			return b.leaf();
		}
		let child = |b: &mut Builder, rng: &mut Rng| generate(b, rng, depth - 1);
		match rng.below(12) {
			0 | 1 => b.leaf(),
			2 | 3 | 4 | 5 => {
				let count = rng.below(5) + 1;
				let parts = (0..count).map(|_| child(b, rng)).collect();
				b.node(SourceExprKind::Sequence(parts))
			}
			6 | 7 => {
				let count = rng.below(4);
				let parts = (0..count).map(|_| child(b, rng)).collect();
				b.node(SourceExprKind::Alternation(parts))
			}
			8 => {
				let operand = child(b, rng);
				b.node(SourceExprKind::Optional(Box::new(operand)))
			}
			9 => {
				let operand = child(b, rng);
				b.node(SourceExprKind::Group(Box::new(operand)))
			}
			10 => {
				let operand = child(b, rng);
				b.node(SourceExprKind::ZeroOrMore(Box::new(operand)))
			}
			_ => {
				let operand = child(b, rng);
				b.node(SourceExprKind::OneOrMore(Box::new(operand)))
			}
		}
	}

	#[test]
	fn preflight_summary_matches_explicit_cause_membership_on_generated_trees() {
		// Differential evidence, stdlib-free and deterministic: a bounded-tree
		// generator (mirroring the reference model's generator), an explicit
		// cause-set oracle, and the summary algebra compared on every tree. What
		// is checked per tree: the summary's nullability and FIRST/LAST sizes; the
		// summary's membership count against the enumerated count; the materialised
		// relation's cause memberships as a *multiset of identities* against the
		// oracle's (this is where the memberships-versus-distinct-pairs distinction
		// would break if the summary charged endpoints instead of causes); the
		// materialised count against the summary; and the budget boundary at the
		// exact count and one below it, so off-by-one drift fails somewhere in the
		// loop rather than only on hand-picked shapes.
		let mut rng = Rng(0x2026_1213);
		let mut trees = 0usize;
		let mut memberships = 0usize;
		let mut max_memberships = 0usize;
		let mut nodes = 0usize;
		for _ in 0..2_000 {
			let mut b = Builder::new();
			let tree = generate(&mut b, &mut rng, 6);
			let count = b.next;
			let expected = oracle(&tree);
			let expected_triples = oracle_triples(&expected);
			// Memberships summed over the oracle's per-pair cause sets, kept apart
			// from the count of *distinct* cause identities: they agree exactly
			// when each membership carries a unique (kind, operator, from, to),
			// which is the identity domain the production cause maps use too.
			let enumerated: usize = expected.follow.values().map(|causes| causes.len()).sum();
			assert_eq!(
				enumerated,
				expected_triples.len(),
				"cause memberships must be uniquely identified by kind, operator and endpoints"
			);

			let summary =
				preflight_relation_cardinality(&tree, usize::MAX).expect("fixtures carry no count");
			assert_eq!(
				(summary.nullable, summary.first, summary.last),
				(expected.nullable, expected.first.len(), expected.last.len()),
				"summary nullability and set sizes must match the enumeration"
			);
			assert_eq!(
				summary.causes, enumerated,
				"summary cause memberships must equal the enumerated membership count"
			);

			let derived = derive_fixture(&tree, count).expect("fixtures carry no counted repetition");
			assert_eq!(
				production_triples(&derived),
				expected_triples,
				"materialised cause memberships must equal the enumerated multiset"
			);
			assert_eq!(
				production_membership_count(&derived),
				summary.causes,
				"the summary must predict the relation construction actually performs"
			);

			// Boundary check on every tree, not only on hand-picked shapes: the
			// exact count admits, exact-minus-one refuses. Off-by-one drift in the
			// gate would fail somewhere in this loop.
			assert!(
				PositionRelations::derive_bounded(&tree, count, summary.causes).is_ok(),
				"a budget of exactly the membership count must admit"
			);
			if summary.causes > 0 {
				let error = PositionRelations::derive_bounded(&tree, count, summary.causes - 1)
					.expect_err("one membership below the count must refuse");
				assert_eq!(
					error,
					PositionAlgebraError::RelationCauseLimitExceeded {
						causes: summary.causes,
						limit: summary.causes - 1,
					},
					"a refusal names the count that did not fit and the budget"
				);
			}

			trees += 1;
			memberships += enumerated;
			max_memberships = max_memberships.max(enumerated);
			nodes = nodes.max(count);
		}
		// Corpus evidence, deterministic and therefore assertable: the shapes
		// below are what the exactness claim was checked over. The walk stays well
		// under a second, so widening coverage costs the suite almost nothing.
		assert_eq!(trees, 2_000);
		assert_eq!(memberships, 67_186, "the corpus contents are fixed by the seed");
		assert!(max_memberships >= 300, "some tree must carry a dense relation: {max_memberships}");
		assert!(nodes >= 200, "some tree must be structurally large: {nodes}");
	}

	/// Derives a hand-crafted fixture with its own counted-copy allocator.
	///
	/// A per-call allocator is sound here only because these fixtures carry no
	/// counted repetition, so nothing is allocated; a fixture that does carry a
	/// count must derive through one shared [`CopyAllocator`] so its copies get
	/// distinct identities.
	fn derive_fixture(
		expr: &TestExpr,
		count: usize,
	) -> Result<Derived<TestSpan>, PositionAlgebraError> {
		derive_node(expr, count, &mut CopyAllocator::new(count))
	}

	#[test]
	fn preflight_counts_cause_memberships_not_distinct_endpoint_pairs() {
		// `(a*)+` is the shape the whole design turns on: ONE endpoint pair
		// `(a, a)` carrying TWO causes, because the star's `RepeatLoop` and the
		// plus's `OneOrMoreLoop` are distinct provenance for the same self-pair.
		// A budget over unique endpoints would charge one here and under-bound
		// the construction exactly where provenance is densest.
		let mut b = Builder::new();
		let a = b.leaf();
		let a_id = a.id;
		let star = b.node(SourceExprKind::ZeroOrMore(Box::new(a)));
		let star_id = star.id;
		let plus = b.node(SourceExprKind::OneOrMore(Box::new(star)));
		let plus_id = plus.id;
		let count = b.next;

		let summary =
			preflight_relation_cardinality(&plus, usize::MAX).expect("fixture carries no count");
		assert_eq!((summary.first, summary.last), (1, 1), "one endpoint on each side");
		assert_eq!(summary.causes, 2, "two memberships on that single endpoint pair");

		let derived = derive_fixture(&plus, count).expect("fixture carries no counted repetition");
		let causes = &derived.follow_causes[&(a_id, a_id)];
		assert_eq!(causes.len(), 2, "one pair, two causes");
		assert!(causes.iter().any(|cause| matches!(cause,
			RelationCause::RepeatLoop { operator, from, to, .. }
				if *operator == star_id && *from == a_id && *to == a_id)));
		assert!(causes.iter().any(|cause| matches!(cause,
			RelationCause::OneOrMoreLoop { operator, from, to, .. }
				if *operator == plus_id && *from == a_id && *to == a_id)));

		// The budget follows the memberships: a budget of one refuses `(a*)+`
		// even though it contains a single distinct pair.
		let error = PositionRelations::derive_bounded(&plus, count, 1)
			.expect_err("two memberships do not fit in a budget of one");
		assert_eq!(error, PositionAlgebraError::RelationCauseLimitExceeded { causes: 2, limit: 1 });
		assert!(PositionRelations::derive_bounded(&plus, count, 2).is_ok());
	}

	#[test]
	fn preflight_admits_structurally_dead_sequences_under_any_budget() {
		// Resource refusal must never be read as a language or emptiness claim.
		// `a (|) z` is structurally nonproductive — an empty-language child
		// severs every route through the sequence, so `FIRST = {a}`, `LAST = {z}`
		// and no bridging pair exists — yet structural nullability and lexical
		// empty-language normalisation are different questions, and a resource-only
		// policy answers neither: the shape charges no membership at all and so
		// admits even a budget of zero.
		let mut b = Builder::new();
		let a = b.leaf();
		let a_id = a.id;
		let dead = b.empty_language();
		let z = b.leaf();
		let z_id = z.id;
		let tree = b.node(SourceExprKind::Sequence(vec![a, dead, z]));
		let count = b.next;

		let summary = preflight_relation_cardinality(&tree, usize::MAX)
			.expect("fixture carries no counted repetition");
		assert!(
			!summary.nullable && summary.first == 1 && summary.last == 1 && summary.causes == 0,
			"structurally dead, one position on each side, no cause: {summary:?}"
		);
		let relations = PositionRelations::derive_bounded(&tree, count, 0)
			.expect("a dead sequence charges no membership and must admit");
		assert_eq!(relations.first_positions, BTreeSet::from([a_id]));
		assert_eq!(relations.last_positions, BTreeSet::from([z_id]));
		assert!(!relations.position_nullable);
		assert!(relations.follow_causes.is_empty(), "the empty-language child severs the frontier");

		// The contrast that keeps this honest: an *empty nullable carrier* in the
		// same slot is not dead — it passes the frontier through, so `(a, z)` is a
		// real boundary charging one membership, and a budget of zero refuses it.
		// The gate therefore distinguishes structure from structure, never from
		// productivity.
		let mut b = Builder::new();
		let a = b.leaf();
		let carrier = b.empty_nullable();
		let z = b.leaf();
		let bridged = b.node(SourceExprKind::Sequence(vec![a, carrier, z]));
		let count = b.next;
		let summary = preflight_relation_cardinality(&bridged, usize::MAX)
			.expect("fixture carries no counted repetition");
		assert_eq!(summary.causes, 1, "the frontier crosses the empty nullable carrier");
		let relations = PositionRelations::derive_bounded(&bridged, count, 1)
			.expect("one membership fits a budget of one");
		assert_eq!(relations.follow_causes.len(), 1);
		assert_eq!(
			PositionRelations::derive_bounded(&bridged, count, 0),
			Err(PositionAlgebraError::RelationCauseLimitExceeded { causes: 1, limit: 0 })
		);
	}

	#[test]
	fn preflight_boundary_is_exact_and_refusal_reports_the_saturated_count() {
		// `[a?, b?, c?]`: three nullable positions, so the rolling frontier
		// charges 0 + 1 + 2 = 3 boundary memberships. Hand-computed, checked
		// against the derived relation, and then at each side of the boundary.
		// The *positions* are the leaves inside the optional carriers, which is
		// what the relation maps are keyed by — not the carrier nodes.
		let mut b = Builder::new();
		let (a, a_id) = b.optional_leaf();
		let (opt_b, b_id) = b.optional_leaf();
		let (c, c_id) = b.optional_leaf();
		let tree = b.node(SourceExprKind::Sequence(vec![a, opt_b, c]));
		let count = b.next;

		let summary =
			preflight_relation_cardinality(&tree, usize::MAX).expect("fixture carries no count");
		assert_eq!((summary.first, summary.last, summary.causes), (3, 3, 3));

		let derived = derive_fixture(&tree, count).expect("fixture carries no counted repetition");
		assert_eq!(production_membership_count(&derived), 3);

		assert!(PositionRelations::derive_bounded(&tree, count, 3).is_ok());
		assert_eq!(
			PositionRelations::derive_bounded(&tree, count, 2),
			Err(PositionAlgebraError::RelationCauseLimitExceeded { causes: 3, limit: 2 })
		);

		// Saturation: below the budget the refusal reports the exact count; once
		// the walk has blown the budget it stops counting and reports
		// `limit + 1` = `min(exact, limit + 1)`. Both are honest resource
		// statements — the expression does not fit either way.
		assert_eq!(
			PositionRelations::derive_bounded(&tree, count, 1),
			Err(PositionAlgebraError::RelationCauseLimitExceeded { causes: 2, limit: 1 })
		);
		assert_eq!(
			PositionRelations::derive_bounded(&tree, count, 0),
			Err(PositionAlgebraError::RelationCauseLimitExceeded { causes: 1, limit: 0 })
		);

		// The admitted construction is the uncapped one: the gate adds no
		// relation content of its own.
		let bounded = PositionRelations::derive_bounded(&tree, count, 3)
			.expect("exact budget admits")
			.follow_causes;
		assert!(bounded.contains_key(&(a_id, b_id)));
		assert!(bounded.contains_key(&(a_id, c_id)));
		assert!(bounded.contains_key(&(b_id, c_id)));
	}

	#[test]
	fn preflight_huge_family_refuses_through_the_division_guard_without_overflow() {
		// The worst case the algebra produces is the optional family: `n`
		// nullable positions in one sequence charge `n(n-1)/2` memberships.
		// The preflight walks the tree (its cost is linear in the node count and
		// independent of the relation), never the pairs, so a family far larger
		// than any materialisable relation walks in microseconds and refuses.
		fn optional_family(b: &mut Builder, n: usize) -> TestExpr {
			let children = (0..n).map(|_| b.optional_leaf().0).collect();
			b.node(SourceExprKind::Sequence(children))
		}

		// 200 000 optional positions: 19 999 900 000 memberships, a relation no
		// construction should be allowed to materialise.
		let mut b = Builder::new();
		let family = optional_family(&mut b, 200_000);
		let exact = 200_000usize * 199_999 / 2;
		let started = std::time::Instant::now();
		let summary =
			preflight_relation_cardinality(&family, usize::MAX).expect("fixture carries no count");
		assert!(
			started.elapsed() < std::time::Duration::from_millis(500),
			"the walk must be linear in the tree, not the relation: {:?}",
			started.elapsed()
		);
		assert_eq!((summary.first, summary.last, summary.causes), (200_000, 200_000, exact));
		assert_eq!(
			preflight_relation_cardinality(&family, 100_000),
			Err(PositionAlgebraError::RelationCauseLimitExceeded { causes: 100_001, limit: 100_000 })
		);
		// Exact-boundary discipline at the far end of the count domain too.
		assert!(preflight_relation_cardinality(&family, exact).is_ok());
		assert!(preflight_relation_cardinality(&family, exact - 1).is_err());

		// The division guard, at the extreme of the count domain: with a budget
		// of `usize::MAX` the huge family still fits, and one below its exact
		// count refuses — no `limit + 1` sentinel is ever formed, so nothing
		// wraps or panics on the way.
		assert_eq!(
			preflight_relation_cardinality(&family, usize::MAX),
			Ok(summary),
			"an uncapped budget admits every constructible tree"
		);
		let error = preflight_relation_cardinality(&family, exact - 1)
			.expect_err("one membership below the exact count must refuse");
		assert_eq!(
			error,
			PositionAlgebraError::RelationCauseLimitExceeded { causes: exact, limit: exact - 1 }
		);

		// A family beyond the whole `usize` count domain — `n(n-1)/2 > usize::MAX`,
		// i.e. `n ≈ 6.1e9` optional positions, some 0.7 TB of fixture nodes on a
		// 64-bit target — is refused by the same guard, which compares `b` against
		// `remaining / a` and so never forms a product that could wrap. Building
		// that fixture is deliberately not part of the suite; the guard's
		// arithmetic is exercised at the top of the domain by the two boundary
		// calls above, where `limit` itself is `usize::MAX` or one below a count
		// in the tens of billions.
	}

	#[test]
	fn preflight_refusal_precedes_any_relation_construction() {
		// The point of the gate is ordering: an oversized expression must be
		// refused without materialising a single pair. `PREFLIGHT_GATE_VISITS`
		// counts every visit to the postorder walk (test-only instrumentation,
		// like the frontier child counter above), so a refusal with exactly the
		// walk's visit count and no derived relation proves the ordering
		// deterministically instead of by timing.
		let mut b = Builder::new();
		let children = (0..64).map(|_| b.optional_leaf().0).collect();
		let tree = b.node(SourceExprKind::Sequence(children));
		let count = b.next;

		PREFLIGHT_GATE_VISITS.with(|visits| visits.set(0));
		let error = PositionRelations::derive_bounded(&tree, count, 10)
			.expect_err("2 016 memberships (64·63/2) do not fit a budget of 10");
		let visits = PREFLIGHT_GATE_VISITS.with(|visits| visits.get());
		assert_eq!(visits, count, "the refusal walks the authored tree exactly once and stops there");
		assert_eq!(error, PositionAlgebraError::RelationCauseLimitExceeded { causes: 11, limit: 10 });

		// The same tree admitted: the walk still ran once, and nothing else in
		// the construction consults it.
		PREFLIGHT_GATE_VISITS.with(|visits| visits.set(0));
		let relations =
			PositionRelations::derive_bounded(&tree, count, 4_096).expect("fits the budget");
		assert_eq!(PREFLIGHT_GATE_VISITS.with(|visits| visits.get()), count);
		assert_eq!(relations.follow_causes.len(), 64 * 63 / 2, "the relation itself is complete");
	}

	#[test]
	fn counted_repetition_charges_its_copies_not_their_transitive_closure() {
		// `a{1,500}` is the shape the shared-position route refused at its default
		// budget while both other routes built it: desugaring the count into 499
		// `Optional` children let the Sequence frontier close them transitively,
		// pricing the rule at 499·500/2 = 124 750 memberships. A count is one
		// operator's counting structure, so the relation carries the 499 consecutive
		// copy boundaries and nothing else.
		let mut b = Builder::new();
		let a = b.leaf();
		let a_id = a.id;
		let tree = b.node(SourceExprKind::Repeat { min: 1, max: Some(500), expression: Box::new(a) });
		let operator = tree.id;
		let count = b.next;

		let summary =
			preflight_relation_cardinality(&tree, usize::MAX).expect("a count summarises linearly");
		assert_eq!(
			(summary.first, summary.last, summary.causes, summary.nullable),
			(1, 500, 499, false),
			"one FIRST, LAST over every admitted length, one boundary per extra copy"
		);

		// The budget sees the true size: a budget of 498 refuses with the exact
		// membership count, 499 admits. The gate stays pessimistic (saturated
		// `min(exact, limit + 1)`), never optimistic.
		let error = PositionRelations::derive_bounded(&tree, count, 498)
			.expect_err("499 memberships do not fit a budget of 498");
		assert_eq!(error, PositionAlgebraError::RelationCauseLimitExceeded { causes: 499, limit: 498 });
		let relations = PositionRelations::derive_bounded(&tree, count, 499)
			.expect("the true size fits its exact budget");

		assert_eq!(relations.generated.len(), 499, "one generated position per extra copy");
		assert!(
			relations.generated.iter().all(|&(generated, origin)| generated.0 >= count && origin == a_id),
			"generated ids sit above every authored id and every one names the authored operand"
		);
		assert_eq!(relations.first_positions, BTreeSet::from([a_id]), "only copy 1 can start the run");
		assert_eq!(relations.last_positions.len(), 500, "any copy can end an admitted length");
		assert_eq!(relations.follow_causes.len(), 499);
		// Consecutive in *position* order: the ids are dense over the whole authored
		// tree, so the count operator's own id sits between two positions.
		let positions: Vec<_> = {
			let mut all = relations.first_positions.clone();
			all.extend(&relations.last_positions);
			all.into_iter().collect()
		};
		let expected: BTreeSet<_> = positions.windows(2).map(|pair| (pair[0], pair[1])).collect();
		assert_eq!(
			expected.into_iter().collect::<BTreeSet<_>>(),
			relations.follow_causes.keys().copied().collect::<BTreeSet<_>>(),
			"the copy chain links each copy to its successor and skips none"
		);
		assert!(
			relations.follow_causes.values().all(|causes| causes.len() == 1
				&& causes.iter().all(|cause| matches!(cause,
				RelationCause::CountedCopyBoundary { operator: owner, .. } if *owner == operator))),
			"every membership is one copy boundary attributed to the count"
		);
	}

	#[test]
	fn unbounded_count_charges_its_mandatory_copies_plus_one_loop_family() {
		// `a{2,}` denotes `a a a*`. The construction gives the unbounded tail copy
		// the shape the scalar routes already used — a `ZeroOrMore` over a copy of
		// the operand — so its loop closure is charged by the ordinary star rule,
		// and the total is arithmetically identical to the desugared sequence.
		let mut b = Builder::new();
		let counted_leaf = b.leaf();
		let counted =
			b.node(SourceExprKind::Repeat { min: 2, max: None, expression: Box::new(counted_leaf) });
		let counted_count = b.next;
		let counted_summary =
			preflight_relation_cardinality(&counted, usize::MAX).expect("counted fixture summarises");

		let mut b = Builder::new();
		let first = b.leaf();
		let second = b.leaf();
		let star_inner = b.leaf();
		let star = b.node(SourceExprKind::ZeroOrMore(Box::new(star_inner)));
		let desugared = b.node(SourceExprKind::Sequence(vec![first, second, star]));
		let desugared_summary =
			preflight_relation_cardinality(&desugared, usize::MAX).expect("sequence fixture summarises");

		assert_eq!(
			(counted_summary.first, counted_summary.last, counted_summary.causes),
			(desugared_summary.first, desugared_summary.last, desugared_summary.causes),
			"the count prices exactly the sequence it denotes"
		);
		assert_eq!(counted_summary.causes, 3, "two copy boundaries and one star loop");

		let relations = PositionRelations::derive_bounded(&counted, counted_count, 3)
			.expect("three memberships fit their exact budget");
		let pairs: Vec<_> = relations.follow_causes.keys().copied().collect();
		assert_eq!(pairs.len(), 3);
		let loops: usize = relations
			.follow_causes
			.values()
			.map(|causes| {
				causes.iter().filter(|cause| matches!(cause, RelationCause::RepeatLoop { .. })).count()
			})
			.sum();
		assert_eq!(loops, 1, "the unbounded tail copy is a real star with one loop closure");
		assert_eq!(relations.generated.len(), 2, "one generated position per copy beyond the first");
		assert!(!relations.position_nullable, "two mandatory copies cannot be skipped");
	}

	#[test]
	fn nested_counts_generate_their_copies_under_one_authored_origin() {
		// `(a{1,2}){1,3}`: the outer copies re-instantiate a *counted* operand, so a
		// copy of a copy must still resolve to the authored leaf it instantiates —
		// otherwise a generated position would claim another generated position as
		// its origin and the domain could not label it.
		let mut b = Builder::new();
		let a = b.leaf();
		let a_id = a.id;
		let inner =
			b.node(SourceExprKind::Repeat { min: 1, max: Some(2), expression: Box::new(a.clone()) });
		let inner_id = inner.id;
		let outer =
			b.node(SourceExprKind::Repeat { min: 1, max: Some(3), expression: Box::new(inner) });
		let count = b.next;

		let summary =
			preflight_relation_cardinality(&outer, usize::MAX).expect("nested counts summarise");
		// inner: 1 boundary; outer: 2 more inner boundaries (copies 2, 3) plus
		// 2 × (|LAST(inner copy)| · |FIRST(inner copy)|) = 2 × (2 · 1).
		assert_eq!(summary.causes, 1 + 2 + 4, "the operand's memberships are charged per copy too");

		let relations =
			PositionRelations::derive_bounded(&outer, count, 7).expect("the nested charge fits 7");
		assert_eq!(relations.generated.len(), 7, "three inner copies per outer copy");
		assert!(
			relations.generated.iter().all(|&(generated, origin)| generated.0 >= count
				&& matches!(origin, o if o == a_id || o == inner_id)),
			"every generated position names an authored occurrence, never another generated one"
		);
		assert_eq!(relations.follow_causes.len(), 7, "one membership per charged cause");
		assert_eq!(
			relations.last_positions.len(),
			6,
			"every copy can end the run: 2 LAST positions in each of the three copies"
		);
	}

	#[test]
	fn degenerate_counts_derive_as_the_algebra_expects_them_to() {
		// `x{0,0}` denotes the empty word: no positions, no boundaries, nullable.
		let mut b = Builder::new();
		let leaf = b.leaf();
		let zero =
			b.node(SourceExprKind::Repeat { min: 0, max: Some(0), expression: Box::new(leaf.clone()) });
		let summary =
			preflight_relation_cardinality(&zero, usize::MAX).expect("empty count summarises");
		assert_eq!(
			(summary.first, summary.last, summary.causes, summary.nullable),
			(0, 0, 0, true),
			"a count with no copies is the empty word"
		);
		let relations =
			PositionRelations::derive_bounded(&zero, b.next, usize::MAX).expect("nothing to charge");
		assert!(relations.first_positions.is_empty() && relations.last_positions.is_empty());
		assert!(relations.follow_causes.is_empty() && relations.generated.is_empty());
		assert!(relations.position_nullable);
		assert!(relations.nullable_causes.iter().any(|cause| matches!(cause,
			RelationCause::CountedRepetitionEnclosure { operator, .. } if *operator == zero.id)));

		// `x{0,2}`: every copy is skippable, so FIRST and LAST both spread over the
		// whole run while the relation still carries only the consecutive boundary.
		let mut b = Builder::new();
		let leaf = b.leaf();
		let optional_run =
			b.node(SourceExprKind::Repeat { min: 0, max: Some(2), expression: Box::new(leaf) });
		let count = b.next;
		let relations = PositionRelations::derive_bounded(&optional_run, count, usize::MAX)
			.expect("one boundary to charge");
		assert!(relations.position_nullable);
		assert_eq!(relations.first_positions.len(), 2);
		assert_eq!(relations.last_positions.len(), 2);
		assert_eq!(relations.follow_causes.len(), 1);
		for position in &relations.first_positions {
			assert!(relations.first_causes[position].iter().any(|cause| matches!(cause,
				RelationCause::CountedRepetitionEnclosure { occurrence, .. } if occurrence == position)));
		}
	}
}
