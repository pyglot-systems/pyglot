//! Uncompressed dense execution artifact for the independent LR(1) oracle.
//!
//! This is a bounded execution experiment, not a replacement for the map-based
//! oracle.  Construction copies the already-built canonical automaton into
//! artifact-local indexed arrays so its runtime can be differentially checked
//! against [`super::pushdown`].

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

/// Operation counts from one dense-LR run; this diagnostic path is not timed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DenseLrProfile {
	pub action_lookups: u64,
	pub goto_lookups: u64,
	pub shifts: u64,
	pub reductions: u64,
	pub accepted: u64,
	pub consumed_tokens: u64,
	pub popped_states: u64,
	pub pushed_states: u64,
	pub maximum_stack_depth: usize,
	pub steps: u64,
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
	pub fn recognizes(&self, tokens: &[u32]) -> bool { self.run::<false>(tokens).0 }

	/// Runs an operation-count probe for one pretokenized input.
	///
	/// This path deliberately returns deterministic table-operation counts rather
	/// than timing them; use the unprofiled `recognizes` method for throughput.
	#[cfg(feature = "backend-bench")]
	pub fn recognizes_profiled(&self, tokens: &[u32]) -> (bool, DenseLrProfile) {
		self.run::<true>(tokens)
	}

	fn run<const PROFILE: bool>(&self, tokens: &[u32]) -> (bool, DenseLrProfile) {
		const MAX_STEPS: u64 = 1_000_000;
		let mut profile = DenseLrProfile::default();
		let mut stack = vec![0usize];
		let mut position = 0usize;
		let mut steps = 0u64;
		profile.maximum_stack_depth = stack.len();
		while steps < MAX_STEPS {
			steps += 1;
			if PROFILE {
				profile.steps += 1;
				profile.action_lookups += 1;
			}
			let look = tokens.get(position).copied().map_or(Look::Eof, Look::Term);
			let Some(&state) = stack.last() else { return (false, profile) };
			match self.action(state, look) {
				Action::Accept => {
					if PROFILE {
						profile.accepted += 1;
					}
					return (true, profile);
				}
				Action::Shift(next) => {
					stack.push(next);
					position += 1;
					if PROFILE {
						profile.shifts += 1;
						profile.consumed_tokens += 1;
						profile.pushed_states += 1;
						profile.maximum_stack_depth = profile.maximum_stack_depth.max(stack.len());
					}
				}
				Action::Reduce(production) => {
					let Some(rule) = self.cfg.prods.get(production) else { return (false, profile) };
					if rule.rhs.len() >= stack.len() {
						return (false, profile);
					}
					stack.truncate(stack.len() - rule.rhs.len());
					let Some(&top) = stack.last() else { return (false, profile) };
					if PROFILE {
						profile.goto_lookups += 1;
					}
					let Some(next) = self.goto(top, rule.lhs) else { return (false, profile) };
					stack.push(next);
					if PROFILE {
						profile.reductions += 1;
						profile.popped_states += rule.rhs.len() as u64;
						profile.pushed_states += 1;
						profile.maximum_stack_depth = profile.maximum_stack_depth.max(stack.len());
					}
				}
				Action::Error => return (false, profile),
			}
		}
		(false, profile)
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
			assert_eq!(dense.recognizes(&input), crate::oracle::pushdown::recognizes(&lr, &input));
		}
		assert!(dense.recognizes(&[0]));
		assert!(!dense.recognizes(&[]));
	}

	#[cfg(feature = "backend-bench")]
	#[test]
	fn profiled_run_counts_dense_table_operations_without_changing_acceptance() {
		let dense = DenseLr1::build(&lr1::build(&grammar()));
		let (accepted, profile) = dense.recognizes_profiled(&[0]);
		assert!(accepted);
		assert_eq!(profile.action_lookups, profile.steps);
		assert_eq!(profile.shifts, 1);
		assert_eq!(profile.reductions, 1);
		assert_eq!(profile.goto_lookups, profile.reductions);
		assert_eq!(profile.consumed_tokens, 1);
		assert_eq!(profile.popped_states, 1);
		assert_eq!(profile.pushed_states, 2);
		assert_eq!(profile.accepted, 1);
	}
}
