//! Checked conversion from source UTF-8 byte offsets to line/character positions.
//!
//! Parser and scanner spans remain half-open UTF-8 byte offsets into one source
//! snapshot. This module provides a reusable conversion at editor/protocol
//! boundaries without changing that core span identity or coordinate system.

use thiserror::Error;

use crate::pilot::token::TargetSpan;

/// Character-unit convention for positions exposed to a text consumer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PositionEncoding {
	/// UTF-8 code units (bytes) within the line.
	Utf8,
	/// UTF-16 code units within the line, as used by the default LSP encoding.
	Utf16,
	/// Unicode scalar values within the line.
	Utf32,
}

/// Zero-based line and character position in one selected encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextPosition {
	pub line: u32,
	pub character: u32,
}

/// Half-open range in line/character coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextRange {
	pub start: TextPosition,
	pub end: TextPosition,
}

/// Failure to map a byte span into line/character coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TextSourceMapError {
	#[error("byte offset {offset} is past source length {source_len}")]
	OffsetOutOfBounds { offset: usize, source_len: usize },
	#[error("byte offset {offset} is not a UTF-8 character boundary")]
	NotCharBoundary { offset: usize },
	#[error("target span start {start} is after end {end}")]
	ReversedSpan { start: usize, end: usize },
	#[error("source position exceeds the protocol's u32 coordinate limit")]
	CoordinateOverflow,
}

#[derive(Clone, Copy, Debug)]
struct Line {
	start: usize,
	content_end: usize,
}

/// A line index bound to one immutable UTF-8 source snapshot.
///
/// Offsets must be within the source and on UTF-8 scalar boundaries. Newline
/// bytes are not part of a line's character count: an offset within CR, LF, or
/// CRLF is represented as the preceding line's end; the offset after the full
/// line ending is the next line's column zero. Mapping a span never clamps or
/// rounds an invalid byte offset.
#[derive(Clone, Debug)]
pub struct TextSourceMap<'source> {
	source: &'source str,
	lines: Vec<Line>,
}

impl<'source> TextSourceMap<'source> {
	/// Indexes line starts and content ends in `source`, recognizing LF, CRLF,
	/// and lone-CR line endings. The source borrow prevents reuse with another
	/// snapshot whose byte offsets may differ.
	pub fn new(source: &'source str) -> Self {
		let bytes = source.as_bytes();
		let mut lines = Vec::new();
		let mut line_start = 0;
		let mut cursor = 0;
		while cursor < bytes.len() {
			match bytes[cursor] {
				b'\n' => {
					lines.push(Line { start: line_start, content_end: cursor });
					cursor += 1;
					line_start = cursor;
				}
				b'\r' => {
					lines.push(Line { start: line_start, content_end: cursor });
					cursor += 1;
					if bytes.get(cursor) == Some(&b'\n') {
						cursor += 1;
					}
					line_start = cursor;
				}
				_ => cursor += 1,
			}
		}
		lines.push(Line { start: line_start, content_end: bytes.len() });
		Self { source, lines }
	}

	/// Converts one UTF-8 byte offset into a zero-based line/character position.
	///
	/// The byte offset is validated rather than silently clamped or moved to a
	/// nearby scalar boundary. Character counts follow `encoding`; line endings
	/// are excluded from the count. The source and offset must be from the same
	/// immutable snapshot used to construct this map.
	pub fn byte_offset_to_position(
		&self,
		byte_offset: usize,
		encoding: PositionEncoding,
	) -> Result<TextPosition, TextSourceMapError> {
		if byte_offset > self.source.len() {
			return Err(TextSourceMapError::OffsetOutOfBounds {
				offset: byte_offset,
				source_len: self.source.len(),
			});
		}
		if !self.source.is_char_boundary(byte_offset) {
			return Err(TextSourceMapError::NotCharBoundary { offset: byte_offset });
		}
		let line_index = self.lines.partition_point(|line| line.start <= byte_offset).saturating_sub(1);
		let line = self.lines[line_index];
		let content_offset = byte_offset.min(line.content_end);
		let prefix = &self.source[line.start..content_offset];
		let character = match encoding {
			PositionEncoding::Utf8 => prefix.len(),
			PositionEncoding::Utf16 => prefix.encode_utf16().count(),
			PositionEncoding::Utf32 => prefix.chars().count(),
		};
		Ok(TextPosition {
			line: u32::try_from(line_index).map_err(|_| TextSourceMapError::CoordinateOverflow)?,
			character: u32::try_from(character).map_err(|_| TextSourceMapError::CoordinateOverflow)?,
		})
	}

