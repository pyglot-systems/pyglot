//! A deployed text language: a decoded scanner table and a decoded parser plan recognized
//! as one product.
//!
//! [`crate::runtime::LoadedArtifact`] deploys recognition over a token stream a host supplies,
//! and [`ScannerArtifact`] deploys tokenization on its own. [`RuntimeLanguage`] composes the two
//! already-shipped products — it is not a third artifact format, a third engine, or a bundle
//! envelope — so that a generator-free target can do the ordinary thing an authored language does
//! on the host: recognize *text*, not a token list. It is the deployed counterpart of the
//! generator capability's combined text product, `TextLanguage`, reached from that product's
//! `runtime_artifact_pair` and nothing else. The reference stays a plain path rather than an
//! intra-doc link: this module is documented in the generator-free build too, where the
//! generator's items are compiled out and a link would resolve to nothing for exactly the
//! reader the module exists to serve.
//!
//! The two documents stay two documents. They are produced by different semantic operations,
//! versioned independently (`PYGRUN` and `PYGSAN`), replaced independently, and they share no
//! identifier space: state ids, rule ids and terminal indexes are artifact-local table positions
//! inside each. What this product adds at load time is the *pairing*: one check that the scanner
//! vocabulary covers the plan's terminal vocabulary
//! ([`ScannerArtifact::matches_parser_vocabulary`]), made once over the two decoded documents
//! instead of rediscovered per input. The executor keeps resolving token *names* at each token
//! boundary, as it does for any host token source — the pairing guarantees coverage, not a cached
//! name-to-id map — and that is precisely why no adapter or shared id space is needed here.
//!
//! Nothing in this module links generator code: it is part of the build that remains when
//! `pyglot` is compiled with `default-features = false`, and it reaches the scanner table only
//! through [`ScannerArtifact`], never through a lexical specification or a regular expression.

use super::driver::parse;
use super::scanner::{DeployedScanner, ScannerArtifact, ScannerArtifactError};
use super::{ArtifactError, LoadedArtifact, ParseError, RuntimeObserver, ValidatedPlan};

/// Why a pair of deployed documents is not a deployable text language.
///
/// Both refusals are the decode-time refusals of the documents themselves; the combined loader
/// invents no third failure class. Classification stays available by matching through: a malformed
/// or version-skewed scanner document is
/// `Scanner(ScannerArtifactError::UnsupportedVersion(_))`, and a scanner that cannot feed the plan
/// is `Scanner(ScannerArtifactError::UnmatchedTerminals(_))`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeLanguageError {
	/// The parser document did not decode and validate as a deployable plan.
	Plan(ArtifactError),
	/// The scanner document did not decode and validate as a deployable table, or its emitted
	/// terminal vocabulary does not cover the terminals the decoded plan can ask for.
	Scanner(ScannerArtifactError),
}

impl std::fmt::Display for RuntimeLanguageError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Plan(error) => write!(f, "invalid parser artifact: {error}"),
			Self::Scanner(error) => write!(f, "invalid scanner artifact: {error}"),
		}
	}
}

impl std::error::Error for RuntimeLanguageError {}

/// A validated scanner table and a validated parser plan, recognized as one text language.
///
/// Constructed once from bytes; each [`recognize`](Self::recognize) call then does exactly what
/// the host-side combined product does per input — open a scanner over the text and run the
/// executor — with no decoding, no validation and no pairing work repeated. The two documents are
/// held decoded and validated, which is the whole point of deploying them: an input never triggers
/// a table walk's construction.
///
/// The three deployment routes stay independent and none of them goes through this type:
/// tokenization alone is [`ScannerArtifact::scanner`], recognition over a host-supplied token
/// stream is [`LoadedArtifact`] with [`super::parse_runtime_plan`], and a host that wants its own
/// token source *and* its own observer uses those two directly. This product exists for the
/// composition, not to gate it.
///
/// An executed example of the whole route — author on the host, write the pair, load and recognize
/// here — is documented with the host-side half, `TextLanguage::runtime_artifact_pair` in the
/// `generator` capability.
///
pub struct RuntimeLanguage {
	artifact: LoadedArtifact,
	scanner: ScannerArtifact,
}

impl std::fmt::Debug for RuntimeLanguage {
	/// Reports identity and the two documents' digests; the decoded tables are large and their
	/// `Debug` projections are internal table positions, so they are not printed.
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("RuntimeLanguage")
			.field("plan_digest", &self.artifact.plan_digest())
			.field("scanner_digest", &self.scanner.payload_digest())
			.finish()
	}
}

