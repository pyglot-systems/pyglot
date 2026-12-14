//! Derived diagnostic projection: authored evidence for runtime expectation
//! coordinates, deployable without the generator.
//!
//! The executable plan answers *"which atom is actionable in this state"*. It cannot
//! answer *"which authored position requires it, and how confidently do we know"*.
//! That second question needs the generator's lowering evidence (`LoweredGrammar`
//! occurrence states, relation causes, authored spans), which normally lives only in
//! the generator process. The projection is the *derived, independently deployable*
//! answer: a compact evidence table keyed by executable grammar-edge coordinates,
//! carried as an optional second section of the same `PYGRUN` envelope, decoded by
//! this module with no generator dependency and no code execution.
//!
//! Identity binding is deliberately byte-exact rather than structural: a projection
//! names plan-local ordinals (grammar edges, node ids), so pairing it with the wrong
//! plan silently produces confidently wrong explanations. The binding is therefore a
//! digest over the exact serialized plan payload bytes plus the exact coordinate
//! counts, verified before any evidence is presented (see [`DiagnosticProjection::
//! verify_against`]). A digest of the serialized section — not a hash of a decoded
//! in-memory value — is used because the decoded form is not canonical: field order
//! and capacities are not part of the wire contract.
//!
//! The three load questions have exactly one owner and stay separate in the result:
//! envelope/PLAN validity (a load `Err` is only ever this), the diagnostic capability
//! ([`ProjectionCapability`]: absent, available-and-verified, or invalid with a typed
//! reason), and recognition, which runs from the bound plan without consulting the
//! capability at all. Absence, corruption and mismatch are different answers on purpose:
//! absence is the normal recognition-only deployment; corruption is reported as
//! corruption and never downgraded to absence; a stale sidecar is an explicit typed
//! mismatch, because it would otherwise be indistinguishable from a fresh one at the
//! point of use. None of them denies an independently validated plan.

use crate::recognizer::{
	FailureContext, Reader, RuntimeLookahead, RuntimePlan, RuntimeSymbol, Writer,
};

/// Format version of the projection payload itself.
///
/// It is tracked separately from the envelope's `FORMAT_VERSION`: an envelope that a
/// consumer can open may still carry a projection section that consumer cannot read,
/// and conflating the two would force every projection revision into an artifact
/// format break.
/// The v2 record is a fixed 14-byte flat row (edge, relation tag, grade tag, span) with
/// no embedded strings; version 1 carried per-entry owner/symbol strings and a collapsed
/// 7-tag cause vocabulary, and a v1 payload cannot be reinterpreted as v2. `from_payload`
/// therefore rejects any other version by name (`SidecarError::UnsupportedVersion`) at
/// the first field rather than decoding it into a plausible-looking table, which would
/// let an old sidecar present stale or misaligned evidence under a new decoder.
pub const PROJECTION_FORMAT_VERSION: u16 = 2;

/// Byte-exact identity of a serialized plan payload section.
///
/// This is a non-cryptographic content digest (64-bit FNV-1a) intended to detect a
/// projection paired with a different plan build. It is not a security boundary and
/// does not establish authorship; provenance of the artifact as a whole stays with the
/// generator's own fingerprint machinery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ArtifactDigest(pub [u8; 8]);

impl core::fmt::Display for ArtifactDigest {
	fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		write!(formatter, "{:016x}", u64::from_le_bytes(self.0))
	}
}

/// Computes the digest of one section's exact serialized bytes.
pub(in crate::recognizer) fn section_digest(bytes: &[u8]) -> ArtifactDigest {
	// FNV-1a 64: stable, dependency-free and sufficient for accidental-mixup detection.
	// Deliberately identical for the generator and the runtime so the value can be
	// computed by the producer that wrote the plan and re-derived by any consumer.
	let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
	for byte in bytes {
		hash ^= u64::from(*byte);
		hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
	}
	ArtifactDigest(hash.to_le_bytes())
}

/// Exact plan coordinate counts a projection was compiled against.
///
/// The digest already binds the plan bytes; these counts are checked anyway because a
/// truncated or reordered entry table is a *projection* defect that must be reported as
/// a coordinate problem rather than a generic decode failure, and because the counts
/// are what an entry's `edge` ordinal is meaningful against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoordinateFrame {
	pub node_count: u32,
	pub edge_count: u32,
	pub state_count: u32,
	pub terminal_count: u32,
	pub rule_count: u32,
}

impl CoordinateFrame {
	/// Derives the coordinate frame from the plan the projection was compiled against.
	pub fn of_plan(plan: &RuntimePlan) -> Self {
		Self {
			node_count: plan.grammar.nodes.len() as u32,
			edge_count: plan.grammar.edges.len() as u32,
			state_count: plan.states.len() as u32,
			terminal_count: plan.dispatch.terminals.len() as u32,
			rule_count: plan.grammar.rules.len() as u32,
		}
	}
}

/// Half-open UTF-8 byte range in the **authored grammar source**, not in the target
/// input.
///
/// It is a distinct type from the runtime's `TargetSpan` precisely so a consumer cannot
/// accidentally render a grammar-file offset against the parsed document: the two live
/// in different files, different coordinate systems and different lifetimes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrammarSpan {
	pub start: u32,
	pub end: u32,
}

/// How confidently the authored grammar corresponds to one record's edge coordinate.
///
/// The grade is a **generator-side judgement about source correspondence**, made where
/// the authored identity maps are available, and the runtime never recomputes, raises
/// or infers it. `Exact` means the record names a single authored relation and both
/// endpoint nodes of the edge correspond to exactly one authored occurrence in the
/// lowering (`states`/`state_origins`), so opening the named grammar span lands the
/// reader on precisely this position. `Approximate` means the edge has several distinct
/// authored relations and/or endpoints where authored occurrences converged, so the
/// span is a useful pointer into the grammar, not a unique derivation. One authored
/// cause alone proves neither uniqueness nor necessity — merged lowering and node
/// convergence can leave a single recorded cause at a shared endpoint, which is why
/// endpoint occurrence uniqueness is checked separately. `Unavailable` is not a
/// variant: it is the absence of records for a coordinate, which the evaluator reports
/// rather than inventing a grade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceGrade {
	Exact,
	Approximate,
}

/// The authored relation that makes this grammar edge a live expectation.
///
/// This mirrors the generator's authored relation vocabulary at the one boundary where
/// it may be named, so the distinction the author wrote stays visible: enclosure kinds
/// (`Optional`/`Group`/`Repeat`/`OneOrMore`) and loop kinds survive separately instead
/// of collapsing into one "enclosure" or "other" tag. A collapsed mirror was the v1
/// design, and it destroyed exactly the information a consumer uses to phrase the
/// difference between "the optional bracket" and "the repetition step". The mapping
/// from lowering causes is total, so there is no catch-all variant: an unknown wire
/// tag is a decode error naming the tag, not `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationKind {
	/// The first position of a rule (axiom or component entry).
	RootFirst,
	/// The next symbol of an authored sequence (`A B`: `B` is required after `A`).
	SequenceBoundary,
	/// The loop step of an authored zero-or-more repetition.
	RepeatLoop,
	/// The loop step of an authored one-or-more repetition.
	OneOrMoreLoop,
	/// The final position of a rule.
	RootLast,
	/// A rule end reachable through only-nullable content.
	RootNullable,
	/// Another authored alternative is viable at this position.
	AlternativeBranch,
	/// Boundary of an optional enclosure (`X?`).
	OptionalEnclosure,
	/// Boundary of a group enclosure (`( ... )`).
	GroupEnclosure,
	/// Boundary of a repetition enclosure (`X*`).
	RepeatEnclosure,
	/// Boundary of a one-or-more enclosure (`X+`).
	OneOrMoreEnclosure,
}

impl RelationKind {
	fn from_wire_tag(tag: u8) -> Result<Self, SidecarError> {
		Ok(match tag {
			0 => Self::RootFirst,
			1 => Self::SequenceBoundary,
			2 => Self::RepeatLoop,
			3 => Self::OneOrMoreLoop,
			4 => Self::RootLast,
			5 => Self::RootNullable,
			6 => Self::AlternativeBranch,
			7 => Self::OptionalEnclosure,
			8 => Self::GroupEnclosure,
			9 => Self::RepeatEnclosure,
			10 => Self::OneOrMoreEnclosure,
			other => return Err(SidecarError::UnknownRelation(other)),
		})
	}

	fn wire_tag(self) -> u8 {
		match self {
			Self::RootFirst => 0,
			Self::SequenceBoundary => 1,
			Self::RepeatLoop => 2,
			Self::OneOrMoreLoop => 3,
			Self::RootLast => 4,
			Self::RootNullable => 5,
			Self::AlternativeBranch => 6,
			Self::OptionalEnclosure => 7,
			Self::GroupEnclosure => 8,
			Self::RepeatEnclosure => 9,
			Self::OneOrMoreEnclosure => 10,
		}
	}
}

/// One authored relation record for one grammar-edge coordinate.
///
/// The key is a **grammar-edge ordinal** in `RuntimeGrammar::edges` order: a candidate
/// flow (state, symbol, source node, target node) names exactly such an edge, and every
/// dynamically expected atom in a failing state is supported by at least one flow.
/// Keying on edges — instead of precomputing a per-(state, atom) message — keeps the
/// sidecar proportional to the *grammar* rather than to the state table, keeps the
/// evidence close to the authored construct it names, and lets the runtime resolve it
/// from the dynamic candidates it already has.
///
/// The v2 record is deliberately minimal, and the boundary is explicit about which
/// facts are **non-derivable at consumption time** and therefore carried: the relation
/// kind (which authored construct requires this edge), the authored grammar span (a
/// pointer into the grammar file the plan does not contain), and the grade (a
/// generator-side judgement, see [`EvidenceGrade`]). Everything v1 also carried was
/// plan-derivable and was dropped: the owning rule name and the edge's symbol follow
/// from the edge ordinal alone via [`RuntimePlan::edge_description`], so the wire no
/// longer ships strings that could disagree with the very tables the digest binds;
/// v1's `owner_kind` was the edge symbol's kind, also derivable. Dropping them cuts
/// roughly two thirds of the entry wire and removes a whole class of name-vs-plan
/// drift. The cost of `edge_description` is two table lookups and one `String` clone
/// per phrased pointer — failure paths only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionEntry {
	/// Ordinal into `RuntimePlan::grammar.edges`.
	pub edge: u32,
	pub relation: RelationKind,
	pub grade: EvidenceGrade,
	/// Authored grammar-source span for this relation.
	pub grammar_span: GrammarSpan,
}

/// Decode or structural defect of a projection payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidecarError {
	Truncated,
	TooLarge,
	/// A record whose format version this decoder cannot read, named by the version
	/// seen. Rejection happens at the first field so no bytes of an unknown layout are
	/// ever reinterpreted into a plausible record table.
	UnsupportedVersion(u16),
	UnknownRelation(u8),
	UnknownGrade(u8),
	/// Entries are not non-decreasing by edge ordinal (records of one edge may follow
	/// each other; a decrease breaks the lookup the evaluator relies on).
	EntryOrder,
	/// A record's authored span has `end` before `start`, which no authored source
	/// validator can produce and which would render an inverted highlight.
	InvalidSpan {
		start: u32,
		end: u32,
	},
	EdgeOutOfRange {
		edge: u32,
		edge_count: u32,
	},
	TrailingBytes,
}

impl core::fmt::Display for SidecarError {
	fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		match self {
			Self::Truncated => write!(formatter, "diagnostic projection is truncated"),
			Self::TooLarge => write!(formatter, "diagnostic projection exceeds its bound"),
			Self::UnsupportedVersion(found) => write!(
				formatter,
				"diagnostic projection format version {found} is not readable by version {PROJECTION_FORMAT_VERSION}"
			),
			Self::UnknownRelation(tag) => {
				write!(formatter, "unknown authored relation tag {tag}")
			}
			Self::UnknownGrade(tag) => {
				write!(formatter, "unknown evidence grade tag {tag}")
			}
			Self::EntryOrder => {
				write!(formatter, "projection entries are not sorted by edge ordinal")
			}
			Self::InvalidSpan { start, end } => {
				write!(formatter, "projection span {start}..{end} ends before it starts")
			}
			Self::EdgeOutOfRange { edge, edge_count } => {
				write!(formatter, "projection entry names edge {edge} but the plan has {edge_count} edges")
			}
			Self::TrailingBytes => write!(formatter, "diagnostic projection has trailing bytes"),
		}
	}
}

