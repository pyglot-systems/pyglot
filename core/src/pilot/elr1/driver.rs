//! ELR(1) runtime execution.
//!
//! Runs a canonical ELR(1) pilot over a token source with one-symbol lookahead.
//! The pilot is conflict-free by construction, so each configuration has a
//! deterministic action: shift the current terminal when a terminal transition
//! exists, otherwise reduce the final candidate whose lookahead set admits the
//! current token or genuine end-of-input.
//!
//! Runtime candidates carry an origin-specific lookahead subset (`rho`): after a
//! conflict-free convergent transition, distinct origins that map to one grouped
//! pilot candidate keep their own `rho` and are not merged, matching Breveglieri's
//! stack-candidate `rho` being a subset of the grouped pilot `pi`. Variable-length
//! handles are recovered through base-origin/restoration frames, as in the ELR(0)
//! runtime.

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::types::{
	NoTokenCause, ParseError, ParseErrorKind, ParseEvent, ParseObserver, TokenSource,
};

use super::lookahead::{CanonicalLookaheadSet, LookaheadAtom};
use super::pilot::Elr1Pilot;
use std::collections::BTreeSet;

/// A suspended caller: the node to which a closure call returns, its base
/// (shifted) vs closure classification, and any earlier suspended caller.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct CallerOrigin {
	node: GrammarNodeKey,
	base: bool,
	caller: Option<Box<CallerOrigin>>,
}

/// One parser-stack frame recording a shift's handle boundary and caller.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct StackFrame {
	predecessor_state: usize,
	predecessor: CallerOrigin,
	base_start_index: usize,
}

/// One active runtime candidate: physical node, origin-specific lookahead `rho`,
/// and handle-origin state.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct RuntimeCandidate {
	node: GrammarNodeKey,
	/// Whether this candidate entered through a shift (base) rather than closure.
	base: bool,
	rho: CanonicalLookaheadSet,
	stack: Vec<StackFrame>,
	caller: Option<CallerOrigin>,
}

fn internal_error(state: usize, message: impl Into<String>) -> ParseError {
	ParseError {
		kind: ParseErrorKind::Internal(message.into()),
		span: None,
		state_id: state as u32,
		expected: Vec::new(),
	}
}

/// Captures a candidate's suspended origin (node + base + ancestry).
fn origin(candidate: &RuntimeCandidate) -> CallerOrigin {
	CallerOrigin {
		node: candidate.node,
		base: candidate.base,
		caller: candidate.caller.clone().map(Box::new),
	}
}

/// Whether `node` already occurs somewhere in the caller ancestry.
fn ancestry_contains(origin: &CallerOrigin, node: GrammarNodeKey) -> bool {
	origin.node == node || origin.caller.as_deref().is_some_and(|c| ancestry_contains(c, node))
}

/// Expands nonterminal closure calls for active candidates, seeding each called
/// entry's `rho` from the pilot state context and suspending its caller. Bounded
/// by not re-entering an entry already present in a candidate's caller ancestry.
fn activate_closure(
	grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
	state: usize,
	candidates: &mut BTreeSet<RuntimeCandidate>,
) {
	loop {
		let snapshot: Vec<RuntimeCandidate> = candidates.iter().cloned().collect();
		let mut changed = false;

		for candidate in &snapshot {
			let node = grammar.node(candidate.node).expect("candidate node must resolve");
			for edge in node.out_edges() {
				if edge.symbol().is_terminal() {
					continue;
				}
				let callee_entry = grammar
					.start_node_key_of(edge.symbol())
					.expect("nonterminal edge must name a registered grammar rule");
				let Some(seed_rho) = pilot.states.get(state).and_then(|s| s.candidates.get(&callee_entry))
				else {
					continue;
				};
				if seed_rho.is_empty() {
					continue;
				}
				let caller = CallerOrigin {
					node: candidate.node,
					base: candidate.base,
					caller: candidate.caller.clone().map(Box::new),
				};
				// Bound the no-progress closure fixed point.
				if ancestry_contains(&caller, callee_entry) {
					continue;
				}
				changed |= candidates.insert(RuntimeCandidate {
					node: callee_entry,
					base: false,
					rho: seed_rho.clone(),
					stack: candidate.stack.clone(),
					caller: Some(caller),
				});
			}
		}

		if !changed {
			break;
		}
	}
}

