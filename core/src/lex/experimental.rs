//! Test-only probes for lexical requirements beyond one stateless regular DFA.
//!
//! These small transducers isolate mechanism contracts; they are not public
//! APIs, full language lexers, or a proposed universal stateful-scanner design.

use std::ops::Range;

/// The byte range of a Lua-style long-bracket body and the byte after its close.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LongBracket {
	body: Range<usize>,
	end: usize,
}

/// Recognizes `[=*[ ... ]=*]`, remembering the opener's exact `=` count.
fn lua_long_bracket(source: &str, opener: usize) -> Option<LongBracket> {
	let bytes = source.as_bytes();
	if bytes.get(opener) != Some(&b'[') {
		return None;
	}
	let mut body_start = opener + 1;
	while bytes.get(body_start) == Some(&b'=') {
		body_start += 1;
	}
	if bytes.get(body_start) != Some(&b'[') {
		return None;
	}
	let equal_count = body_start - opener - 1;
	body_start += 1;
	let mut at = body_start;
	while at < bytes.len() {
		if bytes[at] == b']' {
			let mut close = at + 1;
			while bytes.get(close) == Some(&b'=') {
				close += 1;
			}
			if close - at - 1 == equal_count && bytes.get(close) == Some(&b']') {
				return Some(LongBracket { body: body_start..at, end: close + 1 });
			}
		}
		at += 1;
	}
	None
}

