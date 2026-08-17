//! Independent bounded exhaustive language oracle over a recursive machine net.
//!
//! For every `BasicGrammar` machine state this computes the set of
//! terminal-token words (as terminal-name strings) derivable from that state, up
//! to a declared terminal-symbol length bound `max_len`:
//!
//! - a reducible (final) state contributes the empty word ε;
//! - a terminal edge `q --t--> q'` prepends `t` to every word of the target
//!   state's language;
//! - a nonterminal-call edge `q --B--> q'` concatenates the callee-start
//!   language (component `B`'s entry state) with the caller-continuation state
//!   `q'` language.
//!
//! Repeated monotone application of these equations reaches a fixed point
//! because the bounded terminal-word universe is finite, and within the declared
//! bound the result is exact language membership, not a heuristic approximation.
//! No LR or ELR pilot or runtime state is built; this is a second, structurally
//! different reference for acceptance/rejection.
//!
//! This differs from Pyglot's pre-existing whole-net language oracle, which
//! iterates over *resolved authored source EBNF* before machine lowering and so
//! supplies source-to-machine language evidence. This oracle instead begins
//! from the shared immutable `BasicGrammar` machine net, so it works directly
//! for machine-net witnesses (including hand-built ones) and gives a language
//! reference localized to the ELR(1) construction/runtime gate. The two are
//! complementary, not interchangeable.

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