// No example here on purpose: an example of this type has to *author* the two documents first,
// which needs the `generator` feature, so it would not compile in the generator-free doctest run.
// The executed example lives on the host-side half, `TextLanguage::runtime_artifact_pair`, and runs
// whenever the feature is on.
impl RuntimeLanguage {
	/// Decodes both documents, validates each on its own terms, then pairs them by terminal name.
	///
	/// Each document is loaded by its own strict loader — [`LoadedArtifact::from_bytes`] accepts a
	/// plan envelope with or without its optional diagnostic sidecar, so evidence built on the
	/// host travels with the plan and needs no cooperation from the scanner document — and only
	/// then does the pairing run over the two *validated* vocabularies. Ordering matters: a
	/// malformed document is reported as its own defect, never as a vocabulary mismatch whose
	/// reported terminal list was derived from bytes that never validated.
	///
	/// # Errors
	///
	/// * [`RuntimeLanguageError::Plan`] — the parser document is not a deployable plan envelope.
	/// * [`RuntimeLanguageError::Scanner`] — the scanner document is not a deployable table, or
	///   one or more terminals the plan can ask for are absent from its vocabulary. The refused
	///   names are carried in the error; a pair is never accepted with a hole for the executor to
	///   discover at runtime.
	pub fn load(plan_bytes: &[u8], scanner_bytes: &[u8]) -> Result<Self, RuntimeLanguageError> {
		Self::from_artifacts(
			LoadedArtifact::from_bytes(plan_bytes).map_err(RuntimeLanguageError::Plan)?,
			ScannerArtifact::from_bytes(scanner_bytes).map_err(RuntimeLanguageError::Scanner)?,
		)
	}

	/// Pairs two documents the caller already decoded, applying the same coverage check as
	/// [`load`](Self::load).
	///
	/// This is the entry point for a host that decoded the documents for another purpose — to
	/// measure either shape, to inspect a projection, or to hold one document in a longer-lived
	/// cache — and does not re-decode or re-validate either one.
	///
	/// # Errors
	///
	/// Exactly the pairing half of [`load`](Self::load).
	pub fn from_artifacts(
		artifact: LoadedArtifact,
		scanner: ScannerArtifact,
	) -> Result<Self, RuntimeLanguageError> {
		scanner.matches_parser_vocabulary(artifact.plan()).map_err(RuntimeLanguageError::Scanner)?;
		Ok(Self { artifact, scanner })
	}

	/// Recognizes one text document: tokenized by the deployed scanner table, parsed by the
	/// deployed plan, with no observation.
	///
	/// The scanner is opened over `source` and borrowed for the duration; the returned error's
	/// spans are byte offsets into `source`. End of input is the physical end of `source`, so a
	/// token *named* `EOF` stays ordinary input here exactly as it does on the host route, and a
	/// character in no lexical rule is a lexical failure at that character's span rather than a
	/// skipped byte.
	///
	/// # Errors
	///
	/// [`ParseError`] for a rejected document, including [`ParseErrorKind::LexicalFailure`].
	///
	/// [`ParseErrorKind::LexicalFailure`]: super::ParseErrorKind::LexicalFailure
	pub fn recognize(&self, source: &str) -> Result<(), ParseError> {
		let mut scanner = self.scanner.scanner(source);
		parse(self.artifact.plan(), &mut scanner, None)
	}

	/// Recognizes one text document while feeding `observer` the executor's events.
	///
	/// This is the composition seam for downstream interpretation — a value fold, a structural
	/// projection, an editor adapter — which needs the same tokenized stream plus the events the
	/// executor emits. It is the same call the standalone route makes; the observer sees terminal
	/// and reduction events with target spans into `source`, and the value of each lexeme stays the
	/// consumer's decision, decoded from the span it is given.
	///
	/// # Errors
	///
	/// As [`recognize`](Self::recognize).
	pub fn parse(&self, source: &str, observer: &mut dyn RuntimeObserver) -> Result<(), ParseError> {
		let mut scanner = self.scanner.scanner(source);
		parse(self.artifact.plan(), &mut scanner, Some(observer))
	}

	/// The decoded parser document, for projection, explanation and evidence queries.
	pub fn artifact(&self) -> &LoadedArtifact { &self.artifact }

	/// The validated plan the executor runs, the same `&ValidatedPlan` the standalone route passes
	/// to [`super::parse_runtime_plan`].
	pub fn plan(&self) -> &ValidatedPlan { self.artifact.plan() }

	/// The decoded scanner document, for shape, occupancy and vocabulary queries.
	pub fn scanner_artifact(&self) -> &ScannerArtifact { &self.scanner }

	/// Opens a deployed token cursor over `source` without parsing, for a host that drives tokens
	/// itself — an editor's incremental rehighlighting, a formatter, a lexer-only tool — and wants
	/// the cursor that recognition uses.
	pub fn scanner<'source>(&'source self, source: &'source str) -> DeployedScanner<'source> {
		self.scanner.scanner(source)
	}
}
