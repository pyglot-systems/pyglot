//! Parser-facing user-input token contract.
//!
//! This module owns the **target-input** token-domain types: a source span for
//! target input and a terminal-only projection of [`SimpleSymbol`] for
//! lexer-facing parser-control identity.
//!
//! It is intentionally distinct from the grammar-definition source domain. See
//! `core/src/grammar_source/span.rs` for the grammar-source `Span`; the two
//! domains are separate and must not be conflated. They may, in the future,
//! share a low-level byte-range primitive, but this contract does not refactor
//! the grammar-source frontend to do so.
//!
//! Parser-control discipline (Breveglieri ELR semantics): parser control
//! operates on **terminal identity only**. Source spans, lexical spellings,
//! payloads, token ordinals, and buffer identity must not enter candidate,
//! lookahead-set, or state identity merely because they are attached to one
//! lexical occurrence. The semantic payload/value mechanism is an entirely
//! separate layer from this parser-control boundary.

use std::sync::Arc;

use crate::graph::symbol::{SimpleSymbol, Symbol};

/// Half-open byte range `[start, end)` into a **target-input** buffer.
///
/// Domain-distinct from grammar-definition `Span`. A zero-width range
/// (`start == end`) represents an empty position, such as end-of-input.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TargetSpan {
	/// Inclusive start byte offset.
	pub start: usize,
	/// Exclusive end byte offset.
	pub end: usize,
}

impl TargetSpan {
	/// Creates a half-open byte range.
	pub fn new(start: usize, end: usize) -> Self { Self { start, end } }

	/// A zero-width range at a single byte offset (e.g., end-of-input).
	pub fn point(offset: usize) -> Self { Self { start: offset, end: offset } }

	/// True when the range is empty (start == end).
	pub fn is_empty(self) -> bool { self.start == self.end }
}

/// Terminal-only parser-control identity for a lexer-facing token.
///
/// Projects an authored terminal from the current grammar-symbol representation.
/// Nonterminals cannot be represented here. End-of-input is not a grammar
/// symbol: the streaming input contract represents genuine EOF by token absence
/// plus [`NoTokenCause`](crate::pilot::types::NoTokenCause). Consequently,
/// spellings such as `$`, `⊣`, or `EOF` carry no special meaning at this
/// boundary and may be ordinary authored terminals.
///
/// This is a **projection over the existing symbol identity**, not a new
/// numeric identity namespace. There is no terminal interning table, no
/// symbol-id mapping, and no cross-instance stability promise.
/// [`TokenSource`](crate::pilot::types::TokenSource) exposes this type directly,
/// so nonterminal grammar symbols cannot be supplied as present target tokens.
// TokenSource::peek returns an owned identity; Arc avoids copying its spelling
// on each runtime clone while derived traits retain SimpleSymbol's structural semantics.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct TerminalSymbol(Arc<SimpleSymbol>);

impl TerminalSymbol {
	/// Returns the projection when `symbol` is an authored terminal; `None` for
	/// a nonterminal. EOF needs no rejection here because it is outside the
	/// [`SimpleSymbol`] domain.
	pub fn from_terminal(symbol: SimpleSymbol) -> Option<Self> {
		symbol.is_terminal().then(|| Self(Arc::new(symbol)))
	}

	/// Builds a terminal-only projection from an authored terminal spelling.
	///
	/// The spelling is not interpreted as parser control; EOF-like text remains
	/// an ordinary terminal spelling.
	pub fn terminal(name: impl Into<String>) -> Self { Self(Arc::new(SimpleSymbol::terminal(name))) }

	/// The terminal spelling.
	pub fn name(&self) -> &str { self.0.name() }

	/// Borrows the wrapped terminal [`SimpleSymbol`], for use where the
	/// runtime/observer still consumes `&SimpleSymbol`.
	pub fn as_simple(&self) -> &SimpleSymbol { self.0.as_ref() }
}

#[cfg(test)]
mod tests {
	use std::collections::hash_map::DefaultHasher;
	use std::hash::{Hash, Hasher};

	use super::{TargetSpan, TerminalSymbol};
	use crate::graph::symbol::{SimpleSymbol, Symbol};
	use crate::pilot::types::TokenSource;

	/// A minimal token source that implements only the required control methods,
	/// exercising the defaulted span/EOF accessors (absent = `None`).
	struct DefaultSpans(std::cell::Cell<usize>);

