use crate::pilot::elr0::pilot_graph::PilotGraph;
use crate::pilot::recognizer::TokenSource;

use crate::pilot::types::{ParseError, ParseErrorKind, ParserObserver};








/// Run the pilot graph as an ELR(0) recognizer.
/// - Deterministic: at most one outgoing edge per input symbol.
/// - No reductions performed here; reducible items mean “accept at end”.
pub fn recognize_elr0(
	pilot: &PilotGraph,
	tokens: &mut dyn TokenSource,
	mut observer: Option<&mut dyn ParserObserver>,
) -> Result<(), ParseError> {
	let mut state = pilot.start_state_id();
	loop {
		match tokens.peek() {
			None => {
				// End of input: accept if state has any reducible item, else error.
				if pilot.state_has_reducible(state) {
					return Ok(());
				}
				let expected = pilot.expected_terminals(state);
				let err = ParseError {
					kind: ParseErrorKind::EarlyEof,
					position: 0, // unknown—depends on your lexer; keep 0 for now
					state_id: state,
					expected,
				};
				if let Some(ref mut obs) = observer {
					obs.on_error(&err);
				}
				return Err(err);
			}
			Some(tok) => {
				if let Some(next) = pilot.transition(state, tok.kind) {
					if let Some(ref mut obs) = observer {
						obs.on_shift(state, tok.kind, next);
					}
					state = next;
					tokens.bump();
					continue;
				}
				// Unexpected token at this state.
				let expected = pilot.expected_terminals(state);
				let err = ParseError {
					kind: ParseErrorKind::UnexpectedToken,
					position: tok.position,
					state_id: state,
					expected,
				};
				if let Some(ref mut obs) = observer {
					obs.on_error(&err);
				}
				return Err(err);
			}
		}
	}
}
