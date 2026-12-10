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
//! this crate with no generator dependency and no code execution.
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

use crate::{FailureContext, Reader, RuntimeLookahead, RuntimePlan, RuntimeSymbol, Writer};

/// Format version of the projection payload itself.
///
/// It is tracked separately from the envelope's `FORMAT_VERSION`: an envelope that a
/// consumer can open may still carry a projection section that consumer cannot read,
/// and conflating the two would force every projection revision into an artifact
/// format break.
pub const PROJECTION_FORMAT_VERSION: u16 = 1;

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
pub(crate) fn section_digest(bytes: &[u8]) -> ArtifactDigest {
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

/// How directly the authored grammar supports an expectation.
///
/// `Exact` means one owned authored occurrence backs the expectation with a single
/// relation cause, so naming that occurrence is a factual claim about the grammar.
/// `Approximate` means the runtime coordinate maps to several authored positions or to
/// an operator-level span (a repetition or optional enclosure), where naming one span
/// is a useful pointer but not a unique derivation. `Unavailable` is not a variant: it
/// is the absence of an entry, which the evaluator reports rather than inventing a grade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceGrade {
	Exact,
	Approximate,
}

/// The authored relation that makes this grammar edge a live expectation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceCause {
	/// The next symbol of an authored sequence (`A B`: `B` is required after `A`).
	SequenceBoundary,
	/// The separator step of an authored zero-or-more repetition.
	RepeatLoop,
	/// The separator step of an authored one-or-more repetition.
	OneOrMoreLoop,
	/// Another alternative is still viable at this position.
	AlternativeBranch,
	/// The position is an enclosure boundary (optional, group or repetition bracket).
	Enclosure,
	/// Entry or accept position of a component (including the axiom end).
	Root,
	/// Authored evidence exists but the specific relation kind was not preserved.
	Other,
}

/// Whether the expected atom names an authored terminal or a component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerKind {
	Terminal,
	Component,
}

/// One edge-coordinate evidence record.
///
/// The key is a **grammar-edge ordinal** in `RuntimeGrammar::edges` order: a candidate
/// flow (state, symbol, source node, target node) names exactly such an edge, and every
/// dynamically expected atom in a failing state is supported by at least one flow.
/// Keying on edges — instead of precomputing a per-(state, atom) message — keeps the
/// sidecar proportional to the *grammar* rather than to the state table, keeps the
/// evidence close to the authored construct it names, and lets the runtime resolve it
/// from the dynamic candidates it already has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionEntry {
	/// Ordinal into `RuntimePlan::grammar.edges`.
	pub edge: u32,
	/// Terminal or component owner, matching the edge symbol's kind.
	pub owner_kind: OwnerKind,
	/// Authored name of the component (rule) that owns this position.
	pub owner: String,
	/// Authored symbol name at this position: terminal spelling or component name.
	pub symbol: String,
	pub cause: EvidenceCause,
	pub grade: EvidenceGrade,
	/// Authored grammar-source span for this expectation.
	pub grammar_span: GrammarSpan,
}

/// Decode or structural defect of a projection payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidecarError {
	Truncated,
	TooLarge,
	InvalidUtf8,
	UnknownCause(u8),
	UnknownGrade(u8),
	UnknownOwner(u8),
	/// Entries are not strictly increasing by edge ordinal.
	EntryOrder,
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
			Self::InvalidUtf8 => write!(formatter, "diagnostic projection has invalid text"),
			Self::UnknownCause(tag) => {
				write!(formatter, "unknown evidence cause tag {tag}")
			}
			Self::UnknownGrade(tag) => {
				write!(formatter, "unknown evidence grade tag {tag}")
			}
			Self::UnknownOwner(tag) => {
				write!(formatter, "unknown owner kind tag {tag}")
			}
			Self::EntryOrder => {
				write!(formatter, "projection entries are not sorted by edge ordinal")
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
	Version {
		expected: u16,
		found: u16,
	},
	Digest {
		expected: ArtifactDigest,
		found: ArtifactDigest,
	},
	Coordinate {
		coordinate: &'static str,
		plan: u32,
		projection: u32,
	},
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

/// Authored evidence for one expected atom, resolved for one candidate group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectationEvidence {
	pub atom: RuntimeLookahead,
	/// `Unavailable` is expressed by `grammar_span` and `owner` being absent together
	/// with this grade; the plain expectation is still reported.
	pub grade: Option<EvidenceGrade>,
	/// Authored component name owning this position (the rule the consumer should name).
	pub owner: Option<String>,
	/// Authored symbol name at the position, which may differ from the executable
	/// vocabulary spelling.
	pub symbol: Option<String>,
	pub cause: Option<EvidenceCause>,
	/// Span in the authored grammar file. Never a target-input span.
	pub grammar_span: Option<GrammarSpan>,
	/// Distinct authored positions supporting this atom for this candidate group.
	/// More than one forces `Approximate`.
	pub support_count: usize,
}

