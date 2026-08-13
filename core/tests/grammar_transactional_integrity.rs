//! Transactional mutation and identity-boundary regressions for canonical
//! grammar construction.

use pyglot::error::PyError;
use pyglot::graph::grammar::NodeId;
use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, Grammar, GrammarNode,
	GrammarNodeKey, GrammarNodePayload,
};
use pyglot::graph::symbol::{SimpleSymbol, Symbol};

fn node(symbol: &SimpleSymbol, id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), id, reducible))
}

#[test]
fn rejected_duplicate_node_preserves_canonical_payload_and_adjacency() {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let mut rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	rule.add_node(node(&s, 1, true)).unwrap();

	let mut grammar = BasicGrammar::new();
	let rule_id = grammar.add_rule(rule).unwrap();
	let original = GrammarNodeKey::new(rule_id, NodeId(0));
	let target = GrammarNodeKey::new(rule_id, NodeId(1));
	grammar.add_edge(original, a.clone(), target).unwrap();

	let error = grammar.add_node(rule_id, node(&s, 0, true)).unwrap_err();
	assert!(matches!(error, PyError::Grammar(_)));

	let preserved = grammar.node(original).unwrap();
	assert_eq!(preserved.payload().symbol(), &s);
	assert!(!preserved.payload().is_reducible());
	assert_eq!(preserved.out_edges().len(), 1);
	assert_eq!(preserved.out_edges()[0].symbol(), &a);
	assert_eq!(preserved.out_edges()[0].target(), target);
}

#[test]
fn rejected_duplicate_rule_preserves_index_and_next_rule_id() {
	let s = SimpleSymbol::non_terminal("S");
	let t = SimpleSymbol::non_terminal("T");
	let mut grammar = BasicGrammar::new();
	let s_id = grammar.add_rule(BasicGrammarRule::new("S", node(&s, 0, false)).unwrap()).unwrap();

	let error =
		grammar.add_rule(BasicGrammarRule::new("S", node(&s, 1, false)).unwrap()).unwrap_err();
	assert!(matches!(error, PyError::DuplicateRule));
	assert_eq!(grammar.rule_id_of_symbol(&s), Some(s_id));

	let t_id = grammar.add_rule(BasicGrammarRule::new("T", node(&t, 0, false)).unwrap()).unwrap();
	assert_eq!(t_id.0, s_id.0 + 1);
}

#[test]
fn failed_axiom_selection_preserves_existing_axiom() {
	let s = SimpleSymbol::non_terminal("S");
	let missing = SimpleSymbol::non_terminal("Missing");
	let mut grammar = BasicGrammar::new();
	let s_id = grammar.add_rule(BasicGrammarRule::new("S", node(&s, 0, false)).unwrap()).unwrap();
	grammar.set_axiom(&s).unwrap();

	let error = grammar.set_axiom(&missing).unwrap_err();
	assert!(matches!(error, PyError::UndefinedRule { rule } if rule == "Missing"));
	assert_eq!(grammar.start_node_key(), Some(GrammarNodeKey::new(s_id, NodeId(0))));
}

#[test]
fn component_lookup_preserves_terminal_nonterminal_identity() {
	let nt_a = SimpleSymbol::non_terminal("A");
	let t_a = SimpleSymbol::terminal("A");
	let mut grammar = BasicGrammar::new();
	let rule = BasicGrammarRule::new("A", node(&nt_a, 0, true)).unwrap();
	assert!(!rule.component_symbol().is_terminal());
	let rule_id = grammar.add_rule(rule).unwrap();
	grammar.set_axiom(&nt_a).unwrap();

	assert_eq!(grammar.rule_id_of_symbol(&nt_a), Some(rule_id));
	assert_eq!(grammar.rule_id_for_symbol(&t_a), None);
	assert_eq!(grammar.start_node_key_of(&t_a), None);
	assert!(matches!(grammar.get_rule(&t_a), Err(PyError::UnknownSymbol { name }) if name == "A"));
	assert!(matches!(grammar.set_axiom(&t_a), Err(PyError::UndefinedRule { rule }) if rule == "A"));
	assert_eq!(grammar.start_node_key(), Some(GrammarNodeKey::new(rule_id, NodeId(0))));
}

