//! ELR(0) recognizer over the Macro-State Graph.
//!
//! Consumes a token stream using the ELR(0) pilot produced by `elr0::builder`.
//! This is a recognizer (accept/reject) — no tree building, no recovery.
//!
//! Algorithm (ELR(0)):
//! - Maintain current macro-state `S`.
//! - For each input terminal `t`, if there is an outgoing terminal edge from `S`
//!   labeled `t`, shift to its target; otherwise error.
//! - On end-of-input (⊣), accept iff `S` contains at least one reducible item.
//!
//! Non-goals: lookaheads (ELR(1)+), error recovery, AST construction.
//! We’ll extend this with observer hooks and richer errors as needed.

use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::elr0::pilot_graph::PilotGraph;

/// A compact error for ELR(0) recognition.
pub struct RecognizerError {
	/// Macro-state where we failed.
	pub state_id: u32,
	/// The terminal we couldn't consume (or `⊣`).
	pub got: SimpleSymbol,
	/// Terminals available from this state (for messages/tooling).
	pub expected: Vec<SimpleSymbol>,
}

/// # Token Source Abstraction
///
/// Unified trait for reading terminal symbols during parsing.
/// Minimal requirement is `next()`. The source **must** return the
/// same unique EOF (`⊣`) symbol when input is exhausted.
pub trait TokenSource {
	/// Pulls the next terminal symbol from the stream.
	/// Should yield the EOF (`⊣`) symbol when input ends.
	fn next(&mut self) -> SimpleSymbol;

	/// Optional preview (unused by this ELR(0) driver).
	fn peek(&self) -> Option<TokenView<'_>> { None }

	/// Optional consume after peek (unused by this ELR(0) driver).
	fn bump(&mut self) {}
}

/// Token view (reserved for richer drivers).
pub struct TokenView<'a> {
	pub kind: &'a str,   // e.g., "id", "+", "NUM"
	pub lexeme: &'a str, // slice for display (optional)
	pub position: usize, // byte offset / token index
}

/// Run the ELR(0) recognizer. Returns `Ok(())` on full acceptance.
pub fn run(pilot: &PilotGraph, mut src: impl TokenSource) -> Result<(), RecognizerError> {
	let mut state = pilot.start_state_id();

	loop {
		let tok = src.next();
		let name = tok.name();

		// Treat the unique EOF symbol as end of input
		if name == "⊣" {
			if pilot.state_has_reducible(state) {
				return Ok(());
			}
			let expected_names = pilot.expected_terminals(state);
			let expected_syms = expected_names
				.into_iter()
				.map(SimpleSymbol::terminal)
				.collect::<Vec<_>>();
			return Err(RecognizerError { state_id: state, got: tok, expected: expected_syms });
		}

		// Deterministic transition on a terminal
		if let Some(next) = pilot.transition(state, name) {
			state = next;
			continue;
		}

		// Unexpected terminal at this state
		let expected_names = pilot.expected_terminals(state);
		let expected_syms = expected_names
			.into_iter()
			.map(SimpleSymbol::terminal)
			.collect::<Vec<_>>();
		return Err(RecognizerError { state_id: state, got: tok, expected: expected_syms });
	}
}
