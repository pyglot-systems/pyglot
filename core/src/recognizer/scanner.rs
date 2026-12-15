//! Deployed scanner tables: the generator-free half of scanner execution.
//!
//! This module owns one question — *what does a token-acquisition loop actually
//! consult, and how do those bytes travel?* — and answers it with no generator code.
//! The [`ScannerArtifact`] it decodes is the recognition-and-arbitration state the
//! production scanner reads while scanning, and the [`DeployedScanner`] cursor walks
//! those decoded tables the way `crate::lexer::GlobalScanner` walks its
//! own, so a host that ships artifact bytes can tokenize without compiling a grammar,
//! a regular expression, or an automaton.
//!
//! # What is deployable, and what stays generator-side
//!
//! A scanner's life has three parts, and only the last one is scan-time state:
//!
//! ```text
//! regular-language construction  (expression trees, automaton building)   generator-only
//! policy validation              (global determinism proof, arbitration)  generator-only
//! scan-time consultation         (transitions, acceptances, dispositions)  DEPLOYED
//! ```
//!
//! The deployed section therefore carries exactly what a scan reads: the transition
//! function over an equivalence-class alphabet that includes end-of-input, which states
//! accept and with which candidate rules, the explicit dominance relation those
//! candidate sets are filtered by, and each rule's disposition (skip, or emit which
//! terminal). It carries no pattern text, no expression tree, no automaton-library
//! state, and no construction limits — nothing that only a builder consults.
//!
//! The single supported policy is the global scanner's: longest accepted prefix wins,
//! explicit dominance arbitrates only the rules tying at that endpoint, and every
//! observable candidate set has exactly one winner. Finite-context arbitration
//! (`crate::lexer::ContextualScannerPlan` on the generator side)
//! is *not* expressible in this section: its state is the set of participating rules per
//! caller-admitted context, it is validated per context, and its runtime is a
//! request/commit protocol whose context comes from the consumer. That is a stated
//! boundary, not a silent narrowing: an artifact declaring any other policy is refused
//! by name ([`ScannerArtifactError::UnsupportedPolicy`]) instead of being executed as a
//! global scanner that quietly means something else. A contextual deployment would
//! arrive as a new section identity — the way the diagnostic projection's second version
//! did — so a reader of this format refuses by name rather than misreading a weaker
//! table as a familiar one.
//!
//! # Format
//!
//! ```text
//! "PYGSAN\0\0"  u8[8]   magic
//! u16                   format version
//! u32                   section identity (SCANNER)
//! u32                   declared payload length
//! --- payload -----------------------------------------------------------
//! u8                    policy tag
//! u32                   rule count; per rule: u8 disposition tag and, for an
//!                       emitting rule, the u32 index of its terminal below
//! u32                   emitted-terminal count; then length-prefixed terminal
//!                       spellings, ascending and duplicate-free
//! u32                   byte-class count (byte classes, excluding end-of-input)
//! u8[256]               byte to class index, first-appearance numbering
//! u32                   state count
//! u8[state]             per-state flags (bit 0 dead, bit 1 accepting)
//! u32[N]                dense transition rows, width = class count + 1
//!                       (the last column of every row is end-of-input)
//! u32                   accepting-state count; then u32[states] acceptance
//!                       end-offsets (compressed sparse row over candidates)
//! u32[N]                candidate rule ids, ascending within each group
//! u32                   dominance pair count; then (dominant, dominated) pairs
//! ```
//!
//! Several rules may emit one terminal — a lexer with `DECIMAL` and `HEX` both spelling
//! `NUMBER` is ordinary — so a rule names its terminal by *index* into a vocabulary that is
//! sorted and deduplicated rather than repeating spellings, exactly as the parser artifact's
//! dispatch vocabulary does. That shared convention is what makes the vocabulary searchable
//! and comparable across the two artifacts without either one owning the other's coordinates.
//!
//! Like the parser envelope, the framing carries no backend tag: a deployed table names
//! no automaton library, and nothing in the payload can be traced back to one. The
//! end-of-input column is a trailing column per state for the same reason the parser's
//! action table has one: end of input is a symbol of the alphabet, not a special case
//! outside the table.
//!
//! Encoding is canonical — ascending rule, class, state, candidate and dominance order,
//! no duplicates — so `encode(decode(bytes)) == bytes` is a property the tests pin.
//! Decoding *enforces* that canonical order, because a decoder that tolerated a second
//! ordering could not promise the re-encode identity it claims.

use std::fmt;

use super::{
	ArtifactDigest, ArtifactError, MAX_ARTIFACT_BYTES, MAX_ITEMS, NoTokenCause, Reader,
	RuntimeTokenSource, TargetSpan, ValidatedPlan, Writer, evidence::section_digest,
};

/// Magic bytes of the scanner artifact envelope (Pyglot scanner table). The version
/// field, not the magic, carries the format role, as in the parser envelope.
const SCANNER_MAGIC: &[u8; 8] = b"PYGSAN\0\0";
/// Scanner envelope format version. A decoder refuses any other value by name.
pub const SCANNER_FORMAT_VERSION: u16 = 1;
/// Section identity of the scanner table payload (`SCAN`).
const SECTION_SCANNER: u32 = 0x5343_414E;

/// Byte offset of the declared payload length inside a scanner envelope: 8-byte magic +
/// u16 version + u32 section identity. The one written-down definition of the framing,
/// mirroring the parser envelope's payload-length offset: [`write_envelope`] is the only
/// writer and [`frame_scanner_envelope`] the only reader, so no helper can drift from the
/// layout it re-parses.
const SCANNER_PAYLOAD_LENGTH_OFFSET: usize = 14;
/// Byte offset at which the scanner payload begins (the length prefix adds four).
const SCANNER_PAYLOAD_OFFSET: usize = SCANNER_PAYLOAD_LENGTH_OFFSET + 4;

/// Upper bound on a scanner artifact a loader accepts, in the same byte domain as the
/// parser artifact's [`MAX_PLAN_ARTIFACT_BYTES`](super::MAX_PLAN_ARTIFACT_BYTES) because
/// the same framing rule applies: the declared payload length has to fit the buffer that
/// carries it.
pub const MAX_SCANNER_ARTIFACT_BYTES: usize = MAX_ARTIFACT_BYTES;
/// Per-counted-section entry bound, shared with the parser codec. A scanner reaches it
/// through the dense transition array (`states × (byte classes + 1)`), so a language
/// family's distance to the bound is the product of its state count and its alphabet
/// width — the two numbers [`ScannerShape`] reports.
pub const MAX_SCANNER_SECTION_ITEMS: usize = MAX_ITEMS;

/// Set in a state's flag byte when the state has no outgoing escape: the walk stops
/// there, which is how a maximal-munch attempt stops consuming bytes without failing.
const FLAG_DEAD: u8 = 1 << 0;
/// Set in a state's flag byte when at least one rule is accepted at this state. In a
/// delayed-acceptance machine an acceptance is reported on the state reached *after* the
/// lexeme's final byte (for a lexeme ending at end of input, after taking the
/// end-of-input transition), so acceptance is a property of states, not of transitions.
const FLAG_MATCH: u8 = 1 << 1;
/// The only flag bits this format version defines. A bit outside this mask is refused
/// rather than ignored, so a future flag can be added without a reader of this version
/// silently misreading a table whose meaning changed.
const KNOWN_FLAGS: u8 = FLAG_DEAD | FLAG_MATCH;

/// Rule coordinate meaning "this state accepts nothing".
const NO_RULE: u32 = u32::MAX;

/// The scanner policy a deployed table declares.
///
/// One policy is deployable today; the tag exists so that a producer of a different one
/// is refused by name instead of being executed as a global scanner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScannerPolicy {
	/// Longest accepted prefix wins; explicit dominance arbitrates only the rules that
	/// tie at that endpoint; every observable candidate set has exactly one winner. This
	/// is the production global scanner's policy.
	Global,
}

impl ScannerPolicy {
	fn tag(self) -> u8 {
		match self {
			Self::Global => 1,
		}
	}

	fn from_tag(tag: u8) -> Result<Self, ScannerArtifactError> {
		match tag {
			1 => Ok(Self::Global),
			other => Err(ScannerArtifactError::UnsupportedPolicy(other)),
		}
	}
}

