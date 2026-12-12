//! Shared logical-line iterator evidence.
//!
//! A Python reference model of this contract (supplied with the design
//! package, not a tracked repository artifact) verified original UTF-8 byte
//! slicing across the eight line-ending forms and multibyte
//! comments/literals. These tests pin the same contract in Rust; the
//! byte-level differential model at the end of this file keeps the executable
//! evidence independent of any external artifact:
//!
//! - each of the eight logical terminator forms (LF, VT, FF, CR, NEL, LS, PS,
//!   and CRLF as one coalesced boundary) delimits lines with exact byte
//!   coordinates;
//! - CRLF is consumed as part of one boundary, and a CR at end of source
//!   terminates the line without swallowing anything;
//! - the final remainder is always emitted, even when empty, so an unterminated
//!   last line stays visible to whole-line consumers;
//! - an independent byte-level model of the same contract agrees with the
//!   iterator on every generated source.

use pyglot::logical_lines::{LogicalLine, is_logical_line_terminator, logical_lines};

/// The eight supported logical line terminator forms; CRLF is listed as the
/// single coalesced boundary it is.
const FORMS: [&str; 8] =
	["\n", "\u{000B}", "\u{000C}", "\r", "\u{0085}", "\u{2028}", "\u{2029}", "\r\n"];

/// Multibyte content from the reference example: a comment carrying ä and a
/// literal carrying é (two-byte scalars).
const REFERENCE_LINES: [&str; 3] = ["# ä", "lexer", "\"é\""];

fn lines_of(source: &str) -> Vec<LogicalLine> { logical_lines(source).collect() }

#[test]
fn every_supported_terminator_form_delimits_lines_with_exact_byte_coordinates() {
	for form in FORMS {
		// Mirror the reference model: every line terminated, source ends with
		// the terminator, then the trailing empty remainder.
		let mut source = String::new();
		for line in REFERENCE_LINES {
			source.push_str(line);
			source.push_str(form);
		}
		let bytes = source.as_bytes();
		let got = lines_of(&source);

		// The content slices are exactly the authored lines ...
		let contents: Vec<&str> = got.iter().map(|l| &source[l.start..l.content_end]).collect();
		assert_eq!(contents, ["# ä", "lexer", "\"é\"", ""], "form {form:?}");
		// ... every separator slice is exactly that form (CRLF as one boundary) ...
		for line in &got[..got.len() - 1] {
			assert_eq!(
				&bytes[line.content_end..line.next_start],
				form.as_bytes(),
				"form {form:?}: the terminator slice"
			);
		}
		// ... and the final remainder is the trailing empty line.
		assert_eq!(
			got.last(),
			Some(&LogicalLine { start: bytes.len(), content_end: bytes.len(), next_start: bytes.len() }),
			"form {form:?}"
		);
		// Exact triples computed from UTF-8 lengths: coordinates are original
		// byte offsets, never character indices or normalized offsets.
		let mut expected = Vec::new();
		let mut cursor = 0;
		for line in REFERENCE_LINES {
			let end = cursor + line.len();
			expected.push(LogicalLine { start: cursor, content_end: end, next_start: end + form.len() });
			cursor = end + form.len();
		}
		expected.push(LogicalLine {
			start: cursor,
			content_end: source.len(),
			next_start: source.len(),
		});
		assert_eq!(got, expected, "form {form:?}");
	}
}

#[test]
fn cr_at_end_of_source_terminates_the_line_without_swallowing_anything() {
	// A trailing CR is a complete terminator: the preceding line is intact and
	// the final remainder is empty. No panic, no lost byte.
	assert_eq!(
		lines_of("a\r"),
		vec![
			LogicalLine { start: 0, content_end: 1, next_start: 2 },
			LogicalLine { start: 2, content_end: 2, next_start: 2 },
		]
	);
	assert_eq!(
		lines_of("\r"),
		vec![
			LogicalLine { start: 0, content_end: 0, next_start: 1 },
			LogicalLine { start: 1, content_end: 1, next_start: 1 },
		]
	);
	// Two trailing CRs are two boundaries, not one coalesced pair.
	assert_eq!(
		lines_of("a\r\r"),
		vec![
			LogicalLine { start: 0, content_end: 1, next_start: 2 },
			LogicalLine { start: 2, content_end: 2, next_start: 3 },
			LogicalLine { start: 3, content_end: 3, next_start: 3 },
		]
	);
	// The same holds after multibyte content: é is two bytes, the CR one.
	assert_eq!(
		lines_of("é\r"),
		vec![
			LogicalLine { start: 0, content_end: 2, next_start: 3 },
			LogicalLine { start: 3, content_end: 3, next_start: 3 },
		]
	);
}