/// Skips one Rust-style nested block comment using an unbounded depth counter.
fn rust_nested_comment_end(source: &str, start: usize) -> Option<usize> {
	let bytes = source.as_bytes();
	if bytes.get(start..start + 2)? != b"/*" {
		return None;
	}
	let mut depth = 1usize;
	let mut at = start + 2;
	while at < bytes.len() {
		if bytes.get(at..at + 2) == Some(b"/*") {
			depth = depth.checked_add(1)?;
			at += 2;
		} else if bytes.get(at..at + 2) == Some(b"*/") {
			depth -= 1;
			at += 2;
			if depth == 0 {
				return Some(at);
			}
		} else {
			at += source[at..].chars().next()?.len_utf8();
		}
	}
	None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delimiter {
	Open(char),
	Close(char),
	Other,
}

#[derive(Clone, Debug)]
struct PhysicalLine {
	/// Visual indentation column as computed by the upstream indentation scanner.
	indent: usize,
	/// Whether the line contains code rather than only whitespace/comment trivia.
	has_code: bool,
	/// Structural delimiter observations from already-lexed tokens.
	delimiters: Vec<Delimiter>,
	/// Whether the physical line ends in explicit backslash continuation.
	explicit_continuation: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LayoutToken {
	Indent,
	Dedent,
	Newline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayoutError {
	MismatchedDelimiter,
	UnclosedDelimiter,
	DanglingExplicitContinuation,
	InconsistentDedent,
}

/// Transforms physical-line observations into Python-like layout tokens.
///
/// This prototype assumes indentation columns and already-recognized delimiter
/// tokens; it isolates stack/layout semantics from string/comment lexing and tab
/// expansion. Blank lines do not alter indentation or terminate logical lines.
fn python_layout(lines: &[PhysicalLine]) -> Result<Vec<LayoutToken>, LayoutError> {
	let mut indents = vec![0usize];
	let mut delimiters: Vec<char> = Vec::new();
	let mut continued = false;
	let mut output = Vec::new();
	for line in lines.iter().filter(|line| line.has_code) {
		if !continued && delimiters.is_empty() {
			let top = *indents.last().unwrap();
			if line.indent > top {
				indents.push(line.indent);
				output.push(LayoutToken::Indent);
			} else if line.indent < top {
				while line.indent < *indents.last().unwrap() {
					indents.pop();
					output.push(LayoutToken::Dedent);
				}
				if line.indent != *indents.last().unwrap() {
					return Err(LayoutError::InconsistentDedent);
				}
			}
		}
		for delimiter in &line.delimiters {
			match *delimiter {
				Delimiter::Open(open) => delimiters.push(open),
				Delimiter::Close(close) => {
					let open = delimiters.pop().ok_or(LayoutError::MismatchedDelimiter)?;
					let expected = match open {
						'(' => ')',
						'[' => ']',
						'{' => '}',
						_ => return Err(LayoutError::MismatchedDelimiter),
					};
					if close != expected {
						return Err(LayoutError::MismatchedDelimiter);
					}
				}
				Delimiter::Other => {}
			}
		}
		continued = line.explicit_continuation || !delimiters.is_empty();
		if !continued {
			output.push(LayoutToken::Newline);
		}
	}
	if !delimiters.is_empty() {
		return Err(LayoutError::UnclosedDelimiter);
	}
	if continued {
		return Err(LayoutError::DanglingExplicitContinuation);
	}
	while indents.len() > 1 {
		indents.pop();
		output.push(LayoutToken::Dedent);
	}
	Ok(output)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoToken {
	Identifier,
	Literal,
	Break,
	Continue,
	Fallthrough,
	Return,
	Increment,
	Decrement,
	RightParen,
	RightBracket,
	RightBrace,
	Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoInput {
	Token(GoToken),
	Newline { at: usize },
	BlockCommentWithNewline { at: usize },
	BlockCommentWithoutNewline,
	Eof { at: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoOutput {
	Token(GoToken),
	Semicolon { at: usize },
}

fn can_end_go_statement(token: GoToken) -> bool {
	matches!(
		token,
		GoToken::Identifier
			| GoToken::Literal
			| GoToken::Break
			| GoToken::Continue
			| GoToken::Fallthrough
			| GoToken::Return
			| GoToken::Increment
			| GoToken::Decrement
			| GoToken::RightParen
			| GoToken::RightBracket
			| GoToken::RightBrace
	)
}

/// Inserts Go-like semicolons after eligible final tokens at newline and EOF.
fn go_semicolons(input: &[GoInput]) -> Vec<GoOutput> {
	let mut output = Vec::new();
	let mut previous_can_end = false;
	for event in input {
		match *event {
			GoInput::Token(token) => {
				output.push(GoOutput::Token(token));
				previous_can_end = can_end_go_statement(token);
			}
			GoInput::Newline { at } | GoInput::BlockCommentWithNewline { at } => {
				if previous_can_end {
					output.push(GoOutput::Semicolon { at });
				}
				previous_can_end = false;
			}
			GoInput::BlockCommentWithoutNewline => {}
			GoInput::Eof { at } => {
				if previous_can_end {
					output.push(GoOutput::Semicolon { at });
				}
				previous_can_end = false;
			}
		}
	}
	output
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn lua_delimiter_register_requires_exact_opener_match_in_strings_and_comments() {
		let source = "[==[ α ]=] still body ]==] trailing";
		let token = lua_long_bracket(source, 0).unwrap();
		assert_eq!(&source[token.body], " α ]=] still body ");
		assert_eq!(&source[token.end..], " trailing");
		let comment = "--[=[ comment ]==] still comment ]=] code";
		let comment_token = lua_long_bracket(comment, 2).unwrap();
		assert_eq!(&comment[comment_token.body], " comment ]==] still comment ");
		assert_eq!(&comment[comment_token.end..], " code");
		let long_opener = format!("[{}[x]{}]", "=".repeat(300), "=".repeat(300));
		assert_eq!(lua_long_bracket(&long_opener, 0).unwrap().end, long_opener.len());
	}

	#[test]
	fn rust_nested_comments_use_depth_and_reject_unclosed_input() {
		let source = "/* outer /* inner */ still outer */tail";
		assert_eq!(rust_nested_comment_end(source, 0), Some(source.find("tail").unwrap()));
		assert_eq!(rust_nested_comment_end("/* /* nested */", 0), None);
	}

	#[test]
	fn python_layout_uses_indentation_stack_and_suppresses_joined_newlines() {
		let lines = [
			PhysicalLine { indent: 0, has_code: true, delimiters: vec![], explicit_continuation: false },
			PhysicalLine { indent: 4, has_code: true, delimiters: vec![], explicit_continuation: false },
			PhysicalLine { indent: 4, has_code: true, delimiters: vec![], explicit_continuation: false },
			PhysicalLine { indent: 0, has_code: true, delimiters: vec![], explicit_continuation: false },
		];
		assert_eq!(
			python_layout(&lines).unwrap(),
			[
				LayoutToken::Newline,
				LayoutToken::Indent,
				LayoutToken::Newline,
				LayoutToken::Newline,
				LayoutToken::Dedent,
				LayoutToken::Newline,
			]
		);
		let continued = [
			PhysicalLine {
				indent: 0,
				has_code: true,
				delimiters: vec![Delimiter::Open('('), Delimiter::Other],
				explicit_continuation: false,
			},
			PhysicalLine {
				indent: 9,
				has_code: true,
				delimiters: vec![Delimiter::Other, Delimiter::Close(')')],
				explicit_continuation: false,
			},
		];
		assert_eq!(python_layout(&continued).unwrap(), [LayoutToken::Newline]);
		let inconsistent = [
			PhysicalLine { indent: 0, has_code: true, delimiters: vec![], explicit_continuation: false },
			PhysicalLine { indent: 4, has_code: true, delimiters: vec![], explicit_continuation: false },
			PhysicalLine { indent: 2, has_code: true, delimiters: vec![], explicit_continuation: false },
		];
		assert_eq!(python_layout(&inconsistent), Err(LayoutError::InconsistentDedent));
		let dangling_continuation =
			[PhysicalLine { indent: 0, has_code: true, delimiters: vec![], explicit_continuation: true }];
		assert_eq!(
			python_layout(&dangling_continuation),
			Err(LayoutError::DanglingExplicitContinuation)
		);
	}

	#[test]
	fn every_specified_terminating_token_class_is_eligible_for_insertion() {
		use GoInput as I;
		use GoOutput as O;
		use GoToken as T;
		for token in [
			T::Identifier,
			T::Literal,
			T::Break,
			T::Continue,
			T::Fallthrough,
			T::Return,
			T::Increment,
			T::Decrement,
			T::RightParen,
			T::RightBracket,
			T::RightBrace,
		] {
			assert_eq!(
				go_semicolons(&[I::Token(token), I::Eof { at: 99 }]),
				[O::Token(token), O::Semicolon { at: 99 }]
			);
		}
		assert_eq!(go_semicolons(&[I::Token(T::Other), I::Eof { at: 99 }]), [O::Token(T::Other)]);
	}

	#[test]
	fn go_semicolon_transform_tracks_previous_token_and_comment_newlines() {
		use GoInput as I;
		use GoOutput as O;
		use GoToken as T;
		assert_eq!(
			go_semicolons(&[
				I::Token(T::Identifier),
				I::Newline { at: 1 },
				I::Token(T::Identifier),
				I::Token(T::Other),
				I::Newline { at: 4 },
				I::Token(T::RightParen),
				I::BlockCommentWithNewline { at: 6 },
				I::Token(T::Return),
				I::Eof { at: 8 },
			]),
			[
				O::Token(T::Identifier),
				O::Semicolon { at: 1 },
				O::Token(T::Identifier),
				O::Token(T::Other),
				O::Token(T::RightParen),
				O::Semicolon { at: 6 },
				O::Token(T::Return),
				O::Semicolon { at: 8 },
			]
		);
		assert_eq!(
			go_semicolons(&[
				I::Token(T::Identifier),
				I::BlockCommentWithoutNewline,
				I::Token(T::Other),
				I::Newline { at: 3 },
			]),
			[O::Token(T::Identifier), O::Token(T::Other),]
		);
	}
}