impl core::error::Error for SidecarError {}

/// Why a structurally decodable projection cannot be used for a specific plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectionMismatch {
	Version { expected: u16, found: u16 },
	Digest { expected: ArtifactDigest, found: ArtifactDigest },
	Coordinate { coordinate: &'static str, plan: u32, projection: u32 },
	Malformed(SidecarError),
}

impl core::fmt::Display for ProjectionMismatch {
	fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		match self {
			Self::Version { expected, found } => write!(
				formatter,
				"diagnostic projection format version {found} is unsupported (expected {expected})"
			),
			Self::Digest { expected, found } => write!(
				formatter,
				"diagnostic projection was compiled for plan {found} but the deployed plan is {expected}"
			),
			Self::Coordinate { coordinate, plan, projection } => write!(
				formatter,
				"diagnostic projection {coordinate} count {projection} does not match plan count {plan}"
			),
			Self::Malformed(error) => write!(formatter, "malformed diagnostic projection: {error}"),
		}
	}
}

impl core::error::Error for ProjectionMismatch {}

/// One authored position phrased for a consumer: the record's own facts plus the
/// plan-derived names of the edge it is attached to.
///
/// `owner` and `symbol` are not carried by the wire; they are resolved from the bound
/// plan at [`RuntimePlan::edge_description`], so the names a consumer reads are always
/// the names of the plan the evidence was verified against — a sidecar cannot smuggle a
/// name the plan does not contain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthoredPointer {
	/// Ordinal of the grammar edge this record was read from.
	pub edge: u32,
	/// Owning rule name of the edge, from the plan.
	pub owner: String,
	/// Edge symbol spelling, from the plan (terminal name or component rule name).
	pub symbol: String,
	pub relation: RelationKind,
	pub grade: EvidenceGrade,
	/// Span in the authored grammar file. Never a target-input span.
	pub grammar_span: GrammarSpan,
}

/// How the deployed records support one expected atom for one candidate group.
///
/// Coverage and correspondence are separate axes and this enum keeps them separate.
/// Coverage asks which live supporting edges carry *any* record; correspondence asks
/// whether the recorded ones name one authored position or several. An atom can be
/// unanimously attested yet partially covered, or fully covered yet contested — and
/// reporting partial coverage as grounding would let an atom with one recorded edge
/// and one silent edge claim a single confident origin, when the silent edge's origin
/// is simply unknown. The hazard this separation exists to block is a consumer that
/// renders only the pointer and grade: the grade is the generator's judgement and is
/// never recomputed here, so beside a `PartiallyCovered` or `Contested` variant that
/// rendering overstates — the variant is part of the evidence, not chrome around a
/// pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvidenceSupport {
	/// Every live supporting edge carries records **and** all of them name the same
	/// authored relation and span, so one pointer can be shown. `support_count`
	/// counts **supporting edges**, not authored positions — all of them evidenced,
	/// and several of them may carry the same authored position rather than several
	/// concurring ones. The count alone also records nothing about which edges were
	/// silent; that question belongs to `PartiallyCovered`'s separate counters. The
	/// grade on the pointer is the generator's, never recomputed here.
	Grounded { pointer: Box<AuthoredPointer>, support_count: u32 },
	/// The recorded edges agree on one authored position, but the support set is
	/// only partially covered: `edges_supporting - edges_covered` live edges carry no
	/// record at all.
	///
	/// This is the partial attribution, and the gap stays visible rather than being
	/// folded into grounding or into the record's grade tag: an unevidenced edge may
	/// have a different authored origin — nothing was recorded about it. This is the
	/// routine shape under the sidecar's documented coverage limits.
	PartiallyCovered {
		/// The authored position every covered edge agrees on.
		pointer: Box<AuthoredPointer>,
		/// Live supporting edges carrying at least one record.
		edges_covered: u32,
		/// All live supporting edges, recorded or not (always above `edges_covered`).
		edges_supporting: u32,
	},
	/// The recorded edges name *distinct* authored relations or spans. Which one the
	/// author means is not decidable from the deployed artifact, so all are reported
	/// and none is chosen. v1 collapsed partial agreement into a single
	/// `Other`-tagged pointer; that invented a relation the author never wrote and
	/// was removed deliberately. `edges_supporting` keeps the coverage horizon
	/// visible here too (it can exceed the number of edges the pointers came from).
	Contested { pointers: Vec<AuthoredPointer>, edges_supporting: u32 },
	/// No supporting edge carries an authored record. This is a statement about the
	/// sidecar's coverage, not about the input: the atom remains in `expected`.
	Unavailable,
}

/// Authored support for one expected atom, resolved for one candidate group.
///
/// `group_node` is the candidate-group coordinate the support was computed against —
/// raw data, not a label: the same atom in two candidate groups can have different
/// support, and merging groups would be an inference, which this type deliberately
/// does not make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectationEvidence {
	/// Node of the surviving candidate group this support was evaluated for.
	pub group_node: u32,
	pub atom: RuntimeLookahead,
	pub support: EvidenceSupport,
}

/// A structured diagnostic produced from the plan plus the deployed projection.
///
/// This is *all* the diagnostic asserts, and the deliberate deletion of a third
/// semantic authority is part of the contract. An earlier revision derived an
/// `Obligation` (`Mandatory`/`OneOf`) by intersecting per-group expectation sets and
/// promoting singletons; that inference is unsound as a necessity claim: candidate
/// groups `{X}` and `{X, Y}` intersect to `{X}` with a singleton present, yet the
/// second group is an alternative viable possibility that admits `Y` — so an
/// intersection-plus-singleton rule establishes no global necessity whatsoever. The
/// propositions it conflated stay distinct here: `expected` reports **row admission**
/// at the failing coordinate — the action row's actionable columns, from the
/// executor's own dispatch — which is strictly weaker than **local consumability**
/// after zero or more non-consuming reductions (the fact
/// [`probe_consumability`](crate::recognizer::probe_consumability) establishes by replaying the
/// executor, and the one a "you can continue with X here" phrasing needs);
/// **ultimate acceptability** is something no static or local analysis here can
/// establish; and **global necessity** is something nothing in this module claims.
/// A singleton next-atom result justifies "expected X" and nothing more;
/// authored *relation* support is the projection's separate axis (`evidence`), and
/// coverage and accuracy of that correspondence is the capability's business
/// ([`EvidenceSupport`]), not a necessity claim. Consumers phrasing "you must insert
/// Y" are asserting what neither the executor nor the sidecar established.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
	/// The boundary's row-admitted atoms: exactly the failing state's action row, the set
	/// the executor's own dispatch admits there — identical to the typed
	/// `expected_atoms` the plain parse entry point reports for the same rejection
	/// ([`FailureContext::static_row`] states the claim and its near-miss relations).
	/// Row admission, not consumption: a row-admitted atom can still be rejected
	/// before consumption (the row is compiled from static lookahead while
	/// reduction eligibility is decided by dynamic rho), and even a consumed atom
	/// can still lead to failure one token later.
	/// [`probe_consumability`](crate::recognizer::probe_consumability) answers whether the
	/// executor actually consumes an atom at the probed boundary.
	pub expected: Vec<RuntimeLookahead>,
	/// Authored correspondence for each (candidate group, expected atom) pair the
	/// executor admitted, with coverage and agreement reported separately. Empty for
	/// atoms no author justified — which changes no expectation: an unevidenced atom
	/// stays in `expected` as the plain row-admission fact it is, with `Unavailable`
	/// support on its row. The type expresses no satisfied/unsatisfied requirement
	/// state at all, so an atom can never be rendered as a satisfied requirement from
	/// these fields — a consumer phrasing "requirement met" or "obligation" language
	/// is authoring it, not reading it.
	pub evidence: Vec<ExpectationEvidence>,
}

/// A validated plan plus the diagnostic capability deployed alongside it.
///
/// This is the one place where the three load questions get one owner: the envelope and
/// PLAN either decode (a load `Err` is only ever that failure), the capability is a
/// separate typed answer ([`LoadedArtifact::projection`]), and recognition runs through
/// the bound plan without touching the capability at all. Because the pairing is
/// validated once here, evidence lookups never re-derive it and cannot be fed a sidecar
/// or a plan that arrived separately.
pub struct LoadedArtifact {
	plan: crate::recognizer::ValidatedPlan,
	/// Digest of the exact serialized plan payload this artifact was decoded from —
	/// the identity [`LoadedArtifact::explain`] authenticates a captured failure
	/// against.
	///
	/// The bound plan carries a second, independently derived payload identity:
	/// [`ValidatedPlan::payload_digest`] is re-serialized from the *decoded* plan at
	/// construction, and that is the value the executor stamps into a
	/// [`crate::recognizer::FailureContext`]. So a recognition run through a loaded
	/// artifact stamps one value while this field supplies the other side of the
	/// comparison, and any divergence between them would make a plan refuse its own
	/// failure as foreign.
	///
	/// They cannot diverge, and this is the audit result rather than an assumption:
	/// the plan codec normalizes nothing (fixed-width little-endian fields, strict
	/// section/bool/option tags, exact format version, strict sortedness and id
	/// invariants enforced by `validate`, payload framed by its declared length), so
	/// every byte sequence this loader accepts re-encodes to itself. The executable
	/// owner is `core/tests/plan_selection_single_call.rs`, which enumerates every
	/// single-bit mutation of three fixtures (569 admissible mutations as this
	/// comment lands): none re-encoded differently, and the two digests agreed for
	/// every artifact that still loaded — including ones whose trailing or truncated
	/// bytes are a *section* defect (`UnrecognizedSection`, `TrailingBytes`,
	/// `Malformed(Truncated)`), which lies outside both digests because each covers
	/// the PLAN payload slice only. Scope of that evidence: single-bit mutations of
	/// three fixtures, not a proof over arbitrary byte strings.
	///
	/// Consequence for maintenance: with a canonical codec this field is redundant
	/// with `plan().payload_digest()`, so retiring it is behavior-preserving *if* the
	/// decoder never gains a normalization path — a decoder that accepted a legacy
	/// encoding and rewrote it would make the two identities differ, and the
	/// decoded-bytes form is deliberately the stricter of the two (see
	/// [`LoadedArtifact::from_bytes`]). `core/tests/plan_selection_single_call.rs`
	/// pins that the two agree and that the stamped identity is the one this artifact
	/// authenticates, so such a change cannot silently break the diagnostic identity.
	plan_digest: ArtifactDigest,
	projection: ProjectionCapability,
}

/// The diagnostic capability deployed beside a validated plan, as a typed answer.
///
/// `Available` means the projection is not merely decoded but **verified against this
/// exact plan payload** (digest, coordinate frame and entry invariants) at load time;
/// the pairing lives in one value, so it cannot drift afterward and no per-use
/// re-verification is needed. Every other state is honest about why no authored
/// evidence can be served: `Absent` is the normal recognition-only deployment, while
/// `Invalid` distinguishes corruption of the capability itself from stray bytes that
/// are not this capability at all and from a well-formed projection compiled for a
/// different plan. None of these states denies the plan beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectionCapability {
	/// No diagnostic section is deployed.
	Absent,
	/// A projection verified against exactly this plan payload at load time.
	Available(Box<DiagnosticProjection>),
	/// Bytes claiming diagnostic evidence that cannot be served for this plan.
	Invalid(ProjectionDefect),
}

impl ProjectionCapability {
	/// The verified projection, if the capability is served. This is the
	/// always-available artifact-side view: it answers whether evidence is deployed
	/// independently of recognition success and independently of any failure
	/// context the caller happens to hold, so the ranking inside
	/// [`LoadedArtifact::explain`] can prefer artifact-side facts without ever
	/// hiding them.
	pub fn projection(&self) -> Option<&DiagnosticProjection> {
		match self {
			Self::Available(projection) => Some(projection),
			Self::Absent | Self::Invalid(_) => None,
		}
	}
}

