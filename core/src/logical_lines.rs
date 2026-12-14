//! The shared logical-line model for the authored source front ends.
//!
//! Pyglot's authored sources delimit declarations with *logical* newlines:
//! the Unicode newline characters LF, VT, FF, CR, NEL, LS and PS, with CRLF
//! coalesced into a single boundary. This module is the one owner of that
//! model:
//!
//! - [`is_logical_line_terminator`] is the single predicate every front end
//!   consults for "does this character end a logical line";
//! - [`terminator_len_at`] is the single owner of the CR/LF coalescing rule
//!   for a terminator at a known offset;
//! - [`logical_lines`] iterates a source's logical lines in original UTF-8
//!   byte coordinates, for consumers that work on whole lines (the combined
//!   source's section splitter).
//!
//! # Why one owner
//!
//! Before this module the combined-source section splitter recognized only
//! LF/CRLF line ends while both authoring front ends' lexers already
//! recognized the full terminator set, so whether a `lexer`/`parser` section
//! header was honored depended on the container's line endings. That was a
//! source-shape inconsistency, not a layout dialect: this module corrects the
//! shape without adding directive heuristics, and contextual keywords remain
//! valid names.
//!
//! # Coordinates and rejected simplifications
//!
//! Every coordinate is an offset into the **original** source bytes. There
//! is no source reconstruction and no normalize-then-offset arithmetic:
//! diagnostics slice the original file, so a terminator whose UTF-8 encoding
//! spans two bytes (CRLF, NEL) or three (LS, PS) must still leave every span
//! exact.
//! [`str::lines`] is deliberately not used: it splits only on LF and its
//! trailing-remainder semantics differ from the contract below.
//!
//! # Division of labour and mirrors
//!
//! Token-level front ends (the grammar-source and lexer-source lexers) share
//! the *predicate* and the coalescing rule but emit one token per logical
//! newline; they do not need the whole-line iterator. The generated
//! grammar-source scanner (`syntax::grammar::lexer_generated`) is built from
//! programmatic `RegularExpression` values whose line-terminator class is
//! this same set expressed as native scalar ranges, not from a second textual
//! regex; the handwritten-vs-generated differential tests pin the two front
//! ends' token streams together.

/// The authored-source logical line terminator set: LF, VT, FF, CR, NEL,
/// LS, PS — the Unicode newline characters.
///
/// A CR optionally coalesces with an immediately following LF into one
/// boundary; [`terminator_len_at`] and [`logical_lines`] own that coalescing,
/// while this predicate recognizes only the single-character members. The set
/// is the language contract shared by the grammar-source and lexer-source
/// front ends and by the combined-source section splitter.
pub fn is_logical_line_terminator(c: char) -> bool {
	matches!(c, '\n' | '\u{000B}' | '\u{000C}' | '\r' | '\u{0085}' | '\u{2028}' | '\u{2029}')
}

/// Byte length of the logical terminator starting at `at`: 1 for LF, VT, FF
/// and CR, 2 for a CR immediately followed by an LF (one coalesced CRLF
/// boundary) and for NEL, 3 for LS and PS, and 0 when `at` does not start a
/// terminator or lies at end of source. The length is the terminator's UTF-8
/// encoding, so a single-character terminator is not one byte in general.
///
/// `at` must be a char boundary of `source`; callers arrive here having just
/// decoded a terminator character at it. A CR at end of source has length 1:
/// nothing follows it to coalesce, and nothing is swallowed.
pub fn terminator_len_at(source: &str, at: usize) -> usize {
	let Some(c) = source[at..].chars().next() else { return 0 };
	if !is_logical_line_terminator(c) {
		return 0;
	}
	let len = c.len_utf8();
	// CRLF is one logical boundary: the LF directly after a CR is part of this
	// terminator, never the next line's content and never a boundary of its own.
	// `at + 1` is a valid offset because the CR occupies exactly one byte.
	let coalesced = c == '\r' && source[at + 1..].starts_with('\n');
	len + usize::from(coalesced)
}

