//! Deployment of scanner tables into the generator-free execution build.
//!
//! This target declares no `required-features`, so it builds and runs under
//! `--no-default-features` as well: every table below is *hand-authored envelope bytes*,
//! written in the artifact's own format rather than produced by the generator. That is the
//! only honest shape for this evidence — it shows that a decoded table can be executed where
//! no generator, regex library or automaton builder exists, and that the format's refusals
//! are decisions of the decoder rather than accidents of a particular producer.
//!
//! The fixture models one tiny language: the literal `a` emits terminal `A`, the literal
//! space is skipped, and every other byte is unmatchable. A second fixture adds a second rule
//! matching `a` so dominance arbitration is exercised on bytes alone.
//!
//! Lexeme ends follow the deployed delayed-acceptance convention, which is the production
//! scanner's too: an acceptance is recorded on the state entered *after* the byte following
//! the lexeme, so the end offset is that byte's own offset, and a lexeme ending at the end of
//! the input is recognized by the end-of-input column of the last row reached.

use pyglot::recognizer::scanner::{DeployedScanner, ScannerArtifact, ScannerArtifactError};
use pyglot::recognizer::{
	NoTokenCause, ParseErrorKind, RuntimeCandidate, RuntimeDispatch, RuntimeGrammar,
	RuntimeInitialSet, RuntimeLanguage, RuntimeLanguageError, RuntimeLookahead, RuntimeNode,
	RuntimePlan, RuntimeReduction, RuntimeRule, RuntimeState, RuntimeTokenSource, TargetSpan,
};

/// Section identity of a scanner envelope (`SCAN`).
const SCANNER_SECTION: u32 = 0x5343_414E;
const FLAG_DEAD: u8 = 1 << 0;
const FLAG_MATCH: u8 = 1 << 1;

/// A writable scanner envelope.
///
/// Every field is a knob a test can set to an incoherent value, which is what makes the
/// hostile-decode assertions statements about structure rather than byte-slicing guesses.
struct Fixture {
	magic: [u8; 8],
	version: u16,
	section: u32,
	policy: u8,
	/// `(disposition tag, emitted terminal)` per rule; tag 0 skips, tag 1 emits.
	rules: Vec<(u8, Option<&'static str>)>,
	/// Terminal vocabulary to write verbatim instead of the derived one, for the assertions
	/// that need a non-canonical vocabulary. Rule entries then name a terminal by its position
	/// in this list.
	vocabulary: Option<Vec<&'static str>>,
	class_count: u32,
	byte_class: [u8; 256],
	flags: Vec<u8>,
	transitions: Vec<u32>,
	/// Accepting states with their candidate rule sets, written in the order given.
	accepts: Vec<(u32, Vec<u32>)>,
	dominance: Vec<(u32, u32)>,
	/// Overrides the framing's declared payload length.
	declared_len: Option<u32>,
	/// Writes these `accept_ends` words verbatim instead of the CSR ends derived from
	/// `accepts`, for the assertions about hostile group bounds the encoder cannot produce.
	raw_accept_ends: Option<Vec<u32>>,
	/// Bytes appended after the payload.
	trailing: Vec<u8>,
}

impl Fixture {
	/// The two-rule fixture described in the module documentation.
	///
	/// Byte classes use the canonical first-appearance numbering, where a class is opened by
	/// the lowest byte that needs one: class 0 is every byte except space and `a`, class 1 is
	/// space (0x20, the lower of the two), class 2 is `a`. Each row is therefore
	/// `[other, space, a, end-of-input]`, with end-of-input last.
	fn lexical() -> Self {
		let mut byte_class = [0u8; 256];
		byte_class[b' ' as usize] = 1;
		byte_class[b'a' as usize] = 2;
		Self {
			magic: *b"PYGSAN\0\0",
			version: 1,
			section: SCANNER_SECTION,
			policy: 1,
			rules: vec![(1, Some("A")), (0, None)],
			vocabulary: None,
			class_count: 3,
			byte_class,
			flags: vec![0, 0, 0, FLAG_MATCH, FLAG_MATCH, FLAG_DEAD],
			transitions: vec![
				5, 1, 2, 5, // start: no acceptance is reachable without a byte
				4, 4, 4, 4, // after ` `: any byte, or end of input, confirms it
				3, 3, 3, 3, // after `a`: any byte, or end of input, confirms it
				5, 5, 5, 5, // `a` confirmed: nothing continues it
				5, 5, 5, 5, // ` ` confirmed: nothing continues it
				5, 5, 5, 5, // dead: self-loops, and never an acceptance
			],
			accepts: vec![(3, vec![0]), (4, vec![1])],
			dominance: Vec::new(),
			declared_len: None,
			raw_accept_ends: None,
			trailing: Vec::new(),
		}
	}

	/// The same shapes with a third rule that also matches `a`, so the state confirming `a`
	/// accepts two candidates and only the shipped dominance relation can decide which one
	/// wins.
	fn contested() -> Self {
		let mut fixture = Self::lexical();
		fixture.rules.push((1, Some("Z")));
		fixture.accepts[0] = (3, vec![0, 2]);
		fixture
	}

