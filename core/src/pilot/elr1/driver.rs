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

use super::analysis::InitialTerminalSets;
use super::lookahead::{CanonicalLookaheadSet, LookaheadAtom};
use super::pilot::{ConflictFreeElr1Pilot, Elr1Pilot};
use std::collections::{BTreeMap, BTreeSet};

/// A suspended caller: the node to which a closure call returns, its base
/// (shifted) vs closure classification, its origin-specific lookahead (`rho`),
/// and any earlier suspended caller.
///
/// `rho` is retained here so that a caller's lookahead survives a nested call
/// independently of the callee's own runtime lookahead and is restored when the
/// callee reduces (Breveglieri Alg. 3.8/3.11 return to the suspended caller
/// configuration).
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct CallerOrigin {
	node: GrammarNodeKey,
	base: bool,
	rho: CanonicalLookaheadSet,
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

/// Captures a candidate's suspended origin (node + base + rho + ancestry).
fn origin(candidate: &RuntimeCandidate) -> CallerOrigin {
	CallerOrigin {
		node: candidate.node,
		base: candidate.base,
		rho: candidate.rho.clone(),
		caller: candidate.caller.clone().map(Box::new),
	}
}

/// Whether `node` already occurs somewhere in the caller ancestry.
fn ancestry_contains(origin: &CallerOrigin, node: GrammarNodeKey) -> bool {
	origin.node == node || origin.caller.as_deref().is_some_and(|c| ancestry_contains(c, node))
}

/// Expands nonterminal closure calls for active candidates, deriving each
/// called entry's `rho` from the exact caller-local edge and suspending its
/// caller. The grouped pilot `pi` is only the containing validation envelope.
/// Expansion is bounded by not re-entering an entry already present in a
/// candidate's caller ancestry.
fn activate_closure(
	grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
	ini: &InitialTerminalSets,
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
				let Some(grouped_pi) =
					pilot.states.get(state).and_then(|s| s.candidates.get(&callee_entry))
				else {
					continue;
				};
				let return_node = edge.target();
				let mut seed_rho = CanonicalLookaheadSet::from_atoms(
					ini.ini(&return_node).iter().cloned().map(LookaheadAtom::Terminal),
				);
				if ini.nullable(return_node) {
					seed_rho.absorb(&candidate.rho);
				}
				if seed_rho.is_empty() {
					continue;
				}
				debug_assert!(
					seed_rho.iter().all(|atom| grouped_pi.contains(atom)),
					"caller-local closure rho must refine grouped pilot pi"
				);
				let caller = CallerOrigin {
					node: candidate.node,
					base: candidate.base,
					rho: candidate.rho.clone(),
					caller: candidate.caller.clone().map(Box::new),
				};
				// Bound the no-progress closure fixed point.
				if ancestry_contains(&caller, callee_entry) {
					continue;
				}
				changed |= candidates.insert(RuntimeCandidate {
					node: callee_entry,
					base: false,
					rho: seed_rho,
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
	ini: &InitialTerminalSets,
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
	activate_closure(grammar, pilot, ini, pilot.start_state, &mut candidates);
	Ok(candidates.into_iter().collect())
}

/// Completes the newly entered state: preserves each shifted/base candidate's
/// origin-specific `rho` (never widening it to the grouped pilot lookahead) and
/// activates closure candidates from their exact caller-local edges.
///
/// This keeps the two information sources distinct and hard to confuse:
/// - shifted/base origins carry their source `rho` (a subset of the target
///   pilot `pi`, possibly strict after conflict-free convergence);
/// - closure (initial-node) candidates are seeded from the canonical pilot
///   closure context.
fn enter_state(
	grammar: &BasicGrammar,
	pilot: &Elr1Pilot,
	ini: &InitialTerminalSets,
	state: usize,
	base: Vec<RuntimeCandidate>,
) -> Vec<RuntimeCandidate> {
	let mut set: BTreeSet<RuntimeCandidate> = base.into_iter().collect();
	activate_closure(grammar, pilot, ini, state, &mut set);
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
		// Nullable/closure reduction: restore the suspended caller in the same
		// state, recovering its own origin-specific lookahead (not the callee's).
		let caller = candidate
			.caller
			.as_ref()
			.ok_or_else(|| internal_error(state, "closure reduction has no caller"))?;
		let restored = RuntimeCandidate {
			node: caller.node,
			base: caller.base,
			rho: caller.rho.clone(),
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
			rho: predecessor.rho.clone(),
			stack,
			caller: predecessor.caller.as_deref().cloned(),
		};
		Ok((caller_state, vec![restored]))
	}
}

/// Restores every eligible physical origin for one logical completion.
/// Equivalent restorations collapse, while distinct callers remain available
/// for the LHS goto to merge or distinguish.
fn restore_reduction_origins(
	grammar: &BasicGrammar,
	state: usize,
	matching: &[&RuntimeCandidate],
	is_initial: bool,
) -> Result<Vec<(usize, RuntimeCandidate)>, ParseError> {
	let mut restored_actions = BTreeSet::new();
	for candidate in matching {
		let (restored_state, restored) = reduce(grammar, state, candidate, is_initial)?;
		for restored_candidate in restored {
			restored_actions.insert((restored_state, restored_candidate));
		}
	}
	if restored_actions.is_empty() {
		return Err(internal_error(state, "reduction restored no caller actions"));
	}
	Ok(restored_actions.into_iter().collect())
}

/// Yields the active runtime origins eligible to reduce on `current`: a final
/// graph node whose origin-specific lookahead `rho` admits the atom.
///
/// Eligibility is resolved on the physical origin *before* any logical
/// projection or deduplication, so lookahead disambiguates convergent origins
/// that map to the same canonical node but with disjoint `rho` subsets.
fn eligible_reduction_origins<'a>(
	grammar: &BasicGrammar,
	candidates: &'a [RuntimeCandidate],
	current: &LookaheadAtom,
) -> Vec<&'a RuntimeCandidate> {
	candidates
		.iter()
		.filter(|c| {
			grammar.node(c.node).expect("candidate node must resolve").payload().is_reducible()
				&& c.rho.contains(current)
		})
		.collect()
}

