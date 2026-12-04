//! Execution of a validated immutable ELR plan with fresh per-input state.
use crate::{
	ExecutionPlan, ExecutionPlanInput, NoTokenCause, ParseError, ParseErrorKind, RuntimeEvent,
	RuntimeLookahead, RuntimeObserver, RuntimePlan, RuntimeSymbol, RuntimeTokenSource,
};
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum ControlAtom {
	Terminal(u32),
	EndOfInput,
	UnknownTerminal,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Candidate {
	node: u32,
	rho: BTreeSet<ControlAtom>,
	origin: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Frame {
	state: u32,
	candidates: Arc<[Candidate]>,
	candidate_hash: u64,
}

impl Frame {
	fn new(state: u32, candidates: Vec<Candidate>) -> Self {
		let mut hasher = std::collections::hash_map::DefaultHasher::new();
		candidates.hash(&mut hasher);
		Self { state, candidates: candidates.into(), candidate_hash: hasher.finish() }
	}
}

impl Hash for Frame {
	fn hash<H: Hasher>(&self, hasher: &mut H) {
		self.state.hash(hasher);
		self.candidate_hash.hash(hasher);
	}
}

/// Progress snapshots hash the persistent stack prefix in O(1), then use exact
/// frame equality inside a collision bucket. A digest can accelerate cycle
/// checks but can never decide semantic equality by itself.
#[derive(Default)]
struct NoProgressConfigurations {
	buckets: HashMap<u64, Vec<(ControlAtom, Arc<[Frame]>)>>,
}
impl NoProgressConfigurations {
	fn clear(&mut self) { self.buckets.clear(); }

	fn insert(&mut self, atom: &ControlAtom, stack: &[Frame], stack_digest: u64) -> bool {
		let mut hasher = std::collections::hash_map::DefaultHasher::new();
		atom.hash(&mut hasher);
		stack.len().hash(&mut hasher);
		stack_digest.hash(&mut hasher);
		let bucket = self.buckets.entry(hasher.finish()).or_default();
		if bucket
			.iter()
			.any(|(prior_atom, prior_stack)| prior_atom == atom && prior_stack.as_ref() == stack)
		{
			return false;
		}
		bucket.push((atom.clone(), Arc::from(stack.to_vec())));
		true
	}
}

fn next_stack_digest(prefix: u64, frame: &Frame) -> u64 {
	let mut hasher = std::collections::hash_map::DefaultHasher::new();
	prefix.hash(&mut hasher);
	frame.hash(&mut hasher);
	hasher.finish()
}

/// Executes a runtime input adapter with fresh per-parse state.
///
/// Untrusted plans are revalidated because their public fields may have changed
/// since decoding. A [`crate::ValidatedPlan`] carries validation forward for immutable
/// repeated-use plans; built and decoded plans share this same engine.
pub fn parse<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	parse_impl::<false, P>(plan, tokens, observer)
}

/// Benchmark-only reference path that records a guard snapshot after every
/// operation, including consuming shifts. It exists so the shift-snapshot
/// specialization can be checked against the general policy; production parsing
/// always uses the non-consuming guard.
#[cfg(feature = "backend-bench")]
pub fn parse_with_full_snapshot_guard<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	parse_impl::<true, P>(plan, tokens, observer)
}

/// Benchmark-only entry point naming the production policy explicitly, so a
/// differential probe can select both policies in one process regardless of the
/// compile-time baseline selected by `backend-bench-full-snapshot-guard`.
#[cfg(feature = "backend-bench")]
pub fn parse_with_non_consuming_snapshot_guard<P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	observer: Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	parse_impl::<false, P>(plan, tokens, observer)
}

fn parse_impl<const SNAPSHOT_ON_SHIFT: bool, P: ExecutionPlan + ?Sized>(
	plan: &P,
	tokens: &mut dyn RuntimeTokenSource,
	mut observer: Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	let result = match plan.execution_input() {
		ExecutionPlanInput::Validated(validated) => {
			run::<SNAPSHOT_ON_SHIFT>(validated.as_plan(), tokens, &mut observer)
		}
		ExecutionPlanInput::Unvalidated(runtime_plan) => match runtime_plan.validate() {
			Ok(()) => run::<SNAPSHOT_ON_SHIFT>(runtime_plan, tokens, &mut observer),
			Err(invalid) => Err(error(
				ParseErrorKind::Internal(format!("invalid runtime plan: {invalid}")),
				None,
				0,
				vec![],
			)),
		},
	};
	if let (Err(error), Some(observer)) = (&result, observer) {
		observer.on_event(RuntimeEvent::Failed { kind: error.kind.clone() });
	}
	result
}

