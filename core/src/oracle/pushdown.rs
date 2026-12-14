//! Reference LR(1) recognition: a plain pushdown driver.
//!
//! Named for the mechanism it drives rather than for a deployment domain: the
//! crate's generator-free execution domain is `crate::recognizer`, while this
//! driver is differential evidence that never participates in production
//! recognition.
//!
//! Consumes a token stream of terminal ids followed by an implicit EOF marker
//! and returns whether the stream is accepted by the independently built LR(1)
//! automaton. It has no target-input error-class semantics (that is outside this
//! reference's profile); it only distinguishes acceptance from rejection.

use super::grammar::Look;
use super::lr1::{Action, Lr1};

/// A hard bound so a malformed table can never spin forever.
const MAX_STEPS: u64 = 1_000_000;

/// Returns whether `tokens` (terminal ids) followed by EOF is accepted.
pub fn recognizes(lr: &Lr1, tokens: &[u32]) -> bool {
	let mut stack: Vec<usize> = vec![0];
	let mut pos = 0usize;
	let mut steps: u64 = 0;
	while steps < MAX_STEPS {
		steps += 1;
		let look = if pos < tokens.len() { Look::Term(tokens[pos]) } else { Look::Eof };
		let action =
			*lr.action.get(&(*stack.last().expect("nonempty stack"), look)).unwrap_or(&Action::Error);
		match action {
			Action::Accept => return true,
			Action::Shift(next) => {
				stack.push(next);
				pos += 1;
			}
			Action::Reduce(prod) => {
				let n = lr.cfg.prods[prod].rhs.len();
				for _ in 0..n {
					stack.pop();
				}
				let top = *stack.last().expect("nonempty stack after pop");
				let lhs = super::grammar::Sym::Nont(lr.cfg.prods[prod].lhs);
				match lr.goto.get(&(top, lhs)) {
					Some(&next) => stack.push(next),
					None => return false,
				}
			}
			Action::Error => return false,
		}
	}
	false
}