/// Failures to load, validate or pair a deployed scanner artifact.
///
/// Every variant is a statement about the *bytes or the pairing*, never about the text
/// being scanned: once a [`ScannerArtifact`] exists, framing, counted bounds, the
/// allocation budget, every coordinate domain, the canonical ordering and every
/// arbitration invariant have already been checked, once, at load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScannerArtifactError {
	/// The bytes do not begin with the scanner envelope magic: a wrong file, or a parser
	/// artifact handed to a scanner loader.
	InvalidMagic,
	/// The envelope declares a format version this build cannot read.
	UnsupportedVersion(u16),
	/// The section identity after the header is not the scanner section.
	WrongSection(u32),
	/// The declared policy is not deployable in this format version.
	UnsupportedPolicy(u8),
	/// A payload field or counted section is shorter than declared.
	Truncated,
	/// A declared length overflowed, or contradicted the structure it bounds.
	InvalidLength,
	/// A terminal spelling is not valid UTF-8.
	InvalidUtf8,
	/// A rule disposition tag is neither skip nor emit.
	UnsupportedDisposition(u8),
	/// A state flag byte used bits this format version does not define.
	ReservedFlagBits { state: u32, bits: u8 },
	/// Byte-class indices are not a dense first-appearance numbering, so the payload is
	/// not canonical and cannot promise a byte-identical re-encode.
	NonCanonicalByteClasses,
	/// The emitted-terminal vocabulary is not strictly ascending and duplicate-free. Canonical
	/// form requires it because the vocabulary order *is* the canonical order, and it is the
	/// order [`ScannerArtifact::matches_parser_vocabulary`] binary-searches.
	NonCanonicalTerminals,
	/// An emitting rule names a terminal outside the declared terminal vocabulary.
	TerminalDomain { terminal: u32, terminals: u32 },
	/// The counted transition array is not `states × (byte classes + 1)`.
	TransitionWidthMismatch { declared: usize, expected: usize },
	/// A transition targets a state outside the declared state domain.
	StateDomain { state: u32, target: u32 },
	/// A rule coordinate is outside the declared rule domain.
	RuleDomain { rule: u32, rules: u32 },
	/// The acceptance end-offsets are not ascending, or the last one does not account for
	/// every candidate entry.
	MalformedAcceptanceIndex,
	/// A dead state has a transition into a live state. Dead-state early stopping
	/// requires closure under the full alphabet, including end of input.
	DeadStateEscape { state: u32, target: u32 },
	/// A delayed acceptance would end inside a UTF-8 scalar on valid input.
	NonScalarLexemeBoundary { state: u32, target: u32 },
	/// A state is flagged both dead and accepting. The automaton this format is extracted
	/// from cannot produce one — a dead state is never a match state — and the deployed walk
	/// reads the two flags with different consequences (an acceptance is recorded, a dead
	/// state ends the attempt), so a table asserting both has no defined meaning and is
	/// refused instead of executed with whichever check happens to run first.
	DeadStateAccepting { state: u32 },
	/// Accepting states are not strictly ascending and unique.
	NonAscendingAcceptState { state: u32, previous: u32 },
	/// Candidate rules within one acceptance group are not strictly ascending.
	NonAscendingCandidate { state: u32 },
	/// A state's accepting flag and its acceptance data disagree: the flag says the state
	/// accepts but the artifact ships no candidate group for it, or a group ships for a
	/// state the flags do not call accepting. Either way the walk could reach an acceptance
	/// it cannot resolve, so the table is refused rather than scanned with the acceptance
	/// quietly ignored.
	EmptyAcceptanceGroup { state: u32 },
	/// Dominance pairs are not in ascending canonical order with no duplicates.
	NonCanonicalDominance,
	/// The start state or an initial byte/EOI transition signals acceptance of the empty
	/// prefix. The scanner uses delayed acceptance, so the first transition must also
	/// be checked. Selecting an empty
	/// token cannot advance a cursor: a skipped empty lexeme restarts the scan at the same
	/// offset forever. The generator refuses a nullable rule before a scanner becomes
	/// deployable, and the decoder refuses a table that offers one anyway, so no loaded
	/// scanner can loop.
	EmptyLexemeAcceptance,
	/// Arbitration left no survivor at an accepting state: the shipped dominance relation
	/// is cyclic on that candidate set.
	ArbitrationCycle { state: u32 },
	/// Arbitration left more than one survivor at an accepting state. That is the
	/// unresolved-competition condition the generator validates away before a scanner is
	/// deployable; a table that still carries it is refused rather than scanned with an
	/// arbitrary tie break.
	UnresolvedCompetition { state: u32 },
	/// Unaccounted bytes remain either inside or after the declared payload. A scanner
	/// artifact is a single-section document, so neither kind of trailing data may be ignored.
	TrailingBytes,
	/// A producer-side refusal: the scanner exceeds a deployment bound and could never
	/// round-trip through this envelope.
	TooLarge,
	/// A producer-side refusal of the tables it extracted, because the automaton did not
	/// behave the way a deployed table can represent. Like the parser codec's producer
	/// refusal, this names an inconsistency the encoder detected in its own output — an
	/// accepting state whose winner the plan's validated arbitration does not share, a dead
	/// state that is not closed under the alphabet, a successor outside the plan's rule
	/// domain — and it is reported instead of shipping a table the decoder would execute
	/// differently from the scanner it came from.
	ProducerRejected(&'static str),
	/// The scanner cannot produce every terminal the paired parser plan declares. The
	/// defect is listed by name, never by position, because positions in two independently
	/// produced artifacts mean nothing to each other.
	UnmatchedTerminals(Vec<String>),
}

impl fmt::Display for ScannerArtifactError {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::InvalidMagic => write!(formatter, "not a scanner artifact (magic mismatch)"),
			Self::UnsupportedVersion(version) => {
				write!(formatter, "unsupported scanner artifact version {version}")
			}
			Self::WrongSection(section) => {
				write!(formatter, "expected the scanner section, found {section:#x}")
			}
			Self::UnsupportedPolicy(tag) => write!(
				formatter,
				"scanner policy {tag} is not deployable in format version {SCANNER_FORMAT_VERSION}"
			),
			Self::Truncated => write!(formatter, "scanner artifact is truncated"),
			Self::InvalidLength => write!(formatter, "scanner artifact declares an invalid length"),
			Self::InvalidUtf8 => write!(formatter, "scanner artifact contains invalid UTF-8"),
			Self::UnsupportedDisposition(tag) => {
				write!(formatter, "unknown rule disposition tag {tag}")
			}
			Self::ReservedFlagBits { state, bits } => write!(
				formatter,
				"state {state} uses undefined flag bits {bits:#04x}; this version defines only dead and accepting"
			),
			Self::DeadStateEscape { state, target } => {
				write!(formatter, "dead state {state} reaches live state {target}")
			}
			Self::NonScalarLexemeBoundary { state, target } => write!(
				formatter,
				"delayed acceptance from state {state} to {target} can end inside a UTF-8 scalar"
			),
			Self::DeadStateAccepting { state } => write!(
				formatter,
				"state {state} is flagged both dead and accepting, which no scanner automaton produces"
			),
			Self::NonCanonicalByteClasses => write!(
				formatter,
				"byte classes are not a dense first-appearance numbering, so the payload is not canonical"
			),
			Self::TerminalDomain { terminal, terminals } => write!(
				formatter,
				"an emitting rule names terminal {terminal}, outside the {terminals} declared terminals"
			),
			Self::NonCanonicalTerminals => {
				write!(formatter, "emitted terminal spellings are not in ascending canonical order")
			}
			Self::TransitionWidthMismatch { declared, expected } => write!(
				formatter,
				"transition array holds {declared} cells, expected {expected} (states x alphabet width)"
			),
			Self::StateDomain { state, target } => write!(
				formatter,
				"transition from state {state} targets state {target}, outside the declared state domain"
			),
			Self::RuleDomain { rule, rules } => {
				write!(formatter, "rule coordinate {rule} is outside the {rules}-rule domain")
			}
			Self::MalformedAcceptanceIndex => write!(
				formatter,
				"acceptance index is not ascending or does not account for every candidate"
			),
			Self::NonAscendingAcceptState { state, previous } => write!(
				formatter,
				"accepting state {state} breaks the strictly ascending order (previous {previous})"
			),
			Self::NonAscendingCandidate { state } => {
				write!(formatter, "acceptance at state {state} repeats or reorders a candidate rule")
			}
			Self::EmptyAcceptanceGroup { state } => {
				write!(formatter, "accepting state {state} has no candidate group")
			}
			Self::NonCanonicalDominance => {
				write!(formatter, "dominance pairs are not ascending and duplicate-free")
			}
			Self::EmptyLexemeAcceptance => write!(
				formatter,
				"an initial state or transition accepts the empty prefix, so this scanner could select an empty token and never advance"
			),
			Self::ArbitrationCycle { state } => write!(
				formatter,
				"no rule survives dominance at accepting state {state} (cyclic dominance)"
			),
			Self::UnresolvedCompetition { state } => write!(
				formatter,
				"accepting state {state} has more than one surviving candidate; a deployable global scanner must be deterministic"
			),
			Self::TrailingBytes => {
				write!(formatter, "unaccounted bytes remain in or after the scanner payload")
			}
			Self::ProducerRejected(reason) => {
				write!(formatter, "scanner deployment refused by its producer: {reason}")
			}
			Self::TooLarge => write!(formatter, "scanner artifact exceeds a deployment bound"),
			Self::UnmatchedTerminals(missing) => {
				write!(formatter, "scanner cannot produce the parser's terminals: {}", missing.join(", "))
			}
		}
	}
}

impl std::error::Error for ScannerArtifactError {}

/// Maps a failure from the shared envelope primitives onto the scanner taxonomy.
///
/// The scanner codec reuses the parser codec's counting, allocation-budget and UTF-8
/// primitives rather than forking a second set, so it also inherits their error names.
/// Only six of them can occur while reading a scanner payload — `Truncated`,
/// `InvalidLength`, `TooLarge`, `InvalidUtf8`, `InvalidMagic` and `UnsupportedVersion` —
/// because a scanner payload has no backend tag, no boolean tag and no plan section. The
/// remaining mappings name the nearest scanner condition instead of inventing variants no
/// test could reach; a scanner payload that somehow carried one of those is malformed
/// framing all the same.
impl From<ArtifactError> for ScannerArtifactError {
	fn from(error: ArtifactError) -> Self {
		match error {
			ArtifactError::Truncated => Self::Truncated,
			ArtifactError::InvalidLength => Self::InvalidLength,
			ArtifactError::TooLarge => Self::TooLarge,
			ArtifactError::InvalidUtf8 => Self::InvalidUtf8,
			ArtifactError::InvalidMagic => Self::InvalidMagic,
			ArtifactError::UnsupportedVersion(version) => Self::UnsupportedVersion(version),
			ArtifactError::WrongSection(section) => Self::WrongSection(section),
			ArtifactError::UnsupportedBackend(tag) | ArtifactError::InvalidTag(tag) => {
				Self::UnsupportedDisposition(tag)
			}
			ArtifactError::InvalidPlan(_) | ArtifactError::TrailingBytes => Self::InvalidLength,
			ArtifactError::ProducerRejected(reason) => Self::ProducerRejected(reason),
		}
	}
}

/// A rule's deployable disposition: skip the matched lexeme, or emit this terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Disposition {
	Skip,
	/// Index into [`ScannerArtifact::terminals`].
	Emit(u32),
}

