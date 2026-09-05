//! Uncompressed dense execution artifact for the independent LR(1) oracle.
//!
//! This is a bounded execution experiment, not a replacement for the map-based
//! oracle.  Construction copies the already-built canonical automaton into
//! artifact-local indexed arrays so its runtime can be differentially checked
//! against [`super::runtime`].

use super::grammar::{Look, Sym};
use super::lr1::{Action, Lr1};

/// A dense, uncompressed LR(1) artifact.
pub struct DenseLr1 {
	pub cfg: super::grammar::Cfg,
	state_count: usize,
	terminal_count: usize,
	nonterminal_count: usize,
	actions: Vec<Action>,
	gotos: Vec<Option<usize>>,
}

impl DenseLr1 {
	/// Number of indexed action cells, including the EOF column.
	pub fn action_slots(&self) -> usize { self.actions.len() }

	/// Number of indexed goto cells.
	pub fn goto_slots(&self) -> usize { self.gotos.len() }

	/// Compiles the canonical automaton into direct-indexed action and goto arrays.
	///
	/// The final action column is the EOF sentinel; grammar terminals occupy the
	/// preceding columns. Missing entries remain [`Action::Error`].
	pub fn build(lr: &Lr1) -> Self {
		let state_count = lr.states.len();
		let terminal_count = lr.cfg.term_names.len();
		let nonterminal_count = lr.cfg.nt_names.len();
		let action_width = terminal_count.checked_add(1).expect("LR action width overflow");
		// This is an internal artifact over validated, bounded oracle inputs; an
		// overflow is corruption, not a recoverable parser rejection.
		let action_slots =
			state_count.checked_mul(action_width).expect("LR action table size overflow");
		let goto_slots =
			state_count.checked_mul(nonterminal_count).expect("LR goto table size overflow");
		let mut actions = vec![Action::Error; action_slots];
		for (&(state, look), &action) in &lr.action {
			let column = match look {
				Look::Term(terminal) => terminal as usize,
				Look::Eof => terminal_count,
			};
			if state < state_count && column <= terminal_count {
				actions[state * action_width + column] = action;
			}
		}

		let mut gotos = vec![None; goto_slots];
		for (&(state, symbol), &target) in &lr.goto {
			let Sym::Nont(nonterminal) = symbol else { continue };
			let column = nonterminal as usize;
			if state < state_count && column < nonterminal_count {
				gotos[state * nonterminal_count + column] = Some(target);
			}
		}

		Self { cfg: lr.cfg.clone(), state_count, terminal_count, nonterminal_count, actions, gotos }
	}

	fn action(&self, state: usize, look: Look) -> Action {
		if state >= self.state_count {
			return Action::Error;
		}
		let column = match look {
			Look::Term(terminal) if (terminal as usize) < self.terminal_count => terminal as usize,
			Look::Eof => self.terminal_count,
			Look::Term(_) => return Action::Error,
		};
		self.actions[state * (self.terminal_count + 1) + column]
	}

	fn goto(&self, state: usize, nonterminal: u32) -> Option<usize> {
		if state >= self.state_count || (nonterminal as usize) >= self.nonterminal_count {
			return None;
		}
		self.gotos[state * self.nonterminal_count + nonterminal as usize]
	}

	/// Returns whether `tokens` followed by the implicit EOF marker is accepted.
	pub fn recognizes(&self, tokens: &[u32]) -> bool {
		const MAX_STEPS: u64 = 1_000_000;
		let mut stack = vec![0usize];
		let mut position = 0usize;
		let mut steps = 0u64;
		while steps < MAX_STEPS {
			steps += 1;
			let look = tokens.get(position).copied().map_or(Look::Eof, Look::Term);
			let Some(&state) = stack.last() else { return false };
			match self.action(state, look) {
				Action::Accept => return true,
				Action::Shift(next) => {
					stack.push(next);
					position += 1;
				}
				Action::Reduce(production) => {
					let Some(rule) = self.cfg.prods.get(production) else { return false };
					if rule.rhs.len() >= stack.len() {
						return false;
					}
					stack.truncate(stack.len() - rule.rhs.len());
					let Some(&top) = stack.last() else { return false };
					let Some(next) = self.goto(top, rule.lhs) else { return false };
					stack.push(next);
				}
				Action::Error => return false,
			}
		}
		false
	}
}

#[cfg(test)]
mod tests {
	use super::DenseLr1;
	use crate::oracle::grammar::{Cfg, Sym};
	use crate::oracle::lr1;

	fn grammar() -> Cfg {
		let mut cfg = Cfg::new(vec!["a".into()], vec!["S".into(), "S'".into()], 1);
		cfg.add_prod(0, vec![Sym::Term(0)]);
		cfg.add_prod(1, vec![Sym::Nont(0)]);
		cfg
	}

	#[test]
	fn indexed_runtime_matches_map_runtime() {
		let lr = lr1::build(&grammar());
		let dense = DenseLr1::build(&lr);
		for input in [vec![], vec![0], vec![0, 0], vec![7]] {
			assert_eq!(dense.recognizes(&input), crate::oracle::runtime::recognizes(&lr, &input));
		}
		assert!(dense.recognizes(&[0]));
		assert!(!dense.recognizes(&[]));
	}
}