	/// The vocabulary this fixture writes: derived from the rules, sorted and deduplicated,
	/// unless a test asked for a specific one.
	fn vocabulary(&self) -> Vec<&'static str> {
		if let Some(vocabulary) = &self.vocabulary {
			return vocabulary.clone();
		}
		let mut vocabulary: Vec<&'static str> =
			self.rules.iter().filter_map(|(_, terminal)| *terminal).collect();
		vocabulary.sort_unstable();
		vocabulary.dedup();
		vocabulary
	}

	fn encode(&self) -> Vec<u8> {
		let vocabulary = self.vocabulary();
		let mut payload = Vec::new();
		payload.push(self.policy);
		push_len(&mut payload, self.rules.len());
		for (tag, terminal) in &self.rules {
			payload.push(*tag);
			if let Some(terminal) = terminal {
				let index = vocabulary.iter().position(|name| *name == *terminal).expect("named");
				push_u32(&mut payload, index as u32);
			}
		}
		push_len(&mut payload, vocabulary.len());
		for terminal in &vocabulary {
			push_len(&mut payload, terminal.len());
			payload.extend_from_slice(terminal.as_bytes());
		}
		push_u32(&mut payload, self.class_count);
		payload.extend_from_slice(&self.byte_class);
		push_len(&mut payload, self.flags.len());
		payload.extend_from_slice(&self.flags);
		push_len(&mut payload, self.transitions.len());
		for &word in &self.transitions {
			push_u32(&mut payload, word);
		}
		push_len(&mut payload, self.accepts.len());
		for &(state, _) in &self.accepts {
			push_u32(&mut payload, state);
		}
		// Both CSR arrays are counted arrays of `u32`, like every other variable-length
		// field of this format.
		push_len(&mut payload, self.accepts.len());
		let total: usize = self.accepts.iter().map(|(_, candidates)| candidates.len()).sum();
		if let Some(ends) = &self.raw_accept_ends {
			for &end in ends {
				push_u32(&mut payload, end);
			}
		} else {
			let mut accounted = 0usize;
			for (_, candidates) in &self.accepts {
				accounted += candidates.len();
				push_u32(&mut payload, accounted as u32);
			}
		}
		push_len(&mut payload, total);
		for (_, candidates) in &self.accepts {
			for &rule in candidates {
				push_u32(&mut payload, rule);
			}
		}
		push_len(&mut payload, self.dominance.len());
		for &(dominant, dominated) in &self.dominance {
			push_u32(&mut payload, dominant);
			push_u32(&mut payload, dominated);
		}

		let mut bytes = Vec::new();
		bytes.extend_from_slice(&self.magic);
		bytes.extend_from_slice(&self.version.to_le_bytes());
		bytes.extend_from_slice(&self.section.to_le_bytes());
		bytes.extend_from_slice(&self.declared_len.unwrap_or(payload.len() as u32).to_le_bytes());
		bytes.extend_from_slice(&payload);
		bytes.extend_from_slice(&self.trailing);
		bytes
	}

	fn decode(&self) -> Result<ScannerArtifact, ScannerArtifactError> {
		ScannerArtifact::from_bytes(&self.encode())
	}
}

fn push_u32(bytes: &mut Vec<u8>, value: u32) { bytes.extend_from_slice(&value.to_le_bytes()); }

/// Counts and string lengths share one `u32` field in this format, with a shared bound.
fn push_len(bytes: &mut Vec<u8>, length: usize) { push_u32(bytes, length as u32); }

/// How a cursor explained an absent token: exhaustion, or a failure with its span.
fn absence(scanner: &DeployedScanner<'_>) -> String {
	match scanner.no_token_cause() {
		NoTokenCause::EndOfInput => "end-of-input".to_owned(),
		NoTokenCause::LexicalFailure(Some(span)) => {
			format!("lexical-failure {}..{}", span.start, span.end)
		}
		NoTokenCause::LexicalFailure(None) => "lexical-failure".to_owned(),
	}
}
/// One lookahead's complete answer, copied out so a later lookahead can be compared with it.
fn answer(scanner: &mut DeployedScanner<'_>) -> (Option<String>, Option<TargetSpan>, NoTokenCause) {
	(scanner.peek().map(str::to_owned), scanner.token_span(), scanner.no_token_cause())
}

/// Drives a deployed cursor the way the executor does, as data a test can compare.
fn drive(artifact: &ScannerArtifact, source: &str) -> Vec<String> {
	let mut scanner = artifact.scanner(source);
	let mut trace = Vec::new();
	loop {
		// Copied out so the lookahead borrow ends before the span is read and before `bump`
		// commits anything.
		let token = scanner.peek().map(str::to_owned);
		match token {
			Some(name) => {
				let span = scanner.token_span().expect("a selected token has a span");
				trace.push(format!("{name} {}..{} cursor={}", span.start, span.end, scanner.offset()));
				scanner.bump();
			}
			None => {
				let eof = scanner.eof_location().map_or(0, |span| span.start);
				trace.push(format!("{} eof={eof}", absence(&scanner)));
				break;
			}
		}
	}
	trace
}

