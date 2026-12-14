//! Sparse packed execution artifact for the independent LR(1) oracle.
//!
//! Rows retain only populated action/goto cells. This is a physical storage
//! experiment over the same canonical map artifact; it does not change table
//! semantics or canonical identity.

use super::grammar::Look;
use super::lr1::{Action, Lr1};

#[derive(Clone)]
struct Row<T> {
	entries: Vec<(usize, T)>,
}

/// Row-packed LR(1) execution artifact using binary search within each row.
pub struct PackedLr1 {
	pub cfg: super::grammar::Cfg,
	actions: Vec<Row<Action>>,
	gotos: Vec<Row<usize>>,
}

impl PackedLr1 {
	/// Constructs a packed artifact from the independent canonical table.
	/// Only populated logical cells are retained, sorted by column within each
	/// row; absent cells still resolve to semantic `Error`.
	pub fn build(lr: &Lr1) -> Self {
		let mut actions = (0..lr.states.len()).map(|_| Row { entries: Vec::new() }).collect::<Vec<_>>();
		for (&(state, look), &action) in &lr.action {
			actions[state].entries.push((look_key(look), action));
		}
		let mut gotos = (0..lr.states.len()).map(|_| Row { entries: Vec::new() }).collect::<Vec<_>>();
		for (&(state, symbol), &target) in &lr.goto {
			if let super::grammar::Sym::Nont(nonterminal) = symbol {
				gotos[state].entries.push((nonterminal as usize, target));
			}
		}
		Self { cfg: lr.cfg.clone(), actions, gotos }
	}

	fn action(&self, state: usize, look: Look) -> Action {
		self
			.actions
			.get(state)
			.and_then(|row| {
				row
					.entries
					.binary_search_by_key(&look_key(look), |(key, _)| *key)
					.ok()
					.map(|i| row.entries[i].1)
			})
			.unwrap_or(Action::Error)
	}

	fn goto(&self, state: usize, nonterminal: u32) -> Option<usize> {
		self.gotos.get(state).and_then(|row| {
			row
				.entries
				.binary_search_by_key(&(nonterminal as usize), |(key, _)| *key)
				.ok()
				.map(|i| row.entries[i].1)
		})
	}

	/// Returns an approximate retained payload size, excluding the cloned CFG.
	pub fn retained_bytes(&self) -> usize {
		self
			.actions
			.iter()
			.map(|r| r.entries.len() * std::mem::size_of::<(usize, Action)>())
			.sum::<usize>()
			+ self
				.gotos
				.iter()
				.map(|r| r.entries.len() * std::mem::size_of::<(usize, usize)>())
				.sum::<usize>()
	}

	/// Returns whether `tokens` followed by implicit EOF is accepted.
	pub fn recognizes(&self, tokens: &[u32]) -> bool {
		let mut stack = vec![0usize];
		let mut position = 0;
		for _ in 0..1_000_000 {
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

fn look_key(look: Look) -> usize {
	match look {
		Look::Term(terminal) => terminal as usize,
		Look::Eof => usize::MAX,
	}
}

#[cfg(test)]
mod tests {
	use super::PackedLr1;
	use crate::oracle::grammar::{Cfg, Sym};
	use crate::oracle::lr1;

	#[test]
	fn packed_runtime_matches_map_runtime() {
		let mut grammar = Cfg::new(vec!["a".into()], vec!["S".into(), "S'".into()], 1);
		grammar.add_prod(0, vec![Sym::Term(0)]);
		grammar.add_prod(1, vec![Sym::Nont(0)]);
		let map = lr1::build(&grammar);
		let packed = PackedLr1::build(&map);
		for input in [vec![], vec![0], vec![0, 0], vec![7]] {
			assert_eq!(packed.recognizes(&input), crate::oracle::pushdown::recognizes(&map, &input));
		}
	}
}