/// Why deployed diagnostic bytes cannot be served for an otherwise valid plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectionDefect {
	/// The section framing was valid but the projection payload is malformed.
	Malformed(SidecarError),
	/// Trailing bytes carry a section identity this runtime does not define; they
	/// might be a diagnostic capability of another format, and must not be mistaken
	/// for either an absent or a corrupt one.
	UnrecognizedSection { identity: u32 },
	/// Bytes follow the declared projection payload; only one optional section is
	/// defined, so anything beyond it is unaccounted for.
	TrailingBytes,
	/// A structurally valid projection that is not valid for this exact plan.
	Mismatch(ProjectionMismatch),
	/// The section carries the **v1** diagnostic identity. v1 embedded owner and
	/// symbol strings per record and shares no layout with v2; this runtime refuses
	/// to guess at its structure. Rebuild the sidecar from the current generator —
	/// the plan beside it loads and recognizes normally.
	LegacyProjectionVersion,
}

impl core::fmt::Display for ProjectionDefect {
	fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		match self {
			Self::Malformed(error) => write!(formatter, "malformed diagnostic projection: {error}"),
			Self::UnrecognizedSection { identity } => {
				write!(formatter, "trailing section {identity:#010x} is not a known capability")
			}
			Self::LegacyProjectionVersion => {
				write!(formatter, "diagnostic projection uses the retired v1 section format")
			}
			Self::TrailingBytes => {
				write!(formatter, "bytes follow the declared diagnostic projection")
			}
			Self::Mismatch(mismatch) => {
				write!(formatter, "diagnostic projection is not valid for this plan: {mismatch}")
			}
		}
	}
}

impl core::error::Error for ProjectionDefect {}

/// Why an otherwise understood failure cannot be grounded in authored evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExplainBlocked {
	/// No diagnostic capability is deployed: the plain expected set stands, and this
	/// is a graceful deployment state, not a defect.
	Absent,
	/// A capability is deployed but cannot be served for this plan.
	Invalid(ProjectionDefect),
	/// The captured failure did not come from executing this artifact's plan.
	/// Two independent reasons refuse through this one variant, both meaning
	/// "wrong pairing, refuse to explain": the context's construction-carried
	/// plan-identity stamp (stamped by the executor that captured it) differs from
	/// this artifact's payload digest, or its coordinates do not even resolve in this
	/// plan's tables. Rejecting either is the point of binding plan, projection and
	/// context in one value — a foreign configuration must never receive confidently
	/// wrong evidence. Reachable only when the capability is `Available`: absent
	/// and defective artifacts answer with the artifact-side fact first (see the
	/// ranking documented at [`LoadedArtifact::explain`]), so a deployment-side
	/// answer is never shadowed by a caller-side one.
	ForeignContext,
}

impl core::fmt::Display for ExplainBlocked {
	fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		match self {
			Self::Absent => write!(formatter, "no diagnostic capability is deployed"),
			Self::Invalid(defect) => write!(formatter, "diagnostic capability unavailable: {defect}"),
			Self::ForeignContext => {
				write!(formatter, "failure context was not produced by executing this artifact's plan")
			}
		}
	}
}

impl core::error::Error for ExplainBlocked {}

/// Why an authored-source excerpt could not be rendered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExcerptError {
	/// No diagnostic capability is deployed, so no authored spans exist to render.
	Absent,
	/// A capability is deployed but cannot be served for this plan; the same typed
	/// defect the explain channel reports.
	Invalid(ProjectionDefect),
	/// The supplied text is **not** the authored source snapshot this sidecar was
	/// derived from: its content digest differs from the projection's header value.
	///
	/// The rejection this exists for: plan-payload identity cannot save an excerpt
	/// renderer, because the plan binds executable topology only — two sources with
	/// identical topology lower to one plan digest with spans that index *different*
	/// texts, and slice-valid UTF-8 boundaries say nothing about which text they are
	/// valid in. Checking the source digest at the render site keeps authored-source
	/// identity at its authoritative origin instead of pretending the plan carries it.
	SourceMismatch,
}

impl core::fmt::Display for ExcerptError {
	fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		match self {
			Self::Absent => write!(formatter, "no diagnostic capability is deployed"),
			Self::Invalid(defect) => write!(formatter, "diagnostic capability unavailable: {defect}"),
			Self::SourceMismatch => {
				write!(formatter, "supplied text is not the authored source snapshot of this sidecar")
			}
		}
	}
}

impl core::error::Error for ExcerptError {}

impl LoadedArtifact {
	/// Decodes an artifact into the validated plan plus its typed diagnostic capability.
	///
	/// The digest and pairing checks run against the bytes this loader actually decoded —
	/// recomputing from a re-encoded plan would compare a *canonical* form against itself
	/// and miss a producer that wrote different bytes than a later `to_bytes` would emit.
	/// A defective capability never fails this load; only a malformed envelope or PLAN
	/// does (see [`RuntimePlan::from_bytes`] for the strict no-sections loader).
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, crate::recognizer::ArtifactError> {
		let (plan, plan_digest, projection) = RuntimePlan::from_bytes_with_projection(bytes)?;
		Ok(Self { plan: crate::recognizer::ValidatedPlan::from_decoded(plan), plan_digest, projection })
	}

	/// Borrows the validated plan; recognition through it never consults the capability.
	pub fn plan(&self) -> &crate::recognizer::ValidatedPlan { &self.plan }

	/// Digest of the exact serialized plan payload this artifact was decoded from.
	pub fn plan_digest(&self) -> ArtifactDigest { self.plan_digest }

	/// The typed capability answer, independent of whether recognition succeeded.
	pub fn projection(&self) -> &ProjectionCapability { &self.projection }

	/// Renders the authored grammar text one evidence span points into, refusing any
	/// text that is not the sidecar's own source snapshot.
	///
	/// Grammar authors read excerpts ("this `S` comes from `(S X)*`"), so rendering is
	/// the one place authored *source* identity must be enforced — the plan digest
	/// cannot do this job ([`ExcerptError::SourceMismatch`] explains why), and offset
	/// arithmetic on an unchecked text produces confidently wrong quotations. Digest
	/// equality pins byte-identical content, and the generator derived spans from that
	/// same text, so boundary validity inside it holds by construction; the checked
	/// slice below is belt-and-braces against a hand-crafted sidecar pairing a real
	/// digest with spans outside the text, reported as the same typed refusal rather
	/// than a panic. Limit: content identity, not location — the same source text at
	/// a different path is the same snapshot, by design.
	pub fn authored_excerpt<'a>(
		&self,
		source: &'a str,
		span: GrammarSpan,
	) -> Result<&'a str, ExcerptError> {
		let projection = match &self.projection {
			ProjectionCapability::Available(projection) => projection,
			ProjectionCapability::Absent => return Err(ExcerptError::Absent),
			ProjectionCapability::Invalid(defect) => return Err(ExcerptError::Invalid(defect.clone())),
		};
		if content_digest(source.as_bytes()) != projection.source_digest {
			return Err(ExcerptError::SourceMismatch);
		}
		source.get(span.start as usize..span.end as usize).ok_or(ExcerptError::SourceMismatch)
	}

	/// Explains a captured failure through the bound plan and verified capability.
	///
	/// The only supported explanation entry point, and pairing works by construction,
	/// not by inference: the plan and projection are already inside `self`, and the
	/// context arrives carrying the payload identity of the plan whose execution
	/// produced it — the executor stamps it at capture. A context from any other plan
	/// is refused ([`ExplainBlocked::ForeignContext`]) even when both plans share
	/// identical coordinate ranges and terminal vocabulary, because domain agreement
	/// describes number compatibility, not origin. Absent or defective capabilities
	/// are typed refusals, never answers invented from a mismatched table; the caller
	/// still holds the plain expected set on the context itself, which needs no
	/// capability.
	///
	/// Refusal precedence is a deliberate ranking, because a caller holding two
	/// faults at once can only be told one thing, and the ranking answers with the
	/// fact the caller cannot recover elsewhere: **capability defect first** — a
	/// corrupt or mispaired sidecar blocks *every* context, so masking it behind a
	/// context-specific complaint would hide a deployment fault from exactly the
	/// consumer trying to fix the deployment; **then capability absence** — a
	/// recognition-only deployment is an artifact-side fact that must be reported
	/// even to a caller holding the wrong context, because the context's
	/// foreignness is the caller's own finding while "this artifact carries no
	/// evidence channel at all" is knowable only from the artifact; **then capture
	/// identity** — the executor-stamped payload digest, identity by construction;
	/// **then domain revalidation** — the nonsense filter, defense in depth only.
	/// Both artifact-side states remain visible through the `projection()` accessor
	/// regardless of context, so no ranking hides them. Pinned by
	/// `an_invalid_capability_outranks_provenance_in_refusals` and
	/// `a_recognition_only_artifact_answers_absence_even_to_a_foreign_context`.
	pub fn explain(&self, context: &FailureContext) -> Result<Diagnostic, ExplainBlocked> {
		let plan = self.plan.as_plan();
		// Artifact-side states answer first, in the documented order: a defect
		// blocks every context, and absence — whether this deployment carries an
		// evidence channel at all — must be reported even to a caller holding the
		// wrong context, because the context's foreignness is the caller's own
		// finding while "there is no evidence channel here at all" is knowable only
		// from the artifact.
		let projection = match &self.projection {
			ProjectionCapability::Invalid(defect) => {
				return Err(ExplainBlocked::Invalid(defect.clone()));
			}
			ProjectionCapability::Absent => return Err(ExplainBlocked::Absent),
			ProjectionCapability::Available(projection) => projection,
		}; // Identity next, and it is identity *by construction*: the executor that ran
		// this plan's payload stamped `context.bound` at capture, so a mismatch means
		// the context provably came from executing something else — no coordinate or
		// vocabulary agreement with this plan can substitute for having run it.
		if context.bound != self.plan_digest {
			return Err(ExplainBlocked::ForeignContext);
		}
		// Domain validity last, as a nonsense filter only. It proves the coordinates
		// address tables this plan actually has; it establishes nothing about origin —
		// distinct plans can share a coordinate domain and a terminal vocabulary — so
		// it is defense in depth against a mis-stamped context reaching this call from
		// within the crate, not the authentication step.
		if !context.resolvable_in(plan) {
			return Err(ExplainBlocked::ForeignContext);
		}
		Ok(explain(projection, plan, context))
	}
}

/// Derived authored evidence keyed by executable grammar-edge coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticProjection {
	pub format_version: u16,
	/// Digest of the exact serialized plan payload this projection was compiled against.
	pub plan_digest: ArtifactDigest,
	/// Identity of the **authored grammar source** the records were derived from —
	/// [`content_digest`] over the exact source text the lowering consumed.
	///
	/// This is a second, independent axis from `plan_digest`, and the distinction is
	/// load-bearing: the plan payload binds executable topology only, so two authored
	/// sources that differ anywhere *outside* the topology (a comment, whitespace, a
	/// reworded unrelated rule) lower to one identical plan digest while their record
	/// spans point into different texts. Rendering a grammar excerpt from a
	/// caller-supplied text is therefore governed by this field, never by the plan
	/// digest ([`LoadedArtifact::authored_excerpt`]); `verify_against` deliberately
	/// does **not** check it, because a plan cannot attest to its source. Honest
	/// limit: the digest identifies *content*, not location — the same text at two
	/// paths is one snapshot.
	pub source_digest: ArtifactDigest,
	pub coordinates: CoordinateFrame,
	/// Non-decreasing by `edge`; several authored relations may be recorded for one
	/// edge, which is the normal output for converged positions.
	pub entries: Vec<ProjectionEntry>,
}

