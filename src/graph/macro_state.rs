use super::symbol::{Symbol, SimpleSymbol};
use super::node::Node;
use super::edge::SimpleEdge;
use super::grammar::{BasicGrammarNode, BasicGrammarNodePayload};
use crate::graph::lookahead::BasicLookaheadSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmsSurjunctiveMapping {
  pub target_candidate_item_id: usize,
  pub source_candidate_item_number: i32,
  pub is_from_base_item: bool,
}

#[derive(Clone, Debug)]
pub struct MacroStateItem {
  pub node: BasicGrammarNode,
  pub lookaheads: BasicLookaheadSet<SimpleSymbol>,
}

#[derive(Clone, Debug, Default)]
pub struct MacroStateItemSet {
  pub items: Vec<MacroStateItem>,
}

impl MacroStateItemSet {
  pub fn push(&mut self, item: MacroStateItem) { self.items.push(item); }
  pub fn len(&self) -> usize { self.items.len() }
  pub fn is_empty(&self) -> bool { self.items.is_empty() }
  pub fn iter(&self) -> impl Iterator<Item=&MacroStateItem> { self.items.iter() }
}

#[derive(Clone, Debug)]
pub struct MacroStateEdgePayload {
  pub symbol: SimpleSymbol,
  pub vms_surjunctive_mappings: Vec<VmsSurjunctiveMapping>,
}

impl MacroStateEdgePayload {
  pub fn new(symbol: SimpleSymbol) -> Self {
    Self { symbol, vms_surjunctive_mappings: Vec::new() }
  }
}

pub type MacroStateNodeEdge = SimpleEdge<MacroStateNode, MacroStateEdgePayload>;

#[derive(Clone, Debug, Default)]
pub struct MacroStateNodeEdgeSet(pub Vec<MacroStateNodeEdge>);

#[derive(Clone, Debug)]
pub struct MacroState {
  pub base_items: MacroStateItemSet,
  pub closure_items: MacroStateItemSet,
  pub identifier: u32,
}

impl MacroState {
  pub fn new(identifier: u32) -> Self {
    Self {
      base_items: MacroStateItemSet::default(),
      closure_items: MacroStateItemSet::default(),
      identifier,
    }
  }
}

pub type MacroStateNode = Node<MacroState, MacroStateNodeEdgeSet>;