/// One logical line of a source, in original UTF-8 byte coordinates.
///
/// The three fields form the `(start, content_end, next_start)` triple:
/// `source[start..content_end]` is the line's content and
/// `source[content_end..next_start]` is exactly the line's terminator (empty
/// for the final remainder).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LogicalLine {
	/// First byte of the line's content: just past the previous line's
	/// terminator, or zero for the first line.
	pub start: usize,
	/// First byte of the line's terminator, so `source[start..content_end]` is
	/// the line's content. Equals `next_start` for the final remainder.
	pub content_end: usize,
	/// First byte just past the whole terminator — for a CR, an immediately
	/// following LF is consumed as part of this one boundary. Equals
	/// `source.len()` for the final remainder.
	pub next_start: usize,
}

/// Iterates the logical lines of `source`, each item in original UTF-8 byte
/// coordinates.
///
/// # Contract
///
/// For every item, `source[start..content_end]` is the line's content and
/// `source[content_end..next_start]` is exactly its terminator — one
/// character, or CRLF as one two-byte boundary. The final remainder is always
/// emitted, even when empty:
///
/// - a source ending in a terminator yields a trailing empty line
///   `(len, len, len)`;
/// - an empty source yields the single line `(0, 0, 0)`;
/// - an unterminated final line is emitted with
///   `content_end == next_start == len`.
///
/// The always-emitted remainder is what keeps a header or declaration on an
/// unterminated final line visible to whole-line consumers, and what preserves
/// the current meaning of empty logical lines; an iterator that stopped at the
/// first unterminated remainder would silently drop exactly those lines.
///
/// # Invariants
///
/// - Items are contiguous and non-overlapping: each item's `start` equals the
///   previous item's `next_start`.
/// - Coordinates never cross a scalar boundary: the scan advances by decoded
///   characters, so every coordinate slices the source.
/// - A CR at end of source terminates the line alone; nothing is swallowed and
///   nothing panics.
pub fn logical_lines(source: &str) -> impl Iterator<Item = LogicalLine> + '_ {
	let mut cursor = 0;
	let mut exhausted = false;
	std::iter::from_fn(move || {
		if exhausted {
			return None;
		}
		let start = cursor;
		// Scan the remainder for the next terminator. `char_indices` keeps the
		// scan on scalar boundaries, so multibyte content never yields a
		// coordinate that cannot slice the source.
		let found = source[cursor..].char_indices().find_map(|(offset, ch)| {
			is_logical_line_terminator(ch).then(|| {
				let at = cursor + offset;
				LogicalLine { start, content_end: at, next_start: at + terminator_len_at(source, at) }
			})
		});
		match found {
			Some(line) => {
				cursor = line.next_start;
				Some(line)
			}
			None => {
				exhausted = true;
				Some(LogicalLine { start, content_end: source.len(), next_start: source.len() })
			}
		}
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	// Unit-level invariants live with the implementation; the cross-form
	// evidence and the pipeline behaviour are pinned in
	// `tests/logical_lines.rs` and `tests/logical_lines_combined.rs`.

	#[test]
	fn cr_at_end_of_source_is_a_terminator_of_length_one() {
		assert_eq!(terminator_len_at("a\r", 1), 1);
		assert_eq!(terminator_len_at("a\r\n", 1), 2);
		assert_eq!(terminator_len_at("a\r\nb", 1), 2);
		assert_eq!(terminator_len_at("a\r\rb", 1), 1);
		assert_eq!(terminator_len_at("a\n", 1), 1);
		assert_eq!(terminator_len_at("a", 1), 0, "end of source is not a terminator");
		assert_eq!(terminator_len_at("aé", 1), 0, "a non-terminator is length zero");
	}

	#[test]
	fn iterator_coordinates_slice_the_original_source() {
		// Every emitted coordinate pair slices the source, and the content
		// slices reassemble the source's lines exactly.
		let source = "# ä\nlexer\r\n\u{2028}S = \"é\"\r";
		let mut rebuilt = String::new();
		let mut cursor = 0;
		for line in logical_lines(source) {
			assert!(source.is_char_boundary(line.start));
			assert!(source.is_char_boundary(line.content_end));
			assert!(source.is_char_boundary(line.next_start));
			assert!(line.start <= line.content_end);
			assert!(line.content_end <= line.next_start);
			assert_eq!(line.start, cursor, "lines are contiguous");
			rebuilt.push_str(&source[line.start..line.content_end]);
			cursor = line.next_start;
		}
		assert_eq!(cursor, source.len(), "the scan consumes the whole source");
		// The LS terminates the empty line between the CRLF and the declaration,
		// so it is a boundary here, not content.
		assert_eq!(rebuilt, "# älexerS = \"é\"", "content reassembles the lines");
	}
}