/// A validated, immutable deployed scanner table.
///
/// Constructing one is where every cost and every check lives; executing it afterwards
/// reads one `u32` per accepting state and revalidates nothing. Besides the transition
/// rows, a load *recomputes* each accepting state's arbitration winner from the candidate
/// group and the dominance relation the artifact itself carries, so a producer cannot ship
/// an arbitration decision that its own shipped evidence contradicts.
///
/// Artifact-local coordinates (rule, byte class, state) are offsets into *this* decoded
/// table. They are not authored rule names, not lexical-rule identities, and not stable
/// across separately produced artifacts.
#[derive(Clone, Debug)]
pub struct ScannerArtifact {
	policy: ScannerPolicy,
	/// Artifact-local rule table: disposition only. Pattern text, authored names and
	/// provenance are construction and diagnostic state, and are deliberately absent.
	dispositions: Vec<Disposition>,
	/// Interned emitted terminal spellings, strictly ascending and duplicate-free.
	terminals: Vec<String>,
	/// Winner per accepting state, in artifact-local rule coordinates; [`NO_RULE`] where
	/// the state accepts nothing. Derived at load from the acceptance groups and
	/// [`ScannerArtifact::dominance`], never shipped as an opaque fact.
	arbitration: Vec<u32>,
	/// Byte to equivalence-class index, and the number of byte classes. The end-of-input
	/// column is the one after the last byte class, so a row's width is
	/// `byte_class_count + 1`.
	byte_class: [u8; 256],
	byte_class_count: u32,
	/// Per-state flag byte (see [`FLAG_DEAD`] / [`FLAG_MATCH`]).
	flags: Vec<u8>,
	/// Dense transition rows, row-major, width `byte_class_count + 1`.
	transitions: Vec<u32>,
	/// Compressed sparse row of the accepting states and their candidate groups: state
	/// ids ascending, `accept_ends[i]` the exclusive end of group `i`. Retained because it
	/// is the deployable evidence the arbitration table above was derived from — and
	/// because a context-relative deployment needs exactly these groups, not the collapsed
	/// winner.
	accept_states: Vec<u32>,
	accept_ends: Vec<u32>,
	candidates: Vec<u32>,
	/// Explicit, directed, non-transitive dominance pairs, ascending.
	dominance: Vec<(u32, u32)>,
	/// Identity of this table's exact serialized payload bytes, in the same identity domain
	/// as a parser plan's payload digest.
	payload_digest: ArtifactDigest,
}

impl ScannerArtifact {
	/// Decodes and validates a scanner artifact, refusing trailing bytes.
	pub fn from_bytes(bytes: &[u8]) -> Result<Self, ScannerArtifactError> {
		let (payload, tail, digest) = frame_scanner_envelope(bytes)?;
		if !tail.is_empty() {
			return Err(ScannerArtifactError::TrailingBytes);
		}
		decode_payload(payload).map(|mut artifact| {
			artifact.payload_digest = digest;
			artifact
		})
	}

	/// Re-encodes this table into its canonical envelope bytes.
	///
	/// Byte-identical to the bytes this artifact was decoded from whenever those bytes were
	/// canonical — which [`ScannerArtifact::from_bytes`] enforces — so this is the re-encode
	/// identity the format claims, and the route a measurement tool uses to report section
	/// bytes without duplicating the framing.
	pub fn to_bytes(&self) -> Result<Vec<u8>, ScannerArtifactError> {
		write_envelope(&self.encode_payload()?)
	}

	/// Byte-exact identity of this table's serialized payload section.
	///
	/// Same hash and same standing as a parser plan's payload digest: content identity among
	/// cooperating processes, not authentication. This is what a consumer stamps when it
	/// must later be able to say *which* scanner build produced a token stream.
	pub fn payload_digest(&self) -> ArtifactDigest { self.payload_digest }

	/// The policy this table declares.
	pub fn policy(&self) -> ScannerPolicy { self.policy }

	/// The terminal spellings this scanner can emit, strictly ascending and duplicate-free.
	///
	/// This is the scanner's half of the vocabulary contract: a spelling domain,
	/// deliberately not a coordinate list. Pairing with a parser plan goes through
	/// [`ScannerArtifact::matches_parser_vocabulary`], by name.
	pub fn terminal_vocabulary(&self) -> &[String] { &self.terminals }

	/// Checks this scanner against a decoded parser plan's declared terminal vocabulary, by
	/// **name**, and reports the terminals this scanner can never produce.
	///
	/// An empty result is the pairing claim a deployment needs: every terminal the plan may
	/// ask for is producible. The converse is deliberately not claimed — a scanner that can
	/// emit more than the plan consumes is normal, trivia rules and unused alternatives
	/// included — and nothing here says which inputs reach which terminal; scanning answers
	/// that.
	///
	/// Name matching is the only sound correspondence available: the two artifacts are
	/// produced independently, their rule, terminal and state coordinates are local to their
	/// own tables, and a scanner artifact carries no parser vocabulary to index into. Equal
	/// table sizes or matching positions would prove nothing, and a positional check would
	/// be a claim a host could satisfy by accident while tokenizing wrongly.
	pub fn matches_parser_vocabulary(
		&self,
		plan: &ValidatedPlan,
	) -> Result<(), ScannerArtifactError> {
		let missing: Vec<String> = plan
			.as_plan()
			.dispatch
			.terminals
			.iter()
			.filter(|terminal| {
				self
					.terminals
					.binary_search_by(|candidate| candidate.as_str().cmp(terminal.as_str()))
					.is_err()
			})
			.cloned()
			.collect();
		if missing.is_empty() { Ok(()) } else { Err(ScannerArtifactError::UnmatchedTerminals(missing)) }
	}

	/// Shape and dense-array occupancy of this decoded table, in the same vocabulary the
	/// parser's two dense dispatch tables are reported with.
	pub fn shape(&self) -> ScannerShape {
		let width = self.alphabet_width();
		let match_states = self.flags.iter().filter(|flag| is_flag_set(**flag, FLAG_MATCH)).count();
		let dead_states = self.flags.iter().filter(|flag| is_flag_set(**flag, FLAG_DEAD)).count();
		let skip_rules = self.dispositions.iter().filter(|d| matches!(d, Disposition::Skip)).count();
		let accepting = self.arbitration.iter().filter(|rule| **rule != NO_RULE).count();
		ScannerShape {
			rule_count: self.dispositions.len(),
			skip_rule_count: skip_rules,
			emitted_rule_count: self.dispositions.len() - skip_rules,
			byte_class_count: self.byte_class_count as usize,
			alphabet_width: width,
			state_count: self.flags.len(),
			transition_cells: self.transitions.len(),
			addressable_cells: self.flags.len() * width,
			accepting_state_count: accepting,
			match_state_count: match_states,
			dead_state_count: dead_states,
			candidate_cells: self.candidates.len(),
			dominance_pair_count: self.dominance.len(),
		}
	}

	/// Approximate retained heap of the decoded tables — capacities actually reserved, plus
	/// the bytes the terminal table owns. Same cost-transparency purpose as the parser
	/// plan's own estimate: a deployment chooses between shipping bytes and keeping tables
	/// resident with numbers, not adjectives.
	pub fn estimated_retained_bytes(&self) -> usize {
		self.transitions.capacity() * std::mem::size_of::<u32>()
			+ self.flags.capacity()
			+ self.arbitration.capacity() * std::mem::size_of::<u32>()
			+ self.accept_states.capacity() * std::mem::size_of::<u32>()
			+ self.accept_ends.capacity() * std::mem::size_of::<u32>()
			+ self.candidates.capacity() * std::mem::size_of::<u32>()
			+ self.dominance.capacity() * std::mem::size_of::<(u32, u32)>()
			+ self.dispositions.capacity() * std::mem::size_of::<Disposition>()
			+ self
				.terminals
				.iter()
				.map(|terminal| terminal.capacity() + std::mem::size_of::<String>())
				.sum::<usize>()
	}

	/// Opens a token-acquisition cursor over `source` from these tables.
	///
	/// The cursor borrows both the input and the artifact, so one decoded scanner serves
	/// many inputs and any number of simultaneous cursors; neither is mutated.
	pub fn scanner<'source>(&'source self, source: &'source str) -> DeployedScanner<'source> {
		DeployedScanner { artifact: self, source, cursor: 0, acquired: None }
	}

	fn alphabet_width(&self) -> usize { self.byte_class_count as usize + 1 }

	fn row(&self, state: u32) -> &[u32] {
		let start = state as usize * self.alphabet_width();
		&self.transitions[start..start + self.alphabet_width()]
	}

	/// Cells in one row whose target is not a dead state.
	///
	/// This is the scanner's counterpart of an *occupied* dispatch cell. A transition into a
	/// dead state is addressable and stored, but it carries no information the walk could use:
	/// entering a dead state ends the attempt for this start offset, whatever byte caused it. A
	/// row of dead targets is therefore the scanner's empty row, and counting non-dead targets
	/// is what makes the occupancy percentage mean the same thing here as it does for the
	/// parser's two dense tables. It is a measurement definition, not an execution fact — the
	/// walk never asks this question. The predicate is per target rather than a single named
	/// dead state because decoding constrains what a dead flag *means*, not how many states
	/// carry it.
	pub fn row_occupied(&self, state: u32) -> usize {
		self.row(state).iter().filter(|&&target| !self.is_dead(target)).count()
	}

	/// Sum of [`Self::row_occupied`] over every state, with the denominator in
	/// [`ScannerShape::addressable_cells`].
	pub fn occupied_transition_cells(&self) -> usize {
		(0..self.flags.len() as u32).map(|state| self.row_occupied(state)).sum()
	}

	fn is_dead(&self, state: u32) -> bool { is_flag_set(self.flags[state as usize], FLAG_DEAD) }

	fn is_match(&self, state: u32) -> bool { is_flag_set(self.flags[state as usize], FLAG_MATCH) }

	/// Serializes the payload section, without envelope framing.
	fn encode_payload(&self) -> Result<Vec<u8>, ScannerArtifactError> {
		let mut writer = Writer::new();
		writer.u8(self.policy.tag());
		writer.count(self.dispositions.len())?;
		for disposition in &self.dispositions {
			match disposition {
				Disposition::Skip => writer.u8(0),
				Disposition::Emit(index) => {
					writer.u8(1);
					writer.u32(*index);
				}
			}
		}
		writer.strings(&self.terminals)?;
		writer.u32(self.byte_class_count);
		writer.extend_from_slice(&self.byte_class);
		writer.count(self.flags.len())?;
		writer.extend_from_slice(&self.flags);
		writer.words(&self.transitions)?;
		writer.words(&self.accept_states)?;
		writer.words(&self.accept_ends)?;
		writer.words(&self.candidates)?;
		writer.count(self.dominance.len())?;
		for &(dominant, dominated) in &self.dominance {
			writer.u32(dominant);
			writer.u32(dominated);
		}
		Ok(writer.into_bytes())
	}
}