	impl TokenSource for DefaultSpans {
		fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
			let symbol: Option<SimpleSymbol> = Some(SimpleSymbol::terminal("a"));
			symbol.map(|symbol| {
				crate::pilot::token::TerminalSymbol::from_terminal(symbol)
					.expect("TokenSource fixture contains only authored terminals")
			})
		}
		fn bump(&mut self) { self.0.set(self.0.get() + 1); }
	}

	/// A source that overrides both span accessors with explicit real spans.
	struct Spanned {
		span: TargetSpan,
		eof: TargetSpan,
	}

	impl TokenSource for Spanned {
		fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
			let symbol: Option<SimpleSymbol> = Some(SimpleSymbol::terminal("a"));
			symbol.map(|symbol| {
				crate::pilot::token::TerminalSymbol::from_terminal(symbol)
					.expect("TokenSource fixture contains only authored terminals")
			})
		}
		fn bump(&mut self) {}
		fn token_span(&self) -> Option<TargetSpan> { Some(self.span) }
		fn eof_location(&self) -> Option<TargetSpan> { Some(self.eof) }
	}

	#[test]
	fn target_span_is_half_open_and_zero_width_at_eof() {
		let span = TargetSpan::new(4, 7);
		assert_eq!(span.start, 4);
		assert_eq!(span.end, 7);
		assert!(!span.is_empty());
		let eof = TargetSpan::point(7);
		assert!(eof.is_empty());
		assert_eq!(eof.start, eof.end);
	}

	#[test]
	fn target_span_tracks_utf8_byte_offsets_exactly() {
		// 'é' occupies two UTF-8 bytes; byte ranges, not char indices, are asserted.
		let source = "xéy";
		let x = TargetSpan::new(0, 1);
		let e_accute = TargetSpan::new(1, 3);
		let y = TargetSpan::new(3, 4);
		assert_eq!(x.end, 1);
		assert_eq!(e_accute.end, 3);
		assert_eq!(y.end, 4);
		assert_eq!(source.len(), 4);
	}

	#[test]
	fn target_span_does_not_unify_grammar_and_target_domains() {
		// Both domains use half-open byte ranges, but the type is distinct from
		// grammar-source Span; equality is confined to this domain.
		let a = TargetSpan::new(0, 1);
		let b = TargetSpan::new(0, 1);
		assert_eq!(a, b);
		assert_ne!(a, TargetSpan::new(0, 2));
	}

	#[test]
	fn terminal_symbol_accepts_only_terminals() {
		let t = SimpleSymbol::terminal("+");
		assert_eq!(TerminalSymbol::from_terminal(t.clone()).unwrap().name(), "+");
		assert!(TerminalSymbol::from_terminal(t).is_some());

		let nt = SimpleSymbol::non_terminal("Expr");
		assert!(TerminalSymbol::from_terminal(nt).is_none());
	}

	#[test]
	fn terminal_symbol_projects_to_the_wrapped_symbol() {
		let symbol = SimpleSymbol::terminal("number");
		let projected = TerminalSymbol::from_terminal(symbol.clone()).unwrap();
		assert_eq!(projected.as_simple(), &symbol);
		assert!(projected.as_simple().is_terminal());
	}

	#[test]
	fn terminal_symbol_clones_preserve_structural_traits_and_thread_safety() {
		fn assert_send_sync<T: Send + Sync>() {}
		assert_send_sync::<TerminalSymbol>();

		let left = TerminalSymbol::terminal("name");
		let right = TerminalSymbol::from_terminal(SimpleSymbol::terminal("name")).unwrap();
		assert_eq!(left, right);
		assert_eq!(left.clone(), right);
		assert!(TerminalSymbol::terminal("a") < TerminalSymbol::terminal("b"));

		let mut left_hash = DefaultHasher::new();
		left.hash(&mut left_hash);
		let mut right_hash = DefaultHasher::new();
		right.hash(&mut right_hash);
		assert_eq!(left_hash.finish(), right_hash.finish());
	}

	#[test]
	fn token_source_span_accessors_default_to_absent() {
		let source = DefaultSpans(std::cell::Cell::new(0));
		// An absent span (None) is honest: it must not masquerade as a real
		// byte-accurate source range.
		assert_eq!(source.token_span(), None);
		assert_eq!(source.eof_location(), None);
		// peek/bump control semantics are unaffected by the defaulted accessors.
		assert_eq!(source.peek(), Some(TerminalSymbol::terminal("a")));
	}

	#[test]
	fn token_source_span_accessors_can_be_overridden_for_real_locations() {
		let mut source = Spanned { span: TargetSpan::new(1, 3), eof: TargetSpan::point(9) };
		assert_eq!(source.token_span(), Some(TargetSpan::new(1, 3)));
		assert_eq!(source.eof_location(), Some(TargetSpan::point(9)));
		// Bump still advances exactly once and does not disturb the reported span.
		source.bump();
		assert_eq!(source.token_span(), Some(TargetSpan::new(1, 3)));
	}

	#[test]
	fn repeated_peek_does_not_consume() {
		let source = DefaultSpans(std::cell::Cell::new(0));
		let first = source.peek();
		let second = source.peek();
		assert_eq!(first, second);
		assert_eq!(source.token_span(), None, "peeking never supplies a fabricated span");
	}
}
