//! Minimal nonconvergent ELR(0) runtime.
//!
//! This driver accepts only the conflict-free subset whose pilot has exactly one
//! valid VMS mapping per transition, exactly one outgoing edge for each
//! `(state, symbol)` pair, exactly one distinct reducible candidate per state,
//! and no terminal transition from a reducible state. The builder guarantees
//! edge uniqueness; manually constructed pilots must preserve it. Both non-empty
//! reductions and initial-state/null reductions are supported; nullability is a
//! rule start node that is also final, never an ε-labelled transition. Zero or
//! multiple mappings return [`ParseErrorKind::UnsupportedMapping`].
//!
//! Repeated complete nullable-reduction configurations without a terminal shift
//! return [`ParseErrorKind::NullableReductionCycle`]. The configuration includes
//! the pilot state, selected candidate, and complete runtime stack because an
//! initial-state reduction performs a nonterminal shift that can change the
//! stack without consuming input. This is not grammar-level nullable-cycle
//! analysis: malformed pilots that grow a stack forever without repeating an
//! exact configuration are not detected. This deliberately does not implement
//! general ELR(1), convergent ELR runtime behavior, or vector-stack/candidate
//! multiplicity. Those require preserving multiple candidate origins and
//! lookaheads in each runtime stack state.

use std::collections::HashSet;

use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::elr0::pilot_graph::PilotGraph;
use crate::pilot::types::ItemKey;
use crate::pilot::types::{ParseError, ParseErrorKind, ParserObserver, TokenSource};

#[derive(Copy, Clone, Eq, PartialEq, Hash)]
struct StackFrame {
	predecessor_state: u32,
	base_start_index: usize,
}

/// Complete runtime configuration relevant to a null reduction.
///
/// Algorithm 3.8 / 3.11 performs the following nonterminal shift without
/// reading input, so state and candidate alone do not identify a configuration.
#[derive(Clone, Eq, PartialEq, Hash)]
struct NullableConfiguration {
	state: u32,
	stack: Vec<StackFrame>,
	item: ItemKey,
}

fn report_error(observer: &mut Option<&mut dyn ParserObserver>, error: &ParseError) {
	if let Some(observer) = observer.as_deref_mut() {
		observer.on_error(error);
	}
}

fn internal_error(state_id: u32, message: impl Into<String>) -> ParseError {
	ParseError {
		kind: ParseErrorKind::Internal(message.into()),
		position: 0,
		state_id,
		expected: Vec::new(),
	}
}

fn unsupported_mapping_error(state_id: u32) -> ParseError {
	ParseError {
		kind: ParseErrorKind::UnsupportedMapping,
		position: 0,
		state_id,
		expected: Vec::new(),
	}
}

/// Follows one pilot edge and records the mapping-derived reduction boundary.
///
/// A minimal runtime supports one candidate mapping per action. Multiple
/// mappings identify an ELR(0) convergence that requires the fuller dynamic
/// candidate machinery and is reported rather than guessed.
fn shift(
	pilot: &PilotGraph,
	stack: &mut Vec<StackFrame>,
	state: &mut u32,
	symbol: &SimpleSymbol,
) -> Result<(), ParseError> {
	let edge = pilot.transition_edge(*state, symbol).ok_or_else(|| {
		internal_error(*state, format!("missing pilot transition for {}", symbol.name()))
	})?;
	let mapping = match edge.payload.vms_surjunctive_mappings.as_slice() {
		[mapping] => mapping,
		[] | [_, _, ..] => return Err(unsupported_mapping_error(*state)),
	};
	let source_items = if mapping.is_from_base_item {
		&pilot.states[*state as usize].base_items.items
	} else {
		&pilot.states[*state as usize].closure_items.items
	};
	if source_items.get(mapping.source_candidate_item_number).is_none()
		|| pilot.states[edge.to].base_items.items.get(mapping.target_candidate_item_id).is_none()
	{
		return Err(internal_error(*state, "pilot transition has an invalid candidate mapping"));
	}
	let base_start_index = if mapping.is_from_base_item {
		stack
			.last()
			.map(|frame| frame.base_start_index)
			.ok_or_else(|| internal_error(*state, "base-item transition has no caller stack frame"))?
	} else {
		stack.len()
	};
	stack.push(StackFrame { predecessor_state: *state, base_start_index });
	*state = edge.to as u32;
	Ok(())
}