/// Table shape and dense-array occupancy of a decoded scanner artifact.
///
/// `addressable_cells` is what the dense row layout addresses (`states × alphabet width`)
/// and `transition_cells` is the same product as stored; both are reported for the same
/// reason the parser's tables report both — an occupancy claim has to state its
/// denominator. The scanner's notion of an *occupied* cell is a measurement definition
/// rather than an execution fact, so it lives with the measurement owner: a cell counts as
/// occupied when its target is not a dead state, because a transition into a dead state
/// can only ever end the attempt it was taken in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScannerShape {
	pub rule_count: usize,
	pub skip_rule_count: usize,
	pub emitted_rule_count: usize,
	pub byte_class_count: usize,
	pub alphabet_width: usize,
	pub state_count: usize,
	pub transition_cells: usize,
	pub addressable_cells: usize,
	pub accepting_state_count: usize,
	pub match_state_count: usize,
	pub dead_state_count: usize,
	pub candidate_cells: usize,
	pub dominance_pair_count: usize,
}

fn is_flag_set(flags: u8, flag: u8) -> bool { flags & flag != 0 }

/// Wraps a scanner payload in the envelope framing.
fn write_envelope(payload: &[u8]) -> Result<Vec<u8>, ScannerArtifactError> {
	let total =
		SCANNER_PAYLOAD_OFFSET.checked_add(payload.len()).ok_or(ScannerArtifactError::TooLarge)?;
	if total > MAX_SCANNER_ARTIFACT_BYTES {
		return Err(ScannerArtifactError::TooLarge);
	}
	let payload_len = u32::try_from(payload.len()).map_err(|_| ScannerArtifactError::TooLarge)?;
	let mut writer = Writer::with_capacity(total);
	writer.extend_from_slice(SCANNER_MAGIC);
	writer.u16(SCANNER_FORMAT_VERSION);
	writer.u32(SECTION_SCANNER);
	writer.u32(payload_len);
	debug_assert_eq!(writer.len(), SCANNER_PAYLOAD_LENGTH_OFFSET + 4);
	writer.extend_from_slice(payload);
	Ok(writer.into_bytes())
}

/// Frames a scanner envelope and digests exactly its declared payload bytes.
///
/// The scanner twin of [`super::frame_envelope`], and deliberately the only route by which
/// any loader, digester or measurement helper learns this framing: the declared length
/// bounds both the payload slice and the returned tail, so a lying length is malformed
/// framing, never a digest over bytes nobody read.
fn frame_scanner_envelope(
	bytes: &[u8],
) -> Result<(&[u8], &[u8], ArtifactDigest), ScannerArtifactError> {
	if bytes.len() > MAX_SCANNER_ARTIFACT_BYTES {
		return Err(ScannerArtifactError::TooLarge);
	}
	let mut header = Reader::new(bytes);
	if header.take(SCANNER_MAGIC.len())? != SCANNER_MAGIC {
		return Err(ScannerArtifactError::InvalidMagic);
	}
	let version = header.u16()?;
	if version != SCANNER_FORMAT_VERSION {
		return Err(ScannerArtifactError::UnsupportedVersion(version));
	}
	let section = header.u32()?;
	if section != SECTION_SCANNER {
		return Err(ScannerArtifactError::WrongSection(section));
	}
	let payload_len = header.u32()? as usize;
	let payload_end =
		SCANNER_PAYLOAD_OFFSET.checked_add(payload_len).ok_or(ScannerArtifactError::InvalidLength)?;
	if payload_end > bytes.len() {
		return Err(ScannerArtifactError::Truncated);
	}
	let payload = &bytes[SCANNER_PAYLOAD_OFFSET..payload_end];
	let tail = &bytes[payload_end..];
	let digest = section_digest(payload);
	Ok((payload, tail, digest))
}

// Both producer-side items below are `generator`-gated. Their only caller is the automaton
// extractor in `crate::lexer`, which is itself generator-only, so in the generator-free build
// they would be unreachable code: the gate is what makes "the encoder is host-side, the decoder
// and the walk are deployed" a fact of this module's compilation rather than a comment claiming
// it. With these two items the execution domain carries no other generator-gated code at all —
// `grep` over this module tree finds no further `cfg(feature = "generator")`.

/// One extracted state as the extractor observed it: its full row (byte classes, then
/// end-of-input) and the rules it accepts.
///
/// The two booleans are the semantic facts the automaton reported. The flag byte is not a field a
/// producer sets, because which bits mean "dead" and "accepting" is a wire-format fact this module
/// owns; [`encode_scanner_table`] assigns the bits while it packs.
#[cfg(feature = "generator")]
pub(crate) struct ScannerRow {
	row: Vec<u32>,
	/// Candidate rules accepted at this state, ascending; empty when it accepts nothing.
	/// The extractor takes these from the backend's per-state match information, which is
	/// the same evidence the generator's arbitration proof reads.
	candidates: Vec<u32>,
	dead: bool,
	accepting: bool,
}

#[cfg(feature = "generator")]
impl ScannerRow {
	/// Describes one state by what the automaton reported about it: where each alphabet
	/// symbol goes, which rules accept here, whether this state can still reach an
	/// acceptance, and whether it accepts now.
	///
	/// `row` must hold one target per byte class plus the end-of-input target, in the
	/// artifact's class numbering; the width is checked when the table is validated.
	pub(crate) fn new(row: Vec<u32>, candidates: Vec<u32>, dead: bool, accepting: bool) -> Self {
		Self { row, candidates, dead, accepting }
	}
}

/// The one route by which observed automaton facts become deployed scanner bytes.
///
/// This is the producer half of the format, and the only writer of a `ScannerArtifact`
/// besides the decoder. The generator describes what it observed — a policy, one terminal
/// spelling per rule (`None` for a skip rule), a byte-class map, one [`ScannerRow`] per
/// reachable state, dominance pairs — and this route alone turns that description into the
/// wire representation: it derives the canonical vocabulary, packs the CSR columns, assigns the
/// flag bits, encodes, envelopes, and then decodes its own bytes.
///
/// Producing through the decoder is the point. The invariants that make a table executable and
/// *canonically re-encodable* are the decoder's; re-deriving them on the generator side would put
/// a second copy of them in the tree, free to drift. Encoding and decoding the producer's own bytes
/// makes "the encoder produced a table the decoder refuses" impossible rather than merely untested,
/// and costs one extra encode per artifact — preparation time, never scan time. A table extractor
/// therefore never constructs `ScannerArtifact` fields directly.
///
/// The vocabulary is derived here, never inherited from authored order: rules are authored in the
/// order a language writer chose them, while the wire format's canonical order is the vocabulary's
/// own. Sorting and deduplicating here is what lets two rules emit one terminal and keeps the
/// interning order equal to the canonical order the decoder insists on
/// ([`ScannerArtifactError::NonCanonicalTerminals`]).
#[cfg(feature = "generator")]
pub(crate) fn encode_scanner_table(
	policy: ScannerPolicy,
	terminal_of_rule: Vec<Option<String>>,
	byte_class: [u8; 256],
	byte_class_count: u32,
	states: Vec<ScannerRow>,
	dominance: Vec<(u32, u32)>,
) -> Result<ScannerArtifact, ScannerArtifactError> {
	let mut terminals: Vec<String> = terminal_of_rule.iter().flatten().cloned().collect();
	terminals.sort_unstable();
	terminals.dedup();
	let terminals = terminals;
	let mut dispositions = Vec::with_capacity(terminal_of_rule.len());
	for spelling in terminal_of_rule.iter() {
		match spelling {
			None => dispositions.push(Disposition::Skip),
			Some(spelling) => {
				let index =
					terminals.binary_search(spelling).expect("the vocabulary was built from these spellings");
				dispositions.push(Disposition::Emit(
					u32::try_from(index).map_err(|_| ScannerArtifactError::TooLarge)?,
				));
			}
		}
	}
	// The width bound is checked here rather than left to validation, because this is
	// the one place the number is used to reserve memory.
	if byte_class_count == 0 || byte_class_count > 256 {
		return Err(ScannerArtifactError::InvalidLength);
	}
	let width = byte_class_count as usize + 1;
	let mut transitions = Vec::with_capacity(states.len() * width);
	let mut flags = Vec::with_capacity(states.len());
	let mut accept_states = Vec::new();
	let mut accept_ends = Vec::new();
	let mut candidates = Vec::new();
	for (state, record) in states.into_iter().enumerate() {
		// The semantic pair becomes a wire byte only now, at the single site that owns
		// the bit assignment.
		let mut state_flags = 0u8;
		if record.dead {
			state_flags |= FLAG_DEAD;
		}
		if record.accepting {
			state_flags |= FLAG_MATCH;
		}
		flags.push(state_flags);
		transitions.extend_from_slice(&record.row);
		if !record.candidates.is_empty() {
			accept_states.push(u32::try_from(state).map_err(|_| ScannerArtifactError::TooLarge)?);
			candidates.extend_from_slice(&record.candidates);
			accept_ends
				.push(u32::try_from(candidates.len()).map_err(|_| ScannerArtifactError::TooLarge)?);
		}
	}
	let artifact = ScannerArtifact {
		policy,
		dispositions,
		terminals,
		arbitration: Vec::new(),
		byte_class,
		byte_class_count,
		flags,
		transitions,
		accept_states,
		accept_ends,
		candidates,
		dominance,
		payload_digest: ArtifactDigest([0; 8]),
	};
	let payload = artifact.encode_payload()?;
	let bytes = write_envelope(&payload)?;
	ScannerArtifact::from_bytes(&bytes)
}

