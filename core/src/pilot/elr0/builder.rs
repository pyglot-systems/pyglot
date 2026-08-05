//! # ELR(0) Builder
//!
//! Constructs a lookahead-free Macro-State Graph directly from canonical,
//! rule-qualified Grammar Graph identities. Grammar nodes are resolved through
//! `BasicGrammar` only while reading payload or adjacency; pilot states retain
//! identities rather than cloned nodes.
//!
//! ## Algorithm
//! 1. Seed the root state from the explicit axiom entry.
//! 2. Compute nonterminal closure to a fixed point by adding the entry node of
//!    each referenced nonterminal rule.
//! 3. For each non-exit symbol reachable from the state's base and closure
//!    items, collect rule-qualified edge targets as the successor kernel.
//! 4. Compute that kernel's closure and intern or reuse the resulting
//!    macro-state.
//!
//! Each state's symbols are collected into a set before edges are emitted, so
//! generation creates at most one `PilotEdge` for each `(state, symbol)` pair.
//! Successor kernels are stored in `base_items`; `closure_items` contain the
//! full kernel-plus-nonterminal closure. Mappings record state-local source and
//! kernel-target positions; richer provenance and lookahead propagation are
//! outside the current ELR(0) builder.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use crate::graph::grammar::{BasicGrammar, GrammarNodeKey};
use crate::graph::macro_state::{MacroState, MacroStateEdgePayload, VmsSurjunctiveMapping};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::elr0::pilot_graph::{PilotEdge, PilotGraph};
use crate::pilot::item_key_helpers::items_from_keys;

fn closure(grammar: &BasicGrammar, seeds: &[GrammarNodeKey]) -> Vec<GrammarNodeKey> {
	let mut seen: BTreeSet<GrammarNodeKey> = seeds.iter().copied().collect();
	let mut queue: VecDeque<GrammarNodeKey> = seeds.iter().copied().collect();

	while let Some(node_key) = queue.pop_front() {
		let node = grammar.node(node_key).expect("closure item key must resolve to a grammar node");
		for edge in node.out_edges() {
			let symbol = edge.symbol();
			if symbol.is_terminal() || symbol == grammar.exit_symbol() {
				continue;
			}
			let start = grammar
				.start_node_key_of(symbol)
				.expect("nonterminal edge must name a registered grammar rule");
			if seen.insert(start) {
				queue.push_back(start);
			}
		}
	}

	seen.into_iter().collect()
}

fn state_node_keys(state: &MacroState) -> Vec<GrammarNodeKey> {
	state
		.base_items
		.items
		.iter()
		.chain(state.closure_items.items.iter())
		.map(|item| GrammarNodeKey::new(item.key.rule, item.key.node))
		.collect::<BTreeSet<_>>()
		.into_iter()
		.collect()
}