impl DiagnosticProjection {
	/// Verifies the identity binding to a specific plan before any evidence is used.
	///
	/// Both checks are required: the digest detects a plan that differs in any byte
	/// (including one whose coordinate counts coincidentally match), while the counts
	/// give a targeted diagnostic and bound entry-ordinal validation even if a future
	/// producer chose to carry a weaker identity.
	pub fn verify_against(
		&self,
		plan: &RuntimePlan,
		plan_digest: ArtifactDigest,
	) -> Result<(), ProjectionMismatch> {
		if self.format_version != PROJECTION_FORMAT_VERSION {
			return Err(ProjectionMismatch::Version {
				expected: PROJECTION_FORMAT_VERSION,
				found: self.format_version,
			});
		}
		if self.plan_digest != plan_digest {
			return Err(ProjectionMismatch::Digest { expected: plan_digest, found: self.plan_digest });
		}
		// `source_digest` is deliberately *not* verified here: the plan cannot attest to
		// the text it was generated from (identical topology, different sources), so a
		// plan-vs-source comparison would be a category error. It is checked at its own
		// authoritative use site — excerpt rendering against a candidate source text.
		let frame = CoordinateFrame::of_plan(plan);
		if frame != self.coordinates {
			let plan_frame = [
				("node", frame.node_count, self.coordinates.node_count),
				("edge", frame.edge_count, self.coordinates.edge_count),
				("state", frame.state_count, self.coordinates.state_count),
				("terminal", frame.terminal_count, self.coordinates.terminal_count),
				("rule", frame.rule_count, self.coordinates.rule_count),
			];
			for (coordinate, plan, projection) in plan_frame {
				if plan != projection {
					return Err(ProjectionMismatch::Coordinate { coordinate, plan, projection });
				}
			}
		}
		// Ordering and range are structural invariants checked here rather than assumed by
		// the lookup: a misordered or out-of-range table would silently resolve an
		// expectation to the wrong authored position, which is exactly the confidently-wrong
		// answer this module exists to prevent. Order is *non-decreasing*: one edge may
		// legitimately carry several authored relation records (converged positions).
		if self.entries.windows(2).any(|pair| pair[0].edge > pair[1].edge) {
			return Err(ProjectionMismatch::Malformed(SidecarError::EntryOrder));
		}
		if let Some(entry) = self.entries.iter().find(|entry| entry.edge >= self.coordinates.edge_count)
		{
			return Err(ProjectionMismatch::Malformed(SidecarError::EdgeOutOfRange {
				edge: entry.edge,
				edge_count: self.coordinates.edge_count,
			}));
		}
		Ok(())
	}

	/// All authored relation records for one grammar-edge coordinate, in emission order.
	///
	/// The table is sorted non-decreasing by `edge`, so the records naming one edge are
	/// contiguous; two partitioning searches bound the range without scanning the table.
	/// An edge no author justified yields the empty slice — the evaluator reports that
	/// as unavailability, it never upgrades it.
	pub fn entries_for(&self, edge: u32) -> &[ProjectionEntry] {
		let start = self.entries.partition_point(|entry| entry.edge < edge);
		&self.entries[start..self.entries.partition_point(|entry| entry.edge <= edge)]
	}

	/// Encodes the projection payload (without the section header).
	pub fn to_payload_bytes(&self) -> Result<Vec<u8>, SidecarError> {
		let mut writer = Writer(Vec::new());
		writer.u16(self.format_version);
		writer.0.extend_from_slice(&self.plan_digest.0);
		writer.0.extend_from_slice(&self.source_digest.0);
		writer.u32(self.coordinates.node_count);
		writer.u32(self.coordinates.edge_count);
		writer.u32(self.coordinates.state_count);
		writer.u32(self.coordinates.terminal_count);
		writer.u32(self.coordinates.rule_count);
		writer.count(self.entries.len()).map_err(|_| SidecarError::TooLarge)?;
		for entry in &self.entries {
			writer.u32(entry.edge);
			writer.u8(entry.relation.wire_tag());
			writer.u8(match entry.grade {
				EvidenceGrade::Exact => 0,
				EvidenceGrade::Approximate => 1,
			});
			writer.u32(entry.grammar_span.start);
			writer.u32(entry.grammar_span.end);
		}
		Ok(writer.0)
	}

	/// Decodes a projection payload, enforcing bounds and the sorted-entry invariant.
	pub fn from_payload(bytes: &[u8]) -> Result<Self, SidecarError> {
		let mut reader = Reader { bytes, pos: 0, allocated_bytes: 0 };
		let format_version = reader.u16().map_err(|_| SidecarError::Truncated)?;
		// The version gate runs before anything else is interpreted: a v1 record has a
		// different entry layout (embedded strings), and decoding it "far enough to
		// report a mismatch" would build a plausible-but-shifted entry table first.
		if format_version != PROJECTION_FORMAT_VERSION {
			return Err(SidecarError::UnsupportedVersion(format_version));
		}
		let digest_bytes = reader.take(8).map_err(|_| SidecarError::Truncated)?;
		let mut digest = [0u8; 8];
		digest.copy_from_slice(digest_bytes);
		// Source-snapshot identity rides in the header right beside the plan identity:
		// two axes, adjacent by layout, never checked against each other.
		let source_bytes = reader.take(8).map_err(|_| SidecarError::Truncated)?;
		let mut source_digest = [0u8; 8];
		source_digest.copy_from_slice(source_bytes);
		let node_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let edge_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let state_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let terminal_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let rule_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let count = reader.count().map_err(|_| SidecarError::TooLarge)?;
		// Each v2 record is exactly 14 bytes (u32 edge, u8 relation, u8 grade, two u32
		// span bounds), so the remaining payload bounds how many can exist: a count
		// claiming more records than bytes remain is rejected as truncated here, before
		// the loop allocates or iterates. Unlike v1 — whose variable-width records could
		// only be charged against the global allocation budget — this check runs against
		// the payload actually present, so a hostile count can never drive work
		// proportional to itself. (The v1 figure "24" that survives in old comments was
		// a charge budget, not a record size: v1 records were 19 + owner + symbol bytes;
		// v2 records are exactly 14.)
		if count > (bytes.len().saturating_sub(reader.pos)) / 14 {
			return Err(SidecarError::Truncated);
		}
		let mut entries = Vec::new();
		let mut previous: Option<u32> = None;
		for _ in 0..count {
			let edge = reader.u32().map_err(|_| SidecarError::Truncated)?;
			if previous.is_some_and(|previous| edge < previous) {
				return Err(SidecarError::EntryOrder);
			}
			previous = Some(edge);
			let relation =
				RelationKind::from_wire_tag(reader.u8().map_err(|_| SidecarError::Truncated)?)?;
			let grade = match reader.u8().map_err(|_| SidecarError::Truncated)? {
				0 => EvidenceGrade::Exact,
				1 => EvidenceGrade::Approximate,
				tag => return Err(SidecarError::UnknownGrade(tag)),
			};
			let start = reader.u32().map_err(|_| SidecarError::Truncated)?;
			let end = reader.u32().map_err(|_| SidecarError::Truncated)?;
			if end < start {
				return Err(SidecarError::InvalidSpan { start, end });
			}
			entries.push(ProjectionEntry {
				edge,
				relation,
				grade,
				grammar_span: GrammarSpan { start, end },
			});
		}
		if reader.pos != bytes.len() {
			return Err(SidecarError::TrailingBytes);
		}
		Ok(Self {
			format_version,
			plan_digest: ArtifactDigest(digest),
			source_digest: ArtifactDigest(source_digest),
			coordinates: CoordinateFrame {
				node_count,
				edge_count,
				state_count,
				terminal_count,
				rule_count,
			},
			entries,
		})
	}
}

/// Resolves authored evidence for a captured failure against a verified projection.
///
/// Private: the public surface is [`LoadedArtifact::explain`], which binds the plan, the
/// verified projection and a context validated against that plan. A free public function
/// over three independently supplied objects could pair one artifact's sidecar with
/// another artifact's plan and a third artifact's context, producing confidently wrong
/// explanations no loader could prevent.
///
/// Algorithm (all inputs are already dynamic, so eliminated alternatives cannot appear):
/// 1. Group the failing frame's surviving candidates by node — a candidate group is one
///    authored continuation the parser still considers viable.
/// 2. For each group, collect the atoms it can consume: terminals with a candidate flow
///    from that node in the failing state, plus end-of-input when the group carries it
///    in its dynamic rho.
/// 3. `Mandatory` iff one atom is present in every group and some group admits only
///    that atom. Otherwise `OneOf` over the union. This intersection rule is the proven
///    condition: a group admitting only `x` means no surviving alternative escapes `x`.
/// 4. Evidence per atom separates coverage from correspondence over **all**
///    supporting edge coordinates: `Grounded` requires full coverage *and* unanimous
///    agreement on relation, span and grade; agreement with silent edges in the
///    support set is `PartiallyCovered` with the gap counted; divergence is
///    `Contested` with every distinct pointer; total silence leaves the atom
///    `Unavailable` while it stays expected. Absence degrades, agreement alone does
///    not ground, and the evaluator never merges partial agreement into a label no
///    author wrote.
pub(in crate::recognizer) fn explain(
	projection: &DiagnosticProjection,
	plan: &RuntimePlan,
	context: &FailureContext,
) -> Diagnostic {
	// The boundary's row-admitted atoms: the failing state's action row, the very
	// set the executor's dispatch admits at this coordinate
	// (`FailureContext::static_row`). Admission, not consumption — the probe is the
	// consumability surface.
	let expected = context.static_row(plan);
	// Raw facts only, one row per (candidate group, expected atom) — no intersection,
	// no promotion, no fallback phrasing, and no pre-filter that could hide a row:
	// `evidence_for` classifies silence itself, so an atom with no live authored edge
	// for a group still appears with `Unavailable` support. Expectations never depend
	// on the sidecar: removing it changes evidence rows' support, never `expected`.
	// Groups keep their own coordinates because support is per-group and merging
	// groups would be the deleted inference wearing a different hat.
	//
	// Two authorities, deliberately distinct so neither looks redundant with the
	// other: `expected` answers boundary row admission through the action row, while
	// the support classification inside `evidence_for` answers authored-edge liveness
	// through the flow relation, which enumerates only direct transitions of closure
	// items. Attribution is therefore exact at direct-continuation boundaries and
	// partial — reported as `PartiallyCovered` or `Unavailable`, never as an invented
	// pointer — at boundaries whose continuation passes through a reduction.
	let mut evidence: Vec<ExpectationEvidence> = Vec::new();
	for candidate in &context.candidates {
		for atom in &expected {
			let mut entry = evidence_for(projection, plan, context.state_id, candidate.node, atom);
			entry.group_node = candidate.node;
			evidence.push(entry);
		}
	}
	Diagnostic { expected, evidence }
}

/// Authored support for one (candidate group, atom) pair.
///
/// Every supporting edge is consulted, not just the first found: an atom may be
/// reachable through several runtime edges (the same authored construct at different
/// positions), and reporting one of them silently overstates both the evidence's
/// uniqueness and its reach. The lookup is a linear scan over the grammar edges
/// because `grammar.edges` is grouped by source node in the graph's canonical
/// per-node `(symbol, target)` order — a node's edges are adjacent, but the array
/// is not ordered by symbol as a whole, so there is no seek key to binary-search —
/// and building a per-failure index would cost more than the scan for any artifact
/// this slice targets. Failure paths are rare and bounded by grammar size, so this
/// is deliberate, not an oversight.
fn evidence_for(
	projection: &DiagnosticProjection,
	plan: &RuntimePlan,
	state: u32,
	node: u32,
	atom: &RuntimeLookahead,
) -> ExpectationEvidence {
	let symbol = match atom {
		RuntimeLookahead::Terminal(name) => RuntimeSymbol::Terminal(name.clone()),
		// End-of-input is not an authored symbol: it names no grammar edge, so its
		// support is deliberately unavailable rather than borrowed from an unrelated
		// position. A consumer still sees it in `expected`. An authored terminal
		// literally spelled "EOF" is a different atom (`Terminal("EOF")`), resolves
		// through the normal edge lookup, and must never be conflated with this arm.
		RuntimeLookahead::EndOfInput => {
			return ExpectationEvidence {
				group_node: node,
				atom: atom.clone(),
				support: EvidenceSupport::Unavailable,
			};
		}
	};
	let mut pointers: Vec<AuthoredPointer> = Vec::new();
	// Two counters, never merged: `edges_supporting` is every live edge that could
	// carry this atom for this group; `edges_covered` is the subset with authored
	// records. Collapsing them — counting only covered edges, or ignoring silence —
	// would turn the coverage question into a correspondence answer, which is the
	// exact unsoundness this split exists to prevent.
	let mut edges_supporting = 0u32;
	let mut edges_covered = 0u32;
	for (ordinal, edge) in plan.grammar.edges.iter().enumerate() {
		if edge.from != node || edge.symbol != symbol {
			continue;
		}
		if !plan.candidate_flows.iter().any(|flow| {
			flow.state == state
				&& flow.source_node == node
				&& flow.symbol == symbol
				&& flow.target_node == edge.to
		}) {
			continue;
		}
		edges_supporting += 1;
		let records = projection.entries_for(ordinal as u32);
		if records.is_empty() {
			// Absence on a live edge neither disqualifies the edge — the atom stays
			// expected — nor pretends to attest: it counts toward the support total,
			// never toward coverage.
			continue;
		}
		edges_covered += 1;
		let (owner, edge_symbol) =
			plan.edge_description(ordinal as u32).expect("ordinal came from grammar.edges itself");
		let spelled = match edge_symbol {
			RuntimeSymbol::Terminal(name) => name.clone(),
			// A nonterminal edge cannot support a terminal atom (the symbol equality
			// above filtered it out); this arm only keeps the phrasing total.
			RuntimeSymbol::Nonterminal(rule) => plan.grammar.rules[*rule as usize].name.clone(),
		};
		for record in records {
			let pointer = AuthoredPointer {
				edge: record.edge,
				owner: owner.to_owned(),
				symbol: spelled.clone(),
				relation: record.relation,
				grade: record.grade,
				grammar_span: record.grammar_span,
			};
			if !pointers.contains(&pointer) {
				pointers.push(pointer);
			}
		}
	}
	if pointers.is_empty() {
		return ExpectationEvidence {
			group_node: node,
			atom: atom.clone(),
			support: EvidenceSupport::Unavailable,
		};
	}
	// Compare every recorded pointer on the authored facts — relation kind, authored
	// span, generator grade. Agreement among records is a correspondence verdict;
	// grounding additionally demands the coverage verdict (every supporting edge
	// recorded), because agreement among the attested edges says nothing about the
	// origins of the silent ones. Divergence reports all distinct pointers as
	// contested; there is no answer that merges partial agreement — v1's collapse to
	// a shared `Other` label invented a relation no author wrote, and picking the
	// first record invented uniqueness. When the recorded pointers agree, all
	// supporting edges share the same from-node and symbol (the scan filtered them),
	// so the phrased owner and spelling match across every pointer kept or dropped.
	let agree = pointers.iter().all(|pointer| {
		pointer.relation == pointers[0].relation
			&& pointer.grammar_span == pointers[0].grammar_span
			&& pointer.grade == pointers[0].grade
	});
	let support = if !agree {
		EvidenceSupport::Contested { pointers, edges_supporting }
	} else if edges_covered == edges_supporting {
		EvidenceSupport::Grounded {
			pointer: Box::new(pointers.swap_remove(0)),
			support_count: edges_supporting,
		}
	} else {
		EvidenceSupport::PartiallyCovered {
			pointer: Box::new(pointers.swap_remove(0)),
			edges_covered,
			edges_supporting,
		}
	};
	ExpectationEvidence { group_node: node, atom: atom.clone(), support }
}

