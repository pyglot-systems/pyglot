//! Independent bounded exhaustive language oracle over a recursive machine net.
//!
//! Computes, for every machine state, the set of terminal-name strings of
//! length <= `max_len` derivable there, with nonterminal calls expanded through
//! the callee's start state followed by the caller's continuation state. This is
//! a monotone least-fixed-point iteration over bounded strings: no LR or ELR
//! automaton is built. It is therefore a second, structurally different
//! reference for acceptance/rejection.

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::grammar::{BasicGrammar, GrammarNode, GrammarNodeKey, GrammarNodePayload};
use crate::graph::symbol::Symbol;

/// The bounded terminal-string language of every machine state (by name).
pub fn bounded_language(
	grammar: &BasicGrammar,
	max_len: usize,
) -> BTreeMap<GrammarNodeKey, BTreeSet<Vec<String>>> {
	let keys: Vec<GrammarNodeKey> = grammar.node_keys().collect();
	let mut lang: BTreeMap<GrammarNodeKey, BTreeSet<Vec<String>>> =
		keys.iter().copied().map(|k| (k, BTreeSet::new())).collect();

	for &k in &keys {
		if grammar.node(k).expect("machine node").payload().is_reducible() {
			lang.get_mut(&k).expect("state present").insert(Vec::new());
		}
	}

	loop {
		let snapshot: BTreeMap<GrammarNodeKey, Vec<Vec<String>>> =
			lang.iter().map(|(k, v)| (*k, v.iter().cloned().collect())).collect();
		let mut changed = false;
		for &k in &keys {
			let node = grammar.node(k).expect("machine node");
			let mut additions: Vec<Vec<String>> = Vec::new();
			for edge in node.out_edges() {
				let target = edge.target();
				if edge.symbol().is_terminal() {
					let name = edge.symbol().name().to_string();
					if let Some(suffixes) = snapshot.get(&target) {
						for suffix in suffixes {
							if suffix.len() < max_len {
								let mut s = vec![name.clone()];
								s.extend(suffix.iter().cloned());
								additions.push(s);
							}
						}
					}
				} else {
					let callee = grammar.rule_id_of_symbol(edge.symbol()).expect("callee rule");
					let start = grammar.start_node_key_of_rule(callee).expect("callee start");
					let (Some(prefixes), Some(suffixes)) = (snapshot.get(&start), snapshot.get(&target))
					else {
						continue;
					};
					for prefix in prefixes {
						for suffix in suffixes {
							if prefix.len() + suffix.len() <= max_len {
								let mut s = prefix.clone();
								s.extend(suffix.iter().cloned());
								additions.push(s);
							}
						}
					}
				}
			}
			let entry = lang.get_mut(&k).expect("state present");
			for s in additions {
				if entry.insert(s) {
					changed = true;
				}
			}
		}
		if !changed {
			break;
		}
	}
	lang
}