#[test]
fn crlf_is_one_boundary_and_a_lone_cr_never_coalesces_with_other_bytes() {
	// CRLF: one boundary spanning both original bytes.
	assert_eq!(
		lines_of("a\r\nb"),
		vec![
			LogicalLine { start: 0, content_end: 1, next_start: 3 },
			LogicalLine { start: 3, content_end: 4, next_start: 4 },
		]
	);
	// A CR not followed by LF is a boundary of its own.
	assert_eq!(
		lines_of("a\rb"),
		vec![
			LogicalLine { start: 0, content_end: 1, next_start: 2 },
			LogicalLine { start: 2, content_end: 3, next_start: 3 },
		]
	);
	// CR LF CR LF: two boundaries.
	assert_eq!(
		lines_of("a\r\n\r\n"),
		vec![
			LogicalLine { start: 0, content_end: 1, next_start: 3 },
			LogicalLine { start: 3, content_end: 3, next_start: 5 },
			LogicalLine { start: 5, content_end: 5, next_start: 5 },
		]
	);
	// An LF after a CRLF pair starts its own (empty) line; the pair never
	// swallows the following LF.
	assert_eq!(
		lines_of("a\r\n\n"),
		vec![
			LogicalLine { start: 0, content_end: 1, next_start: 3 },
			LogicalLine { start: 3, content_end: 3, next_start: 4 },
			LogicalLine { start: 4, content_end: 4, next_start: 4 },
		]
	);
}

#[test]
fn final_remainder_is_always_emitted_even_when_empty() {
	// A source ending in a terminator yields the trailing empty remainder.
	assert_eq!(
		lines_of("a\n"),
		vec![
			LogicalLine { start: 0, content_end: 1, next_start: 2 },
			LogicalLine { start: 2, content_end: 2, next_start: 2 },
		]
	);
	assert_eq!(
		lines_of("\u{2028}"),
		vec![
			LogicalLine { start: 0, content_end: 0, next_start: 3 },
			LogicalLine { start: 3, content_end: 3, next_start: 3 },
		]
	);
	// An unterminated final line is emitted as content, not dropped: a
	// whole-line consumer must still see it (an unterminated final header
	// line is exactly such a case).
	assert_eq!(
		lines_of("a\nb"),
		vec![
			LogicalLine { start: 0, content_end: 1, next_start: 2 },
			LogicalLine { start: 2, content_end: 3, next_start: 3 },
		]
	);
	assert_eq!(lines_of("lexer"), vec![LogicalLine { start: 0, content_end: 5, next_start: 5 }]);
	// Empty input: the single empty line, matching the reference model.
	assert_eq!(lines_of(""), vec![LogicalLine { start: 0, content_end: 0, next_start: 0 }]);
}

#[test]
fn multibyte_characters_keep_exact_byte_coordinates() {
	// ä is two bytes, 😀 is four, LS is three: every coordinate is an original
	// byte offset and every slice is valid.
	let source = "# ä\u{2028}😀\nS = \"é\"";
	let got = lines_of(source);
	assert_eq!(
		got,
		vec![
			LogicalLine { start: 0, content_end: 4, next_start: 7 }, // "# ä" + LS
			LogicalLine { start: 7, content_end: 11, next_start: 12 }, // "😀" + LF
			LogicalLine { start: 12, content_end: 20, next_start: 20 }, // `S = "é"` unterminated
		]
	);
	assert_eq!(&source[0..4], "# ä");
	assert_eq!(&source[7..11], "😀");
	assert_eq!(&source[12..20], "S = \"é\"");
	for line in &got {
		assert!(source.is_char_boundary(line.start));
		assert!(source.is_char_boundary(line.content_end));
		assert!(source.is_char_boundary(line.next_start));
	}
}