/// Encodes a plan and its optional projection as one `PYGRUN` envelope.
///
/// The projection's `plan_digest` must already match the plan being encoded, so a
/// mismatched pairing cannot even be produced by a correct producer; the runtime repeats
/// the check at load time because artifacts travel between processes. Both sides derive
/// the digest through the codec's own framing (`frame_envelope`, crate-internal), never by reslicing
/// the envelope at hard-coded offsets.
pub fn encode_artifact(
	plan: &RuntimePlan,
	projection: Option<&DiagnosticProjection>,
) -> Result<Vec<u8>, crate::recognizer::ArtifactError> {
	let mut bytes = plan.to_bytes()?;
	let Some(projection) = projection else { return Ok(bytes) };
	let payload = projection.to_payload_bytes().map_err(|_| {
		crate::recognizer::ArtifactError::ProducerRejected(
			"diagnostic projection rejected its own payload encoding",
		)
	})?;
	let (_, _, digest) = crate::recognizer::frame_envelope(&bytes)?;
	if projection.plan_digest != digest {
		// A producer holding a sidecar compiled against a different plan than the one
		// handed in: caught before emission, reported as the producer self-check it
		// is — not as a length complaint about bytes nobody transported.
		return Err(crate::recognizer::ArtifactError::ProducerRejected(
			"projection plan_digest does not match the plan being encoded",
		));
	}
	let section_len =
		8usize.checked_add(payload.len()).ok_or(crate::recognizer::ArtifactError::TooLarge)?;
	if bytes.len().checked_add(section_len).ok_or(crate::recognizer::ArtifactError::TooLarge)?
		> crate::recognizer::MAX_ARTIFACT_BYTES
	{
		return Err(crate::recognizer::ArtifactError::TooLarge);
	}
	bytes.extend_from_slice(&crate::recognizer::SECTION_DIAGNOSTIC_PROJECTION_V2.to_le_bytes());
	bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
	bytes.extend_from_slice(&payload);
	Ok(bytes)
}

/// Content identity of arbitrary bytes, in the same domain as plan and projection
/// payload digests (FNV-1a 64 over the exact byte sequence).
///
/// The one non-plan identity that needs a name: the projection header carries the
/// digest of the *authored grammar source* its records were derived from, and an
/// excerpt consumer hashes a candidate source text with this same function to ask
/// whether it is that snapshot. One hash implementation means producer and consumer
/// agree by construction. Standing matches the payload digests: content identity for
/// cooperating processes, not cryptography.
pub fn content_digest(bytes: &[u8]) -> ArtifactDigest { section_digest(bytes) }

/// Computes the exact plan-payload digest a projection must carry for this plan.
///
/// This is the producer-side twin of the load-time check: a generator stamps a
/// [`DiagnosticProjection`] before encoding, and both sides derive the same value from
/// the same serialized payload bytes, produced by the codec's own payload serialization.
/// Exposed publicly because the projection compiler lives in the generator crate, which
/// must not duplicate the FNV machinery or the envelope header layout.
pub fn plan_digest(plan: &RuntimePlan) -> Result<ArtifactDigest, crate::recognizer::ArtifactError> {
	Ok(section_digest(&plan.plan_payload_bytes()?))
}