#[test]
fn deployed_tables_tokenize_a_source_without_any_generator_code() {
	let artifact = Fixture::lexical().decode().expect("the fixture is a valid table");
	assert_eq!(
		drive(&artifact, "a a b"),
		vec![
			"A 0..1 cursor=0".to_owned(),
			// The space between the two `a`s is skipped *inside* the next lookahead, which
			// commits nothing: the cursor still names the first byte the consumer has not
			// consumed.
			"A 2..3 cursor=1".to_owned(),
			// `b` matches no rule. The failure span is that byte's full range, and it is not
			// end of input even though it happens to sit at the end of the source.
			"lexical-failure 4..5 eof=5".to_owned(),
		]
	);
	// The terminal spellings a generator-free host can hand a parser.
	let vocabulary: Vec<&str> = artifact.terminal_vocabulary().iter().map(String::as_str).collect();
	assert_eq!(vocabulary, ["A"]);
}

#[test]
fn a_lexeme_ending_at_end_of_input_is_recognized_by_the_end_of_input_column() {
	let artifact = Fixture::lexical().decode().expect("valid");
	// `aa` ends exactly at the end of the source: the second `a`'s acceptance exists only in
	// the end-of-input column of the row reached after consuming it.
	assert_eq!(
		drive(&artifact, "aa"),
		vec![
			"A 0..1 cursor=0".to_owned(),
			"A 1..2 cursor=1".to_owned(),
			"end-of-input eof=2".to_owned(),
		]
	);
	assert_eq!(drive(&artifact, ""), vec!["end-of-input eof=0".to_owned()]);
}

#[test]
fn a_failure_span_covers_the_whole_first_unmatched_scalar() {
	let artifact = Fixture::lexical().decode().expect("valid");
	// `é` is two bytes and matches nothing: the reported span is the scalar's full byte range,
	// so the locator is always a valid slice boundary of the source.
	let source = "aé";
	let trace = drive(&artifact, source);
	assert_eq!(trace[0], "A 0..1 cursor=0");
	let start = source.find('é').expect("fixture input");
	assert_eq!(trace[1], format!("lexical-failure {start}..{} eof={}", source.len(), source.len()));
	assert_eq!(&source[start..], "é");
}

#[test]
fn dominance_carried_by_the_artifact_decides_which_competing_rule_wins() {
	// Dominance is directed: `(2, 0)` means rule 2 dominates rule 0.
	let mut dominant_z = Fixture::contested();
	dominant_z.dominance = vec![(2, 0)];
	let artifact = dominant_z.decode().expect("one survivor");
	assert_eq!(
		drive(&artifact, "aa"),
		vec![
			"Z 0..1 cursor=0".to_owned(),
			"Z 1..2 cursor=1".to_owned(),
			"end-of-input eof=2".to_owned(),
		]
	);

	let mut dominant_a = Fixture::contested();
	dominant_a.dominance = vec![(0, 2)];
	let artifact = dominant_a.decode().expect("one survivor");
	assert_eq!(drive(&artifact, "a").first().expect("one token"), "A 0..1 cursor=0");
}

#[test]
fn an_artifact_re_encodes_to_the_exact_bytes_it_was_decoded_from() {
	let mut resolving = Fixture::contested();
	resolving.dominance = vec![(0, 2)];
	for fixture in [Fixture::lexical(), resolving] {
		let bytes = fixture.encode();
		let artifact = ScannerArtifact::from_bytes(&bytes).expect("valid");
		assert_eq!(artifact.to_bytes().expect("re-encodable"), bytes);
		// The digest identifies the payload the decoder actually validated.
		let again = ScannerArtifact::from_bytes(&artifact.to_bytes().unwrap()).unwrap();
		assert_eq!(artifact.payload_digest(), again.payload_digest());
	}
}

#[test]
fn a_shape_reports_the_dense_row_layout_and_its_denominator() {
	let artifact = Fixture::lexical().decode().expect("valid");
	let shape = artifact.shape();
	assert_eq!(
		(
			shape.rule_count,
			shape.skip_rule_count,
			shape.emitted_rule_count,
			shape.byte_class_count,
			shape.alphabet_width,
			shape.state_count
		),
		(2, 1, 1, 3, 4, 6)
	);
	assert_eq!(shape.transition_cells, 24);
	assert_eq!(shape.addressable_cells, shape.state_count * shape.alphabet_width);
	assert_eq!(shape.accepting_state_count, 2);
	assert_eq!(shape.match_state_count, 2);
	assert_eq!(shape.dead_state_count, 1);
	assert_eq!(shape.candidate_cells, 2);
	assert_eq!(shape.dominance_pair_count, 0);
	// The retained estimate covers the decoded tables, not the scanned input.
	assert!(artifact.estimated_retained_bytes() >= shape.transition_cells * 4);
}