/// Builds the initial active candidates: the axiom entry plus closure entries.
fn initial_candidates(
	grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
) -> Result<Vec<RuntimeCandidate>, ParseError> {
	let axiom = pilot.axiom_rule.ok_or_else(|| internal_error(pilot.start_state, "no axiom rule"))?;
	let entry = grammar
		.start_node_key_of_rule(axiom)
		.ok_or_else(|| internal_error(pilot.start_state, "no axiom entry"))?;

	let mut candidates = BTreeSet::new();
	candidates.insert(RuntimeCandidate {
		node: entry,
		base: false,
		rho: CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput),
		stack: Vec::new(),
		caller: None,
	});
	activate_closure(grammar, pilot, pilot.start_state, &mut candidates);
	Ok(candidates.into_iter().collect())
}

/// Adds closure candidates for the newly entered state and re-keys each active
/// candidate's `rho` to the pilot's grouped lookahead (`pi`) for its node in
/// that state. For conflict-free (non-convergent) configurations `rho` equals
/// `pi`; convergent origins remain separate runtime candidates via their handle
/// state.
fn enter_state(
	grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
	state: usize,
	base: Vec<RuntimeCandidate>,
) -> Vec<RuntimeCandidate> {
	let mut set: BTreeSet<RuntimeCandidate> = base
		.into_iter()
		.map(|mut c| {
			if let Some(pi) = pilot.states.get(state).and_then(|s| s.candidates.get(&c.node)) {
				c.rho = pi.clone();
			}
			c
		})
		.collect();
	activate_closure(grammar, pilot, state, &mut set);
	set.into_iter().collect()
}

/// Shifts active candidates across `symbol`, producing base candidates that
/// preserve each origin's `rho` and record a handle frame.
fn shift(
	grammar: &BasicGrammar,
	candidates: &[RuntimeCandidate],
	state: usize,
	symbol: &SimpleSymbol,
) -> Result<Vec<RuntimeCandidate>, ParseError> {
	let mut out: BTreeSet<RuntimeCandidate> = BTreeSet::new();
	for candidate in candidates {
		let node = grammar.node(candidate.node).expect("candidate node must resolve");
		for edge in node.out_edges() {
			if edge.symbol() != symbol {
				continue;
			}
			let base_start_index = if candidate.base {
				candidate.stack.last().map(|f| f.base_start_index).unwrap_or(0)
			} else {
				candidate.stack.len()
			};
			let mut stack = candidate.stack.clone();
			stack.push(StackFrame {
				predecessor_state: state,
				predecessor: candidate.caller.clone().unwrap_or_else(|| origin(candidate)),
				base_start_index,
			});
			out.insert(RuntimeCandidate {
				node: edge.target(),
				base: true,
				rho: candidate.rho.clone(),
				stack,
				caller: None,
			});
		}
	}
	if out.is_empty() {
		return Err(internal_error(state, format!("no active candidate shifts on {}", symbol.name())));
	}
	Ok(out.into_iter().collect())
}

fn handle_arity(candidate: &RuntimeCandidate, is_initial: bool) -> usize {
	if is_initial {
		return 0;
	}
	let base = candidate.stack.last().map(|f| f.base_start_index).unwrap_or(0);
	candidate.stack.len().saturating_sub(base)
}