/// The requirement a failing configuration imposes, phrased conservatively.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Obligation {
	/// One atom is required by every surviving candidate group, and at least one group
	/// admits nothing else. Naming it is safe; claiming that inserting it makes the
	/// input valid is not, and this type does not claim that.
	Mandatory { atom: RuntimeLookahead, evidence: Box<ExpectationEvidence> },
	/// Viable candidates diverge: each alternative is reported with its own evidence so
	/// a consumer can present a disjunction instead of asserting one branch.
	OneOf { alternatives: Vec<ExpectationEvidence> },
	/// No authored evidence backs the expectation at all, so the plain expected set
	/// stands unchanged and no requirement is phrased.
	Unavailable,
}

/// A structured diagnostic produced from the plan plus the deployed projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
	/// Atoms a surviving dynamic candidate can still consume (rho- and flow-filtered).
	pub expected: Vec<RuntimeLookahead>,
	/// The failing state's full action row, retained so a consumer can show that the
	/// dynamic set is narrower rather than merely asserting it.
	pub row_expected: Vec<RuntimeLookahead>,
	pub obligation: Obligation,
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
	plan: crate::ValidatedPlan,
	/// Digest of the exact serialized plan payload this artifact was decoded from.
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
	/// The verified projection, if the capability is served.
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
}

impl core::fmt::Display for ProjectionDefect {
	fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		match self {
			Self::Malformed(error) => write!(formatter, "malformed diagnostic projection: {error}"),
			Self::UnrecognizedSection { identity } => {
				write!(formatter, "trailing section {identity:#010x} is not a known capability")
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
	/// The captured failure does not belong to this artifact's plan, refused for one
	/// of two independent reasons, checked in this order: its constructor-stamped
	/// plan-payload identity differs from this artifact's payload identity (it was
	/// captured by a different plan, or never captured at all), or — for a stamped
	/// context whose origin matches — some stored coordinate no longer resolves
	/// against this plan's tables (defense in depth against in-crate assembly).
	///
	/// Rejecting is the point of binding plan, projection and context in one value: a
	/// foreign configuration must never receive confidently wrong evidence. Note what
	/// this is *not*: the stamp compares payload digests, and an `ArtifactDigest` is
	/// publicly constructible, so this refuses accidents, mix-ups and stale captures
	/// in cooperating processes — not a forger inside the runtime crate. And identity
	/// here is *executable payload* identity; authored-source identity is a separate
	/// axis (see the projection module's identity lattice).
	ForeignContext,
}

impl core::fmt::Display for ExplainBlocked {
	fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		match self {
			Self::Absent => write!(formatter, "no diagnostic capability is deployed"),
			Self::Invalid(defect) => write!(formatter, "diagnostic capability unavailable: {defect}"),
			Self::ForeignContext => {
				write!(formatter, "failure context does not resolve against this artifact's plan")
			}
		}
	}
}

impl core::error::Error for ExplainBlocked {}

impl LoadedArtifact {
	/// Decodes an artifact into the validated plan plus its typed diagnostic capability.
	///
	/// The digest and pairing checks run against the bytes this loader actually decoded —
	/// recomputing from a re-encoded plan would compare a *canonical* form against itself
	/// and miss a producer that wrote different bytes than a later `to_bytes` would emit.
	/// A defective capability never fails this load; only a malformed envelope or PLAN
	/// does (see [`RuntimePlan::from_bytes`] for the strict no-sections loader).
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, crate::ArtifactError> {
		let (plan, plan_digest, projection) = RuntimePlan::from_bytes_with_projection(bytes)?;
		Ok(Self {
			plan: crate::ValidatedPlan::from_decoded(plan),
			plan_digest,
			projection,
		})
	}

	/// Borrows the validated plan; recognition through it never consults the capability.
	pub fn plan(&self) -> &crate::ValidatedPlan { &self.plan }

	/// Digest of the exact serialized plan payload this artifact was decoded from.
	pub fn plan_digest(&self) -> ArtifactDigest { self.plan_digest }

	/// The typed capability answer, independent of whether recognition succeeded.
	pub fn projection(&self) -> &ProjectionCapability { &self.projection }