fn run<const SNAPSHOT_ON_SHIFT: bool>(
	plan: &RuntimePlan,
	tokens: &mut dyn RuntimeTokenSource,
	observer: &mut Option<&mut dyn RuntimeObserver>,
) -> Result<(), ParseError> {
	let nonterminal_columns: HashMap<_, _> =
		plan.dispatch.nonterminals.iter().enumerate().map(|(column, rule)| (*rule, column)).collect();
	let axiom_entry = plan.grammar.rules[plan.grammar.axiom_rule as usize].entry_node;
	let mut seed = vec![Candidate {
		node: axiom_entry,
		rho: [ControlAtom::EndOfInput].into_iter().collect(),
		origin: 0,
	}];
	closure(plan, plan.start_state as usize, 0, &mut seed);
	let mut stack = vec![Frame::new(plan.start_state, seed)];
	let mut stack_digests = vec![next_stack_digest(0, &stack[0])];
	let mut lookahead: Option<ControlAtom> = None;
	let mut seen = NoProgressConfigurations::default();
	loop {
		let top = stack.last().expect("runtime stack is nonempty");
		let state = top.state as usize;
		if lookahead.is_none() {
			lookahead = Some(match tokens.peek() {
				Some(name) => plan
					.dispatch
					.terminals
					.binary_search_by(|candidate| candidate.as_str().cmp(name))
					.map(|id| ControlAtom::Terminal(id as u32))
					.unwrap_or(ControlAtom::UnknownTerminal),
				None => match tokens.no_token_cause() {
					NoTokenCause::EndOfInput => ControlAtom::EndOfInput,
					NoTokenCause::LexicalFailure(span) => {
						return Err(error(ParseErrorKind::LexicalFailure, span, state, vec![]));
					}
				},
			});
			seen.clear();
		}
		let atom = *lookahead.as_ref().unwrap();
		let column = match atom {
			ControlAtom::Terminal(column) => Some(column as usize),
			ControlAtom::EndOfInput => Some(plan.dispatch.terminals.len()),
			ControlAtom::UnknownTerminal => None,
		};
		let code = column
			.and_then(|c| plan.dispatch.action_codes.get(state * (plan.dispatch.terminals.len() + 1) + c))
			.copied()
			.unwrap_or(u32::MAX);
		let successful_shift =
			matches!(atom, ControlAtom::Terminal(_) if code > 0 && code <= plan.states.len() as u32);
		if SNAPSHOT_ON_SHIFT || !successful_shift {
			// In production, a shift consumes the lookahead and the guard table is
			// cleared before the next token is considered. Only non-consuming
			// actions can repeat a configuration, so recording an O(stack-depth)
			// snapshot on a shift is unobservable guard work. The benchmark-only
			// reference mode retains those snapshots for differential checks.
			if !seen.insert(&atom, &stack, *stack_digests.last().expect("digest tracks active stack")) {
				return Err(error(
					ParseErrorKind::NullableReductionCycle,
					None,
					state,
					expected(plan, state),
				));
			}
		}
		if let (ControlAtom::Terminal(terminal_id), Some(col)) = (atom, column) {
			if code > 0 && code <= plan.states.len() as u32 {
				let name = &plan.dispatch.terminals[terminal_id as usize];
				let symbol = RuntimeSymbol::Terminal(name.clone());
				let mut shifted = Vec::new();
				for candidate in stack.last().unwrap().candidates.iter() {
					for flow in flows_for(plan, state as u32, candidate.node, &symbol) {
						shifted.push(Candidate {
							node: flow.target_node,
							rho: candidate.rho.clone(),
							origin: candidate.origin,
						});
					}
				}
				canonicalize(&mut shifted);
				if shifted.is_empty() {
					return Err(error(
						ParseErrorKind::Internal("compiled shift has no candidate flow".into()),
						None,
						state,
						vec![],
					));
				}
				if let Some(observer) = observer.as_deref_mut() {
					observer.on_event(RuntimeEvent::TerminalRead {
						terminal: name.clone(),
						span: tokens.token_span(),
					});
				}
				tokens.bump();
				lookahead = None;
				seen.clear();
				let target = code - 1;
				closure(plan, target as usize, stack.len(), &mut shifted);
				canonicalize(&mut shifted);
				let next = Frame::new(target, shifted);
				let digest = next_stack_digest(*stack_digests.last().unwrap(), &next);
				stack.push(next);
				stack_digests.push(digest);
				continue;
			}
			let _ = col;
		}
		let Some(reduction_id) = (code as usize).checked_sub(plan.states.len() + 1) else {
			let (kind, span) = match atom {
				ControlAtom::Terminal(_) | ControlAtom::UnknownTerminal => {
					(ParseErrorKind::UnexpectedToken, tokens.token_span())
				}
				ControlAtom::EndOfInput => (ParseErrorKind::EarlyEof, tokens.eof_location()),
			};
			return Err(error(kind, span, state, expected(plan, state)));
		};
		let reduction = match plan.dispatch.reductions.get(reduction_id) {
			Some(value) => value,
			None => {
				let (kind, span) = match atom {
					ControlAtom::Terminal(_) | ControlAtom::UnknownTerminal => {
						(ParseErrorKind::UnexpectedToken, tokens.token_span())
					}
					ControlAtom::EndOfInput => (ParseErrorKind::EarlyEof, tokens.eof_location()),
				};
				return Err(error(kind, span, state, expected(plan, state)));
			}
		};
		let eligible: Vec<_> = stack
			.last()
			.unwrap()
			.candidates
			.iter()
			.filter(|candidate| candidate.node == reduction.node && candidate.rho.contains(&atom))
			.collect();
		if eligible.is_empty() {
			return Err(error(
				ParseErrorKind::UnexpectedToken,
				tokens.token_span(),
				state,
				expected(plan, state),
			));
		}
		let mut restore = None;
		let mut arity = None;
		for candidate in eligible {
			let n = if reduction.initial {
				if candidate.origin != state_stack_index(&stack) {
					return Err(error(
						ParseErrorKind::Internal("invalid initial reduction origin".into()),
						None,
						state,
						vec![],
					));
				}
				0
			} else {
				state_stack_index(&stack).checked_sub(candidate.origin).filter(|n| *n > 0).ok_or_else(
					|| {
						error(ParseErrorKind::Internal("invalid reduction origin".into()), None, state, vec![])
					},
				)?
			};
			if arity.replace(n).is_some_and(|prior| prior != n)
				|| restore.replace(candidate.origin).is_some_and(|prior| prior != candidate.origin)
			{
				return Err(error(ParseErrorKind::AmbiguousReduction, None, state, expected(plan, state)));
			}
		}
		let origin = restore.unwrap();
		let used_arity = arity.unwrap();
		if reduction.lhs_rule == plan.grammar.axiom_rule
			&& atom == ControlAtom::EndOfInput
			&& origin == 0
		{
			if let Some(observer) = observer.as_deref_mut() {
				observer.on_event(RuntimeEvent::ComponentReduced {
					component: plan.grammar.rules[reduction.lhs_rule as usize].name.clone(),
					arity: used_arity,
				});
				observer.on_event(RuntimeEvent::Accepted);
			}
			return Ok(());
		}
		let restored_state = stack[origin].state as usize;
		let lhs_column = nonterminal_columns.get(&reduction.lhs_rule).copied().ok_or_else(|| {
			error(
				ParseErrorKind::Internal("missing LHS goto identity".into()),
				None,
				restored_state,
				vec![],
			)
		})?;
		let goto_slot = restored_state * plan.dispatch.nonterminals.len() + lhs_column;
		let target = plan.dispatch.nonterminal_targets.get(goto_slot).copied().unwrap_or(0);
		if target == 0 {
			return Err(error(
				ParseErrorKind::Internal("missing nonterminal goto".into()),
				None,
				restored_state,
				vec![],
			));
		}
		let mut shifted = Vec::new();
		let lhs = RuntimeSymbol::Nonterminal(reduction.lhs_rule);
		for candidate in stack[origin].candidates.iter() {
			for flow in flows_for(plan, restored_state as u32, candidate.node, &lhs) {
				shifted.push(Candidate {
					node: flow.target_node,
					rho: candidate.rho.clone(),
					origin: candidate.origin,
				});
			}
		}
		if shifted.is_empty() {
			return Err(error(
				ParseErrorKind::Internal("reduction goto has no candidate flow".into()),
				None,
				restored_state,
				vec![],
			));
		}
		if let Some(observer) = observer.as_deref_mut() {
			observer.on_event(RuntimeEvent::ComponentReduced {
				component: plan.grammar.rules[reduction.lhs_rule as usize].name.clone(),
				arity: used_arity,
			});
		}
		stack.truncate(origin + 1);
		stack_digests.truncate(origin + 1);
		closure(plan, (target - 1) as usize, stack.len(), &mut shifted);
		canonicalize(&mut shifted);
		let next = Frame::new(target - 1, shifted);
		let digest = next_stack_digest(*stack_digests.last().unwrap(), &next);
		stack.push(next);
		stack_digests.push(digest);
	}
}