/// Restores the caller state and candidate for a reduction.
fn reduce(
	grammar: &BasicGrammar,
	state: usize,
	candidate: &RuntimeCandidate,
	is_initial: bool,
) -> Result<(usize, Vec<RuntimeCandidate>), ParseError> {
	let _ = grammar;
	if is_initial {
		// Nullable/closure reduction: restore the suspended caller in the same state.
		let caller = candidate
			.caller
			.as_ref()
			.ok_or_else(|| internal_error(state, "closure reduction has no caller"))?;
		let restored = RuntimeCandidate {
			node: caller.node,
			base: caller.base,
			rho: candidate.rho.clone(),
			stack: candidate.stack.clone(),
			caller: caller.caller.as_deref().cloned(),
		};
		Ok((state, vec![restored]))
	} else {
		let Some(last) = candidate.stack.last() else {
			return Err(internal_error(state, "non-nullable reduction has no handle frame"));
		};
		let first_rhs = last.base_start_index;
		let Some(frame) = candidate.stack.get(first_rhs) else {
			return Err(internal_error(state, "reduction boundary outside the stack"));
		};
		let caller_state = frame.predecessor_state;
		let predecessor = frame.predecessor.clone();
		let mut stack = candidate.stack.clone();
		stack.truncate(first_rhs);
		let restored = RuntimeCandidate {
			node: predecessor.node,
			base: predecessor.base,
			rho: candidate.rho.clone(),
			stack,
			caller: predecessor.caller.as_deref().cloned(),
		};
		Ok((caller_state, vec![restored]))
	}
}

/// Runs the canonical ELR(1) driver over `tokens`.
pub fn recognize_elr1(
	pilot: &Elr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	mut observer: Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	let mut state = pilot.start_state;
	let mut candidates = initial_candidates(grammar, pilot)?;

	loop {
		let atom = match tokens.peek() {
			Some(token) => LookaheadAtom::Terminal(token.clone()),
			None => match tokens.no_token_cause() {
				NoTokenCause::EndOfInput => LookaheadAtom::EndOfInput,
				NoTokenCause::LexicalFailure { span } => {
					return Err(ParseError {
						kind: ParseErrorKind::LexicalFailure,
						span,
						state_id: state as u32,
						expected: Vec::new(),
					});
				}
			},
		};

		// Shift when a terminal transition on the current terminal exists.
		if let LookaheadAtom::Terminal(t) = &atom {
			if pilot.transition(state, t.as_simple()).is_some() {
				let symbol = t.as_simple().clone();
				let next = shift(grammar, &candidates, state, &symbol)?;
				if let Some(o) = observer.as_deref_mut() {
					o.on_event(ParseEvent::TerminalRead { terminal: &symbol, span: tokens.token_span() });
				}
				tokens.bump();
				state = pilot.transition(state, &symbol).expect("checked above").to;
				candidates = enter_state(grammar, pilot, state, next);
				continue;
			}
		}

		// Otherwise reduce: the candidate whose node is final and whose `rho`
		// admits the current atom. Conflict-free pilot implies uniqueness.
		let matching: Vec<RuntimeCandidate> = candidates
			.iter()
			.filter(|c| {
				grammar.node(c.node).expect("candidate node must resolve").payload().is_reducible()
					&& c.rho.contains(&atom)
			})
			.cloned()
			.collect();

		let Some(selected) = matching.first() else {
			return Err(ParseError {
				kind: ParseErrorKind::UnexpectedToken,
				span: tokens.token_span(),
				state_id: state as u32,
				expected: Vec::new(),
			});
		};

		// Ensure all matching origins select the same logical reduction.
		if matching.iter().any(|c| c.node != selected.node) {
			return Err(ParseError {
				kind: ParseErrorKind::Internal("unexpected R/R at runtime".to_string()),
				span: None,
				state_id: state as u32,
				expected: Vec::new(),
			});
		}

		let rule = selected.node.rule;
		let is_initial =
			pilot.rule_start_nodes.get(&rule).is_some_and(|start| *start == selected.node.node);

		// Acceptance: the axiom reduces at genuine end-of-input when its handle
		// starts at the root (no suspended outer context).
		let at_root = selected.stack.last().map(|f| f.base_start_index).unwrap_or(0) == 0;
		if Some(rule) == pilot.axiom_rule && atom == LookaheadAtom::EndOfInput && at_root {
			if let Some(o) = observer.as_deref_mut() {
				o.on_event(ParseEvent::ProductionReduced {
					rule,
					arity: handle_arity(selected, is_initial),
				});
				o.on_event(ParseEvent::Accepted);
			}
			return Ok(());
		}

		let arity = handle_arity(selected, is_initial);
		if let Some(o) = observer.as_deref_mut() {
			o.on_event(ParseEvent::ProductionReduced { rule, arity });
		}
		let (restored_state, restored) = reduce(grammar, state, selected, is_initial)?;
		state = restored_state;

		let lhs = pilot
			.rule_symbols
			.get(&rule)
			.cloned()
			.ok_or_else(|| internal_error(state, "missing LHS symbol for reduced rule"))?;
		let goto_target = pilot
			.transition(state, &lhs)
			.ok_or_else(|| internal_error(state, format!("missing goto on {}", lhs.name())))?
			.to;

		let next = shift(grammar, &restored, state, &lhs)?;
		state = goto_target;
		candidates = enter_state(grammar, pilot, state, next);
	}
}