/// Decodes one scanner payload into a fully validated table.
fn decode_payload(bytes: &[u8]) -> Result<ScannerArtifact, ScannerArtifactError> {
	let mut reader = Reader::new(bytes);
	let policy = ScannerPolicy::from_tag(reader.u8()?)?;

	// Rule table: the disposition tag selects whether a terminal index follows, so a skip rule
	// costs one byte and a terminal shared by several rules is spelled once.
	let (mut dispositions, rule_count) = reader.vector::<Disposition>()?;
	for _ in 0..rule_count {
		match reader.u8()? {
			0 => dispositions.push(Disposition::Skip),
			1 => dispositions.push(Disposition::Emit(reader.u32()?)),
			other => return Err(ScannerArtifactError::UnsupportedDisposition(other)),
		}
	}

	// The terminal vocabulary is validated as a vocabulary: canonical order first, because a
	// tolerated reordering would break the re-encode identity, then the coordinate domain,
	// because a disposition index is only meaningful against the table it was read beside.
	let terminals = reader.strings()?;
	if terminals.windows(2).any(|pair| pair[0].as_str() >= pair[1].as_str()) {
		return Err(ScannerArtifactError::NonCanonicalTerminals);
	}
	let terminal_count = terminals.len() as u32;
	for disposition in &dispositions {
		if let Disposition::Emit(terminal) = disposition {
			if *terminal >= terminal_count {
				return Err(ScannerArtifactError::TerminalDomain {
					terminal: *terminal,
					terminals: terminal_count,
				});
			}
		}
	}

	let byte_class_count = reader.u32()?;
	if byte_class_count == 0 || byte_class_count > 256 {
		return Err(ScannerArtifactError::InvalidLength);
	}
	let mut byte_class = [0u8; 256];
	let class_bytes = reader.take(256)?;
	byte_class.copy_from_slice(class_bytes);
	if !is_canonical_class_map(&byte_class, byte_class_count) {
		return Err(ScannerArtifactError::NonCanonicalByteClasses);
	}

	let (mut flags, state_count) = reader.vector::<u8>()?;
	flags.extend_from_slice(reader.take(state_count)?);
	if state_count == 0 {
		return Err(ScannerArtifactError::InvalidLength);
	}
	for (state, &flag) in flags.iter().enumerate() {
		if flag & !KNOWN_FLAGS != 0 {
			return Err(ScannerArtifactError::ReservedFlagBits {
				state: state as u32,
				bits: flag & !KNOWN_FLAGS,
			});
		}
		if is_flag_set(flag, FLAG_DEAD) && is_flag_set(flag, FLAG_MATCH) {
			return Err(ScannerArtifactError::DeadStateAccepting { state: state as u32 });
		}
	}
	let width = byte_class_count as usize + 1;
	let expected = state_count.checked_mul(width).ok_or(ScannerArtifactError::InvalidLength)?;
	let transitions = reader.words()?;
	if transitions.len() != expected {
		return Err(ScannerArtifactError::TransitionWidthMismatch {
			declared: transitions.len(),
			expected,
		});
	}
	for (index, &target) in transitions.iter().enumerate() {
		if target as usize >= state_count {
			return Err(ScannerArtifactError::StateDomain { state: (index / width) as u32, target });
		}
	}

	// Acceptance groups, indexed by compressed sparse row. The index is validated against
	// the state domain and the flags *before* any arbitration runs, because arbitration is
	// the only consumer of these groups and a group that names a state the flags do not
	// call accepting is a table whose two halves disagree about what this scanner accepts.
	let (mut accept_states, accept_count) = reader.vector::<u32>()?;
	for _ in 0..accept_count {
		accept_states.push(reader.u32()?);
	}
	let accept_ends = reader.words()?;
	let candidates = reader.words()?;
	if accept_ends.len() != accept_count {
		return Err(ScannerArtifactError::MalformedAcceptanceIndex);
	}
	let accounted = accept_ends.last().copied().map_or(0, |end| end as usize);
	if accounted != candidates.len() {
		return Err(ScannerArtifactError::MalformedAcceptanceIndex);
	}
	// `vector` bounded the count at `MAX_ITEMS`, which fits a `u32` rule coordinate.
	let rules = rule_count as u32;
	// A state counted as accepting must carry a group, just as every group must sit on an
	// accepting state (checked in the loop below). An ungrouped acceptance would otherwise
	// be an acceptance the walk reaches and silently drops.
	let match_states = flags.iter().filter(|&&flag| is_flag_set(flag, FLAG_MATCH)).count();
	if match_states != accept_count {
		return Err(ScannerArtifactError::MalformedAcceptanceIndex);
	}
	let mut previous_state: Option<u32> = None;
	let mut previous_end = 0usize;
	for (&state, &end) in accept_states.iter().zip(accept_ends.iter()) {
		if let Some(previous) = previous_state {
			if state <= previous {
				return Err(ScannerArtifactError::NonAscendingAcceptState { state, previous });
			}
		}
		let end = end as usize;
		if end < previous_end {
			return Err(ScannerArtifactError::MalformedAcceptanceIndex);
		}
		// The `accounted` check bounds only the LAST group end. An earlier end past the
		// candidate count passes that check and the monotone check, and would slice past
		// the slice below: hostile framed bytes must reach a typed refusal here, because
		// this decoder is the trust boundary for an untrusted deployed table.
		if end > candidates.len() {
			return Err(ScannerArtifactError::MalformedAcceptanceIndex);
		}
		if state as usize >= state_count {
			return Err(ScannerArtifactError::StateDomain { state, target: state });
		}
		if state == 0 {
			return Err(ScannerArtifactError::EmptyLexemeAcceptance);
		}
		if !is_flag_set(flags[state as usize], FLAG_MATCH) || end == previous_end {
			return Err(ScannerArtifactError::EmptyAcceptanceGroup { state });
		}
		let group = &candidates[previous_end..end];
		for window in group.windows(2) {
			if window[0] >= window[1] {
				return Err(ScannerArtifactError::NonAscendingCandidate { state });
			}
		}
		for &rule in group {
			if rule >= rules {
				return Err(ScannerArtifactError::RuleDomain { rule, rules });
			}
		}
		previous_state = Some(state);
		previous_end = end;
	}

	let (mut dominance, pair_count) = reader.vector::<(u32, u32)>()?;
	for _ in 0..pair_count {
		let dominant = reader.u32()?;
		let dominated = reader.u32()?;
		if dominant >= rules || dominated >= rules {
			return Err(ScannerArtifactError::RuleDomain { rule: dominant.max(dominated), rules });
		}
		dominance.push((dominant, dominated));
	}
	if dominance.windows(2).any(|window| window[0] >= window[1]) {
		return Err(ScannerArtifactError::NonCanonicalDominance);
	}

	if reader.remaining() != 0 {
		return Err(ScannerArtifactError::TrailingBytes);
	}

	// Arbitration is derived here, never read: an accepting state's winner is what the
	// shipped candidate group and the shipped dominance relation produce together. A
	// producer that ships winners which do not follow from its own shipped evidence is
	// therefore refused at load rather than executed with a decision nobody can audit.
	let mut arbitration = vec![NO_RULE; state_count];
	for (position, &state) in accept_states.iter().enumerate() {
		let start = accept_ends.get(position.wrapping_sub(1)).map_or(0, |&end| end as usize);
		let end = accept_ends[position] as usize;
		arbitration[state as usize] = arbitrate(state, &candidates[start..end], &dominance)?;
	}
	if let Some((state, _)) = flags
		.iter()
		.enumerate()
		.find(|&(state, &flag)| is_flag_set(flag, FLAG_MATCH) && arbitration[state] == NO_RULE)
	{
		return Err(ScannerArtifactError::EmptyAcceptanceGroup { state: state as u32 });
	}

	validate_walk_invariants(&mut reader, &flags, &transitions, &byte_class, width)?;

	Ok(ScannerArtifact {
		policy,
		dispositions,
		terminals,
		arbitration,
		byte_class,
		byte_class_count,
		flags,
		transitions,
		accept_states,
		accept_ends,
		candidates,
		dominance,
		payload_digest: ArtifactDigest([0; 8]),
	})
}

/// Finite UTF-8 prefix automaton. State zero is a scalar boundary; states 1..3
/// expect that many unrestricted continuation bytes. The other four states
/// enforce the restricted second-byte ranges for E0, ED, F0 and F4. Every live
/// prefix has a completion to a valid UTF-8 string; invalid byte sequences have
/// no successor. This is a validation alphabet, not an additional scanner.
fn utf8_prefix_successor(state: usize, byte: u8) -> Option<usize> {
	match state {
		0 => match byte {
			0x00..=0x7f => Some(0),
			0xc2..=0xdf => Some(1),
			0xe0 => Some(4),
			0xe1..=0xec | 0xee..=0xef => Some(2),
			0xed => Some(5),
			0xf0 => Some(6),
			0xf1..=0xf3 => Some(3),
			0xf4 => Some(7),
			_ => None,
		},
		1..=3 if (0x80..=0xbf).contains(&byte) => Some(state - 1),
		4 if (0xa0..=0xbf).contains(&byte) => Some(1),
		5 if (0x80..=0x9f).contains(&byte) => Some(1),
		6 if (0x90..=0xbf).contains(&byte) => Some(2),
		7 if (0x80..=0x8f).contains(&byte) => Some(2),
		_ => None,
	}
}