#[test]
fn framing_refusals_name_the_framing_problem() {
	let mut wrong_magic = Fixture::lexical();
	wrong_magic.magic = *b"PYGRUN\0\0";
	assert_eq!(wrong_magic.decode().unwrap_err(), ScannerArtifactError::InvalidMagic);
	// A buffer shorter than the fixed header carries no magic to compare, so it is reported
	// as truncated framing rather than as a wrong format.
	assert_eq!(ScannerArtifact::from_bytes(b"").unwrap_err(), ScannerArtifactError::Truncated);

	let mut version = Fixture::lexical();
	version.version = 2;
	assert_eq!(version.decode().unwrap_err(), ScannerArtifactError::UnsupportedVersion(2));

	// A parser envelope read by a scanner loader is refused as a wrong section, never
	// misparsed as a scanner.
	let mut wrong_section = Fixture::lexical();
	wrong_section.section = 0x504C_414E;
	assert_eq!(wrong_section.decode().unwrap_err(), ScannerArtifactError::WrongSection(0x504C_414E));

	// A payload one byte shorter than its declared length is truncated framing.
	let mut bytes = Fixture::lexical().encode();
	bytes.pop();
	assert_eq!(ScannerArtifact::from_bytes(&bytes).unwrap_err(), ScannerArtifactError::Truncated);

	// A declared length that does not fit the buffer is malformed framing, not a digest over
	// bytes nobody read.
	let mut lying = Fixture::lexical();
	lying.declared_len = Some(1 << 30);
	assert_eq!(lying.decode().unwrap_err(), ScannerArtifactError::Truncated);

	let mut trailing = Fixture::lexical();
	trailing.trailing = vec![0];
	assert_eq!(trailing.decode().unwrap_err(), ScannerArtifactError::TrailingBytes);
}

#[test]
fn policy_and_disposition_refusals_are_explicit() {
	let mut policy = Fixture::lexical();
	// A contextual or otherwise unknown policy is refused by tag rather than executed as a
	// global scanner that silently means something else.
	policy.policy = 2;
	assert_eq!(policy.decode().unwrap_err(), ScannerArtifactError::UnsupportedPolicy(2));

	let mut disposition = Fixture::lexical();
	disposition.rules[0] = (7, None);
	assert_eq!(disposition.decode().unwrap_err(), ScannerArtifactError::UnsupportedDisposition(7));
}

#[test]
fn non_canonical_ordering_is_refused_because_canonical_form_is_the_contract() {
	// Emitted terminals are interned in ascending order; a spelling that sorts before the one
	// before it has no canonical encoding.
	let mut terminals = Fixture::lexical();
	terminals.vocabulary = Some(vec!["B", "A"]);
	assert_eq!(terminals.decode().unwrap_err(), ScannerArtifactError::NonCanonicalTerminals);

	// A duplicate in the vocabulary is the same canonicality failure, and the reason the
	// vocabulary is deduplicated rather than merely sorted.
	let mut duplicate = Fixture::lexical();
	duplicate.vocabulary = Some(vec!["A", "A"]);
	assert_eq!(duplicate.decode().unwrap_err(), ScannerArtifactError::NonCanonicalTerminals);

	// An emitting rule may not name a terminal the vocabulary does not contain. The payload
	// begins at 18, with the policy byte, the rule count, then this rule's disposition tag, so
	// its terminal index is the four bytes at 24.
	let mut outside = Fixture::lexical().encode();
	assert_eq!(outside[23], 1, "disposition tag of the first rule");
	outside[24] = 7;
	assert_eq!(
		ScannerArtifact::from_bytes(&outside).unwrap_err(),
		ScannerArtifactError::TerminalDomain { terminal: 7, terminals: 1 }
	);

	// Byte-class ids must be a dense first-appearance numbering; skipping ids makes the
	// payload non-canonical and the row width dishonest.
	let mut classes = Fixture::lexical();
	classes.byte_class[200] = 4;
	assert_eq!(classes.decode().unwrap_err(), ScannerArtifactError::NonCanonicalByteClasses);

	let mut empty_classes = Fixture::lexical();
	empty_classes.class_count = 0;
	assert_eq!(empty_classes.decode().unwrap_err(), ScannerArtifactError::InvalidLength);

	// Dominance pairs must be ascending and duplicate-free.
	let mut unordered = Fixture::contested();
	unordered.dominance = vec![(2, 0), (0, 2)];
	assert_eq!(unordered.decode().unwrap_err(), ScannerArtifactError::NonCanonicalDominance);

	let mut duplicated = Fixture::contested();
	duplicated.dominance = vec![(0, 2), (0, 2)];
	assert_eq!(duplicated.decode().unwrap_err(), ScannerArtifactError::NonCanonicalDominance);
}

#[test]
fn coordinate_domains_are_checked_before_any_scan_can_read_them() {
	// One cell short: the counted array no longer matches states × (classes + 1).
	let mut width = Fixture::lexical();
	width.transitions.pop();
	assert_eq!(
		width.decode().unwrap_err(),
		ScannerArtifactError::TransitionWidthMismatch { declared: 23, expected: 24 }
	);

	let mut outside = Fixture::lexical();
	outside.transitions[0] = 9;
	assert_eq!(
		outside.decode().unwrap_err(),
		ScannerArtifactError::StateDomain { state: 0, target: 9 }
	);

	let mut rule_outside = Fixture::lexical();
	rule_outside.accepts[0] = (3, vec![7]);
	assert_eq!(
		rule_outside.decode().unwrap_err(),
		ScannerArtifactError::RuleDomain { rule: 7, rules: 2 }
	);

	let mut dominance_outside = Fixture::lexical();
	dominance_outside.dominance = vec![(0, 4)];
	assert_eq!(
		dominance_outside.decode().unwrap_err(),
		ScannerArtifactError::RuleDomain { rule: 4, rules: 2 }
	);
}