/// Debug invariant: a runtime origin's lookahead is always a subset of the
/// grouped pilot lookahead at its node. It may be strict after conflict-free
/// convergence; it must never be a widening.
fn assert_runtime_refines_pilot(candidates: &[RuntimeCandidate], state: &super::pilot::Elr1State) {
	#[cfg(debug_assertions)]
	for c in candidates {
		if let Some(pi) = state.candidates.get(&c.node) {
			debug_assert!(
				c.rho.iter().all(|atom| pi.contains(atom)),
				"runtime rho must refine pilot pi at node"
			);
		}
	}
}

/// Runs the canonical ELR(1) driver over `tokens`.
///
/// Accepts only a [`ConflictFreeElr1Pilot`] whose construction established
/// deterministic ELR(1), so a conflicted grammar cannot be executed.
pub fn recognize_elr1(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	observer: Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	let mut observer = observer;
	let result = recognize_elr1_inner(pilot, grammar, tokens, &mut observer);
	if let Err(error) = &result {
		if let Some(observer) = observer {
			observer.on_event(ParseEvent::Failed { error });
		}
	}
	result
}

fn recognize_elr1_inner(
	pilot: &ConflictFreeElr1Pilot,
	grammar: &BasicGrammar,
	tokens: &mut dyn TokenSource,
	observer: &mut Option<&mut dyn ParseObserver>,
) -> Result<(), ParseError> {
	let pilot = &pilot.inner;
	if !grammar.matches_snapshot(&pilot.grammar_snapshot) {
		return Err(internal_error(
			pilot.start_state,
			"ELR(1) pilot and grammar snapshot do not match",
		));
	}
	let ini = &pilot.initial_terminals;
	let mut state = pilot.start_state;
	let mut candidates = initial_candidates(grammar, pilot, ini)?;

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
				candidates = enter_state(grammar, pilot, ini, state, next);
				continue;
			}
		}

		// Otherwise reduce: the eligible origins whose final node and `rho` admit
		// the current atom. The conflict-free pilot implies the logical reduction
		// is unique, but eligibility is resolved per physical origin first.
		let matching: Vec<&RuntimeCandidate> = eligible_reduction_origins(grammar, &candidates, &atom);
		assert_runtime_refines_pilot(&candidates, &pilot.states[state]);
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
		let start = pilot
			.rule_start_nodes
			.get(&rule)
			.ok_or_else(|| internal_error(state, format!("missing start node for rule {rule:?}")))?;
		let is_initial = *start == selected.node.node;
		let arities: BTreeSet<usize> =
			matching.iter().map(|candidate| handle_arity(candidate, is_initial)).collect();
		if arities.len() != 1 {
			return Err(ParseError {
				kind: ParseErrorKind::AmbiguousReduction,
				span: None,
				state_id: state as u32,
				expected: Vec::new(),
			});
		}
		let arity = *arities.first().expect("matching reduction has one arity");

		// Acceptance: the axiom reduces at genuine end-of-input when its handle
		// starts at the root (no suspended outer context).
		let at_root = matching
			.iter()
			.all(|candidate| candidate.stack.last().map(|f| f.base_start_index).unwrap_or(0) == 0);
		if Some(rule) == pilot.axiom_rule && atom == LookaheadAtom::EndOfInput && at_root {
			if let Some(o) = observer.as_deref_mut() {
				o.on_event(ParseEvent::ProductionReduced { node: selected.node, arity });
				o.on_event(ParseEvent::Accepted);
			}
			return Ok(());
		}

		let restored = restore_reduction_origins(grammar, state, &matching, is_initial)?;

		let lhs = pilot
			.rule_symbols
			.get(&rule)
			.cloned()
			.ok_or_else(|| internal_error(state, "missing LHS symbol for reduced rule"))?;
		let mut restored_by_state: BTreeMap<usize, Vec<RuntimeCandidate>> = BTreeMap::new();
		for (restored_state, restored_candidate) in restored {
			restored_by_state.entry(restored_state).or_default().push(restored_candidate);
		}
		let mut goto_targets = BTreeSet::new();
		for restored_state in restored_by_state.keys() {
			goto_targets.insert(
				pilot
					.transition(*restored_state, &lhs)
					.ok_or_else(|| {
						internal_error(*restored_state, format!("missing goto on {}", lhs.name()))
					})?
					.to,
			);
		}
		if goto_targets.len() != 1 {
			return Err(ParseError {
				kind: ParseErrorKind::AmbiguousReduction,
				span: None,
				state_id: state as u32,
				expected: Vec::new(),
			});
		}
		let goto_target = goto_targets.pop_first().expect("one reduction goto target");

		if let Some(o) = observer.as_deref_mut() {
			o.on_event(ParseEvent::ProductionReduced { node: selected.node, arity });
		}
		let mut next = BTreeSet::new();
		for (restored_state, restored_candidates) in restored_by_state {
			next.extend(shift(grammar, &restored_candidates, restored_state, &lhs)?);
		}
		state = goto_target;
		candidates = enter_state(grammar, pilot, ini, state, next.into_iter().collect());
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

	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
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
		let mut e_rule = BasicGrammarRule::new(e_nt.clone(), node(0, true)).unwrap();
		e_rule.add_node(node(1, true)).unwrap();
		let e_rule = g.add_rule(e_rule).unwrap();
		g.set_axiom(&e_nt).unwrap();
		edge(&mut g, e_rule, 0, &t_nt, 1);
		edge(&mut g, e_rule, 1, &t_nt, 1);
		let mut t_rule = BasicGrammarRule::new(t_nt.clone(), node(0, false)).unwrap();
		for id in 1..=3 {
			t_rule.add_node(node(id, id == 3)).unwrap();
		}
		let t_rule = g.add_rule(t_rule).unwrap();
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
		let build = build_elr_1(grammar).expect("fixture must be a valid normalized net");
		assert!(!build.has_conflicts(), "fixture must be canonical ELR(1)");
		let pilot = build.ready().expect("conflict-free pilot available");
		let mut src = Scanned(tokens(input), 0);
		recognize_elr1(pilot, grammar, &mut src, None).map(|_| ()).map_err(|e| e.kind)
	}

	#[test]
	fn running_example_executes_under_elr1() {
		let g = running_example();
		for input in ["", "a", "a a", "()", "(a)", "((a))", "(())", "()()", "(()a)"] {
			assert!(outcome(&g, input).is_ok(), "should accept {input:?}");
		}
		for input in ["(", ")", "a)", "(a", "a("] {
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

#[cfg(test)]
mod semantics_tests {
	use super::{
		CallerOrigin, RuntimeCandidate, StackFrame, eligible_reduction_origins, origin, reduce,
		restore_reduction_origins, shift,
	};
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
		NodeId, RuleId,
	};
	use crate::graph::symbol::SimpleSymbol;
	use crate::pilot::elr1::lookahead::{CanonicalLookaheadSet, LookaheadAtom};
	use crate::pilot::token::TerminalSymbol;
	use std::collections::BTreeSet;

	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}

	fn key(rule: RuleId, node: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node)) }

	fn edge(g: &mut BasicGrammar, rule: RuleId, from: u32, sym: &SimpleSymbol, to: u32) {
		g.add_edge(key(rule, from), sym.clone(), key(rule, to)).unwrap();
	}

	fn rhos(names: &[&str]) -> CanonicalLookaheadSet {
		names.iter().map(|n| LookaheadAtom::Terminal(TerminalSymbol::terminal(*n))).collect()
	}

	fn eof() -> CanonicalLookaheadSet { CanonicalLookaheadSet::single(LookaheadAtom::EndOfInput) }

	/// R = "a" "b": a simple two-terminal rule.
	fn simple_rule() -> (BasicGrammar, RuleId, SimpleSymbol, SimpleSymbol) {
		let r = SimpleSymbol::non_terminal("R");
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");
		let mut g = BasicGrammar::new();
		let mut rr = BasicGrammarRule::new(r, node(0, false)).unwrap();
		rr.add_node(node(1, false)).unwrap();
		rr.add_node(node(2, true)).unwrap();
		let rr = g.add_rule(rr).unwrap();
		edge(&mut g, rr, 0, &a, 1);
		edge(&mut g, rr, 1, &b, 2);
		(g, rr, a, b)
	}

	#[test]
	fn shift_preserves_exact_rho_and_remains_below_pilot_pi() {
		// source q --"a"--> R1; the shifted successor must keep the source rho
		// exactly, and it must refine (be a subset of) the pilot lookahead at the
		// target. In the strict-subset witness the target pi = {d, EOF} while the
		// surviving origin rho = {d}.
		let (g, rr, a, _b) = simple_rule();
		let source = RuntimeCandidate {
			node: key(rr, 0),
			base: false,
			rho: rhos(&["d"]),
			stack: Vec::new(),
			caller: None,
		};
		let shifted = shift(&g, &[source], 0, &a).unwrap();
		assert_eq!(shifted.len(), 1);
		assert_eq!(shifted[0].node, key(rr, 1));
		// Exact preservation of the origin's runtime lookahead.
		assert_eq!(shifted[0].rho, rhos(&["d"]));
		// In a strict-subset convergence witness the target pilot pi is {d, EOF};
		// the surviving origin rho must stay a proper subset, never widened to the
		// union.
		let target_pi = rhos(&["d", "e"]);
		assert!(shifted[0].rho.iter().all(|x| target_pi.contains(x)));
		assert_ne!(shifted[0].rho, target_pi, "rho must not be widened to pilot pi");
	}

	#[test]
	fn reduce_restores_caller_rho_not_callee_rho() {
		// Caller q had rho={d}; the callee reduction candidate has rho={e} (a
		// genuinely different context). Restoring the caller for the nonterminal
		// goto must recover the caller's own rho {d}.
		let (g, rr, _a, _b) = simple_rule();
		let caller = CallerOrigin { node: key(rr, 0), base: true, rho: rhos(&["d"]), caller: None };
		let frame = StackFrame { predecessor_state: 0, predecessor: caller, base_start_index: 0 };
		let reducing = RuntimeCandidate {
			node: key(rr, 1),
			base: true,
			rho: rhos(&["e"]),
			stack: vec![frame],
			caller: None,
		};
		let (_, restored) = reduce(&g, 0, &reducing, false).unwrap();
		assert_eq!(restored.len(), 1, "must restore a single source origin");
		assert_eq!(restored[0].rho, rhos(&["d"]), "caller rho survives the call");
	}

	#[test]
	fn nullable_reduction_restores_caller_rho() {
		// A closure/initial candidate reduces (epsilon); the suspended caller's
		// rho, not the callee's, is restored.
		let (g, rr, _a, _b) = simple_rule();
		let caller = CallerOrigin { node: key(rr, 0), base: false, rho: rhos(&["d"]), caller: None };
		let reducing = RuntimeCandidate {
			node: key(rr, 1),
			base: false,
			rho: rhos(&["e"]),
			stack: Vec::new(),
			caller: Some(caller),
		};
		let (_, restored) = reduce(&g, 0, &reducing, true).unwrap();
		assert_eq!(restored.len(), 1);
		assert_eq!(restored[0].rho, rhos(&["d"]), "nullable restore recovers caller rho");
	}

	#[test]
	fn eligibility_is_rho_sensitive_per_origin() {
		// Two distinct origins at the same reducible node r with disjoint rho:
		// only the origin admitting the current atom is eligible.
		let (g, rr, _a, _b) = simple_rule();
		let r = key(rr, 2); // reducible node
		let base_origin = RuntimeCandidate {
			node: key(rr, 0),
			base: true,
			rho: rhos(&["d"]),
			stack: Vec::new(),
			caller: None,
		};
		let origin_a = RuntimeCandidate {
			node: r,
			base: true,
			rho: rhos(&["d"]),
			stack: vec![StackFrame {
				predecessor_state: 0,
				predecessor: origin(&base_origin),
				base_start_index: 0,
			}],
			caller: None,
		};
		let mut origin_b = origin_a.clone();
		origin_b.rho = eof();

		let both: Vec<RuntimeCandidate> = vec![origin_a.clone(), origin_b.clone()];
		let d_atom = LookaheadAtom::Terminal(TerminalSymbol::terminal("d"));
		let eligible_d = eligible_reduction_origins(&g, &both, &d_atom);
		assert_eq!(eligible_d.len(), 1, "only the {{d}} origin is eligible on d");
		assert_eq!(eligible_d[0].rho, rhos(&["d"]));

		let eligible_eof = eligible_reduction_origins(&g, &both, &LookaheadAtom::EndOfInput);
		assert_eq!(eligible_eof.len(), 1, "only the {{EOF}} origin is eligible on EOF");
		assert_eq!(eligible_eof[0].rho, eof());
	}

	#[test]
	fn converged_origins_remain_distinct_through_shift() {
		// Deterministic converging net: R0 --x--> q1, R0 --y--> q2, q1 --a--> r,
		// q2 --a--> r. Two distinct active source candidates q1, q2 both shift "a"
		// to the same target r with disjoint runtime rho. The shift must produce
		// two distinct same-node origins (rho={d} and rho={EOF}), never merged or
		// widened to {d, EOF}.
		let r_nt = SimpleSymbol::non_terminal("R");
		let x = SimpleSymbol::terminal("x");
		let y = SimpleSymbol::terminal("y");
		let a = SimpleSymbol::terminal("a");
		let mut g = BasicGrammar::new();
		let mut rr = BasicGrammarRule::new(r_nt, node(0, false)).unwrap();
		for id in 1..=4 {
			// node 1 = q1, node 2 = q2, node 3 = r, node 4 = final
			rr.add_node(node(id, id == 4)).unwrap();
		}
		let rr = g.add_rule(rr).unwrap();
		edge(&mut g, rr, 0, &x, 1);
		edge(&mut g, rr, 0, &y, 2);
		edge(&mut g, rr, 1, &a, 3);
		edge(&mut g, rr, 2, &a, 3);
		edge(&mut g, rr, 3, &x, 4);

		let q1 = RuntimeCandidate {
			node: key(rr, 1),
			base: false,
			rho: rhos(&["d"]),
			stack: Vec::new(),
			caller: None,
		};
		let q2 = RuntimeCandidate {
			node: key(rr, 2),
			base: false,
			rho: eof(),
			stack: Vec::new(),
			caller: None,
		};
		let shifted = shift(&g, &[q1, q2], 0, &a).unwrap();
		assert_eq!(shifted.len(), 2, "two distinct same-target origins survive convergence");
		for origin in &shifted {
			assert_eq!(origin.node, key(rr, 3), "both converge to the same target node");
			assert!(
				origin.rho == rhos(&["d"]) || origin.rho == eof(),
				"each origin keeps exactly its own disjoint rho subset"
			);
			assert_ne!(origin.rho, rhos(&["d", "e"]), "no widening to the grouped union");
		}
	}

	// Order/permutation invariance (semantic obligation I1/I3, campaign §8).
	// Deterministic BTree iteration is reproducibility, not a proof that origin
	// selection is semantically order-independent. Permuting the candidate slice
	// handed to eligible_reduction_origins must not change which origin is
	// selected for the current lookahead (a hidden .first()/smallest-id selection
	// would fail this).
	#[test]
	fn eligible_origin_selection_is_permutation_independent() {
		let (g, rr, _a, _b) = simple_rule();
		let r = key(rr, 2); // reducible node
		let base_origin = RuntimeCandidate {
			node: key(rr, 0),
			base: true,
			rho: rhos(&["d"]),
			stack: Vec::new(),
			caller: None,
		};
		let origin_d = RuntimeCandidate {
			node: r,
			base: true,
			rho: rhos(&["d"]),
			stack: vec![StackFrame {
				predecessor_state: 0,
				predecessor: origin(&base_origin),
				base_start_index: 0,
			}],
			caller: None,
		};
		let mut origin_eof = origin_d.clone();
		origin_eof.rho = eof();

		let forward = vec![origin_d.clone(), origin_eof.clone()];
		let reversed = vec![origin_eof.clone(), origin_d.clone()];

		let d_atom = LookaheadAtom::Terminal(TerminalSymbol::terminal("d"));
		let eof_atom = LookaheadAtom::EndOfInput;

		let sel_fwd_d: Vec<&CanonicalLookaheadSet> =
			eligible_reduction_origins(&g, &forward, &d_atom).iter().map(|c| &c.rho).collect();
		let sel_rev_d: Vec<&CanonicalLookaheadSet> =
			eligible_reduction_origins(&g, &reversed, &d_atom).iter().map(|c| &c.rho).collect();
		// Only the {d} origin is eligible on 'd', in either ordering.
		assert_eq!(sel_fwd_d.len(), 1);
		assert_eq!(sel_fwd_d, sel_rev_d, "lookahead selection must be order-independent");
		assert_eq!(sel_fwd_d[0], &rhos(&["d"]));

		let sel_fwd_eof: Vec<&CanonicalLookaheadSet> =
			eligible_reduction_origins(&g, &forward, &eof_atom).iter().map(|c| &c.rho).collect();
		let sel_rev_eof: Vec<&CanonicalLookaheadSet> =
			eligible_reduction_origins(&g, &reversed, &eof_atom).iter().map(|c| &c.rho).collect();
		assert_eq!(sel_fwd_eof.len(), 1);
		assert_eq!(sel_fwd_eof, sel_rev_eof, "EOF selection must be order-independent");
		assert_eq!(sel_fwd_eof[0], &eof());
	}

	#[test]
	fn same_completion_origins_preserve_distinct_callers() {
		let (g, rr, _a, _b) = simple_rule();
		let completed = key(rr, 2);
		let first = RuntimeCandidate {
			node: completed,
			base: false,
			rho: rhos(&["d"]),
			stack: Vec::new(),
			caller: Some(CallerOrigin { node: key(rr, 0), base: false, rho: rhos(&["d"]), caller: None }),
		};
		let second = RuntimeCandidate {
			caller: Some(CallerOrigin { node: key(rr, 1), base: false, rho: rhos(&["d"]), caller: None }),
			..first.clone()
		};

		let forward = restore_reduction_origins(&g, 7, &[&first, &second], true).unwrap();
		let reverse = restore_reduction_origins(&g, 7, &[&second, &first], true).unwrap();
		assert_eq!(forward, reverse, "restoration must not depend on candidate order");
		assert_eq!(forward.len(), 2, "both caller-local continuations must survive");
		assert!(forward.iter().all(|(state, _)| *state == 7));
		assert_eq!(
			forward.iter().map(|(_, candidate)| candidate.node).collect::<BTreeSet<_>>(),
			BTreeSet::from([key(rr, 0), key(rr, 1)])
		);
	}
}