/// The execution contract is stronger than coordinate validity. An accepting
/// byte transition reports the prefix BEFORE that byte, not the prefix after
/// it. Starting at a scalar boundary, prove that all reported prefixes are
/// positive-length and end at a scalar boundary, and that stopping at a dead
/// state cannot hide a later acceptance. EOI can occur only at a UTF-8 boundary.
///
/// Reachability is over (table state, UTF-8 prefix state). A table byte class
/// may mix different UTF-8 transitions; use the union of their actual successor
/// states, not one representative byte. Seen and pending masks encode the eight
/// prefix states per table state. Each product pair is expanded at most once;
/// a state appears at most once on the pending stack. Thus work is bounded by
/// eight times the stored transition count (plus the fixed alphabet setup), and
/// scratch space is linear in table states. No changes to the execution walk.
fn validate_walk_invariants(
	reader: &mut Reader<'_>,
	flags: &[u8],
	transitions: &[u32],
	byte_class: &[u8; 256],
	width: usize,
) -> Result<(), ScannerArtifactError> {
	for (state, row) in transitions.chunks_exact(width).enumerate() {
		if is_flag_set(flags[state], FLAG_DEAD) {
			for &target in row {
				if !is_flag_set(flags[target as usize], FLAG_DEAD) {
					return Err(ScannerArtifactError::DeadStateEscape { state: state as u32, target });
				}
			}
		}
	}

	let mut successors = [[0u8; 256]; 8];
	for (utf8, classes) in successors.iter_mut().enumerate() {
		for byte in 0u8..=255 {
			if let Some(next) = utf8_prefix_successor(utf8, byte) {
				classes[byte_class[usize::from(byte)] as usize] |= 1u8 << next;
			}
		}
	}
	// The initial EOI or any legal first input byte reports an empty prefix
	// if its target accepts. A revisit of state zero later is not empty.
	let start_row = &transitions[..width];
	if is_flag_set(flags[start_row[width - 1] as usize], FLAG_MATCH)
		|| start_row[..width - 1].iter().enumerate().any(|(class, &target)| {
			successors[0][class] != 0 && is_flag_set(flags[target as usize], FLAG_MATCH)
		}) {
		return Err(ScannerArtifactError::EmptyLexemeAcceptance);
	}
	if is_flag_set(flags[0], FLAG_DEAD) {
		return Ok(());
	}

	// Two byte masks and a single u32 pending coordinate per state. Charge
	// scratch to the same decode allocation budget before reserving it.
	let scratch = flags
		.len()
		.checked_mul(2 + std::mem::size_of::<u32>())
		.ok_or(ScannerArtifactError::TooLarge)?;
	reader.charge(scratch)?;
	let mut seen = Vec::<u8>::new();
	let mut pending = Vec::<u8>::new();
	let mut work = Vec::<u32>::new();
	seen.try_reserve_exact(flags.len()).map_err(|_| ScannerArtifactError::TooLarge)?;
	pending.try_reserve_exact(flags.len()).map_err(|_| ScannerArtifactError::TooLarge)?;
	work.try_reserve_exact(flags.len()).map_err(|_| ScannerArtifactError::TooLarge)?;
	let actual = seen.capacity() + pending.capacity() + work.capacity() * std::mem::size_of::<u32>();
	if actual > scratch {
		reader.charge(actual - scratch)?;
	}
	seen.resize(flags.len(), 0);
	pending.resize(flags.len(), 0);
	seen[0] = 1;
	pending[0] = 1;
	work.push(0);
	while let Some(state) = work.pop() {
		let q = state as usize;
		let active = std::mem::take(&mut pending[q]);
		let row = &transitions[q * width..(q + 1) * width - 1];
		for (class, &target) in row.iter().enumerate() {
			let t = target as usize;
			if is_flag_set(flags[t], FLAG_DEAD) {
				continue;
			}
			let mut next_mask = 0u8;
			let mut remaining = active;
			while remaining != 0 {
				let utf8 = remaining.trailing_zeros() as usize;
				remaining &= remaining - 1;
				let next = successors[utf8][class];
				if next != 0 && utf8 != 0 && is_flag_set(flags[t], FLAG_MATCH) {
					return Err(ScannerArtifactError::NonScalarLexemeBoundary { state, target });
				}
				next_mask |= next;
			}
			let fresh = next_mask & !seen[t];
			if fresh != 0 {
				seen[t] |= fresh;
				if pending[t] == 0 {
					work.push(target);
				}
				pending[t] |= fresh;
			}
		}
	}
	Ok(())
}

/// Filters a candidate group by the shipped dominance relation and requires one survivor.
///
/// This is the deployed reading of the generator's arbitration rule, so the decoder
/// validates against the same proposition the cursor later executes: maximal munch already
/// chose the endpoint, what remains is to drop every candidate that another candidate of
/// the *same* group directly dominates, and the deployable precondition is that exactly one
/// rule survives. Zero survivors means the shipped relation is cyclic on this group; more
/// than one means this scanner was never proved globally deterministic. Both are refusals,
/// never a tie break. A self-pair is inert here exactly as it is in the generator's
/// `undominated`, because only a *different* candidate can dominate one.
///
/// The dominance vector was already validated ascending, so membership is a binary search
/// rather than a scan — the one place a hostile artifact could otherwise turn load time
/// quadratic in the dominance relation.
fn arbitrate(
	state: u32,
	candidates: &[u32],
	dominance: &[(u32, u32)],
) -> Result<u32, ScannerArtifactError> {
	let mut survivors = candidates.iter().copied().filter(|candidate| {
		!candidates
			.iter()
			.any(|other| *other != *candidate && dominance.binary_search(&(*other, *candidate)).is_ok())
	});
	match (survivors.next(), survivors.next()) {
		(Some(winner), None) => Ok(winner),
		(None, _) => Err(ScannerArtifactError::ArbitrationCycle { state }),
		(Some(_), Some(_)) => Err(ScannerArtifactError::UnresolvedCompetition { state }),
	}
}

/// Checks the dense first-appearance numbering a canonical payload must use: byte `0` is in
/// class `0`, and scanning bytes upward a new class id may only ever be the next id in
/// sequence. That is both the canonical-form requirement and the proof that every class
/// below `byte_class_count` is used by at least one byte, which is what makes the row width
/// honest.
fn is_canonical_class_map(byte_class: &[u8; 256], byte_class_count: u32) -> bool {
	let mut next = 0u32;
	for &class in byte_class.iter() {
		let class = u32::from(class);
		if class > next {
			return false;
		}
		if class == next {
			next += 1;
		}
	}
	next == byte_class_count
}

/// A transactional token-acquisition cursor over one input, driven by deployed tables.
///
/// This is the [`RuntimeTokenSource`] a generator-free host hands to the executor: one
/// decoded artifact, one cursor per input, no generator code. `peek` is transactional in
/// exactly the sense `crate::lexer::GlobalScanner`'s is — lookahead may cross
/// skipped trivia and still leaves the cursor where it was — and `bump` is the only
/// operation that commits.
///
/// # Behaviour it reproduces
///
/// * **Maximal munch with delayed acceptance.** The walk follows byte transitions while
///   recording the acceptances it passes, then crosses the end-of-input transition once. An
///   acceptance is read from the state reached *after* the lexeme's final byte, so the
///   longest accepted prefix wins while the walk keeps going past shorter ones, and a lexeme
///   ending exactly at the end of input is recognized only by that final crossing.
/// * **Skip as the selected rule's disposition.** A skipped lexeme restarts the scan at the
///   byte after it, with the same full participant set — not a separate whitespace-skipping
///   pre-pass, and not a filter applied after tokenizing.
/// * **End of input versus lexical failure.** Exhaustion answers [`NoTokenCause::EndOfInput`];
///   a scan that ends with no acceptance answers [`NoTokenCause::LexicalFailure`] carrying the
///   full byte range of the first scalar that cannot start or continue any accepted lexeme, so
///   the executor never collapses the two. [`DeployedScanner::eof_location`] names the end of
///   the input in both cases, because it is a location rather than a classification.
/// * **Byte-accurate half-open spans** into the target input, never beyond it.
/// * **One acquisition per position.** That walk is made at most once per committed cursor
///   position and its closed outcome is kept, so a consumer that looks ahead again without
///   consuming — including one that asks *why* there is no token — reads the stored answer
///   instead of re-walking the same trivia or the same unmatched run.
#[derive(Debug)]
pub struct DeployedScanner<'source> {
	artifact: &'source ScannerArtifact,
	source: &'source str,
	/// Committed byte offset: every byte before it belongs to a committed token, or to trivia
	/// skipped while selecting that token. Lookahead and lexical failure never move it.
	cursor: usize,
	/// The closed outcome of the acquisition made at `cursor`, or `None` when this position
	/// has not been asked for a token yet.
	///
	/// **Invalidation invariant (load-bearing).** This field is a pure function of `cursor`.
	/// `artifact` and `source` are shared borrows a cursor never mutates, and `cursor` is
	/// written in exactly one place: the `bump` arm that consumes an [`Acquisition::Emit`],
	/// which writes `None` beside the advance. Nothing else moves the committed position —
	/// `token_span` and `no_token_cause` only project this field, `peek` may compute it but
	/// never moves the cursor, and a
	/// `bump` with no token to commit leaves both the cursor and the cached outcome alone —
	/// so no arm of this field can ever describe a position other than the one the cursor
	/// holds. Keeping the negative arms cached is therefore sound: re-running the
	/// deterministic table walk from the same offset over the same bytes could only reproduce
	/// the same answer.
	acquired: Option<Acquisition>,
}

/// The closed outcome of one token acquisition from the committed cursor.
///
/// One acquisition is the whole attempt to find the next token at the current cursor: the
/// maximal-munch walk at that offset together with every skip disposition it crosses, up to
/// the point where it either selects a token or answers that none exists. These three arms
/// are everything that attempt can conclude, and each is *closed* — it leaves nothing for the
/// next question of the same kind to discover — which is why the cursor can hold on to the one
/// it computed.
///
/// * **`Exhausted` and `Unmatched` are different observations and must not be merged.**
///   `Exhausted` is an end-of-input observation: the committed position is at the end of the
///   source, or only trivia stands between it and the end, so nothing is found because no
///   byte is left to try. `Unmatched` is a live-input observation: bytes *are* present at the
///   committed position and the table refuses the first scalar that neither starts nor
///   continues any accepted lexeme. The executor reports the two as different causes
///   ([`NoTokenCause::EndOfInput`] versus [`NoTokenCause::LexicalFailure`]), so collapsing
///   the arms would erase precisely the distinction [`DeployedScanner::advance_to_token`]
///   exists to draw.
/// * **A cached negative is a function of a position, not of a moment.** The walk is
///   deterministic table reads over one immutable buffer: same artifact, same bytes, same
///   start offset, same answer. That is what licenses keeping `Exhausted` and `Unmatched`
///   across repeated lookaheads, and [`DeployedScanner::acquired`] states the invariant that
///   keeps the cache honest.
///
/// An acquisition outcome is an execution decision, not a read-dependency observation record
/// of the generator-side lexical scanner: it says what one lookahead concluded, never which
/// byte ranges an automaton consulted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Acquisition {
	/// A token was selected at this position: the arbitrated winner rule and the half-open
	/// byte span of its lexeme. The rule's disposition is always emit, because
	/// [`DeployedScanner::advance_to_token`] crosses skip dispositions inside the
	/// acquisition rather than handing one back.
	Emit { rule: u32, span: TargetSpan },
	/// No token exists here because the input is finished: the cursor is at the end of the
	/// source, or every remaining byte was crossed as a skipped lexeme.
	Exhausted,
	/// No token exists here although bytes remain: the walk found no acceptance, and `at` is
	/// the maximal first scalar that cannot be part of any accepted lexeme.
	Unmatched { at: TargetSpan },
}