#[cfg(test)]
mod tests {
	use super::recognize_elr1;
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;
	use crate::pilot::elr1::pilot::build_elr_1;
	use crate::pilot::types::{ParseErrorKind, TokenSource};

	fn node(symbol: &SimpleSymbol, id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), id, reducible))
	}

	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }

	fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
		g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
	}

	fn running_example() -> BasicGrammar {
		let e_nt = SimpleSymbol::non_terminal("E");
		let t_nt = SimpleSymbol::non_terminal("T");
		let a = SimpleSymbol::terminal("a");
		let lp = SimpleSymbol::terminal("(");
		let rp = SimpleSymbol::terminal(")");
		let mut g = BasicGrammar::new();
		let mut e_rule = BasicGrammarRule::new("E", node(&e_nt, 0, true)).unwrap();
		e_rule.add_node(node(&e_nt, 1, true)).unwrap();
		let e_rule = g.add_rule(&e_nt, e_rule).unwrap();
		g.set_axiom(&e_nt).unwrap();
		edge(&mut g, e_rule, 0, &t_nt, 1);
		edge(&mut g, e_rule, 1, &t_nt, 1);
		let mut t_rule = BasicGrammarRule::new("T", node(&t_nt, 0, false)).unwrap();
		for id in 1..=3 {
			t_rule.add_node(node(&t_nt, id, id == 3)).unwrap();
		}
		let t_rule = g.add_rule(&t_nt, t_rule).unwrap();
		edge(&mut g, t_rule, 0, &a, 3);
		edge(&mut g, t_rule, 0, &lp, 1);
		edge(&mut g, t_rule, 1, &e_nt, 2);
		edge(&mut g, t_rule, 2, &rp, 3);
		g
	}

	struct Scanned(Vec<SimpleSymbol>, usize);

	impl TokenSource for Scanned {
		fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
			self.0.get(self.1).cloned().map(|s| {
				crate::pilot::token::TerminalSymbol::from_terminal(s).expect("terminal fixture token")
			})
		}
		fn bump(&mut self) {
			if self.1 < self.0.len() {
				self.1 += 1;
			}
		}
	}

	fn tokens(input: &str) -> Vec<SimpleSymbol> {
		input
			.chars()
			.filter(|c| !c.is_whitespace())
			.map(|c| SimpleSymbol::terminal(c.to_string()))
			.collect()
	}

	fn outcome(grammar: &BasicGrammar, input: &str) -> Result<(), ParseErrorKind> {
		let result = build_elr_1(grammar);
		assert!(!result.has_conflicts(), "fixture must be canonical ELR(1)");
		let mut src = Scanned(tokens(input), 0);
		recognize_elr1(&result.pilot, grammar, &mut src, None).map(|_| ()).map_err(|e| e.kind)
	}

	#[test]
	fn running_example_executes_under_elr1() {
		let g = running_example();
		for input in ["", "a", "a a", "()", "(a)", "((a))", "(())", "()()", "(()a)"] {
			assert!(outcome(&g, input).is_ok(), "should accept {input:?}");
		}
		for input in ["(", ")", "a)", "(a", "(", ")"] {
			assert!(
				matches!(
					outcome(&g, input),
					Err(ParseErrorKind::UnexpectedToken) | Err(ParseErrorKind::EarlyEof)
				),
				"should reject {input:?}"
			);
		}
	}

	#[test]
	fn running_example_accepts_the_paper_parse_trace() {
		// The paper parses ( ( ) a ) successfully.
		let g = running_example();
		assert!(outcome(&g, "(() a)").is_ok(), "paper trace (()a) must parse");
	}
}