	/// Explains a captured failure through the bound plan and verified capability.
	///
	/// The only supported explanation entry point. The plan and the capability are
	/// already bound inside `self` — they cannot come from inconsistent sources — and
	/// the context's provenance is checked, in this order, before any evidence is
	/// read:
	///
	/// 1. A deployed-but-defective capability answers [`ExplainBlocked::Invalid`]
	///    first, whatever the context says. Capability state is a property of the
	///    *artifact*; context provenance is a property of the *caller*. A broken
	///    sidecar must be reported as broken even to a caller holding an unrelated
	///    context — if the context gate ran first, artifact defects would be
	///    silently masked for exactly the callers that cannot see their own evidence,
	///    which is the worst observability failure this API could have.
	/// 2. The context's constructor-stamped payload identity must equal this
	///    artifact's. This is the pairing-by-construction check ([`ExplainBlocked::
	///    ForeignContext`]): a *different but domain-compatible* plan — same state
	///    ranges, same terminal vocabulary, different tables — carries a different
	///    stamp and is refused here, where coordinate validation alone could not
	///    distinguish it.
	/// 3. Coordinate resolvability is then re-validated as defense in depth (an
	///    in-crate assembly path, see [`FailureContext::resolvable_in`]).
	///
	/// `Absent` stays a distinct outcome and never collapses into `Invalid` or a
	/// refusal: recognition-only deployments are a graceful state, and a consumer
	/// must be able to tell "this artifact has no evidence channel" from "the context
	/// is foreign". The caller always keeps the plain expected set on the context
	/// itself, which needs no capability at all.
	pub fn explain(&self, context: &FailureContext) -> Result<Diagnostic, ExplainBlocked> {
		if let ProjectionCapability::Invalid(defect) = &self.projection {
			return Err(ExplainBlocked::Invalid(defect.clone()));
		}
		let plan = self.plan.as_plan();
		if context.bound != self.plan_digest {
			return Err(ExplainBlocked::ForeignContext);
		}
		if !context.resolvable_in(plan) {
			return Err(ExplainBlocked::ForeignContext);
		}
		match &self.projection {
			ProjectionCapability::Absent => Err(ExplainBlocked::Absent),
			// Filtered first above; unreachable rather than reordered into a match arm
			// that would silently change the documented precedence.
			ProjectionCapability::Invalid(_) => unreachable!("defect returned before identity"),
			ProjectionCapability::Available(projection) => Ok(explain(projection, plan, context)),
		}
	}
}

/// Derived authored evidence keyed by executable grammar-edge coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticProjection {
	pub format_version: u16,
	/// Digest of the exact serialized plan payload this projection was compiled against.
	pub plan_digest: ArtifactDigest,
	pub coordinates: CoordinateFrame,
	/// Sorted by `edge` (strictly increasing), enabling exact binary lookup.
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
		// answer this module exists to prevent.
		if self.entries.windows(2).any(|pair| pair[0].edge >= pair[1].edge) {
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

	fn entries_binary_search(&self, edge: u32) -> Option<usize> {
		self.entries.binary_search_by(|entry| entry.edge.cmp(&edge)).ok()
	}

	/// Authored evidence for one grammar-edge coordinate, if any.
	pub fn entry_for(&self, edge: u32) -> Option<&ProjectionEntry> {
		self.entries_binary_search(edge).map(|index| &self.entries[index])
	}

	/// Encodes the projection payload (without the section header).
	pub fn to_payload_bytes(&self) -> Result<Vec<u8>, SidecarError> {
		let mut writer = Writer(Vec::new());
		writer.u16(self.format_version);
		writer.0.extend_from_slice(&self.plan_digest.0);
		writer.u32(self.coordinates.node_count);
		writer.u32(self.coordinates.edge_count);
		writer.u32(self.coordinates.state_count);
		writer.u32(self.coordinates.terminal_count);
		writer.u32(self.coordinates.rule_count);
		writer.count(self.entries.len()).map_err(|_| SidecarError::TooLarge)?;
		for entry in &self.entries {
			writer.u32(entry.edge);
			writer.u8(match entry.owner_kind {
				OwnerKind::Terminal => 0,
				OwnerKind::Component => 1,
			});
			writer.string(&entry.owner).map_err(|_| SidecarError::TooLarge)?;
			writer.string(&entry.symbol).map_err(|_| SidecarError::TooLarge)?;
			writer.u8(match entry.cause {
				EvidenceCause::SequenceBoundary => 0,
				EvidenceCause::RepeatLoop => 1,
				EvidenceCause::OneOrMoreLoop => 2,
				EvidenceCause::AlternativeBranch => 3,
				EvidenceCause::Enclosure => 4,
				EvidenceCause::Root => 5,
				EvidenceCause::Other => 6,
			});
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
		let digest_bytes = reader.take(8).map_err(|_| SidecarError::Truncated)?;
		let mut digest = [0u8; 8];
		digest.copy_from_slice(digest_bytes);
		let node_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let edge_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let state_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let terminal_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let rule_count = reader.u32().map_err(|_| SidecarError::Truncated)?;
		let count = reader.count().map_err(|_| SidecarError::TooLarge)?;
		// Each entry is at least its fixed skeleton; requiring the payload to be able to
		// hold that many entries stops a hostile count from driving the allocation bound.
		reader.charge(count.saturating_mul(8 + 4 * 4)).map_err(|_| SidecarError::TooLarge)?;
		let mut entries = Vec::new();
		let mut previous: Option<u32> = None;
		for _ in 0..count {
			let edge = reader.u32().map_err(|_| SidecarError::Truncated)?;
			if previous.is_some_and(|previous| edge <= previous) {
				return Err(SidecarError::EntryOrder);
			}
			previous = Some(edge);
			let owner_kind = match reader.u8().map_err(|_| SidecarError::Truncated)? {
				0 => OwnerKind::Terminal,
				1 => OwnerKind::Component,
				tag => return Err(SidecarError::UnknownOwner(tag)),
			};
			let owner = reader.string().map_err(|_| SidecarError::InvalidUtf8)?;
			let symbol = reader.string().map_err(|_| SidecarError::InvalidUtf8)?;
			let cause = match reader.u8().map_err(|_| SidecarError::Truncated)? {
				0 => EvidenceCause::SequenceBoundary,
				1 => EvidenceCause::RepeatLoop,
				2 => EvidenceCause::OneOrMoreLoop,
				3 => EvidenceCause::AlternativeBranch,
				4 => EvidenceCause::Enclosure,
				5 => EvidenceCause::Root,
				6 => EvidenceCause::Other,
				tag => return Err(SidecarError::UnknownCause(tag)),
			};
			let grade = match reader.u8().map_err(|_| SidecarError::Truncated)? {
				0 => EvidenceGrade::Exact,
				1 => EvidenceGrade::Approximate,
				tag => return Err(SidecarError::UnknownGrade(tag)),
			};
			let start = reader.u32().map_err(|_| SidecarError::Truncated)?;
			let end = reader.u32().map_err(|_| SidecarError::Truncated)?;
			if end < start {
				return Err(SidecarError::EntryOrder);
			}
			entries.push(ProjectionEntry {
				edge,
				owner_kind,
				owner,
				symbol,
				cause,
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

/// Keeps a value only when every supporting entry agrees on it.
fn agree<T: Clone + PartialEq>(
	entries: &[&ProjectionEntry],
	extract: impl Fn(&ProjectionEntry) -> T,
) -> Option<T> {
	let first = entries.first().map(|entry| extract(entry));
	first.filter(|first| entries.iter().all(|entry| extract(entry) == *first))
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
/// 4. Evidence per atom comes from the edge coordinates the group's supporting flows
///    name; several distinct edges (or an approximate entry) downgrade to `Approximate`,
///    and no entry at all yields grade `Unavailable` for that atom.
pub(crate) fn explain(
	projection: &DiagnosticProjection,
	plan: &RuntimePlan,
	context: &FailureContext,
) -> Diagnostic {
	let expected = context.dynamic_expected(plan);
	let row_expected = context.static_row(plan);
	let mut groups: Vec<(u32, Vec<ExpectationEvidence>)> = Vec::new();
	for candidate in &context.candidates {
		let mut group = Vec::new();
		for atom in &expected {
			let supports = match atom {
				RuntimeLookahead::Terminal(name) => supports_flow(
					plan,
					context.state_id,
					candidate.node,
					&RuntimeSymbol::Terminal(name.clone()),
				),
				// End-of-input has no candidate flow: it is admissible exactly when the
				// candidate's dynamic rho carries it, so it is grouped with the atoms that
				// same candidate can act on.
				RuntimeLookahead::EndOfInput => {
					candidate.rho.iter().any(|rho| matches!(rho, RuntimeLookahead::EndOfInput))
				}
			};
			if supports {
				group.push(evidence_for(projection, plan, context.state_id, candidate.node, atom));
			}
		}
		if !group.is_empty() {
			groups.push((candidate.node, group));
		}
	}
	// One decision rule for the fallback: unless at least one expectation carries authored
	// evidence, nothing is phrased as a requirement and the plain expected set stands.
	// The runtime intersection is still *provable* without a sidecar, but reporting it as an
	// obligation would promise authored grounding the artifact does not provide, and a single
	// rule is easier to audit than two.
	let supported =
		groups.iter().any(|(_node, group)| group.iter().any(|evidence| evidence.grade.is_some()));
	let obligation = if groups.is_empty() || !supported {
		Obligation::Unavailable
	} else {
		// A single-member group proves its atom is required by every alternative that
		// survives, provided the atom is also present in the other groups.
		let mandatory = groups.iter().find_map(|(_node, group)| {
			let sole = group.first().filter(|_| group.len() == 1)?.atom.clone();
			groups.iter().all(|(_node, other)| other.iter().any(|evidence| evidence.atom == sole)).then(
				|| Obligation::Mandatory {
					atom: sole.clone(),
					evidence: Box::new(group.first().expect("checked above").clone()),
				},
			)
		});
		mandatory.unwrap_or_else(|| {
			let mut alternatives: Vec<ExpectationEvidence> = Vec::new();
			for (_node, group) in &groups {
				for evidence in group {
					if !alternatives.iter().any(|seen| {
						seen.atom == evidence.atom
							&& seen.grade == evidence.grade
							&& seen.owner == evidence.owner
					}) {
						alternatives.push(evidence.clone());
					}
				}
			}
			Obligation::OneOf { alternatives }
		})
	};
	Diagnostic { expected, row_expected, obligation }
}

fn supports_flow(plan: &RuntimePlan, state: u32, node: u32, symbol: &RuntimeSymbol) -> bool {
	plan
		.candidate_flows
		.iter()
		.any(|flow| flow.state == state && flow.source_node == node && &flow.symbol == symbol)
}

/// Authored evidence for one (candidate group, atom) pair.
///
/// The lookup is a linear scan over the grammar edges because `grammar.edges` is
/// authored-order, not symbol-sorted, and building a per-failure index would cost more
/// than the scan for any artifact this slice targets. Failure paths are rare and bounded
/// by grammar size, so this is deliberate, not an oversight.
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
		// evidence is deliberately unavailable rather than borrowed from an unrelated
		// position. A consumer still sees it in `expected`.
		RuntimeLookahead::EndOfInput => {
			return ExpectationEvidence {
				atom: atom.clone(),
				grade: None,
				owner: None,
				symbol: None,
				cause: None,
				grammar_span: None,
				support_count: 0,
			};
		}
	};
	let mut supporting: Vec<u32> = Vec::new();
	for (ordinal, edge) in plan.grammar.edges.iter().enumerate() {
		if edge.from != node || edge.symbol != symbol {
			continue;
		}
		if plan.candidate_flows.iter().any(|flow| {
			flow.state == state
				&& flow.source_node == node
				&& flow.symbol == symbol
				&& flow.target_node == edge.to
		}) {
			supporting.push(ordinal as u32);
		}
	}
	let entries: Vec<&ProjectionEntry> =
		supporting.iter().filter_map(|edge| projection.entry_for(*edge)).collect();
	let grade = match entries.len() {
		0 => None,
		1 => Some(entries[0].grade),
		// Several authored positions support the same executable coordinate: the parser
		// genuinely cannot name one, so the grade becomes approximate even if each entry
		// is individually exact.
		_ => Some(EvidenceGrade::Approximate),
	};
	// Agreement is claimed only when every supporting entry names the same authored
	// position; divergence yields no name at all rather than an arbitrary one.
	let owner = agree(&entries, |entry| entry.owner.clone());
	let symbol_name = agree(&entries, |entry| entry.symbol.clone());
	let cause = agree(&entries, |entry| entry.cause);
	let grammar_span = agree(&entries, |entry| entry.grammar_span);
	ExpectationEvidence {
		atom: atom.clone(),
		grade,
		owner,
		symbol: symbol_name,
		cause,
		grammar_span,
		support_count: supporting.len(),
	}
}

/// Encodes a plan and its optional projection as one `PYGRUN` envelope.
///
/// The projection's `plan_digest` must already match the plan being encoded, so a
/// mismatched pairing cannot even be produced by a correct producer; the runtime repeats
/// the check at load time because artifacts travel between processes. Both sides derive
/// the digest through the codec's own framing ([`frame_envelope`]), never by reslicing
/// the envelope at hard-coded offsets.
pub fn encode_artifact(
	plan: &RuntimePlan,
	projection: Option<&DiagnosticProjection>,
) -> Result<Vec<u8>, crate::ArtifactError> {
	let mut bytes = plan.to_bytes()?;
	let Some(projection) = projection else { return Ok(bytes) };
	let payload = projection.to_payload_bytes().map_err(|_| crate::ArtifactError::InvalidLength)?;
	let (_, _, digest) = crate::frame_envelope(&bytes)?;
	if projection.plan_digest != digest {
		return Err(crate::ArtifactError::InvalidLength);
	}
	let section_len = 8usize.checked_add(payload.len()).ok_or(crate::ArtifactError::TooLarge)?;
	if bytes.len().checked_add(section_len).ok_or(crate::ArtifactError::TooLarge)?
		> crate::MAX_ARTIFACT_BYTES
	{
		return Err(crate::ArtifactError::TooLarge);
	}
	bytes.extend_from_slice(&crate::SECTION_DIAGNOSTIC_PROJECTION.to_le_bytes());
	bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
	bytes.extend_from_slice(&payload);
	Ok(bytes)
}

/// Computes the exact plan-payload digest a projection must carry for this plan.
///
/// This is the producer-side twin of the load-time check: a generator stamps a
/// [`DiagnosticProjection`] before encoding, and both sides derive the same value from
/// the same serialized payload bytes, produced by the codec's own payload serialization.
/// Exposed publicly because the projection compiler lives in the generator crate, which
/// must not duplicate the FNV machinery or the envelope header layout.
pub fn plan_digest(plan: &RuntimePlan) -> Result<ArtifactDigest, crate::ArtifactError> {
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
pub(crate) fn classify_projection_section(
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
	if identity != crate::SECTION_DIAGNOSTIC_PROJECTION {
		return ProjectionCapability::Invalid(ProjectionDefect::UnrecognizedSection { identity });
	}
	let Ok(declared) = reader.u32() else {
		return ProjectionCapability::Invalid(ProjectionDefect::Malformed(SidecarError::Truncated));
	};
	// The declared section length bounds the decoded slice; over-running the remaining
	// bytes is malformed capability data, never a silently truncated one.
	let Some(payload) = tail.get(reader.pos..reader.pos.saturating_add(declared as usize))
	else {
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
	use crate::{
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
				crate::RuntimeCandidateFlow {
					state: 0,
					symbol: comma.clone(),
					source_node: 0,
					target_node: 1,
				},
				crate::RuntimeCandidateFlow {
					state: 1,
					symbol: comma.clone(),
					source_node: 0,
					target_node: 1,
				},
				crate::RuntimeCandidateFlow {
					state: 1,
					symbol: comma.clone(),
					source_node: 0,
					target_node: 2,
				},
				crate::RuntimeCandidateFlow {
					state: 1,
					symbol: comma.clone(),
					source_node: 1,
					target_node: 1,
				},
				crate::RuntimeCandidateFlow {
					state: 1,
					symbol: brace.clone(),
					source_node: 0,
					target_node: 2,
				},
				crate::RuntimeCandidateFlow {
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
	///
	/// Carries the all-zero stamp, meaning *bound to no real plan* — explain tests
	/// that expect acceptance must route it through [`on`], which is itself part of
	/// what those tests prove: an unstamped context is refused everywhere.
	fn failing(candidates: Vec<(u32, Vec<RuntimeLookahead>)>) -> FailureContext {
		FailureContext {
			bound: ArtifactDigest([0; 8]),
			state_id: 1,
			observed: crate::ObservedAtom::UnknownTerminal { spelling: Some("\"b\"".into()) },
			boundary_states: vec![1],
			candidates: candidates
				.into_iter()
				.map(|(node, rho)| FailureCandidate { node, rho })
				.collect(),
		}
	}

	fn entry(
		edge: u32,
		owner: &str,
		symbol: &str,
		cause: EvidenceCause,
		grammar_span: GrammarSpan,
	) -> ProjectionEntry {
		ProjectionEntry {
			edge,
			owner_kind: OwnerKind::Terminal,
			owner: owner.into(),
			symbol: symbol.into(),
			cause,
			grade: EvidenceGrade::Exact,
			grammar_span,
		}
	}

	/// Authored evidence for the fixture's executable edges. Edges 0 and 2 are the two
	/// runtime positions of the *same* authored separator occurrence in
	/// `Members = Member ("," Member)*`, so they share owner, cause and span; edges 1 and
	/// 3 are the two runtime positions of the authored `"}"` in `Object = "{" Members? "}"`.
	/// Edge 4 is a distinct authored position that happens to support the same executable
	/// `,` coordinate from node 0, which is what forces an approximate grade.
	fn separator_projection(plan_digest: ArtifactDigest) -> DiagnosticProjection {
		let plan = separator_plan();
		let list = GrammarSpan { start: 41, end: 44 };
		let object = GrammarSpan { start: 22, end: 34 };
		DiagnosticProjection {
			format_version: PROJECTION_FORMAT_VERSION,
			plan_digest,
			coordinates: CoordinateFrame::of_plan(&plan),
			entries: vec![
				entry(0, "Members", "\",\"", EvidenceCause::RepeatLoop, list),
				entry(1, "Object", "\"}\"", EvidenceCause::SequenceBoundary, object),
				entry(2, "Members", "\",\"", EvidenceCause::RepeatLoop, list),
				entry(3, "Object", "\"}\"", EvidenceCause::SequenceBoundary, object),
				entry(4, "Object", "\",\"", EvidenceCause::Enclosure, object),
			],
		}
	}

	/// Appends a projection payload to an already-encoded plan envelope, the way a stale
	/// deployment or an older producer would. `encode_artifact` refuses mismatched pairs,
	/// so hand-assembly is the only way to produce the artifacts these tests need.
	fn append_projection(plan: &RuntimePlan, projection: &DiagnosticProjection) -> Vec<u8> {
		let mut bytes = plan.to_bytes().unwrap();
		let payload = projection.to_payload_bytes().unwrap();
		bytes.extend_from_slice(&crate::SECTION_DIAGNOSTIC_PROJECTION.to_le_bytes());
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

	#[test]
	fn projection_payload_round_trips_byte_for_byte() {
		let projection = separator_projection(ArtifactDigest([7; 8]));
		let payload = projection.to_payload_bytes().unwrap();
		assert_eq!(DiagnosticProjection::from_payload(&payload).unwrap(), projection);
	}

	#[test]
	fn every_candidate_group_must_admit_the_atom_for_a_mandatory_obligation() {
		let plan = separator_plan();
		let projection = separator_projection(digest_of(&plan));
		let context = failing(vec![
			(0, vec![RuntimeLookahead::Terminal(",".into()), RuntimeLookahead::Terminal("}".into())]),
			(1, vec![RuntimeLookahead::Terminal(",".into())]),
		]);
		let diagnostic = explain(&projection, &plan, &context);
		// The row offers end-of-input, but no surviving candidate carries it in rho.
		assert_eq!(diagnostic.row_expected.len(), 3);
		assert!(!diagnostic.expected.contains(&RuntimeLookahead::EndOfInput));
		assert_eq!(
			diagnostic.obligation,
			Obligation::Mandatory {
				atom: RuntimeLookahead::Terminal(",".into()),
				evidence: Box::new(ExpectationEvidence {
					atom: RuntimeLookahead::Terminal(",".into()),
					grade: Some(EvidenceGrade::Exact),
					owner: Some("Members".into()),
					symbol: Some("\",\"".into()),
					cause: Some(EvidenceCause::RepeatLoop),
					grammar_span: Some(GrammarSpan { start: 41, end: 44 }),
					support_count: 1,
				}),
			},
			"one group admits only `,`, and every other group admits it too"
		);
	}

	#[test]
	fn diverging_groups_are_reported_as_alternatives_never_as_one_assertion() {
		let plan = separator_plan();
		let projection = separator_projection(digest_of(&plan));
		let context = failing(vec![
			(1, vec![RuntimeLookahead::Terminal(",".into())]),
			(2, vec![RuntimeLookahead::Terminal("}".into())]),
		]);
		let diagnostic = explain(&projection, &plan, &context);
		let Obligation::OneOf { alternatives } = &diagnostic.obligation else {
			panic!("two groups with different sole atoms cannot share a mandatory requirement");
		};
		let atoms: Vec<_> = alternatives.iter().map(|entry| entry.atom.clone()).collect();
		assert_eq!(
			atoms,
			vec![RuntimeLookahead::Terminal(",".into()), RuntimeLookahead::Terminal("}".into())]
		);
		// Each alternative keeps its own authored evidence, so a consumer can phrase the
		// disjunction ("another element, or close the object") without picking a branch.
		let owners: Vec<_> = alternatives.iter().map(|entry| entry.owner.clone()).collect::<Vec<_>>();
		assert_eq!(owners, vec![Some("Members".into()), Some("Object".into())]);
		assert!(alternatives.iter().all(|entry| entry.grade == Some(EvidenceGrade::Exact)));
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
		// End-of-input is now dynamically viable: the candidate carries it in rho.
		assert!(diagnostic.expected.contains(&RuntimeLookahead::EndOfInput));
		let Obligation::OneOf { alternatives } = &diagnostic.obligation else {
			panic!("the two viable atoms differ, so no single requirement holds");
		};
		let eof = alternatives
			.iter()
			.find(|entry| entry.atom == RuntimeLookahead::EndOfInput)
			.expect("end-of-input is an alternative");
		assert_eq!(eof.grade, None);
		assert_eq!(eof.owner, None);
		assert_eq!(eof.grammar_span, None);
	}

	#[test]
	fn an_absent_projection_degrades_to_the_plain_expected_set() {
		let plan = separator_plan();
		let artifact = loaded(&plan, None);
		assert!(matches!(artifact.projection(), ProjectionCapability::Absent));
		let context = failing(vec![(1, vec![RuntimeLookahead::Terminal(",".into())])]);
		let context = on(&plan, context);
		assert_eq!(artifact.explain(&context), Err(ExplainBlocked::Absent));
		// The consumer still has the dynamically filtered expectation available.
		assert_eq!(
			context.dynamic_expected(artifact.plan.as_plan()),
			vec![RuntimeLookahead::Terminal(",".into())]
		);
	}

	#[test]
	fn a_stale_projection_is_a_typed_digest_mismatch_never_absence() {
		let plan = separator_plan();
		let stale = separator_projection(ArtifactDigest([0xa5; 8]));
		// Simulate a stale pairing the way it actually happens in deployment: an older
		// projection payload appended to a freshly encoded plan. `encode_artifact` refuses
		// to produce this, so the envelope is assembled by hand.
		let artifact = LoadedArtifact::from_bytes(&append_projection(&plan, &stale))
			.expect("the independently validated plan loads despite the stale sidecar");
		// The mismatch is the capability answer, not a load failure.
		assert!(matches!(
			artifact.projection(),
			ProjectionCapability::Invalid(ProjectionDefect::Mismatch(
				ProjectionMismatch::Digest { .. }
			))
		));
		let context = failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]);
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
	fn a_rewritten_plan_is_detected_even_with_matching_declared_counts() {
		let plan = separator_plan();
		let digest = digest_of(&plan);
		let projection = separator_projection(digest);
		// Same coordinate counts, different plan bytes: the `}` column is dropped from the
		// row, so the projection's edge-0 evidence would be read against a different plan.
		let mut rewritten = separator_plan();
		rewritten.states[1].candidates[0].lookahead.pop();
		let artifact = LoadedArtifact::from_bytes(&append_projection(&rewritten, &projection))
			.expect("the envelope itself is still well-formed");
		let context = failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]);
		assert!(matches!(
			artifact.explain(&context),
			Err(ExplainBlocked::Invalid(ProjectionDefect::Mismatch(
				ProjectionMismatch::Digest { .. }
			)))
		));
	}

	#[test]
	fn a_coordinate_mismatch_names_the_coordinate() {
		let plan = separator_plan();
		let mut projection = separator_projection(digest_of(&plan));
		projection.coordinates.edge_count += 1;
		let artifact = loaded(&plan, Some(&projection));
		let context = failing(vec![(0, vec![RuntimeLookahead::Terminal(",".into())])]);
		let edges = CoordinateFrame::of_plan(&plan).edge_count;
		assert_eq!(
			artifact.explain(&context),
			Err(ExplainBlocked::Invalid(ProjectionDefect::Mismatch(ProjectionMismatch::Coordinate {
				coordinate: "edge",
				plan: edges,
				projection: edges + 1
			})))
		);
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
		// A context whose origin matches, over a foreign rho vocabulary: `"EOF"` is a
		// terminal of another plan, not of this one's dispatch table, so no candidate
		// of this plan could ever have carried it. With the stamp matching, this is the
		// coordinate filter doing its job as defense in depth.
		let context =
			on(&plan, failing(vec![(0, vec![RuntimeLookahead::Terminal("EOF".into())])]));
		assert_eq!(artifact.explain(&context), Err(ExplainBlocked::ForeignContext));
		// An out-of-domain state id is refused the same way, stamp notwithstanding.
		let context = on(&plan, FailureContext { state_id: 99, ..failing(vec![]) });
		assert_eq!(artifact.explain(&context), Err(ExplainBlocked::ForeignContext));
		// And a context with *fully resolvable* coordinates but no matching origin is
		// refused by the stamp alone — this is the case coordinate validation cannot
		// see: every stored id is in range, the rho set is empty, nothing about the
		// numbers is wrong; the context simply was not produced by this plan.
		let context = failing(vec![]);
		assert!(context.resolvable_in(&plan));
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
			plan_a.payload_digest() != plan_b.payload_digest(),
			"renaming a rule changes payload bytes, so payload identity moves with it"
		);
		let artifact_a = loaded(&plan_a, Some(&separator_projection(digest_of(&plan_a))));
		// Run a real failure capture against B: the executor stamps B's identity.
		let validated_b = crate::ValidatedPlan::from_bytes(
			&encode_artifact(&plan_b, None).expect("artifact encodes"),
		)
		.expect("fixture plan validates");
		let mut tokens = crate::tests::Tokens::new(&["%", "member"]);
		let outcome = crate::driver::parse_with_failure_context(&validated_b, &mut tokens, None);
		let context = match outcome.failure {
			Some(context) => context,
			None => panic!("an out-of-vocabulary token must capture a failure"),
		};
		assert_eq!(context.bound, plan_b.payload_digest());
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
			crate::ValidatedPlan::from_bytes(&encode_artifact(&plan, None).expect("encodes"))
				.expect("validates");
		assert_eq!(artifact.plan_digest(), validated.payload_digest());
		assert_eq!(artifact.plan_digest(), plan.payload_digest());
		// A single-byte table change is a different payload, hence a different stamp:
		// contexts captured by the old deployment are refused against the new one,
		// which is the intended cost — stale evidence is worse than no evidence.
		let mut renamed = separator_plan();
		renamed.grammar.rules[0].name.push('x');
		renamed.validate().expect("still valid");
		assert!(artifact.plan_digest() != loaded(&renamed, None).plan_digest());
	}

	#[test]
	fn several_divergent_supporting_positions_downgrade_evidence() {
		let plan = separator_plan();
		let projection = separator_projection(digest_of(&plan));
		// Node 0 supports `,` through two distinct authored positions whose owners differ
		// (the repetition separator and the enclosure boundary), so no single authored name
		// may be asserted for it even though both entries are individually exact.
		let context = failing(vec![(
			0,
			vec![RuntimeLookahead::Terminal(",".into()), RuntimeLookahead::Terminal("}".into())],
		)]);
		let diagnostic = explain(&projection, &plan, &context);
		let Obligation::OneOf { alternatives } = &diagnostic.obligation else {
			panic!("node 0 keeps both the separator and the closing brace viable")
		};
		let separator = alternatives
			.iter()
			.find(|entry| entry.atom == RuntimeLookahead::Terminal(",".into()))
			.expect("the separator is an alternative");
		assert_eq!(separator.support_count, 2);
		assert_eq!(separator.grade, Some(EvidenceGrade::Approximate));
		assert_eq!(separator.owner, None);
		assert_eq!(separator.cause, None);
		assert_eq!(separator.grammar_span, None);
		// The authored *symbol* still agrees across both positions, so it survives.
		assert_eq!(separator.symbol.as_deref(), Some("\",\""));
		let closing = alternatives
			.iter()
			.find(|entry| entry.atom == RuntimeLookahead::Terminal("}".into()))
			.expect("the closing brace is an alternative");
		assert_eq!(closing.grade, Some(EvidenceGrade::Exact));
		assert_eq!(closing.owner.as_deref(), Some("Object"));
	}

	#[test]
	fn an_unsupported_expectation_reports_no_obligation_at_all() {
		let plan = separator_plan();
		// A projection that carries no evidence for the only viable atom.
		let mut projection = separator_projection(digest_of(&plan));
		projection.entries.clear();
		let context = failing(vec![(1, vec![RuntimeLookahead::Terminal(",".into())])]);
		let diagnostic = explain(&projection, &plan, &context);
		assert_eq!(diagnostic.expected, vec![RuntimeLookahead::Terminal(",".into())]);
		assert_eq!(
			diagnostic.obligation,
			Obligation::Unavailable,
			"with no authored evidence the plain expected set stands and no requirement is phrased"
		);
	}

	#[test]
	fn a_plan_only_consumer_refuses_an_envelope_it_cannot_verify() {
		let plan = separator_plan();
		let artifact = encode_artifact(&plan, Some(&separator_projection(digest_of(&plan))))
			.expect("artifact encodes");
		assert!(
			matches!(ValidatedPlan::from_bytes(&artifact), Err(crate::ArtifactError::TrailingBytes)),
			"silently dropping the section would let a stale projection go unnoticed"
		);
		assert!(ValidatedPlan::from_bytes(&encode_artifact(&plan, None).unwrap()).is_ok());
	}
}