// How many acquisitions actually walked, charged where the walk is made rather than where a
// question is asked, so the count answers "how much scanning did this cursor do" and not "how
// often did the consumer look". Thread-local because the witnesses that pin it share a thread
// pool with the rest of the suite: a global counter would make a per-cursor delta
// nondeterministic under parallel test execution, while a scan is synchronous and always walks
// on the calling thread. (A line comment, not a doc comment: rustdoc does not render
// documentation for a `thread_local!` macro invocation.)
#[cfg(test)]
thread_local! {
	static TOKEN_ACQUISITIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// This thread's token-acquisition count: one per walk that ran, and nothing for an outcome
/// served from the cache. Test-only.
#[cfg(test)]
fn token_acquisitions() -> usize { TOKEN_ACQUISITIONS.with(|counter| counter.get()) }

impl<'source> DeployedScanner<'source> {
	/// Committed byte offset: the start of the token currently pending, or of the trivia being
	/// crossed when no token is pending yet.
	pub fn offset(&self) -> usize { self.cursor }

	/// The closed outcome of the acquisition at the committed cursor, computed at most once
	/// per position.
	///
	/// This is the cursor's only route to [`Self::advance_to_token`], and every projection
	/// below reads the outcome it stores: the walk across a skipped tail or a
	/// live-until-the-end mismatch therefore runs once per committed position no matter how
	/// often a consumer repeats its lookahead or asks why no token is there.
	fn ensure_acquired(&mut self) -> Acquisition {
		if let Some(acquisition) = self.acquired {
			return acquisition;
		}
		#[cfg(test)]
		TOKEN_ACQUISITIONS.with(|counter| counter.set(counter.get() + 1));
		let acquisition = match self.advance_to_token() {
			Ok(Some((rule, span))) => Acquisition::Emit { rule, span },
			// A walk that selects no token and names no failure cannot happen: every exit of
			// `advance_to_token` either selects a token or states which negative arm it
			// reached. The arm is kept total anyway, and reads as exhaustion — the answer a
			// cursor gave when it held no outcome and no failure was recorded.
			Ok(None) | Err(None) => Acquisition::Exhausted,
			Err(Some(at)) => Acquisition::Unmatched { at },
		};
		self.acquired = Some(acquisition);
		acquisition
	}

	/// The token selected at the committed cursor, as the winner rule and its span, or `None`
	/// when this position selected none. Pure projection: it never acquires, so a read-only
	/// question like [`RuntimeTokenSource::token_span`] cannot trigger a walk.
	fn pending(&self) -> Option<(u32, TargetSpan)> {
		match self.acquired? {
			Acquisition::Emit { rule, span } => Some((rule, span)),
			Acquisition::Exhausted | Acquisition::Unmatched { .. } => None,
		}
	}

	/// Reports the next emitted token at the committed cursor, or why there is none.
	///
	/// `Err(Some(span))` is a lexical failure at `span`, `Err(None)` is genuine exhaustion:
	/// this is where the two are separated, and the caller must not confuse them. Skip
	/// dispositions are consumed inside, so a returned token is always one the consumer could
	/// act on. Progress is guaranteed by the loaded table's refusal of empty lexemes
	/// ([`ScannerArtifactError::EmptyLexemeAcceptance`]), so every accepted lexeme advances
	/// this loop by at least one byte.
	///
	/// The walk reads but never writes the committed cursor — `bump` is what moves it — so the
	/// answer depends on nothing but the tables, the buffer and this offset, which is what
	/// lets [`Self::ensure_acquired`] cache it.
	fn advance_to_token(&self) -> Result<Option<(u32, TargetSpan)>, Option<TargetSpan>> {
		let length = self.source.len();
		let mut start = self.cursor;
		loop {
			if start >= length {
				return Err(None);
			}
			match self.scan_longest_at(start) {
				Some((winner, end)) => {
					// Trivia is crossed speculatively, exactly as the in-process scanner does:
					// neither a skipped lexeme nor the selected token moves the committed
					// cursor before `bump`, so `offset` is the start of the token now pending
					// and a later failure is reported from the last committed position.
					if let Disposition::Emit(_) = self.artifact.dispositions[winner as usize] {
						return Ok(Some((winner, TargetSpan { start, end })));
					}
					start = end;
				}
				None => {
					// The span is the *maximal* first unmatched unit, mirroring the
					// in-process scanner: the first byte that cannot be part of any accepted
					// lexeme, plus every continuation byte of the UTF-8 scalar it starts, so
					// the reported span is always a valid slice boundary and names the whole
					// unreadable character rather than half of it.
					let rest = &self.source[start..];
					let width = rest.chars().next().map_or(1, char::len_utf8);
					return Err(Some(TargetSpan { start, end: start + width }));
				}
			}
		}
	}

	/// One maximal-munch attempt at `start`, returning the arbitrated winner and the
	/// exclusive end offset of the accepted lexeme. `None` means no rule accepts any prefix.
	fn scan_longest_at(&self, start: usize) -> Option<(u32, usize)> {
		let bytes = self.source.as_bytes();
		let mut state = 0u32;
		let mut best: Option<(u32, usize)> = None;
		for (index, &byte) in bytes[start..].iter().enumerate() {
			let class = usize::from(self.artifact.byte_class[usize::from(byte)]);
			state = self.artifact.row(state)[class];
			// Acceptances are delayed by one byte: reaching an accepting state *after*
			// consuming the byte at absolute index `start + index` means a lexeme ends at
			// `start + index`, not at the byte just consumed. Adding one here shifts every
			// span by a byte, so this is the single place that fact is expressed.
			let end = start + index;
			if self.artifact.is_match(state) {
				if let Some(winner) = self.winner_of(state) {
					best = Some((winner, end));
				}
			}
			// A dead state cannot lead to any further acceptance, by byte or by end of input,
			// so the walk stops instead of reading the rest of the buffer.
			if self.artifact.is_dead(state) {
				return best;
			}
		}
		// Crossing end of input unconditionally is what lets a lexeme ending exactly at the
		// end of input be recognized: end of input supplies the one extra "byte" the delayed
		// acceptance needs. After a dead-state return this line is unreachable, and end of
		// input from a dead state is the dead state in any case.
		let eoi = self.artifact.row(state)[self.artifact.alphabet_width() - 1];
		if self.artifact.is_match(eoi) {
			if let Some(winner) = self.winner_of(eoi) {
				best = Some((winner, bytes.len()));
			}
		}
		best
	}

	/// The arbitrated winner of an accepting state, or `None` when the state carries the
	/// accepting flag without a derived winner.
	///
	/// A decoded artifact cannot reach that case — the decoder derives a winner for every
	/// accepting state or refuses the table — so this is the guard that keeps a future policy
	/// with per-state filtered participation from treating an unarbitrated state as a match
	/// instead of silently selecting some arbitrary rule.
	fn winner_of(&self, state: u32) -> Option<u32> {
		let winner = self.artifact.arbitration[state as usize];
		(winner != NO_RULE).then_some(winner)
	}
}

impl RuntimeTokenSource for DeployedScanner<'_> {
	fn peek(&mut self) -> Option<&str> {
		// The stored outcome is read, not recomputed, so a repeated lookahead costs one table
		// projection. Nothing here is cleared first: an outcome cached at this position is
		// this position's answer, and the only reason to doubt it would be a cursor that
		// moved, which `bump` invalidates when it happens.
		let Acquisition::Emit { rule, .. } = self.ensure_acquired() else { return None };
		match self.artifact.dispositions[rule as usize] {
			// Unreachable through `advance_to_token`, which never leaves a skipped rule
			// pending; kept as a total match so a future caller cannot expose trivia as a
			// token.
			Disposition::Skip => None,
			Disposition::Emit(index) => Some(self.artifact.terminals[index as usize].as_str()),
		}
	}

	fn bump(&mut self) {
		// The only place the cursor moves: trivia crossed while selecting this token and the
		// token itself are committed together, which is what makes repeated `peek` calls
		// transactional and keeps `offset` pointing at the token about to be consumed.
		//
		// Committing and invalidating are one action: only the `Emit` arm is consumable, and
		// the cursor advance clears the stored outcome in the same statement, so a cached
		// `Exhausted` or `Unmatched` can never outlive the position it was true of (see the
		// invalidation invariant on the field). A bump with no token commits nothing, so it
		// also invalidates nothing — the position has not changed, and the reason there is no
		// token here stays the same reason.
		let Some(acquisition) = self.acquired else { return };
		if let Acquisition::Emit { span, .. } = acquisition {
			self.cursor = span.end;
			self.acquired = None;
		}
	}

	fn token_span(&self) -> Option<TargetSpan> { self.pending().map(|(_, span)| span) }

	fn eof_location(&self) -> Option<TargetSpan> {
		// The end of the input is a location, not a classification: `no_token_cause` is what
		// distinguishes exhaustion from a failure that happens to sit at the end. Naming the
		// location unconditionally is what `crate::lexer::GlobalScanner` does, so the executor
		// gets the same answer from a deployed table as from the in-process scanner.
		Some(TargetSpan { start: self.source.len(), end: self.source.len() })
	}

	fn no_token_cause(&self) -> NoTokenCause {
		// Projected from the same closed outcome `peek` read, so asking *why* never re-walks
		// the input and never disagrees with the lookahead it explains: the cause is stable
		// across repeats because it is one read of one field. Only `Unmatched` is a failure;
		// `Exhausted` is the end-of-input observation, and an unacquired position has no
		// failure to name either, exactly as a cursor with no recorded failure before.
		match self.acquired {
			Some(Acquisition::Unmatched { at }) => NoTokenCause::LexicalFailure(Some(at)),
			Some(Acquisition::Emit { .. } | Acquisition::Exhausted) | None => NoTokenCause::EndOfInput,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Envelope bytes of the acquisition witness: two hand-authored rules and nothing else.
	///
	/// Rule 0 skips a single space, rule 1 emits `WORD` for `a b* c`. The machine carries the
	/// deployed delayed-acceptance convention — a `MATCH` flag sits on the state reached *after*
	/// the lexeme's final byte — so every lexeme here has a prefix state that stays live without
	/// a flag and a confirmation state that carries it: `a b* c` runs `A → AB → W` and is
	/// confirmed by `WC`, a space runs `S` confirmed by `SC`. Byte classes use the canonical
	/// first-appearance numbering (`0` collects every byte outside the four named ones, `1` is
	/// space because it is the lowest of them), so each row is `[other, ' ', a, b, c, eoi]`.
	///
	/// Two shapes make this table the witness's fixture rather than a generic one: an input of
	/// nothing but trivia, where an acquisition confirms and crosses a skipped lexeme per
	/// remaining byte before it can report exhaustion, and `a b…` with no `c`, whose walk stays
	/// live over the whole run and records no acceptance at all.
	fn word_table_bytes() -> Vec<u8> {
		let mut byte_class = [0u8; 256];
		byte_class[b' ' as usize] = 1;
		byte_class[b'a' as usize] = 2;
		byte_class[b'b' as usize] = 3;
		byte_class[b'c' as usize] = 4;
		// States: 0 start, 1 after `a`, 2 after `a b+`, 3 after the completed `a b* c` prefix,
		// 4 after one space, 5 word confirmed, 6 space confirmed, 7 dead.
		let flags = vec![0, 0, 0, 0, 0, FLAG_MATCH, FLAG_MATCH, FLAG_DEAD];
		let transitions = vec![
			7, 4, 1, 7, 7, 7, // start: only `a` and a space open anything
			7, 7, 7, 2, 3, 7, // after `a`: `b` stays live, `c` completes the prefix, end of
			//                     input refuses a prefix still waiting for its `c`
			7, 7, 7, 2, 3, 7, // after `a b+`: more `b`s loop here, `c` completes, end of input
			//                     refuses the same way — this is the live-until-the-end walk
			5, 5, 5, 5, 5, 5, // prefix complete: any byte, or end of input, confirms the word
			6, 6, 6, 6, 6, 6, // after a space: any byte, or end of input, confirms that space
			7, 7, 7, 7, 7, 7, // a word confirmed: nothing continues it
			7, 7, 7, 7, 7, 7, // a space confirmed: nothing continues a skipped lexeme
			7, 7, 7, 7, 7, 7, // dead: self-loops, and never an acceptance
		];
		let mut payload = Vec::new();
		payload.push(1); // the one deployed policy tag: global longest-match
		push_u32(&mut payload, 2); // two rules: skip, then the emitted word
		payload.push(0); // rule 0: skip, so it names no terminal
		payload.push(1); // rule 1: emits terminal index 0
		push_u32(&mut payload, 0);
		push_u32(&mut payload, 1); // one emitted spelling, trivially ascending
		push_u32(&mut payload, 4);
		payload.extend_from_slice(b"WORD");
		push_u32(&mut payload, 5); // other bytes, space, `a`, `b`, `c`
		payload.extend_from_slice(&byte_class);
		push_u32(&mut payload, flags.len() as u32);
		payload.extend_from_slice(&flags);
		push_u32(&mut payload, transitions.len() as u32);
		for &target in &transitions {
			push_u32(&mut payload, target);
		}
		push_u32(&mut payload, 2); // two acceptance groups, ascending, one candidate each
		push_u32(&mut payload, 5);
		push_u32(&mut payload, 6);
		push_u32(&mut payload, 2); // the group ends are a counted array too
		push_u32(&mut payload, 1);
		push_u32(&mut payload, 2); // … and they account for the candidates exactly
		push_u32(&mut payload, 2); // candidate count
		push_u32(&mut payload, 1); // the confirmed word goes to rule 1 …
		push_u32(&mut payload, 0); // … the confirmed space to the skip rule 0
		push_u32(&mut payload, 0); // no dominance: no state has two candidates

		let mut bytes = Vec::new();
		bytes.extend_from_slice(b"PYGSAN\0\0");
		bytes.extend_from_slice(&1u16.to_le_bytes());
		bytes.extend_from_slice(&0x5343_414Eu32.to_le_bytes()); // SCANNER
		bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
		bytes.extend_from_slice(&payload);
		bytes
	}
	fn push_u32(bytes: &mut Vec<u8>, value: u32) { bytes.extend_from_slice(&value.to_le_bytes()); }

	/// The decoded witness table, proven canonical before any witness reads it: an invocation
	/// count is only evidence if the tables being walked are a table the decoder accepts.
	fn word_table() -> ScannerArtifact {
		let bytes = word_table_bytes();
		let artifact = ScannerArtifact::from_bytes(&bytes).expect("the witness table decodes");
		assert_eq!(
			artifact.to_bytes().expect("re-encodable"),
			bytes,
			"the witness fixture must be in canonical form"
		);
		artifact
	}

	#[test]
	fn a_repeated_lookahead_over_a_trivia_tail_acquires_once() {
		let artifact = word_table();
		// Eight skipped bytes and no token anywhere: every acquisition has to cross the whole
		// tail before it can answer, which is exactly the work the closed outcome now keeps.
		let mut scanner = artifact.scanner("        ");
		let before = token_acquisitions();
		for _ in 0..4 {
			assert_eq!(scanner.peek(), None, "a trivia-only source selects no token");
			assert_eq!(scanner.token_span(), None);
			assert_eq!(scanner.no_token_cause(), NoTokenCause::EndOfInput);
		}
		assert_eq!(
			token_acquisitions() - before,
			1,
			"four lookaheads over the same position share one acquisition"
		);
		// A bump with nothing to commit moves no cursor, so it invalidates nothing: the
		// stored `Exhausted` is still the answer for the same position.
		scanner.bump();
		assert_eq!(scanner.offset(), 0);
		assert_eq!(scanner.peek(), None);
		assert_eq!(token_acquisitions() - before, 1, "a no-op bump does not re-walk");
	}

	#[test]
	fn a_repeated_lookahead_of_a_live_mismatch_acquires_once_and_repeats_its_cause() {
		let artifact = word_table();
		// `a` then four `b`s: the walk stays live across the whole run waiting for the `c` and
		// records no acceptance, so this is the expensive negative — a full live walk per
		// acquisition — and it is also the one the old cursor reported from a field it had
		// just cleared.
		let mut scanner = artifact.scanner("abbbb");
		let before = token_acquisitions();
		assert_eq!(scanner.peek(), None);
		let first = scanner.no_token_cause();
		assert_eq!(first, NoTokenCause::LexicalFailure(Some(TargetSpan { start: 0, end: 1 })));
		for _ in 0..3 {
			assert_eq!(scanner.peek(), None);
			assert_eq!(scanner.no_token_cause(), first, "the cause of the same position repeats");
		}
		assert_eq!(
			token_acquisitions() - before,
			1,
			"the live-until-end mismatch is walked once, not once per lookahead"
		);
		scanner.bump();
		assert_eq!(scanner.offset(), 0);
		assert_eq!(scanner.no_token_cause(), first);
		assert_eq!(token_acquisitions() - before, 1);
	}

	#[test]
	fn exhaustion_at_a_cursor_already_at_the_end_costs_one_cheap_acquisition() {
		let artifact = word_table();
		// Bare exhaustion keeps its pre-existing fast path: the acquisition is the bounds test
		// at the top of the walk, and the cache makes even that test happen once.
		let mut empty = artifact.scanner("");
		let before = token_acquisitions();
		for _ in 0..3 {
			assert_eq!(empty.peek(), None);
			assert_eq!(empty.no_token_cause(), NoTokenCause::EndOfInput);
		}
		assert_eq!(token_acquisitions() - before, 1);

		// Same answer once the cursor has consumed the last token and the source is behind it.
		let mut scanner = artifact.scanner("ac");
		let before = token_acquisitions();
		assert_eq!(scanner.peek(), Some("WORD"));
		scanner.bump();
		assert_eq!(scanner.offset(), 2);
		for _ in 0..3 {
			assert_eq!(scanner.peek(), None);
			assert_eq!(scanner.no_token_cause(), NoTokenCause::EndOfInput);
		}
		assert_eq!(token_acquisitions() - before, 2, "one per committed position");
	}

	#[test]
	fn each_committed_position_acquires_once_and_a_commit_opens_a_fresh_acquisition() {
		let artifact = word_table();
		let mut scanner = artifact.scanner("ac ac ");
		let before = token_acquisitions();
		for start in [0, 3] {
			assert_eq!(scanner.peek(), Some("WORD"));
			assert_eq!(
				scanner.token_span(),
				Some(TargetSpan { start, end: start + 2 }),
				"a repeated lookahead reads the same selected span"
			);
			assert_eq!(scanner.peek(), Some("WORD"));
			assert_eq!(scanner.token_span(), Some(TargetSpan { start, end: start + 2 }));
			scanner.bump();
			assert_eq!(scanner.offset(), start + 2);
		}
		// The tail is one skipped byte, and the only route out of a position is the `Emit` arm
		// of the stored outcome: a commit always clears it, so this position acquires afresh.
		assert_eq!(scanner.peek(), None);
		assert_eq!(scanner.no_token_cause(), NoTokenCause::EndOfInput);
		assert_eq!(scanner.peek(), None);
		assert_eq!(
			token_acquisitions() - before,
			3,
			"two selected tokens and one trivia-tail exhaustion — one acquisition each"
		);
	}
}