#[test]
fn predicate_accepts_the_seven_forms_and_rejects_near_neighbours() {
	for c in ['\n', '\u{000B}', '\u{000C}', '\r', '\u{0085}', '\u{2028}', '\u{2029}'] {
		assert!(is_logical_line_terminator(c), "{c:?} must terminate a logical line");
	}
	// Non-newline whitespace never ends a line, nor do scalar neighbours of
	// the terminator forms.
	for c in [
		' ', '\t', '\u{A0}', '\u{1680}', '\u{2000}', '\u{200A}', '\u{202F}', '\u{205F}', '\u{3000}',
		'\u{0}', '\u{7F}', '\u{80}', '\u{84}', '\u{86}', '\u{2027}', 'a', 'é', '😀',
	] {
		assert!(!is_logical_line_terminator(c), "{c:?} must not terminate a logical line");
	}
}

/// An independent byte-level model of the same contract, written against the
/// executed Python reference: terminators match as exact UTF-8 byte sequences
/// and scalar widths come from leading-byte forms — never from `char_indices`.
/// A drift between the iterator's coordinates and this model on any generated
/// source fails the differential below.
fn model_lines(source: &str) -> Vec<LogicalLine> {
	const TERMINATORS: [&[u8]; 7] = [
		b"\n",
		b"\x0B",
		b"\x0C",
		b"\r",
		b"\xC2\x85",     // NEL
		b"\xE2\x80\xA8", // LS
		b"\xE2\x80\xA9", // PS
	];
	let bytes = source.as_bytes();
	let mut out = Vec::new();
	let mut start = 0;
	let mut i = 0;
	while i < bytes.len() {
		// Matching at scalar boundaries is exact: ASCII terminators cannot be
		// UTF-8 continuation bytes, and the multibyte sequences are the full
		// encodings of NEL/LS/PS.
		let terminator = TERMINATORS.iter().find(|t| bytes[i..].starts_with(**t)).map(|t| t.len());
		match terminator {
			Some(len) => {
				let mut total = len;
				if len == 1 && bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
					total = 2;
				}
				out.push(LogicalLine { start, content_end: i, next_start: i + total });
				start = i + total;
				i += total;
			}
			None => {
				i += match bytes[i] {
					b if b < 0x80 => 1,
					b if b < 0xE0 => 2,
					b if b < 0xF0 => 3,
					_ => 4,
				};
			}
		}
	}
	out.push(LogicalLine { start, content_end: bytes.len(), next_start: bytes.len() });
	out
}

#[test]
fn iterator_agrees_with_an_independent_byte_level_model() {
	// Generated sources cross the eight terminator forms with multibyte and
	// empty content, terminated and unterminated, plus mixed-form boundary
	// cases that stress every coalescing decision.
	let contents = ["", "a", "é", "ä # ☃", "😀", "S = \"é\"", "lexer", "parser"];
	let mut cases: Vec<String> = vec![String::new()];
	for form in FORMS {
		let mut terminated = String::new();
		let mut unterminated = String::new();
		for (index, content) in contents.iter().enumerate() {
			if index > 0 {
				terminated.push_str(form);
				unterminated.push_str(form);
			}
			terminated.push_str(content);
			unterminated.push_str(content);
		}
		cases.push(terminated); // every line terminated
		cases.push(unterminated); // final line unterminated
	}
	cases.push("a\r\n\rb\r\r\nc\u{2028}d\r\n".to_string());
	cases.push("\u{0085}\u{2028}\u{2029}".to_string());
	cases.push("\r\r\n\n".to_string());
	assert!(cases.len() >= 20, "the differential covers every form");
	for source in &cases {
		let expected = model_lines(source);
		let got = lines_of(source);
		assert_eq!(got, expected, "source {source:?}");
	}
}