	/// Converts a validated half-open parser/token span to an encoded text range.
	pub fn target_span_to_range(
		&self,
		span: TargetSpan,
		encoding: PositionEncoding,
	) -> Result<TextRange, TextSourceMapError> {
		if span.start > span.end {
			return Err(TextSourceMapError::ReversedSpan { start: span.start, end: span.end });
		}
		Ok(TextRange {
			start: self.byte_offset_to_position(span.start, encoding)?,
			end: self.byte_offset_to_position(span.end, encoding)?,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::{PositionEncoding, TextPosition, TextSourceMap, TextSourceMapError};
	use crate::pilot::token::TargetSpan;

	#[test]
	fn every_utf8_boundary_maps_to_expected_utf8_utf16_and_utf32_positions() {
		let source = "A😀é\nB\r\nC\rD";
		let map = TextSourceMap::new(source);
		let encodings = [PositionEncoding::Utf8, PositionEncoding::Utf16, PositionEncoding::Utf32];
		let cases = [
			(0, 0, 0, 0, 0),
			(1, 0, 1, 1, 1),
			(5, 0, 5, 3, 2),
			(7, 0, 7, 4, 3),
			(8, 1, 0, 0, 0),
			(9, 1, 1, 1, 1),
			(10, 1, 1, 1, 1),
			(11, 2, 0, 0, 0),
			(12, 2, 1, 1, 1),
			(13, 3, 0, 0, 0),
			(14, 3, 1, 1, 1),
		];
		for (offset, line, utf8, utf16, utf32) in cases {
			assert!(source.is_char_boundary(offset));
			for (encoding, character) in encodings.into_iter().zip([utf8, utf16, utf32]) {
				assert_eq!(
					map.byte_offset_to_position(offset, encoding),
					Ok(TextPosition { line, character }),
					"offset {offset} in {encoding:?}"
				);
			}
		}
		for offset in 0..=source.len() {
			if !source.is_char_boundary(offset) {
				for encoding in encodings {
					assert_eq!(
						map.byte_offset_to_position(offset, encoding),
						Err(TextSourceMapError::NotCharBoundary { offset })
					);
				}
			}
		}
	}

	#[test]
	fn line_endings_have_stable_positions_including_crlf_interiors() {
		let map = TextSourceMap::new("A\nB\r\nC\rD");
		let position = |offset| map.byte_offset_to_position(offset, PositionEncoding::Utf16).unwrap();
		assert_eq!(position(1), TextPosition { line: 0, character: 1 });
		assert_eq!(position(2), TextPosition { line: 1, character: 0 });
		assert_eq!(position(3), TextPosition { line: 1, character: 1 });
		assert_eq!(position(4), TextPosition { line: 1, character: 1 });
		assert_eq!(position(5), TextPosition { line: 2, character: 0 });
		assert_eq!(position(6), TextPosition { line: 2, character: 1 });
		assert_eq!(position(7), TextPosition { line: 3, character: 0 });
		assert_eq!(position(8), TextPosition { line: 3, character: 1 });
	}

	#[test]
	fn empty_and_trailing_newline_have_a_final_empty_line() {
		let empty = TextSourceMap::new("");
		assert_eq!(
			empty.byte_offset_to_position(0, PositionEncoding::Utf8),
			Ok(TextPosition { line: 0, character: 0 })
		);
		let trailing = TextSourceMap::new("x\n");
		assert_eq!(
			trailing.byte_offset_to_position(2, PositionEncoding::Utf8),
			Ok(TextPosition { line: 1, character: 0 })
		);
	}

	#[test]
	fn target_spans_convert_as_half_open_ranges_and_reject_bad_offsets() {
		let map = TextSourceMap::new("😀x");
		assert_eq!(
			map.target_span_to_range(TargetSpan::new(0, 4), PositionEncoding::Utf16),
			Ok(super::TextRange {
				start: TextPosition { line: 0, character: 0 },
				end: TextPosition { line: 0, character: 2 },
			})
		);
		assert_eq!(
			map.byte_offset_to_position(2, PositionEncoding::Utf16),
			Err(TextSourceMapError::NotCharBoundary { offset: 2 })
		);
		assert_eq!(
			map.byte_offset_to_position(6, PositionEncoding::Utf16),
			Err(TextSourceMapError::OffsetOutOfBounds { offset: 6, source_len: 5 })
		);
		assert_eq!(
			map.target_span_to_range(TargetSpan::new(4, 1), PositionEncoding::Utf16),
			Err(TextSourceMapError::ReversedSpan { start: 4, end: 1 })
		);
	}
}
