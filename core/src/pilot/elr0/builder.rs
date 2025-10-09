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

use std::collections::{HashSet, VecDeque};

use crate::graph::grammar::{BasicGrammarNode, GrammarNode, GrammarNodePayload};
use crate::graph::lookahead::BasicLookaheadSet;
use crate::graph::macro_state::{
	MacroState, MacroStateEdgePayload, MacroStateItem, VmsSurjunctiveMapping,
};
use crate::graph::symbol::{SimpleSymbol, Symbol};
use crate::pilot::elr0::adapter::GrammarNetAdapter;
use crate::pilot::elr0::pilot_graph::{PilotEdge, PilotGraph};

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

pub fn build_elr_0(adapter: &dyn GrammarNetAdapter) -> PilotGraph {
	let mut graph = PilotGraph::default();

	let start = adapter.start_node();
	let root_closure_nodes = closure(adapter, &[start.clone()]);

	let mut root = MacroState::new(0);
	root.base_items.items = Vec::new();
	root.closure_items.items = root_closure_nodes
		.iter()
		.cloned()
		.map(|n| MacroStateItem { node: n, lookaheads: BasicLookaheadSet::new() })
		.collect();

	let mut states: Vec<MacroState> = vec![root];
	let mut kernels: Vec<(Vec<usize>, usize)> = vec![(Vec::new(), 0)];
	let mut work: VecDeque<usize> = VecDeque::from([0]);

	let exit = adapter.exit_symbol();

	while let Some(sid) = work.pop_front() {
		let (base_nodes, closure_nodes): (Vec<BasicGrammarNode>, Vec<BasicGrammarNode>) = {
			let s = &states[sid];
			let b = s.base_items.items.iter().map(|it| it.node.clone()).collect();
			let c = s.closure_items.items.iter().map(|it| it.node.clone()).collect();
			(b, c)
		};

		let mut sym_set: HashSet<SimpleSymbol> = HashSet::new();
		for n in &closure_nodes {
			for (sym, _) in adapter.edges(n) {
				if sym == exit {
					continue;
				}
				sym_set.insert(sym);
			}
		}
		for n in &base_nodes {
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
			let mut targets: Vec<BasicGrammarNode> = Vec::new();
			let mut seen_t: HashSet<usize> = HashSet::new();
			let mut mappings: Vec<VmsSurjunctiveMapping> = Vec::new();

			let mut add_adv = |from: &Vec<BasicGrammarNode>, is_from_base: bool| {
				for (idx, n) in from.iter().enumerate() {
					for (e_sym, tgt) in adapter.edges(n) {
						if e_sym == sym {
							let id = node_id(&tgt);
							if seen_t.insert(id) {
								targets.push(tgt.clone());
								mappings.push(VmsSurjunctiveMapping {
									target_candidate_item_id: id,
									source_candidate_item_number: idx as i32,
									is_from_base_item: is_from_base,
								});
							}
						}
					}
				}
			};
			add_adv(&base_nodes, true);
			add_adv(&closure_nodes, false);
			if targets.is_empty() {
				continue;
			}

			targets.sort_by_key(|n| node_id(n));
			let next_base_items: Vec<MacroStateItem> = targets
				.iter()
				.cloned()
				.map(|n| MacroStateItem { node: n, lookaheads: BasicLookaheadSet::new() })
				.collect();
			let next_closure_nodes = closure(adapter, &targets);
			let next_closure_items: Vec<MacroStateItem> = next_closure_nodes
				.iter()
				.cloned()
				.map(|n| MacroStateItem { node: n, lookaheads: BasicLookaheadSet::new() })
				.collect();
			let key: Vec<usize> = targets.iter().map(|n| node_id(n)).collect();

			let to_id = if let Some((_, id)) = kernels.iter().find(|(k, _)| *k == key) {
				*id
			} else {
				let nid = states.len();
				let mut ms = MacroState::new(nid as u32);
				ms.base_items.items = next_base_items;
				ms.closure_items.items = next_closure_items;
				states.push(ms);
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
