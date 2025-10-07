use crate::graph::macro_state::MacroStateNode;
use crate::graph::symbol::SimpleSymbol;

#[derive(Clone, Debug)]
pub struct EbnfPilotData {
  pub pilot: MacroStateNode,
  pub rule_list_symbol: SimpleSymbol,
  pub rule_symbol: SimpleSymbol,
  pub alternatives_symbol: SimpleSymbol,
  pub alternative_symbol: SimpleSymbol,
  pub element_symbol: SimpleSymbol,
  pub close_bracket_symbol: SimpleSymbol,
  pub open_bracket_symbol: SimpleSymbol,
  pub colon_symbol: SimpleSymbol,
  pub or_symbol: SimpleSymbol,
}