#[test]
fn acceptance_data_that_could_not_be_executed_is_refused() {
	// Undefined flag bits would silently change what the walk means.
	let mut flags = Fixture::lexical();
	flags.flags[0] |= 1 << 4;
	assert_eq!(
		flags.decode().unwrap_err(),
		ScannerArtifactError::ReservedFlagBits { state: 0, bits: 1 << 4 }
	);

	// A start state that accepts offers an empty lexeme, which cannot advance a cursor.
	let mut nullable = Fixture::lexical();
	nullable.flags[0] = FLAG_MATCH;
	nullable.accepts.insert(0, (0, vec![0]));
	assert_eq!(nullable.decode().unwrap_err(), ScannerArtifactError::EmptyLexemeAcceptance);

	// Accepting states are strictly ascending.
	let mut unordered = Fixture::lexical();
	unordered.accepts = vec![(4, vec![1]), (3, vec![0])];
	assert_eq!(
		unordered.decode().unwrap_err(),
		ScannerArtifactError::NonAscendingAcceptState { state: 3, previous: 4 }
	);

	// Candidates within a group are strictly ascending.
	let mut unsorted = Fixture::contested();
	unsorted.accepts[0] = (3, vec![2, 0]);
	assert_eq!(
		unsorted.decode().unwrap_err(),
		ScannerArtifactError::NonAscendingCandidate { state: 3 }
	);

	let mut duplicated = Fixture::contested();
	duplicated.accepts[0] = (3, vec![0, 0]);
	assert_eq!(
		duplicated.decode().unwrap_err(),
		ScannerArtifactError::NonAscendingCandidate { state: 3 }
	);

	// A group naming a state outside the state domain also breaks the count agreement with the
	// accepting flags, which is the cheaper and equally decisive refusal.
	let mut outside = Fixture::lexical();
	outside.accepts.push((6, vec![0]));
	assert_eq!(outside.decode().unwrap_err(), ScannerArtifactError::MalformedAcceptanceIndex);

	// A group on a state the flags do not call accepting, with the counts still agreeing.
	let mut unflagged = Fixture::lexical();
	unflagged.flags[3] = 0;
	unflagged.flags[1] = FLAG_MATCH;
	assert_eq!(
		unflagged.decode().unwrap_err(),
		ScannerArtifactError::EmptyAcceptanceGroup { state: 3 }
	);

	// A state cannot be both dead and accepting: the two flags have different consequences for
	// the walk, and no scanner automaton produces their conjunction.
	let mut contradictory = Fixture::lexical();
	contradictory.flags[3] = FLAG_DEAD | FLAG_MATCH;
	assert_eq!(
		contradictory.decode().unwrap_err(),
		ScannerArtifactError::DeadStateAccepting { state: 3 }
	);

	// An accepting flag with no group is an acceptance the walk would reach and silently drop.
	let mut ungrouped = Fixture::lexical();
	ungrouped.accepts.remove(0);
	assert_eq!(ungrouped.decode().unwrap_err(), ScannerArtifactError::MalformedAcceptanceIndex);

	// An EARLIER group end past the candidate array, while the last end accounts the total
	// exactly: the count-agreement check passes and only the per-group bound keeps the decoder
	// from slicing out of range. Hostile framed bytes must be refused, never panic the host.
	let mut hostile_ends = Fixture::lexical();
	hostile_ends.raw_accept_ends = Some(vec![5, 2]);
	assert_eq!(hostile_ends.decode().unwrap_err(), ScannerArtifactError::MalformedAcceptanceIndex);
}

#[test]
fn arbitration_that_is_not_deterministic_is_refused_rather_than_broken_by_a_tie_break() {
	// Two survivors: this table was never globally deterministic at that state.
	let mut competition = Fixture::contested();
	competition.dominance = Vec::new();
	assert_eq!(
		competition.decode().unwrap_err(),
		ScannerArtifactError::UnresolvedCompetition { state: 3 }
	);

	// No survivor: the shipped dominance relation is cyclic on this candidate set.
	let mut cycle = Fixture::contested();
	cycle.dominance = vec![(0, 2), (2, 0)];
	assert_eq!(cycle.decode().unwrap_err(), ScannerArtifactError::ArbitrationCycle { state: 3 });

	// An edge whose dominated partner is not in the group changes nothing: arbitration filters
	// a group by the candidates inside it, so this table is valid and still selects `A`.
	let mut outside_group = Fixture::lexical();
	outside_group.dominance = vec![(1, 0)];
	let artifact = outside_group.decode().expect("valid");
	assert_eq!(artifact.scanner("a").peek(), Some("A"));
}

