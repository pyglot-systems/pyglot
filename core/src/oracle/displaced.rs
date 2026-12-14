//! Row-displaced/base-check execution artifact for the LR(1) oracle.
//!
//! Rows are packed into shared arrays at construction time. A lookup is valid
//! only when the shared `check` cell names the querying state; otherwise the
//! logical default is Error/absent. This is physically distinct from the
//! row-packed binary-search artifact while preserving the same canonical table.

use super::grammar::{Look, Sym};
use super::lr1::{Action, Lr1};

/// Shared-array row-displacement LR(1) artifact.
pub struct DisplacedLr1 {
	pub cfg: super::grammar::Cfg,
	terminal_count: usize,
	nonterminal_count: usize,
	action_base: Vec<usize>,
	action_check: Vec<usize>,
	action_values: Vec<Action>,
	goto_base: Vec<usize>,
	goto_check: Vec<usize>,
	goto_values: Vec<Option<usize>>,
}

impl DisplacedLr1 {
	/// Places sparse action and goto rows into shared arrays. `check` is the row
	/// ownership proof: a slot is usable only for the state that placed it;
	/// otherwise lookup returns the same absent-cell result as the map.
	/// Packs populated ACTION and GOTO rows into shared base/check arrays.
	pub fn build(lr: &Lr1) -> Self {
		let states = lr.states.len();
		let terminal_count = lr.cfg.term_names.len();
		let nonterminal_count = lr.cfg.nt_names.len();
		let mut action_rows = vec![Vec::new(); states];
		for (&(state, look), &action) in &lr.action {
			action_rows[state].push((look_column(look, terminal_count), action));
		}
		let mut goto_rows = vec![Vec::new(); states];
		for (&(state, symbol), &target) in &lr.goto {
			if let Sym::Nont(nonterminal) = symbol {
				goto_rows[state].push((nonterminal as usize, Some(target)));
			}
		}
		let (action_base, action_check, action_values) = place_rows(action_rows, Action::Error);
		let (goto_base, goto_check, goto_values) = place_rows(goto_rows, None);
		Self {
			cfg: lr.cfg.clone(),
			terminal_count,
			nonterminal_count,
			action_base,
			action_check,
			action_values,
			goto_base,
			goto_check,
			goto_values,
		}
	}

	fn action(&self, state: usize, look: Look) -> Action {
		let column = look_column(look, self.terminal_count);
		let Some(&base) = self.action_base.get(state) else { return Action::Error };
		let index = base + column;
		if self.action_check.get(index).copied() == Some(state) {
			self.action_values[index]
		} else {
			Action::Error
		}
	}

	fn goto(&self, state: usize, nonterminal: u32) -> Option<usize> {
		if nonterminal as usize >= self.nonterminal_count {
			return None;
		}
		let base = *self.goto_base.get(state)?;
		let index = base + nonterminal as usize;
		if self.goto_check.get(index).copied() == Some(state) { self.goto_values[index] } else { None }
	}

	/// Approximate payload bytes, excluding the cloned grammar and vector headers.
	pub fn retained_bytes(&self) -> usize {
		self.action_base.len() * std::mem::size_of::<usize>()
			+ self.action_check.len() * std::mem::size_of::<usize>()
			+ self.action_values.len() * std::mem::size_of::<Action>()
			+ self.goto_base.len() * std::mem::size_of::<usize>()
			+ self.goto_check.len() * std::mem::size_of::<usize>()
			+ self.goto_values.len() * std::mem::size_of::<Option<usize>>()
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

fn look_column(look: Look, terminal_count: usize) -> usize {
	match look {
		Look::Term(terminal) => terminal as usize,
		Look::Eof => terminal_count,
	}
}

fn place_rows<T: Copy>(rows: Vec<Vec<(usize, T)>>, default: T) -> (Vec<usize>, Vec<usize>, Vec<T>) {
	// Longest rows are placed first to reduce collisions. Placement changes only
	// storage coordinates; the state-qualified check preserves logical lookup.
	let mut order = (0..rows.len()).collect::<Vec<_>>();
	order.sort_by_key(|&state| std::cmp::Reverse(rows[state].len()));
	let mut base = vec![0; rows.len()];
	let mut check = Vec::new();
	let mut values = Vec::new();
	for state in order {
		if rows[state].is_empty() {
			continue;
		}
		let mut candidate = 0;
		loop {
			if rows[state]
				.iter()
				.all(|&(column, _)| check.get(candidate + column).is_none_or(|owner| *owner == usize::MAX))
			{
				break;
			}
			candidate += 1;
		}
		base[state] = candidate;
		for (column, value) in rows[state].iter().copied() {
			let index = candidate + column;
			if index >= check.len() {
				check.resize(index + 1, usize::MAX);
				values.resize(index + 1, default);
			}
			check[index] = state;
			values[index] = value;
		}
	}
	(base, check, values)
}

#[cfg(test)]
mod tests {
	use super::DisplacedLr1;
	use crate::oracle::grammar::{Cfg, Sym};
	use crate::oracle::lr1;

	#[test]
	fn displaced_runtime_matches_map_runtime() {
		let mut grammar = Cfg::new(vec!["a".into()], vec!["S".into(), "S'".into()], 1);
		grammar.add_prod(0, vec![Sym::Term(0)]);
		grammar.add_prod(1, vec![Sym::Nont(0)]);
		let map = lr1::build(&grammar);
		let displaced = DisplacedLr1::build(&map);
		for input in [vec![], vec![0], vec![0, 0], vec![7]] {
			assert_eq!(displaced.recognizes(&input), crate::oracle::pushdown::recognizes(&map, &input));
		}
	}
}