fn state_stack_index(stack: &[Frame]) -> usize { stack.len() - 1 }
fn error(
	kind: ParseErrorKind,
	span: Option<crate::TargetSpan>,
	state: usize,
	expected: Vec<String>,
) -> ParseError {
	ParseError { kind, span, state_id: state as u32, expected }
}
fn canonicalize(candidates: &mut Vec<Candidate>) {
	candidates.sort();
	candidates.dedup();
}
fn expected(plan: &RuntimePlan, state: usize) -> Vec<String> {
	let width = plan.dispatch.terminals.len() + 1;
	plan
		.dispatch
		.terminals
		.iter()
		.enumerate()
		.filter_map(|(column, name)| {
			let code = *plan.dispatch.action_codes.get(state * width + column)?;
			(code != 0 && code != u32::MAX).then(|| name.clone())
		})
		.collect()
}
fn flows_for<'a>(
	plan: &'a RuntimePlan,
	state: u32,
	source: u32,
	symbol: &RuntimeSymbol,
) -> &'a [crate::RuntimeCandidateFlow] {
	let rows = &plan.candidate_flows;
	let start =
		rows.partition_point(|row| (row.state, &row.symbol, row.source_node) < (state, symbol, source));
	let end = rows
		.partition_point(|row| (row.state, &row.symbol, row.source_node) <= (state, symbol, source));
	&rows[start..end]
}