#[test]
fn malformed_text_is_a_typed_refusal_not_a_panic() {
	let mut spelling = Fixture::lexical();
	spelling.rules[0] = (1, Some("AA"));
	let mut bytes = spelling.encode();
	// Find the length-prefixed spelling itself rather than assuming where it sits: a
	// two-byte length followed by `AA`.
	let start = bytes
		.windows(6)
		.position(|window| window == [2, 0, 0, 0, b'A', b'A'])
		.expect("fixture spelling");
	bytes[start + 4] = 0xff;
	assert_eq!(ScannerArtifact::from_bytes(&bytes).unwrap_err(), ScannerArtifactError::InvalidUtf8);
}

#[test]
fn every_reported_span_is_a_valid_non_empty_slice_of_the_source() {
	let artifact = Fixture::lexical().decode().expect("valid");
	for source in ["", "a", "aa", " ", "a a", "b", "éb", "aé", "  a  b", "\u{1F600}a"] {
		let mut scanner = artifact.scanner(source);
		while scanner.peek().is_some() {
			let span = scanner.token_span().expect("span");
			assert!(span.start < span.end, "empty token in {source:?}");
			let lexeme = &source[span.start..span.end];
			assert_eq!(lexeme.len(), span.end - span.start);
			scanner.bump();
			assert!(scanner.offset() <= source.len());
		}
	}
}

#[test]
fn eof_and_lexical_failure_stay_distinguishable() {
	let artifact = Fixture::lexical().decode().expect("valid");
	let mut scanner = artifact.scanner("a");
	assert_eq!(scanner.peek(), Some("A"));
	scanner.bump();
	assert_eq!(scanner.peek(), None);
	assert_eq!(scanner.no_token_cause(), NoTokenCause::EndOfInput);
	assert_eq!(scanner.eof_location(), Some(TargetSpan { start: 1, end: 1 }));

	let mut failing = artifact.scanner("b");
	assert_eq!(failing.peek(), None);
	assert_eq!(
		failing.no_token_cause(),
		NoTokenCause::LexicalFailure(Some(TargetSpan { start: 0, end: 1 }))
	);
	// The end-of-input *location* is a location, not a classification; `no_token_cause` above
	// is what refuses to call this failure exhaustion.
	assert_eq!(failing.eof_location(), Some(TargetSpan { start: 1, end: 1 }));
	// Bumping without a token does not move the committed cursor.
	failing.bump();
	assert_eq!(failing.offset(), 0);
}

#[test]
fn lookahead_is_transactional_over_trivia() {
	let artifact = Fixture::lexical().decode().expect("valid");
	let mut scanner = artifact.scanner("  a");
	// Lookahead crosses two skipped lexemes and still leaves the cursor where it was; only
	// `bump` commits anything.
	assert_eq!(scanner.peek(), Some("A"));
	assert_eq!(scanner.offset(), 0);
	let mut again = artifact.scanner("  a");
	assert_eq!(again.peek(), Some("A"));
	assert_eq!(again.offset(), 0);
	assert_eq!(again.token_span(), Some(TargetSpan { start: 2, end: 3 }));
	again.bump();
	assert_eq!(again.offset(), 3);
	// The source is exhausted and the skipped lexeme committed with the token, so a further
	// lookahead reports exhaustion rather than rescanning the trivia.
	assert_eq!(again.peek(), None);
	assert_eq!(again.no_token_cause(), NoTokenCause::EndOfInput);
}

#[test]
fn an_absent_token_answers_the_same_way_until_the_cursor_moves() {
	// A deployed cursor answers a repeated lookahead from one acquisition, so the answer it
	// gives cannot drift between the first question and the last: the failure below is read
	// four times and names the same byte every time. Before the outcome was kept, the first
	// thing a repeat did was drop the recorded reason and walk again, so the reason a consumer
	// could see depended on which question it happened to ask after which.
	let artifact = Fixture::lexical().decode().expect("valid");
	let mut scanner = artifact.scanner("b");
	let first = answer(&mut scanner);
	assert_eq!(first.0, None);
	assert_eq!(first.1, None);
	assert_eq!(first.2, NoTokenCause::LexicalFailure(Some(TargetSpan { start: 0, end: 1 })));
	for _ in 0..3 {
		assert_eq!(answer(&mut scanner), first, "a repeat repeats the answer, it does not redecide");
	}
	// Bumping with nothing to commit commits nothing, so it also changes nothing about why
	// there is no token; the end-of-input *location* stays a location.
	scanner.bump();
	assert_eq!(scanner.offset(), 0);
	assert_eq!(scanner.no_token_cause(), first.2);
	assert_eq!(scanner.eof_location(), Some(TargetSpan { start: 1, end: 1 }));
	// A committed token, by contrast, leaves the old reason behind: the cursor moves, and the
	// next position answers for itself.
	let mut scanner = artifact.scanner("ab");
	assert_eq!(scanner.peek(), Some("A"));
	scanner.bump();
	assert_eq!(
		answer(&mut scanner),
		(None, None, NoTokenCause::LexicalFailure(Some(TargetSpan { start: 1, end: 2 })))
	);
	// And a token selected after skipped trivia keeps the span of the token, not of the trivia.
	let mut scanner = artifact.scanner("  b");
	assert_eq!(
		answer(&mut scanner),
		(None, None, NoTokenCause::LexicalFailure(Some(TargetSpan { start: 2, end: 3 })))
	);
}

