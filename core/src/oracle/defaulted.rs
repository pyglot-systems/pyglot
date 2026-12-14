//! Exact default-action LR artifact.
//!
//! Each row selects its modal action over the complete terminal-plus-EOF
//! universe, including implicit Error cells. Only deviations are retained as
//! exceptions. Because lookup returns the row default for an absent exception,
//! this is semantically exact rather than the common parser-generator shortcut
//! that silently changes error timing.

use std::collections::BTreeMap;

use super::grammar::{Look, Sym};
use super::lr1::{Action, Lr1};

pub struct DefaultedLr1 {
	pub cfg: super::grammar::Cfg,
	defaults: Vec<Action>,
	exceptions: BTreeMap<(usize, usize), Action>,
	goto: BTreeMap<(usize, u32), usize>,
	terminal_count: usize,
}

impl DefaultedLr1 {
	/// Compiles each complete terminal/EOF row into a modal action plus exact
	/// exceptions. This is physical compression only: absent cells still mean
	/// `Error`, so failure behavior remains identical to the canonical table.
	pub fn build(lr: &Lr1) -> Self {
		let terminal_count = lr.cfg.term_names.len();
		let width = terminal_count + 1;
		let mut defaults = Vec::with_capacity(lr.states.len());
		let mut exceptions = BTreeMap::new();
		for state in 0..lr.states.len() {
			let actions = (0..width)
				.map(|column| {
					lr.action.get(&(state, look(column, terminal_count))).copied().unwrap_or(Action::Error)
				})
				.collect::<Vec<_>>();
			let default = actions.iter().copied().fold(Action::Error, |best, action| {
				let best_count = actions.iter().filter(|candidate| **candidate == best).count();
				let count = actions.iter().filter(|candidate| **candidate == action).count();
				if count > best_count { action } else { best }
			});
			defaults.push(default);
			for (column, action) in
				actions.into_iter().enumerate().filter(|(_, action)| *action != default)
			{
				exceptions.insert((state, column), action);
			}
		}
		let goto = lr
			.goto
			.iter()
			.filter_map(|(&(state, symbol), &target)| match symbol {
				Sym::Nont(nt) => Some(((state, nt), target)),
				Sym::Term(_) => None,
			})
			.collect();
		Self { cfg: lr.cfg.clone(), defaults, exceptions, goto, terminal_count }
	}

	fn action(&self, state: usize, lookahead: Look) -> Action {
		let column = match lookahead {
			Look::Term(term) if (term as usize) < self.terminal_count => term as usize,
			Look::Eof => self.terminal_count,
			Look::Term(_) => return Action::Error,
		};
		self.exceptions.get(&(state, column)).copied().unwrap_or(self.defaults[state])
	}

	pub fn retained_bytes(&self) -> usize {
		self.defaults.len() * std::mem::size_of::<Action>()
			+ self.exceptions.len() * std::mem::size_of::<((usize, usize), Action)>()
	}

	/// Executes the compressed table with canonical LR stack semantics. Unknown
	/// terminal IDs remain errors rather than falling through to a row default.
	pub fn recognizes(&self, tokens: &[u32]) -> bool {
		let mut stack = vec![0usize];
		let mut position = 0;
		for _ in 0..1_000_000 {
			let lookahead = tokens.get(position).copied().map_or(Look::Eof, Look::Term);
			let Some(&state) = stack.last() else { return false };
			match self.action(state, lookahead) {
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
					let Some(&next) = self.goto.get(&(top, rule.lhs)) else { return false };
					stack.push(next);
				}
				Action::Error => return false,
			}
		}
		false
	}
}

fn look(column: usize, terminal_count: usize) -> Look {
	if column == terminal_count { Look::Eof } else { Look::Term(column as u32) }
}

#[cfg(test)]
mod tests {
	use super::DefaultedLr1;
	use crate::oracle::grammar::{Cfg, Sym};
	use crate::oracle::lr1;

	#[test]
	fn defaults_preserve_language_and_unknown_terminals_error() {
		let mut cfg = Cfg::new(vec!["a".into()], vec!["S".into(), "S'".into()], 1);
		cfg.add_prod(0, vec![Sym::Term(0)]);
		cfg.add_prod(1, vec![Sym::Nont(0)]);
		let canonical = lr1::build(&cfg);
		let defaulted = DefaultedLr1::build(&canonical);
		for input in [vec![], vec![0], vec![1], vec![0, 0]] {
			assert_eq!(
				defaulted.recognizes(&input),
				crate::oracle::pushdown::recognizes(&canonical, &input)
			);
		}
	}
}