#[test]
fn failed_edge_insertion_preserves_existing_adjacency() {
	let s = SimpleSymbol::non_terminal("S");
	let a = SimpleSymbol::terminal("a");
	let b = SimpleSymbol::terminal("b");
	let mut rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	rule.add_node(node(&s, 1, true)).unwrap();
	let mut grammar = BasicGrammar::new();
	let rule_id = grammar.add_rule(rule).unwrap();
	let source = GrammarNodeKey::new(rule_id, NodeId(0));
	let target = GrammarNodeKey::new(rule_id, NodeId(1));
	grammar.add_edge(source, a.clone(), target).unwrap();

	let error =
		grammar.add_edge(source, b.clone(), GrammarNodeKey::new(rule_id, NodeId(99))).unwrap_err();
	assert!(matches!(error, PyError::Grammar(_)));
	let error = grammar.add_edge(GrammarNodeKey::new(rule_id, NodeId(99)), b, target).unwrap_err();
	assert!(matches!(error, PyError::Grammar(_)));
	let preserved = grammar.node(source).unwrap();
	assert_eq!(preserved.out_edges().len(), 1);
	assert_eq!(preserved.out_edges()[0].symbol(), &a);
	assert_eq!(preserved.out_edges()[0].target(), target);
}

#[cfg(target_pointer_width = "64")]
#[test]
fn oversized_entry_node_id_is_rejected_before_rule_creation() {
	let s = SimpleSymbol::non_terminal("S");
	let oversized = u32::MAX as usize + 1;

	let error = BasicGrammarRule::new("S", node(&s, oversized, false)).unwrap_err();
	assert!(
		matches!(error, PyError::NodeIdOutOfRange { node_id, max } if node_id == oversized && max == u32::MAX)
	);
}

#[cfg(target_pointer_width = "64")]
#[test]
fn oversized_later_node_id_is_rejected_without_aliasing_existing_node() {
	let s = SimpleSymbol::non_terminal("S");
	let oversized = u32::MAX as usize + 1;
	let mut grammar = BasicGrammar::new();
	let rule_id = grammar.add_rule(BasicGrammarRule::new("S", node(&s, 0, false)).unwrap()).unwrap();

	let error = grammar.add_node(rule_id, node(&s, oversized, true)).unwrap_err();
	assert!(
		matches!(error, PyError::NodeIdOutOfRange { node_id, max } if node_id == oversized && max == u32::MAX)
	);

	let original = grammar.node_of_ids(rule_id, NodeId(0)).unwrap();
	assert_eq!(original.payload().symbol(), &s);
	assert!(!original.payload().is_reducible());
	assert_eq!(original.payload().node_id(), 0);
}

#[test]
fn maximum_node_id_is_accepted_for_rule_entry() {
	let s = SimpleSymbol::non_terminal("S");
	let mut grammar = BasicGrammar::new();
	let rule_id = grammar
		.add_rule(BasicGrammarRule::new("S", node(&s, u32::MAX as usize, false)).unwrap())
		.unwrap();

	let entry = grammar.node_of_ids(rule_id, NodeId(u32::MAX)).unwrap();
	assert_eq!(entry.payload().symbol(), &s);
	assert!(!entry.payload().is_reducible());
}

#[test]
fn maximum_node_id_is_accepted_for_later_node() {
	let s = SimpleSymbol::non_terminal("S");
	let mut grammar = BasicGrammar::new();
	let rule_id = grammar.add_rule(BasicGrammarRule::new("S", node(&s, 0, false)).unwrap()).unwrap();
	grammar.add_node(rule_id, node(&s, u32::MAX as usize, true)).unwrap();

	let later = grammar.node_of_ids(rule_id, NodeId(u32::MAX)).unwrap();
	assert_eq!(later.payload().symbol(), &s);
	assert!(later.payload().is_reducible());
}

#[test]
fn node_ids_are_rule_local_and_valid_node_ids_remain_resolvable() {
	let a = SimpleSymbol::non_terminal("A");
	let b = SimpleSymbol::non_terminal("B");
	let mut grammar = BasicGrammar::new();
	let a_id = grammar.add_rule(BasicGrammarRule::new("A", node(&a, 7, false)).unwrap()).unwrap();
	let b_id = grammar.add_rule(BasicGrammarRule::new("B", node(&b, 7, true)).unwrap()).unwrap();

	assert_ne!(a_id, b_id);
	assert_eq!(grammar.node_of_ids(a_id, NodeId(7)).unwrap().payload().symbol(), &a);
	assert_eq!(grammar.node_of_ids(b_id, NodeId(7)).unwrap().payload().symbol(), &b);
}