#[test]
fn transition_occupancy_counts_the_cells_a_walk_can_act_on() {
	let artifact = Fixture::lexical().decode().expect("valid");
	let shape = artifact.shape();
	assert_eq!((shape.state_count, shape.alphabet_width, shape.addressable_cells), (6, 4, 24));
	// A cell counts as occupied when its target is not a dead state, because a transition into
	// the dead state is where the attempt ends: it is a stored byte the walk gets no
	// information from. So only the start row and the two lexeme-interior rows carry live
	// targets here, and the confirmed and dead rows are the scanner's empty rows.
	assert_eq!(
		(0..shape.state_count as u32).map(|state| artifact.row_occupied(state)).collect::<Vec<_>>(),
		vec![2, 4, 4, 0, 0, 0]
	);
	assert_eq!(artifact.occupied_transition_cells(), 10);
	// The measurement hosts report this denominator alongside the parser tables', so the
	// addressable count is the whole dense grid, EOI column included, not the bytes column.
	assert_eq!(shape.alphabet_width, shape.byte_class_count + 1);
}

/// A deployable parser artifact hand-authored with the recognizer module alone, whose dispatch may
/// ask for the given terminal spellings.
///
/// The plan is the smallest one that validates: a single nullable reduction reachable only through
/// the end-of-input action column, so the `A` column stays empty and no transition is needed. Only
/// the dispatch *vocabulary* matters here — that is the half the pairing check reads; what the plan
/// then does with a token is a parser question, settled separately below.
fn plan_bytes_asking_for(terminals: &[&str]) -> Vec<u8> {
	let mut dispatch = RuntimeDispatch {
		terminals: terminals.iter().map(|terminal| (*terminal).to_owned()).collect(),
		nonterminals: vec![],
		action_codes: vec![],
		// One state: one empty transition cell per terminal column (`0` is "no transition").
		nonterminal_targets: vec![],
		reductions: vec![RuntimeReduction {
			node: 0,
			initial: true,
			lhs_rule: 0,
			dispatch_id: None,
			flow_id: None,
		}],
	};
	// One row: every terminal column empty (code 0), the end-of-input column reducing.
	dispatch.action_codes = vec![0; terminals.len()];
	dispatch.action_codes.push(2);
	RuntimePlan {
		grammar: RuntimeGrammar {
			rules: vec![RuntimeRule { name: "Start".into(), entry_node: 0 }],
			nodes: vec![RuntimeNode { rule: 0, reducible: true }],
			edges: vec![],
			axiom_rule: 0,
		},
		start_state: 0,
		states: vec![RuntimeState {
			id: 0,
			candidates: vec![RuntimeCandidate { node: 0, lookahead: vec![RuntimeLookahead::EndOfInput] }],
			base_nodes: vec![],
		}],
		transitions: vec![],
		dispatch,
		initial_terminals: vec![RuntimeInitialSet { node: 0, terminals: vec![], nullable: true }],
		candidate_flows: vec![],
		closure_recipes: vec![],
	}
	.to_bytes()
	.expect("hand-authored plan encodes")
}

#[test]
fn a_deployed_language_links_both_documents_once_and_refuses_a_hole_by_name() {
	let scanner_bytes = Fixture::lexical().encode();

	// The scanner emits only `A`, so a plan that asks for nothing, or for `A`, deploys.
	let language = RuntimeLanguage::load(&plan_bytes_asking_for(&["A"]), &scanner_bytes)
		.expect("a covering pair loads");
	// Recognition then runs over both decoded documents: the single skipped space is trivia, the
	// cursor reaches physical end of input, and the plan's only action there is a reduction.
	language.recognize("  ").expect("trivia only, then end of input");
	// A token the plan can never use reaches the *parser*, not the lexer: the refusal names the
	// token's span, which is only reportable because the deployed table tokenized it.
	let error = language.recognize("a").expect_err("`A` has no action here");
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(error.span, Some(TargetSpan { start: 0, end: 1 }));

	// The pairing is the load-time half of the deployment: a terminal the plan may ask for and the
	// table cannot emit refuses the pair, naming exactly the missing spellings. No pair is ever
	// accepted with a hole for the executor to discover mid-input.
	assert_eq!(
		RuntimeLanguage::load(&plan_bytes_asking_for(&["A", "MISSING"]), &scanner_bytes).unwrap_err(),
		RuntimeLanguageError::Scanner(ScannerArtifactError::UnmatchedTerminals(vec![
			"MISSING".to_owned()
		]))
	);

	// Each document's own defect stays its own report: the pairing never gets to blame a
	// vocabulary for bytes that never validated in the first place.
	assert_eq!(
		RuntimeLanguage::load(&plan_bytes_asking_for(&["A"]), b"not a scanner envelope").unwrap_err(),
		RuntimeLanguageError::Scanner(ScannerArtifactError::InvalidMagic)
	);
	assert!(matches!(
		RuntimeLanguage::load(b"not a parser envelope", &scanner_bytes).unwrap_err(),
		RuntimeLanguageError::Plan(_)
	));

	// The composition opens no second route to the table: the cursor this product hands out is the
	// same walk, with the same answers, as the standalone scanner artifact.
	let standalone = ScannerArtifact::from_bytes(&scanner_bytes).expect("fixture decodes");
	let mut composed = language.scanner("a a");
	let mut alone = standalone.scanner("a a");
	for _ in 0..2 {
		assert_eq!(composed.peek(), alone.peek());
		assert_eq!(composed.token_span(), alone.token_span());
		assert_eq!(composed.offset(), alone.offset());
		composed.bump();
		alone.bump();
	}
	assert_eq!(composed.offset(), alone.offset());
}

