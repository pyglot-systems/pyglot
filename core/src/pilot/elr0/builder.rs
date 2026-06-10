//! # ELR(0) Builder
//!
//! Constructs a **Macro-State Graph** directly from the **Grammar Graph**,
//! using a lookahead-free ELR variant.
//!
//! ## Algorithm (precise)
//! 1. **Kernel:** seed with each rule’s entry node as an item set.
//! 2. **Closure:** expand items by following **non-terminal** edges to
//!    reachable Grammar Graph nodes until a fixed point.
//! 3. **Transition:** for each outgoing symbol `X` from the kernel,
//!    compute the successor kernel (move over `X` then close) and
//!    create a Macro-State edge labeled `X`.
//!
//! Note: `base_nodes` (kernel items) are intentionally retained even though
//! ELR(0) itself only uses closure nodes. They will become essential in later
//! phases (ELR(1)+) for lookahead propagation and distinguishing kernel vs.
//! closure items without refactoring this builder again.

use std::collections::{HashSet, VecDeque};

use crate::graph::grammar::{BasicGrammarNode, GrammarNode, GrammarNodePayload};
use crate::graph::macro_state::{MacroState, MacroStateEdgePayload, VmsSurjunctiveMapping};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::elr0::adapter::GrammarNetAdapter;
use crate::pilot::elr0::pilot_graph::{PilotEdge, PilotGraph};
use crate::pilot::item_key_helpers::items_from_nodes;

#[inline]
fn node_id(n: &BasicGrammarNode) -> usize { n.payload().node_id() }

fn closure(adapter: &dyn GrammarNetAdapter, seeds: &[BasicGrammarNode]) -> Vec<BasicGrammarNode> {
	let mut seen: HashSet<usize> = seeds.iter().map(|n| node_id(n)).collect();
	let mut q: VecDeque<BasicGrammarNode> = seeds.iter().cloned().collect();
	let exit = adapter.exit_symbol();

	while let Some(n) = q.pop_front() {
		for (sym, _tgt) in adapter.edges(&n) {
			if adapter.is_terminal(&sym) {
				continue;
			}
			if sym == exit {
				continue;
			}
			let start = adapter.start_node_of(&sym);
			if seen.insert(node_id(&start)) {
				q.push_back(start);
			}
		}
	}

	let mut uniq: HashSet<usize> = HashSet::new();
	let mut out: Vec<BasicGrammarNode> = Vec::new();
	let mut push = |n: BasicGrammarNode| {
		if uniq.insert(node_id(&n)) {
			out.push(n);
		}
	};

	for s in seeds {
		push(s.clone());
	}

	let mut q2: VecDeque<BasicGrammarNode> = seeds.iter().cloned().collect();
	while let Some(n) = q2.pop_front() {
		for (sym, _tgt) in adapter.edges(&n) {
			if adapter.is_terminal(&sym) {
				continue;
			}
			if sym == exit {
				continue;
			}
			let start = adapter.start_node_of(&sym);
			if uniq.insert(node_id(&start)) {
				out.push(start.clone());
				q2.push_back(start);
			}
		}
	}

	out
}

/// Build the ELR(0) Macro-State Graph from a Grammar Graph adapter.
pub fn build_elr_0(adapter: &dyn GrammarNetAdapter) -> PilotGraph {
	let mut graph = PilotGraph::default();

	// Root macro-state: closure of the grammar start node.
	let start = adapter.start_node();
	let root_closure_nodes = closure(adapter, &[start.clone()]);

	let mut root = MacroState::new(0);
	root.base_items.items = Vec::new();
	root.closure_items.items = items_from_nodes(adapter, &root_closure_nodes);

	let mut states: Vec<MacroState> = vec![root];
	let mut kernels: Vec<(Vec<usize>, usize)> = vec![(Vec::new(), 0)];
	let mut work: VecDeque<usize> = VecDeque::from([0]);

	// Node caches per state (to avoid resolving from ItemKey).
	let mut state_nodes_base: Vec<Vec<BasicGrammarNode>> = vec![Vec::new()];
	let mut state_nodes_closure: Vec<Vec<BasicGrammarNode>> = vec![root_closure_nodes.clone()];

	let exit = adapter.exit_symbol();

	while let Some(sid) = work.pop_front() {
		let (base_nodes, closure_nodes): (Vec<BasicGrammarNode>, Vec<BasicGrammarNode>) = {
			let b = state_nodes_base[sid].clone();
			let c = state_nodes_closure[sid].clone();
			(b, c)
		};

		// Collect all outgoing symbols from both base and closure nodes
		let mut sym_set: HashSet<SimpleSymbol> = HashSet::new();
		for n in base_nodes.iter().chain(closure_nodes.iter()) {
			for (sym, _) in adapter.edges(n) {
				if sym == exit {
					continue;
				}
				sym_set.insert(sym);
			}
		}

		let mut symbols: Vec<SimpleSymbol> = sym_set.into_iter().collect();
		symbols.sort_by(|a, b| a.name().cmp(b.name()));

		for sym in symbols {
			let mut seen_t: HashSet<usize> = HashSet::new();
			let mut mappings: Vec<VmsSurjunctiveMapping> = Vec::new();
			let mut targets: Vec<BasicGrammarNode> = Vec::new();

			// Process edges from both base and closure nodes
			for n in base_nodes.iter().chain(closure_nodes.iter()) {
				for (esym, tgt) in adapter.edges(n) {
					if esym == sym {
						let tid = node_id(&tgt);
						if seen_t.insert(tid) {
							targets.push(tgt.clone());
						}
						mappings.push(VmsSurjunctiveMapping {
							target_candidate_item_id: 0, // placeholder (not used yet in ELR(0))
							source_candidate_item_number: 0,
							is_from_base_item: false,
						});
					}
				}
			}

			targets.sort_by_key(|n| node_id(n));

			// Convert grammar nodes into ID-based Macro-State items.
			let next_base_items = items_from_nodes(adapter, &targets);

			let next_closure_nodes = closure(adapter, &targets);
			let next_closure_items = items_from_nodes(adapter, &next_closure_nodes);

			let key: Vec<usize> = targets.iter().map(|n| node_id(n)).collect();

			let to_id = if let Some((_, id)) = kernels.iter().find(|(k, _)| *k == key) {
				*id
			} else {
				let nid = states.len();
				let mut ms = MacroState::new(nid as u32);
				ms.base_items.items = next_base_items;
				ms.closure_items.items = next_closure_items;
				states.push(ms);

				// keep node caches aligned with state indices
				state_nodes_base.push(targets.clone());
				state_nodes_closure.push(next_closure_nodes.clone());

				kernels.push((key, nid));
				work.push_back(nid);
				nid
			};

			let payload =
				MacroStateEdgePayload { symbol: sym.clone(), vms_surjunctive_mappings: mappings.clone() };
			graph.edges.push(PilotEdge { from: sid, to: to_id, payload });
		}
	}

	for (i, st) in states.iter_mut().enumerate() {
		st.identifier = i as u32;
	}
	graph.states = states;
	graph
}