/// Classifies the bytes that follow a validly framed PLAN payload into the typed
/// diagnostic capability for the given plan.
///
/// Total by construction: every outcome except a malformed *envelope* (rejected earlier,
/// by [`frame_envelope`]) is a capability answer, so a corrupt or foreign section can
/// never deny the independently validated plan beside it, and corruption is reported as
/// corruption rather than downgraded to absence. The projection payload is decoded
/// through its declared slice only and must consume it entirely; the projection budget is
/// a second, independent allocation bound because the retained objects are distinct from
/// the plan's (entry records and their text versus the plan tables), so a hostile
/// section cannot exhaust the plan's budget nor vice versa, while each stays capped.
pub(in crate::recognizer) fn classify_projection_section(
	tail: &[u8],
	plan: &RuntimePlan,
	plan_digest: ArtifactDigest,
) -> ProjectionCapability {
	if tail.is_empty() {
		return ProjectionCapability::Absent;
	}
	let mut reader = Reader { bytes: tail, pos: 0, allocated_bytes: 0 };
	let Ok(identity) = reader.u32() else {
		// Fewer than four bytes: too short to be any section header at all.
		return ProjectionCapability::Invalid(ProjectionDefect::Malformed(SidecarError::Truncated));
	};
	if identity == crate::recognizer::SECTION_DIAGNOSTIC_PROJECTION {
		// The v1 section identity, deliberately named rather than parsed: v1 records
		// embed strings in a layout v2 shares nothing with, and a decode that got
		// "far enough to complain" would first invent a plausible garbage table.
		return ProjectionCapability::Invalid(ProjectionDefect::LegacyProjectionVersion);
	}
	if identity != crate::recognizer::SECTION_DIAGNOSTIC_PROJECTION_V2 {
		return ProjectionCapability::Invalid(ProjectionDefect::UnrecognizedSection { identity });
	}
	let Ok(declared) = reader.u32() else {
		return ProjectionCapability::Invalid(ProjectionDefect::Malformed(SidecarError::Truncated));
	};
	// The declared section length bounds the decoded slice; over-running the remaining
	// bytes is malformed capability data, never a silently truncated one.
	let Some(payload) = tail.get(reader.pos..reader.pos.saturating_add(declared as usize)) else {
		return ProjectionCapability::Invalid(ProjectionDefect::Malformed(SidecarError::Truncated));
	};
	let projection = match DiagnosticProjection::from_payload(payload) {
		Ok(projection) => projection,
		Err(error) => {
			return ProjectionCapability::Invalid(ProjectionDefect::Malformed(error));
		}
	};
	let section_end = reader.pos + payload.len();
	if section_end != tail.len() {
		return ProjectionCapability::Invalid(ProjectionDefect::TrailingBytes);
	}
	match projection.verify_against(plan, plan_digest) {
		Ok(()) => ProjectionCapability::Available(Box::new(projection)),
		Err(mismatch) => ProjectionCapability::Invalid(ProjectionDefect::Mismatch(mismatch)),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::recognizer::{
		FailureCandidate, RuntimeCandidate, RuntimeClosureRecipe, RuntimeDispatch, RuntimeEdge,
		RuntimeGrammar, RuntimeInitialSet, RuntimeLookahead, RuntimeNode, RuntimePlan,
		RuntimeReduction, RuntimeRule, RuntimeState, RuntimeSymbol, ValidatedPlan,
	};

	/// Two-state fixture shaped like the tail of `Object = "{" Members? "}"` with
	/// `Members = Member ("," Member)*`: in state 1 a `,` continues the list, a `}`
	/// closes the enclosing object, and end-of-input is actionable in the row only for
	/// candidates whose dynamic rho admits it.
	///
	/// Nodes carry distinct continuation capability on purpose: node 0 sees both `,` and
	/// `}`, node 1 only `,`, node 2 only `}`. That is what makes candidate-group
	/// intersection observable without needing the executor.
	fn separator_plan() -> RuntimePlan {
		let comma = RuntimeSymbol::Terminal(",".into());
		let brace = RuntimeSymbol::Terminal("}".into());
		let plan = RuntimePlan {
			grammar: RuntimeGrammar {
				rules: vec![RuntimeRule { name: "Value".into(), entry_node: 0 }],
				nodes: (0..3).map(|_| RuntimeNode { rule: 0, reducible: false }).collect(),
				edges: vec![
					RuntimeEdge { from: 0, symbol: comma.clone(), to: 1 },
					RuntimeEdge { from: 0, symbol: brace.clone(), to: 2 },
					RuntimeEdge { from: 1, symbol: comma.clone(), to: 1 },
					RuntimeEdge { from: 2, symbol: brace.clone(), to: 2 },
					// A second authored `,` position reaching the same executable
					// coordinate from node 0: the fixture's divergence witness.
					RuntimeEdge { from: 0, symbol: comma.clone(), to: 2 },
				],
				axiom_rule: 0,
			},
			start_state: 0,
			states: (0..2)
				.map(|state| RuntimeState {
					id: state,
					candidates: vec![RuntimeCandidate {
						node: 0,
						lookahead: vec![
							RuntimeLookahead::Terminal(",".into()),
							RuntimeLookahead::Terminal("}".into()),
							RuntimeLookahead::EndOfInput,
						],
					}],
					base_nodes: vec![],
				})
				.collect(),
			transitions: vec![],
			dispatch: RuntimeDispatch {
				terminals: vec![",".into(), "}".into()],
				nonterminals: vec![],
				// Terminal columns shift into state 1; the dedicated EOF column reduces.
				action_codes: vec![2, 2, 3, 2, 2, 3],
				terminal_targets: vec![2, 2, 2, 2],
				nonterminal_targets: vec![],
				reductions: vec![RuntimeReduction {
					node: 1,
					initial: false,
					lhs_rule: 0,
					dispatch_id: None,
					flow_id: None,
				}],
			},
			initial_terminals: (0..3)
				.map(|node| RuntimeInitialSet {
					node,
					terminals: vec![",".into(), "}".into()],
					nullable: false,
				})
				.collect(),
			candidate_flows: vec![
				crate::recognizer::RuntimeCandidateFlow {
					state: 0,
					symbol: comma.clone(),
					source_node: 0,
					target_node: 1,
				},
				crate::recognizer::RuntimeCandidateFlow {
					state: 1,
					symbol: comma.clone(),
					source_node: 0,
					target_node: 1,
				},
				crate::recognizer::RuntimeCandidateFlow {
					state: 1,
					symbol: comma.clone(),
					source_node: 0,
					target_node: 2,
				},
				crate::recognizer::RuntimeCandidateFlow {
					state: 1,
					symbol: comma.clone(),
					source_node: 1,
					target_node: 1,
				},
				crate::recognizer::RuntimeCandidateFlow {
					state: 1,
					symbol: brace.clone(),
					source_node: 0,
					target_node: 2,
				},
				crate::recognizer::RuntimeCandidateFlow {
					state: 1,
					symbol: brace.clone(),
					source_node: 2,
					target_node: 2,
				},
			],
			closure_recipes: Vec::<RuntimeClosureRecipe>::new(),
		};
		plan.validate().expect("fixture plan is structurally valid");
		plan
	}

	/// Failing configuration in state 1 over an out-of-vocabulary spelling.
	fn failing(candidates: Vec<(u32, Vec<RuntimeLookahead>)>) -> FailureContext {
		FailureContext {
			bound: ArtifactDigest([0; 8]),
			state_id: 1,
			observed: crate::recognizer::ObservedAtom::UnknownTerminal { spelling: Some("\"b\"".into()) },
			boundary_states: vec![1],
			candidates: candidates
				.into_iter()
				.map(|(node, rho)| FailureCandidate { node, rho })
				.collect(),
		}
	}

	fn entry(
		edge: u32,
		relation: RelationKind,
		grade: EvidenceGrade,
		grammar_span: GrammarSpan,
	) -> ProjectionEntry {
		ProjectionEntry { edge, relation, grade, grammar_span }
	}

	/// Authored records for the fixture's executable edges, in the v2 wire shape:
	/// edge ordinal plus relation/grade/span, no names — owner rule and symbol are
	/// phrased from the *plan* at presentation, never shipped here. Edges 0 and 2 are
	/// the two runtime positions of the same authored separator occurrence in
	/// `Members = Member ("," Member)*` and share relation and span; edges 1 and 3 are
	/// the two positions of the authored `"}"` in `Object = "{" Members? "}"`. Edge 4
	/// is a distinct authored position supporting the same executable `,` coordinate
	/// from node 0 with a different relation and span — the divergence witness that
	/// forces the contested answer.
	fn separator_projection(plan_digest: ArtifactDigest) -> DiagnosticProjection {
		let plan = separator_plan();
		let list = GrammarSpan { start: 41, end: 44 };
		let object = GrammarSpan { start: 22, end: 34 };
		DiagnosticProjection {
			format_version: PROJECTION_FORMAT_VERSION,
			plan_digest,
			// Fixture placeholder: no companion text stands behind it, so any excerpt
			// attempt must refuse SourceMismatch. The excerpt tests replace this value
			// with the digest of a real source text.
			source_digest: content_digest(b""),
			coordinates: CoordinateFrame::of_plan(&plan),
			entries: vec![
				entry(0, RelationKind::RepeatLoop, EvidenceGrade::Exact, list),
				entry(1, RelationKind::SequenceBoundary, EvidenceGrade::Exact, object),
				entry(2, RelationKind::RepeatLoop, EvidenceGrade::Exact, list),
				entry(3, RelationKind::SequenceBoundary, EvidenceGrade::Exact, object),
				entry(4, RelationKind::AlternativeBranch, EvidenceGrade::Exact, object),
			],
		}
	}

	/// Appends a projection payload to an already-encoded plan envelope under the
	/// current (v2) section identity, the way a stale deployment or an older producer
	/// would. `encode_artifact` refuses mismatched pairs, so hand-assembly is the only
	/// way to produce the artifacts these tests need.
	fn append_projection(plan: &RuntimePlan, projection: &DiagnosticProjection) -> Vec<u8> {
		let mut bytes = plan.to_bytes().unwrap();
		let payload = projection.to_payload_bytes().unwrap();
		bytes.extend_from_slice(&crate::recognizer::SECTION_DIAGNOSTIC_PROJECTION_V2.to_le_bytes());
		bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
		bytes.extend_from_slice(&payload);
		bytes
	}

	fn loaded(plan: &RuntimePlan, projection: Option<&DiagnosticProjection>) -> LoadedArtifact {
		let bytes = encode_artifact(plan, projection).expect("artifact encodes");
		LoadedArtifact::from_bytes(&bytes).expect("artifact decodes")
	}

	fn digest_of(plan: &RuntimePlan) -> ArtifactDigest { loaded(plan, None).plan_digest }

	/// Binds a fixture context to `plan` by the same identity the executor would
	/// stamp: the loaded payload digest of that plan's artifact bytes.
	fn on(plan: &RuntimePlan, context: FailureContext) -> FailureContext {
		FailureContext { bound: digest_of(plan), ..context }
	}

	/// Builds a raw v2 payload for decoder-rejection tests, with any version field,
	/// any record count and any (edge, relation tag, grade tag, start, end) records.
	fn v2_payload(version: u16, count: u32, records: &[(u32, u8, u8, u32, u32)]) -> Vec<u8> {
		let frame = CoordinateFrame::of_plan(&separator_plan());
		let mut bytes = Vec::new();
		bytes.extend_from_slice(&version.to_le_bytes());
		bytes.extend_from_slice(&[0u8; 16]);
		for count in [
			frame.node_count,
			frame.edge_count,
			frame.state_count,
			frame.terminal_count,
			frame.rule_count,
		] {
			bytes.extend_from_slice(&count.to_le_bytes());
		}
		bytes.extend_from_slice(&count.to_le_bytes());
		for (edge, relation, grade, start, end) in records {
			bytes.extend_from_slice(&edge.to_le_bytes());
			bytes.push(*relation);
			bytes.push(*grade);
			bytes.extend_from_slice(&start.to_le_bytes());
			bytes.extend_from_slice(&end.to_le_bytes());
		}
		bytes
	}

	#[test]
	fn projection_payload_round_trips_byte_for_byte() {
		let projection = separator_projection(ArtifactDigest([7; 8]));
		let payload = projection.to_payload_bytes().unwrap();
		assert_eq!(DiagnosticProjection::from_payload(&payload).unwrap(), projection);
	}

	#[test]
	fn the_source_level_plan_digest_matches_the_loaded_payload_digest() {
		// Three source-level expressions of the payload identity, pinned against
		// one plan and its own loaded artifact: `plan_digest` (serialize-and-hash a
		// plan value — the producer's route), `ValidatedPlan::payload_digest` (the
		// validated plan's own re-derivation), and `LoadedArtifact::plan_digest`
		// (the load-side hash of the exact bytes decoded, the authority the
		// stamping and refusal decisions compare against). Equality here means a
		// divergence in framing, digest authority, or serialization form fails in
		// this test rather than silently splitting the identity domain producers
		// and consumers believe they share. `the_stamp_pins_the_decoded_payload_bytes_not_a_rederived_form`
		// remains the separate guard that the load-side value is computed over the
		// decoded bytes and not re-derived; deleting it is not covered by this
		// test.
		let plan = separator_plan();
		let projection = separator_projection(digest_of(&plan));
		let artifact = loaded(&plan, Some(&projection));
		let producer = plan_digest(&plan).expect("fixture plan serializes");
		let validated = artifact.plan().payload_digest();
		let loaded_side = artifact.plan_digest();
		assert_eq!(
			producer, loaded_side,
			"the producer's serialize-and-hash equals the load-side hash of decoded bytes"
		);
		assert_eq!(
			validated, loaded_side,
			"the validated plan's derivation equals the load-side hash of decoded bytes"
		);
	}

	#[test]
	fn expectations_stand_on_their_own_and_evidence_names_the_authored_relation() {
		// The executor's own next-atom facts, plus authored correspondence — with no
		// derived "requirement" asserted over either.
		let plan = separator_plan();
		let projection = separator_projection(digest_of(&plan));
		let context = failing(vec![
			(0, vec![RuntimeLookahead::Terminal(",".into()), RuntimeLookahead::Terminal("}".into())]),
			(1, vec![RuntimeLookahead::Terminal(",".into())]),
		]);
		let diagnostic = explain(&projection, &plan, &context);
		// `expected` is the failing row itself — three atoms, end-of-input included:
		// the executor would consume any of them at this boundary. Which of them each
		// surviving group continues to support is evidence, not expectation.
		assert_eq!(diagnostic.expected.len(), 3);
		assert!(diagnostic.expected.contains(&RuntimeLookahead::EndOfInput));
		// Group 1 admits `,` alone: a complete local next-atom result. That justifies
		// "expected `,`" — and nothing beyond it. The singleton is *not* promoted to a
		// global necessity: group 0 remains an alternative that admits `}` too.
		let sole = diagnostic
			.evidence
			.iter()
			.find(|e| e.group_node == 1 && e.atom == RuntimeLookahead::Terminal(",".into()))
			.expect("group 1 expects the separator");
		let EvidenceSupport::Grounded { pointer, support_count } = &sole.support else {
			panic!("the only supporting edge carries one agreeing record");
		};
		assert_eq!(*support_count, 1);
		assert_eq!(pointer.relation, RelationKind::RepeatLoop);
		assert_eq!(pointer.grammar_span, GrammarSpan { start: 41, end: 44 });
		// Names come from the plan's tables, not the wire — the record only carried an
		// edge ordinal, so no deployed sidecar can contradict the plan's own spellings.
		assert_eq!(pointer.owner, "Value");
		assert_eq!(pointer.symbol, ",");
		// The closing brace is attested as a sequence boundary, independently grounded.
		let closing = diagnostic
			.evidence
			.iter()
			.find(|e| e.group_node == 0 && e.atom == RuntimeLookahead::Terminal("}".into()))
			.expect("group 0 admits the closing brace");
		let EvidenceSupport::Grounded { pointer, .. } = &closing.support else {
			panic!("one live edge, one record: grounded");
		};
		assert_eq!(pointer.relation, RelationKind::SequenceBoundary);
	}

	#[test]
	fn candidate_groups_keep_their_own_evidence_and_are_never_merged_into_one_assertion() {
		let plan = separator_plan();
		let projection = separator_projection(digest_of(&plan));
		let context = failing(vec![
			(1, vec![RuntimeLookahead::Terminal(",".into())]),
			(2, vec![RuntimeLookahead::Terminal("}".into())]),
		]);
		let diagnostic = explain(&projection, &plan, &context);
		// Two viable groups with different sole atoms: each keeps its own evidence row.
		// The deleted obligation machinery would have had to *choose* between
		// asserting one requirement and phrasing a disjunction — an inference about
		// necessity neither group's locality supports. Reporting both rows plainly,
		// with their group coordinates, is the whole diagnostic.
		// One row per (group, boundary atom): two groups, three row atoms.
		let groups: Vec<u32> = diagnostic.evidence.iter().map(|e| e.group_node).collect();
		assert_eq!(groups, vec![1, 1, 1, 2, 2, 2]);
		let row = |group: u32, atom: &str| {
			diagnostic
				.evidence
				.iter()
				.find(|e| e.group_node == group && e.atom == RuntimeLookahead::Terminal(atom.to_string()))
				.unwrap_or_else(|| panic!("group {group} has a row for {atom}"))
		};
		// Each group's atom keeps its own grounded row — never merged, never promoted.
		assert!(matches!(row(1, ",").support, EvidenceSupport::Grounded { .. }));
		assert!(matches!(row(2, "}").support, EvidenceSupport::Grounded { .. }));
		// The other groups' atoms stay listed rows with honest silence, not vanished.
		assert!(matches!(row(1, "}").support, EvidenceSupport::Unavailable));
		assert!(matches!(row(2, ",").support, EvidenceSupport::Unavailable));
	}

	#[test]
	fn end_of_input_never_borrows_authored_evidence() {
		let plan = separator_plan();
		let projection = separator_projection(digest_of(&plan));
		let context = failing(vec![(
			0,
			vec![RuntimeLookahead::Terminal(",".into()), RuntimeLookahead::EndOfInput],
		)]);
		let diagnostic = explain(&projection, &plan, &context);
		// The row is actionable for end-of-input here, so it is consumable and expected.
		assert!(diagnostic.expected.contains(&RuntimeLookahead::EndOfInput));
		let eof = diagnostic
			.evidence
			.iter()
			.find(|e| e.atom == RuntimeLookahead::EndOfInput)
			.expect("end-of-input is an expectation with its own row");
		assert_eq!(eof.support, EvidenceSupport::Unavailable);
		// End-of-input names no authored edge and borrows no record; a terminal
		// *literally spelled* "EOF" is a different atom and resolves normally — the
		// control atom is a token-boundary concept, the spelling is data.
	}

	#[test]
	fn an_absent_projection_degrades_to_the_plain_expected_set() {
		let plan = separator_plan();
		let artifact = loaded(&plan, None);
		assert!(matches!(artifact.projection(), ProjectionCapability::Absent));
		let context = on(&plan, failing(vec![(1, vec![RuntimeLookahead::Terminal(",".into())])]));
		assert_eq!(artifact.explain(&context), Err(ExplainBlocked::Absent));
		// Expectations stay fully available without any sidecar: the boundary row is
		// the executor's own view, and it admits the separator.
		assert!(
			context.static_row(artifact.plan.as_plan()).contains(&RuntimeLookahead::Terminal(",".into()))
		);
	}

	#[test]
	fn a_recognition_only_artifact_answers_absence_even_to_a_foreign_context() {
		// The ranked pair on the absence side: a recognition-only artifact (no
		// section at all) examined with a context stamped for a *different* plan.
		// The artifact-side fact answers — the deployment has no evidence channel —
		// rather than the caller-side one, because absence is knowable only from the
		// artifact while a context's foreignness is the caller's own finding. The
		// same-plan absence test above cannot cover this: with an in-domain context
		// the two refusals are already distinguished, so only the combination
		// exercises the ranking.
		let plan = separator_plan();
		let artifact = loaded(&plan, None);
		assert!(matches!(artifact.projection(), ProjectionCapability::Absent));
		let mut foreign = separator_plan();
		foreign.grammar.rules[0].name.push('x');
		foreign.validate().expect("renamed fixture plan stays valid");
		let context = on(&foreign, failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]));
		assert_ne!(context.bound, artifact.plan_digest(), "the context is genuinely foreign");
		assert_eq!(
			artifact.explain(&context),
			Err(ExplainBlocked::Absent),
			"absence outranks foreignness so a recognition-only deployment is never misread as a pairing accident"
		);
	}

	#[test]
	fn a_stale_projection_is_a_typed_digest_mismatch_never_absence() {
		let plan = separator_plan();
		let stale = separator_projection(ArtifactDigest([0xa5; 8]));
		// Simulate a stale pairing the way it actually happens in deployment: an older
		// projection payload appended to a freshly encoded plan. `encode_artifact`
		// refuses to produce this, so the envelope is assembled by hand.
		let artifact = LoadedArtifact::from_bytes(&append_projection(&plan, &stale))
			.expect("the independently validated plan loads despite the stale sidecar");
		// The mismatch is the capability answer, not a load failure.
		assert!(matches!(
			artifact.projection(),
			ProjectionCapability::Invalid(ProjectionDefect::Mismatch(ProjectionMismatch::Digest { .. }))
		));
		let context = on(&plan, failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]));
		let Err(ExplainBlocked::Invalid(ProjectionDefect::Mismatch(ProjectionMismatch::Digest {
			expected,
			found,
		}))) = artifact.explain(&context)
		else {
			panic!("a projection compiled for a different plan must not explain this one");
		};
		assert_eq!(expected, artifact.plan_digest());
		assert_eq!(found, stale.plan_digest);
	}

	#[test]
	fn an_invalid_capability_outranks_provenance_in_refusals() {
		// The ranked pair, isolated: a *defective* artifact examined with a context
		// stamped for a *different* plan. The defect is reported, not the foreignness:
		// a broken sidecar blocks every context, so it is the fact that survives once
		// the caller fixes their pairing — masking it behind a context complaint would
		// hide the deployment fault from the one consumer trying to repair it.
		let plan = separator_plan();
		let mut foreign = separator_plan();
		foreign.grammar.rules[0].name.push('x');
		foreign.validate().expect("renamed fixture plan stays valid");
		let stale = separator_projection(ArtifactDigest([0xa5; 8]));
		let artifact = LoadedArtifact::from_bytes(&append_projection(&plan, &stale))
			.expect("the plan loads despite the stale sidecar");
		let context = on(&foreign, failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]));
		assert_ne!(context.bound, artifact.plan_digest(), "the context is genuinely foreign");
		assert!(matches!(
			artifact.explain(&context),
			Err(ExplainBlocked::Invalid(ProjectionDefect::Mismatch(ProjectionMismatch::Digest { .. })))
		));
	}

	#[test]
	fn a_rewritten_plan_is_detected_even_with_matching_declared_counts() {
		let plan = separator_plan();
		let digest = digest_of(&plan);
		let projection = separator_projection(digest);
		// Same coordinate counts, different plan bytes: the `}` column is dropped from
		// the row, so the projection's edge-0 evidence would be read against a
		// different plan.
		let mut rewritten = separator_plan();
		rewritten.states[1].candidates[0].lookahead.pop();
		let artifact = LoadedArtifact::from_bytes(&append_projection(&rewritten, &projection))
			.expect("the envelope itself is still well-formed");
		let context = on(&rewritten, failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]));
		assert!(matches!(
			artifact.explain(&context),
			Err(ExplainBlocked::Invalid(ProjectionDefect::Mismatch(ProjectionMismatch::Digest { .. })))
		));
	}

	#[test]
	fn every_coordinate_perturbation_names_its_coordinate() {
		// One assertion per coordinate axis, each perturbing exactly that field: the
		// v1 test rewrote *two* fields to make the digest check fire at all, which
		// proved ordering preference, not per-coordinate coverage. Each axis must be
		// individually detectable and individually named.
		let plan = separator_plan();
		type Perturbation = (&'static str, fn(&mut CoordinateFrame));
		let perturbations: [Perturbation; 5] = [
			("node", |frame| frame.node_count += 1),
			("edge", |frame| frame.edge_count += 1),
			("state", |frame| frame.state_count += 1),
			("terminal", |frame| frame.terminal_count += 1),
			("rule", |frame| frame.rule_count += 1),
		];
		for (coordinate, perturb) in perturbations {
			let mut projection = separator_projection(digest_of(&plan));
			perturb(&mut projection.coordinates);
			// The payload digest still matches; only this one axis is wrong.
			let artifact = LoadedArtifact::from_bytes(&append_projection(&plan, &projection))
				.expect("the envelope loads; the coordinate frame is a capability question");
			let plan_frame = CoordinateFrame::of_plan(&plan);
			let plan_value = match coordinate {
				"node" => plan_frame.node_count,
				"edge" => plan_frame.edge_count,
				"state" => plan_frame.state_count,
				"terminal" => plan_frame.terminal_count,
				"rule" => plan_frame.rule_count,
				_ => unreachable!(),
			};
			assert_eq!(
				artifact.projection(),
				&ProjectionCapability::Invalid(ProjectionDefect::Mismatch(
					ProjectionMismatch::Coordinate {
						coordinate,
						plan: plan_value,
						projection: plan_value + 1
					}
				)),
				"perturbing {coordinate} alone must be named as that coordinate"
			);
		}
	}

	#[test]
	fn unordered_entries_are_a_capability_defect_not_a_load_failure() {
		let plan = separator_plan();
		let mut projection = separator_projection(digest_of(&plan));
		projection.entries.reverse();
		let artifact = LoadedArtifact::from_bytes(&append_projection(&plan, &projection))
			.expect("a corrupt capability never denies the validated plan beside it");
		assert_eq!(
			artifact.projection(),
			&ProjectionCapability::Invalid(ProjectionDefect::Malformed(SidecarError::EntryOrder)),
			"a misordered table is reported as malformed evidence, before any entry is read"
		);
		assert!(matches!(
			projection.verify_against(&plan, digest_of(&plan)),
			Err(ProjectionMismatch::Malformed(SidecarError::EntryOrder))
		));
	}

	#[test]
	fn a_foreign_failure_context_is_refused_before_any_evidence_is_read() {
		let plan = separator_plan();
		let artifact = loaded(&plan, Some(&separator_projection(digest_of(&plan))));
		// A context stamped for a different payload is refused whatever its coordinates
		// claim — including a stale all-zero stamp that predates the provenance field.
		let context = failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]);
		assert_eq!(artifact.explain(&context), Err(ExplainBlocked::ForeignContext));
		// A correctly stamped context whose coordinates address tables this plan does
		// not have is refused by the domain filter (defense in depth against a
		// mis-stamped context delivered from inside the crate).
		let context = FailureContext { state_id: 99, ..on(&plan, failing(vec![])) };
		assert_eq!(artifact.explain(&context), Err(ExplainBlocked::ForeignContext));
	}

	#[test]
	fn a_domain_compatible_foreign_plan_is_refused_by_construction_identity() {
		// The named discriminator: two *distinct validated plans* whose coordinate
		// domains are fully compatible. Plan B is plan A with one rule renamed — the
		// frame (counts, terminal vocabulary) is untouched, so every coordinate of a
		// B-captured context resolves happily inside A. Only the payload stamp, which
		// travels by construction from the executor that ran, tells them apart.
		let plan_a = separator_plan();
		let mut plan_b = separator_plan();
		plan_b.grammar.rules[0].name.push('x');
		plan_b.validate().expect("renamed fixture plan stays structurally valid");
		assert!(
			plan_a.payload_digest().unwrap() != plan_b.payload_digest().unwrap(),
			"renaming a rule changes payload bytes, so payload identity moves with it"
		);
		let artifact_a = loaded(&plan_a, Some(&separator_projection(digest_of(&plan_a))));
		// Run a real failure capture against B: the executor stamps B's identity.
		let validated_b = crate::recognizer::ValidatedPlan::from_bytes(
			&encode_artifact(&plan_b, None).expect("artifact encodes"),
		)
		.expect("fixture plan validates");
		let mut tokens = crate::recognizer::tests::Tokens::new(&["%", "member"]);
		let outcome =
			crate::recognizer::driver::parse_with_failure_context(&validated_b, &mut tokens, None);
		let context = match outcome.failure {
			Some(context) => context,
			None => panic!("an out-of-vocabulary token must capture a failure"),
		};
		assert_eq!(context.bound, plan_b.payload_digest().unwrap());
		// Coordinates resolve inside A — the domain check alone would wave this through.
		assert!(
			context.resolvable_in(&plan_a),
			"renaming a rule preserves the coordinate frame, so domain checks cannot refuse this"
		);
		assert_eq!(
			artifact_a.explain(&context),
			Err(ExplainBlocked::ForeignContext),
			"identity, not coordinate resemblance, is what pairs a context with an artifact"
		);
	}

	#[test]
	fn the_stamp_pins_the_decoded_payload_bytes_not_a_rederived_form() {
		// If the executor's stamp ever covered different bytes than the loader's
		// digest — say the codec stopped being canonical — every legitimate capture
		// would silently become a foreign-context refusal. Pin the three routes to one
		// identity and show the identity moves with any payload byte.
		let plan = separator_plan();
		let artifact = loaded(&plan, None);
		let validated =
			crate::recognizer::ValidatedPlan::from_bytes(&encode_artifact(&plan, None).expect("encodes"))
				.expect("validates");
		assert_eq!(artifact.plan_digest(), validated.payload_digest());
		assert_eq!(artifact.plan_digest(), plan.payload_digest().unwrap());
		// A single-byte table change is a different payload, hence a different stamp:
		// contexts captured by the old deployment are refused against the new one,
		// which is the intended cost — stale evidence is worse than no evidence.
		let mut renamed = separator_plan();
		renamed.grammar.rules[0].name.push('x');
		renamed.validate().expect("still valid");
		assert!(artifact.plan_digest() != loaded(&renamed, None).plan_digest());
	}

	#[test]
	fn divergent_supporting_positions_are_contested_never_collapsed() {
		let plan = separator_plan();
		let projection = separator_projection(digest_of(&plan));
		// Node 0 supports `,` through two live edges whose records name different
		// authored relations and spans (the repetition separator versus a distinct
		// branch position). Deciding which one the author means is not possible from
		// the deployed artifact, so both are reported and none is chosen. v1 collapsed
		// partial agreement into one merged pointer and an invented grade — that
		// fabrication is gone: the wire can no longer phrase a mergeable owner, and
		// the evaluator refuses to synthesize a relation the records do not share.
		let context = failing(vec![(
			0,
			vec![RuntimeLookahead::Terminal(",".into()), RuntimeLookahead::Terminal("}".into())],
		)]);
		let diagnostic = explain(&projection, &plan, &context);
		let separator = diagnostic
			.evidence
			.iter()
			.find(|e| e.group_node == 0 && e.atom == RuntimeLookahead::Terminal(",".into()))
			.expect("the separator is expected for group 0");
		let EvidenceSupport::Contested { pointers, edges_supporting } = &separator.support else {
			panic!("two live edges carry divergent records");
		};
		assert_eq!(*edges_supporting, 2);
		assert_eq!(pointers.len(), 2);
		// Each pointer keeps its full authored record — nothing is averaged away.
		assert_eq!(pointers[0].relation, RelationKind::RepeatLoop);
		assert_eq!(pointers[0].grammar_span, GrammarSpan { start: 41, end: 44 });
		assert_eq!(pointers[1].relation, RelationKind::AlternativeBranch);
		assert_eq!(pointers[1].grammar_span, GrammarSpan { start: 22, end: 34 });
		// The agreeing closing brace is unaffected: divergence is per (group, atom).
		let closing = diagnostic
			.evidence
			.iter()
			.find(|e| e.group_node == 0 && e.atom == RuntimeLookahead::Terminal("}".into()))
			.expect("the closing brace is expected for group 0");
		assert!(matches!(closing.support, EvidenceSupport::Grounded { .. }));
	}

	#[test]
	fn partial_coverage_is_reported_as_partial_never_as_agreement() {
		// The concrete discriminator for coverage-vs-correspondence: **three** live
		// supporting edges for one (group, atom), of which **two** carry agreeing
		// records and **one** carries none. The established result is *two covered
		// edges with agreeing records* — not "the evidence agrees", and not grounded
		// coverage. A silent edge may have a different authored origin; nothing was
		// recorded about it, and that gap stays a visible count rather than being
		// folded into the agreement or into the record's grade.
		let mut plan = separator_plan();
		// A third live `,` edge from node 0, in executable position but deliberately
		// *without* any authored record in the witness projection below.
		// Parallel to edge 0 (same source and target): it is live through the state's
		// existing comma flow row — candidate-flow rows are strictly sorted and this
		// transition is already represented — while remaining its own grammar edge for
		// the support count.
		plan.grammar.edges.push(RuntimeEdge {
			from: 0,
			symbol: RuntimeSymbol::Terminal(",".into()),
			to: 1,
		});
		// Make edge 4 (the divergence witness of the other tests) silent here, so the
		// two covered edges (0 and 5) agree.
		plan.validate().expect("witness plan is structurally valid");
		let list = GrammarSpan { start: 41, end: 44 };
		let object = GrammarSpan { start: 22, end: 34 };
		let projection = DiagnosticProjection {
			format_version: PROJECTION_FORMAT_VERSION,
			plan_digest: digest_of(&plan),
			source_digest: content_digest(b""),
			coordinates: CoordinateFrame::of_plan(&plan),
			entries: vec![
				entry(0, RelationKind::RepeatLoop, EvidenceGrade::Exact, list),
				entry(1, RelationKind::SequenceBoundary, EvidenceGrade::Exact, object),
				entry(2, RelationKind::RepeatLoop, EvidenceGrade::Exact, list),
				entry(3, RelationKind::SequenceBoundary, EvidenceGrade::Exact, object),
				entry(5, RelationKind::RepeatLoop, EvidenceGrade::Exact, list),
			],
		};
		let context = failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]);
		let diagnostic = explain(&projection, &plan, &context);
		let separator = diagnostic
			.evidence
			.iter()
			.find(|e| e.atom == RuntimeLookahead::Terminal(",".into()))
			.expect("the separator is expected");
		let EvidenceSupport::PartiallyCovered { pointer, edges_covered, edges_supporting } =
			&separator.support
		else {
			panic!("two of three live edges are evidenced");
		};
		assert_eq!((*edges_covered, *edges_supporting), (2, 3));
		assert_eq!(pointer.relation, RelationKind::RepeatLoop);
	}

	#[test]
	fn an_expectation_without_authored_evidence_keeps_its_place_with_unavailable_support() {
		let plan = separator_plan();
		// A projection that covers nothing.
		let mut projection = separator_projection(digest_of(&plan));
		projection.entries.clear();
		let context = on(&plan, failing(vec![(1, vec![RuntimeLookahead::Terminal(",".into())])]));
		let diagnostic = explain(&projection, &plan, &context);
		// The sidecar is evidence, never a gate: expectations come from the executor
		// and stand unchanged. Nothing is invented to fill the gap — and, post-deletion,
		// nothing *could* be: there is no phrasing channel for a requirement here.
		assert!(diagnostic.expected.contains(&RuntimeLookahead::Terminal(",".into())));
		assert_eq!(diagnostic.evidence.len(), diagnostic.expected.len());
		assert!(diagnostic.evidence.iter().all(|e| e.support == EvidenceSupport::Unavailable));
	}

	#[test]
	fn a_record_count_beyond_the_payload_is_refused_early() {
		// A count larger than the remaining bytes can back must be rejected by the
		// exact-remaining check before any allocation or iteration driven by the
		// hostile count happens — the v1 codec could only charge a global budget.
		let payload = v2_payload(PROJECTION_FORMAT_VERSION, 1_000_000, &[]);
		assert_eq!(
			DiagnosticProjection::from_payload(&payload),
			Err(SidecarError::Truncated),
			"the count is refused against the payload actually present"
		);
	}

	#[test]
	fn unknown_relation_and_grade_tags_are_rejected_with_the_offending_value() {
		// A tag the generator never writes means the payload is corrupt or from an
		// unknown producer; guessing a relation for it would attribute authored
		// structure nobody authored. The byte value is reported, not swallowed.
		assert_eq!(
			DiagnosticProjection::from_payload(&v2_payload(
				PROJECTION_FORMAT_VERSION,
				1,
				&[(0, 42, 0, 0, 1)]
			)),
			Err(SidecarError::UnknownRelation(42))
		);
		assert_eq!(
			DiagnosticProjection::from_payload(&v2_payload(
				PROJECTION_FORMAT_VERSION,
				1,
				&[(0, 0, 7, 0, 1)]
			)),
			Err(SidecarError::UnknownGrade(7))
		);
	}

	#[test]
	fn an_inverted_span_is_rejected_with_both_bounds() {
		// `start > end` is structurally nonsense in any text; accepting it would defer
		// the absurdity to excerpt rendering, where it would surface as a misleading
		// source-mismatch refusal instead of the malformed record it is.
		assert_eq!(
			DiagnosticProjection::from_payload(&v2_payload(
				PROJECTION_FORMAT_VERSION,
				1,
				&[(0, 0, 0, 9, 3)]
			)),
			Err(SidecarError::InvalidSpan { start: 9, end: 3 })
		);
	}

	#[test]
	fn a_foreign_payload_version_is_named_not_decoded() {
		// Inside the v2 section identity, a non-2 version field is refused before any
		// layout interpretation: "far enough to complain" would first invent a
		// plausible-but-shifted record table. Section identity already stops a v1
		// *envelope* (below); this gate stops a hand-edited version field.
		assert_eq!(
			DiagnosticProjection::from_payload(&v2_payload(1, 0, &[])),
			Err(SidecarError::UnsupportedVersion(1))
		);
	}

	#[test]
	fn the_deployed_section_identity_is_v2() {
		let plan = separator_plan();
		let artifact = encode_artifact(&plan, Some(&separator_projection(digest_of(&plan))))
			.expect("artifact encodes");
		let plan_len = plan.to_bytes().unwrap().len();
		assert_eq!(
			&artifact[plan_len..plan_len + 4],
			&crate::recognizer::SECTION_DIAGNOSTIC_PROJECTION_V2.to_le_bytes(),
			"current producers emit the v2 identity — never the retired DPRJ tag"
		);
	}

	#[test]
	fn a_legacy_v1_section_is_named_as_retired_never_decoded() {
		// The migration discriminator, first direction: a v1-format sidecar under the
		// retired `DPRJ` identity gets a *typed legacy refusal*, never a structural
		// guess — v1 records embed strings in a layout v2 shares nothing with, and a
		// decode far enough to complain would first build a plausible garbage table.
		// The plan beside it loads and recognizes normally either way.
		let plan = separator_plan();
		let mut bytes = plan.to_bytes().unwrap();
		let fake_v1_record_body = vec![0u8; 40];
		bytes.extend_from_slice(&crate::recognizer::SECTION_DIAGNOSTIC_PROJECTION.to_le_bytes());
		bytes.extend_from_slice(&(fake_v1_record_body.len() as u32).to_le_bytes());
		bytes.extend_from_slice(&fake_v1_record_body);
		let artifact =
			LoadedArtifact::from_bytes(&bytes).expect("the plan loads; only the capability is refused");
		assert_eq!(
			artifact.projection(),
			&ProjectionCapability::Invalid(ProjectionDefect::LegacyProjectionVersion)
		);
		let context = on(&plan, failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]));
		assert_eq!(
			artifact.explain(&context),
			Err(ExplainBlocked::Invalid(ProjectionDefect::LegacyProjectionVersion)),
			"the refusal names the retirement, so the fix is rebuild-not-debug"
		);
	}

	#[test]
	fn authored_excerpt_renders_only_from_the_matching_source_snapshot() {
		let plan = separator_plan();
		const SOURCE: &str = "axiom List\nList = \"[\" Item (\",\" Item)* \"]\"\n";
		let sep = SOURCE.find(',').expect("fixture source contains the separator");
		let span = GrammarSpan { start: sep as u32, end: (sep + 1) as u32 };
		let mut projection = separator_projection(digest_of(&plan));
		projection.source_digest = content_digest(SOURCE.as_bytes());
		let artifact = loaded(&plan, Some(&projection));
		// Same content as the sidecar's snapshot: the authored text comes out.
		assert_eq!(artifact.authored_excerpt(SOURCE, span).unwrap(), ",");
		// Whitespace differs, topology identical: the plan digest would happily agree,
		// which is exactly why excerpting consults the *source* axis instead. Spans
		// into a near-miss text would slice real bytes of the wrong file — a
		// confidently wrong quotation — so the digest refusal is the whole answer.
		assert_eq!(
			artifact.authored_excerpt("axiom List\nList  = \"[\" Item (\",\" Item)* \"]\"\n", span),
			Err(ExcerptError::SourceMismatch)
		);
		// A span past the end of the matching text is refused, not panicked and not
		// truncated — belt and braces against a hand-crafted sidecar pairing a real
		// digest with out-of-range spans.
		assert_eq!(
			artifact.authored_excerpt(SOURCE, GrammarSpan { start: 0, end: SOURCE.len() as u32 + 64 }),
			Err(ExcerptError::SourceMismatch)
		);
		// No capability: there is nothing to render from, stated as absence.
		let plain = loaded(&plan, None);
		assert_eq!(plain.authored_excerpt(SOURCE, span), Err(ExcerptError::Absent));
		// A capability that exists but cannot be served reports its own defect.
		let stale = LoadedArtifact::from_bytes(&append_projection(&plan, &{
			let mut s = separator_projection(ArtifactDigest([0xa5; 8]));
			s.source_digest = content_digest(SOURCE.as_bytes());
			s
		}))
		.expect("the plan loads");
		assert!(matches!(
			stale.authored_excerpt(SOURCE, span),
			Err(ExcerptError::Invalid(ProjectionDefect::Mismatch(ProjectionMismatch::Digest { .. })))
		));
	}

	#[test]
	fn encode_artifact_refuses_a_mismatched_pairing_as_a_producer_rejection() {
		let plan = separator_plan();
		let foreign = separator_projection(ArtifactDigest([0xa5; 8]));
		assert_eq!(
			encode_artifact(&plan, Some(&foreign)),
			Err(crate::recognizer::ArtifactError::ProducerRejected(
				"projection plan_digest does not match the plan being encoded"
			)),
			"a producer holding a sidecar for another plan is caught before emission, and reported as itself"
		);
	}

	#[test]
	fn a_plan_only_consumer_refuses_an_envelope_it_cannot_verify() {
		let plan = separator_plan();
		let artifact = encode_artifact(&plan, Some(&separator_projection(digest_of(&plan))))
			.expect("artifact encodes");
		assert!(
			matches!(
				ValidatedPlan::from_bytes(&artifact),
				Err(crate::recognizer::ArtifactError::TrailingBytes)
			),
			"silently dropping the section would let a stale projection go unnoticed"
		);
		assert!(ValidatedPlan::from_bytes(&encode_artifact(&plan, None).unwrap()).is_ok());
	}
}