/// Run the pilot graph as a minimal nonconvergent ELR(0) parser.
///
/// Terminal shifts consume tokens. A non-initial reducible item pops frames to
/// the boundary recorded from the real VMS mapping. An initial-and-final item
/// is a null reduction: it pops nothing, emits a reduction, and follows the LHS
/// nonterminal goto without consuming lookahead. The axiom reduces only at EOF:
/// it emits `on_reduce` immediately before `on_accept`, does not perform an LHS
/// goto or record nullable-cycle state, and rejects unread input without either
/// callback.
///
/// A reduction callback means that the stack reduction semantically occurred.
/// If subsequently resolving the LHS or its goto reveals corrupt pilot metadata,
/// `on_reduce` is followed by `on_error`.
pub fn recognize_elr0(
	pilot: &PilotGraph,
	tokens: &mut dyn TokenSource,
	mut observer: Option<&mut dyn ParserObserver>,
) -> Result<(), ParseError> {
	let mut state = pilot.start_state_id();
	let mut stack: Vec<StackFrame> = Vec::new();
	let mut nullable_configurations: HashSet<NullableConfiguration> = HashSet::new();

	loop {
		let reducible_items = pilot.reducible_items(state);
		if reducible_items.len() > 1 {
			let error = ParseError {
				kind: ParseErrorKind::ReduceReduceConflict,
				position: 0,
				state_id: state,
				expected: Vec::new(),
			};
			report_error(&mut observer, &error);
			return Err(error);
		}
		if !reducible_items.is_empty() && pilot.terminal_edges_from(state).next().is_some() {
			let error = ParseError {
				kind: ParseErrorKind::ShiftReduceConflict,
				position: 0,
				state_id: state,
				expected: pilot.expected_terminals(state),
			};
			report_error(&mut observer, &error);
			return Err(error);
		}
		if let Some(reducible_item) = reducible_items.first() {
			let rule = reducible_item.rule;
			if Some(rule) == pilot.axiom_rule {
				if tokens.peek().is_none() {
					if let Some(observer) = observer.as_deref_mut() {
						observer.on_reduce(&rule);
						observer.on_accept();
					}
					return Ok(());
				}
				let error = ParseError {
					kind: ParseErrorKind::UnexpectedToken,
					position: 0,
					state_id: state,
					expected: Vec::new(),
				};
				report_error(&mut observer, &error);
				return Err(error);
			}

			let is_initial = match pilot.rule_start_nodes.get(&rule) {
				Some(start) => *start == reducible_item.node,
				None => {
					let error = internal_error(state, format!("missing start node for rule {rule:?}"));
					report_error(&mut observer, &error);
					return Err(error);
				}
			};
			// Record before the semantic reduction. If its LHS/goto is corrupt,
			// parsing returns immediately, so the retained entry cannot affect a
			// later action; it still preserves the reduce-then-error contract.
			if is_initial
				&& !nullable_configurations.insert(NullableConfiguration {
					state,
					stack: stack.clone(),
					item: *reducible_item,
				}) {
				let error = ParseError {
					kind: ParseErrorKind::NullableReductionCycle,
					position: 0,
					state_id: state,
					expected: Vec::new(),
				};
				report_error(&mut observer, &error);
				return Err(error);
			}
			if !is_initial {
				let first_rhs = match stack.last() {
					Some(frame) => frame.base_start_index,
					None => {
						let error = internal_error(state, "cannot reduce an empty parser stack");
						report_error(&mut observer, &error);
						return Err(error);
					}
				};
				let caller_state = stack[first_rhs].predecessor_state;
				stack.truncate(first_rhs);
				state = caller_state;
			}
			if let Some(observer) = observer.as_deref_mut() {
				observer.on_reduce(&rule);
			}
			let lhs = match pilot.rule_symbols.get(&rule) {
				Some(symbol) => symbol,
				None => {
					let error = internal_error(state, format!("missing LHS symbol for rule {rule:?}"));
					report_error(&mut observer, &error);
					return Err(error);
				}
			};
			if let Err(error) = shift(pilot, &mut stack, &mut state, lhs) {
				report_error(&mut observer, &error);
				return Err(error);
			}
			continue;
		}

		match tokens.peek() {
			Some(token) => match shift(pilot, &mut stack, &mut state, &token) {
				Ok(()) => {
					if let Some(observer) = observer.as_deref_mut() {
						observer.on_shift(&token);
					}
					tokens.bump();
					nullable_configurations.clear();
				}
				Err(_) if pilot.transition_edge(state, &token).is_none() => {
					let error = ParseError {
						kind: ParseErrorKind::UnexpectedToken,
						position: 0,
						state_id: state,
						expected: pilot.expected_terminals(state),
					};
					report_error(&mut observer, &error);
					return Err(error);
				}
				Err(error) => {
					report_error(&mut observer, &error);
					return Err(error);
				}
			},
			None => {
				let error = ParseError {
					kind: ParseErrorKind::EarlyEof,
					position: 0,
					state_id: state,
					expected: pilot.expected_terminals(state),
				};
				report_error(&mut observer, &error);
				return Err(error);
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::{NullableConfiguration, StackFrame};
	use crate::pilot::types::{ItemKey, NodeId, RuleId};

	#[test]
	fn nullable_configuration_distinguishes_the_same_state_and_item_with_different_stacks() {
		let item = ItemKey { rule: RuleId(1), node: NodeId(2), reducible: true };
		let first = NullableConfiguration {
			state: 3,
			stack: vec![StackFrame { predecessor_state: 4, base_start_index: 0 }],
			item,
		};
		let with_an_additional_nonterminal_shift = NullableConfiguration {
			state: 3,
			stack: vec![
				StackFrame { predecessor_state: 4, base_start_index: 0 },
				StackFrame { predecessor_state: 3, base_start_index: 1 },
			],
			item,
		};

		assert!(first != with_an_additional_nonterminal_shift);
	}
}