#[test]
fn delayed_empty_prefix_acceptance_is_refused_before_execution() {
	for (column, accepting) in [(1, 4), (2, 3), (3, 3)] {
		let mut fixture = Fixture::lexical();
		// The start state stays non-accepting. The first space can select
		// a zero-width skip, the first `a` a zero-width emit, or EOI empty.
		fixture.transitions[column] = accepting;
		assert_eq!(fixture.decode().unwrap_err(), ScannerArtifactError::EmptyLexemeAcceptance);
	}
}

#[test]
fn a_dead_row_must_be_closed_under_bytes_and_eoi() {
	for (column, target) in [(0, 2), (3, 3)] {
		let mut fixture = Fixture::lexical();
		fixture.transitions[5 * 4 + column] = target;
		assert_eq!(
			fixture.decode().unwrap_err(),
			ScannerArtifactError::DeadStateEscape { state: 5, target }
		);
	}
}

#[test]
fn unused_bytes_inside_declared_payload_are_refused() {
	let mut bytes = Fixture::lexical().encode();
	let len = u32::from_le_bytes(bytes[14..18].try_into().unwrap());
	bytes[14..18].copy_from_slice(&(len + 1).to_le_bytes());
	bytes.push(0);
	assert_eq!(ScannerArtifact::from_bytes(&bytes).unwrap_err(), ScannerArtifactError::TrailingBytes);
}

/// A hand-authored literal scanner with one accepting rule. Acceptance is delayed
/// by a byte (or EOI), so every proper prefix, including a partial scalar, stays
/// unflagged. Repeated bytes of a scalar share the same byte class.
fn scalar_fixture(ch: char) -> Fixture {
	let mut encoded = [0; 4];
	let bytes = ch.encode_utf8(&mut encoded).as_bytes();
	let mut fixture = Fixture::lexical();
	let mut alphabet = bytes.to_vec();
	alphabet.sort_unstable();
	alphabet.dedup();
	fixture.byte_class = [0; 256];
	for (index, &byte) in alphabet.iter().enumerate() {
		fixture.byte_class[byte as usize] = (index + 1) as u8;
	}
	fixture.class_count = (alphabet.len() + 1) as u32;
	let width = fixture.class_count as usize + 1;
	let confirmed = bytes.len() + 1;
	let dead = confirmed + 1;
	fixture.rules = vec![(1, Some("A"))];
	fixture.flags = vec![0; dead + 1];
	fixture.flags[confirmed] = FLAG_MATCH;
	fixture.flags[dead] = FLAG_DEAD;
	fixture.transitions = vec![dead as u32; (dead + 1) * width];
	for (position, &byte) in bytes.iter().enumerate() {
		let class = fixture.byte_class[byte as usize] as usize;
		fixture.transitions[position * width + class] = (position + 1) as u32;
	}
	fixture.transitions[bytes.len() * width..confirmed * width].fill(confirmed as u32);
	fixture.accepts = vec![(confirmed as u32, vec![0])];
	fixture
}

#[test]
fn accepting_a_partial_utf8_scalar_is_refused() {
	for ch in ['é', '€', '😀', '\u{0800}', '\u{d7ff}', '\u{10000}', '\u{10ffff}'] {
		let mut encoded = [0; 4];
		let bytes = ch.encode_utf8(&mut encoded).as_bytes();
		let fixture = scalar_fixture(ch);
		let good = fixture.decode().expect("the complete scalar is admissible");
		let source = ch.to_string();
		let mut cursor = good.scanner(&source);
		assert_eq!(cursor.peek(), Some("A"));
		assert_eq!(cursor.token_span(), Some(TargetSpan { start: 0, end: bytes.len() }));
		cursor.bump();
		assert_eq!(cursor.offset(), bytes.len());
		assert_eq!(cursor.peek(), None);

		for split in 1..bytes.len() {
			let mut bad = scalar_fixture(ch);
			let width = bad.class_count as usize + 1;
			let class = bad.byte_class[bytes[split] as usize] as usize;
			let target = (bytes.len() + 1) as u32;
			// A delayed match on the next continuation byte reports the
			// preceding partial scalar as a complete lexeme.
			bad.transitions[split * width + class] = target;
			assert_eq!(
				bad.decode().unwrap_err(),
				ScannerArtifactError::NonScalarLexemeBoundary { state: split as u32, target }
			);
		}
	}
}