fn pi_contains(plan: &RuntimePlan, pi: &[RuntimeLookahead], atom: ControlAtom) -> bool {
	match atom {
		ControlAtom::Terminal(id) => {
			let name = &plan.dispatch.terminals[id as usize];
			pi.iter()
				.any(|entry| matches!(entry, RuntimeLookahead::Terminal(candidate) if candidate == name))
		}
		ControlAtom::EndOfInput => pi.contains(&RuntimeLookahead::EndOfInput),
		ControlAtom::UnknownTerminal => false,
	}
}

fn closure(plan: &RuntimePlan, state: usize, origin: usize, candidates: &mut Vec<Candidate>) {
	canonicalize(candidates);
	let mut queue = candidates.clone();
	while let Some(candidate) = queue.pop() {
		let recipe_rows = &plan.closure_recipes;
		let key = (state as u32, candidate.node);
		let start = recipe_rows.partition_point(|row| (row.state, row.source_node) < key);
		let end = recipe_rows.partition_point(|row| (row.state, row.source_node) <= key);
		for recipe in &recipe_rows[start..end] {
			for step in &recipe.steps {
				let mut rho: BTreeSet<_> = step
					.initial_terminals
					.iter()
					.filter_map(|name| {
						plan.dispatch.terminals.binary_search_by(|candidate| candidate.as_str().cmp(name)).ok()
					})
					.map(|id| ControlAtom::Terminal(id as u32))
					.collect();
				if step.nullable {
					rho.extend(candidate.rho.iter().cloned());
				}
				if rho.is_empty() {
					continue;
				}
				let pi = plan.states[state]
					.candidates
					.binary_search_by_key(&step.callee_entry, |entry| entry.node)
					.ok()
					.map(|index| &plan.states[state].candidates[index].lookahead);
				if !pi.is_some_and(|pi| rho.iter().all(|atom| pi_contains(plan, pi, *atom))) {
					continue;
				}
				let next = Candidate { node: step.callee_entry, rho, origin };
				if candidates.binary_search(&next).is_err() {
					candidates.push(next.clone());
					canonicalize(candidates);
					queue.push(next);
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn frame(node: u32) -> Frame {
		Frame::new(
			0,
			vec![Candidate { node, rho: [ControlAtom::EndOfInput].into_iter().collect(), origin: 0 }],
		)
	}

	#[test]
	fn no_progress_guard_rejects_repeated_exact_configuration() {
		let atom = ControlAtom::EndOfInput;
		let stack = vec![frame(1)];
		let digest = next_stack_digest(0, &stack[0]);
		let mut seen = NoProgressConfigurations::default();
		assert!(seen.insert(&atom, &stack, digest));
		assert!(!seen.insert(&atom, &stack, digest));
	}

	#[test]
	fn no_progress_guard_checks_exact_stack_inside_digest_collision_bucket() {
		let atom = ControlAtom::EndOfInput;
		let first = vec![frame(1)];
		let second = vec![frame(2)];
		let mut seen = NoProgressConfigurations::default();
		// A fixed digest forces distinct stacks into one bucket; exact frame
		// equality, not the digest, decides whether work is repeated.
		assert!(seen.insert(&atom, &first, 17));
		assert!(seen.insert(&atom, &second, 17));
		assert!(!seen.insert(&atom, &second, 17));
	}
}