/// Builds the ELR(0) Macro-State Graph from a canonical `BasicGrammar`.
///
/// The grammar must declare an explicit axiom before generation begins.
pub fn build_elr_0(grammar: &BasicGrammar) -> PilotGraph {
	let start =
		grammar.start_node_key().expect("ELR(0) generation requires an explicit grammar axiom");
	let root_closure = closure(grammar, &[start]);

	let mut root = MacroState::new(0);
	root.closure_items.items = items_from_keys(grammar, root_closure);

	let mut graph = PilotGraph { axiom_rule: Some(start.rule), ..PilotGraph::default() };
	let mut states = vec![root];
	let mut kernels: BTreeMap<Vec<GrammarNodeKey>, usize> = BTreeMap::new();
	kernels.insert(Vec::new(), 0);
	let mut work = VecDeque::from([0]);

	while let Some(state_id) = work.pop_front() {
		let node_keys = state_node_keys(&states[state_id]);
		let mut symbol_set: HashSet<SimpleSymbol> = HashSet::new();
		for node_key in &node_keys {
			let node =
				grammar.node(*node_key).expect("macro-state item key must resolve to a grammar node");
			for edge in node.out_edges() {
				if edge.symbol() != grammar.exit_symbol() {
					symbol_set.insert(edge.symbol().clone());
				}
			}
		}

		let mut symbols: Vec<SimpleSymbol> = symbol_set.into_iter().collect();
		symbols.sort_by(|left, right| {
			left.name().cmp(right.name()).then_with(|| left.is_terminal().cmp(&right.is_terminal()))
		});

		for symbol in symbols {
			let mut targets = BTreeSet::new();
			let mut mapping_edges = Vec::new();

			for node_key in &node_keys {
				for edge in grammar.node(*node_key).expect("macro-state item key must resolve").out_edges()
				{
					if edge.symbol() == &symbol {
						targets.insert(edge.target());
						mapping_edges.push((*node_key, edge.target()));
					}
				}
			}

			let kernel: Vec<GrammarNodeKey> = targets.into_iter().collect();
			let to_id = if let Some(existing) = kernels.get(&kernel) {
				*existing
			} else {
				let state_id = states.len();
				let closure = closure(grammar, &kernel);
				let mut state = MacroState::new(state_id as u32);
				state.base_items.items = items_from_keys(grammar, kernel.iter().copied());
				state.closure_items.items = items_from_keys(grammar, closure);
				states.push(state);
				kernels.insert(kernel, state_id);
				work.push_back(state_id);
				state_id
			};

			let mut mappings: Vec<_> = mapping_edges
				.into_iter()
				.map(|(source, target)| {
					let source_key = |item: &crate::graph::macro_state::MacroStateItem| {
						item.key.rule == source.rule && item.key.node == source.node
					};
					let (source_candidate_item_number, is_from_base_item) = states[state_id]
						.base_items
						.items
						.iter()
						.position(source_key)
						.map(|index| (index, true))
						.or_else(|| {
							states[state_id]
								.closure_items
								.items
								.iter()
								.position(source_key)
								.map(|index| (index, false))
						})
						.expect("transition source must be a macro-state item");
					let target_candidate_item_id = states[to_id]
						.base_items
						.items
						.iter()
						.position(|item| item.key.rule == target.rule && item.key.node == target.node)
						.expect("transition target must be a successor-kernel item");
					VmsSurjunctiveMapping {
						target_candidate_item_id,
						source_candidate_item_number,
						is_from_base_item,
					}
				})
				.collect();
			// Canonicalize traversal-derived mappings so generated pilot structure and
			// differential tests are reproducible. Runtime semantics must remain
			// independent of this (source kind, source slot, target slot) order.
			mappings.sort_by_key(|mapping| {
				(
					mapping.is_from_base_item,
					mapping.source_candidate_item_number,
					mapping.target_candidate_item_id,
				)
			});
			graph.edges.push(PilotEdge {
				from: state_id,
				to: to_id,
				payload: MacroStateEdgePayload { symbol, vms_surjunctive_mappings: mappings },
			});
		}
	}

	let reachable_rules = states
		.iter()
		.flat_map(|state| {
			state
				.base_items
				.items
				.iter()
				.chain(state.closure_items.items.iter())
				.map(|item| item.key.rule)
		})
		.collect::<BTreeSet<_>>();
	graph.rule_symbols = reachable_rules
		.iter()
		.copied()
		.map(|rule| {
			let symbol = grammar
				.symbol_of_rule(rule)
				.expect("reachable ELR item rule must resolve to a nonterminal")
				.clone();
			(rule, symbol)
		})
		.collect();
	graph.rule_start_nodes = reachable_rules
		.into_iter()
		.map(|rule| {
			let start = grammar
				.start_node_key_of_rule(rule)
				.expect("reachable ELR item rule must resolve to an entry node");
			(rule, start.node)
		})
		.collect();
	graph.states = states;
	graph
}
