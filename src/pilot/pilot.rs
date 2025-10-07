use crate::graph::macro_state::MacroStateNode;
pub trait Pilot {
  fn root_node(&self) -> &MacroStateNode;
}
pub trait PilotCreator {
  fn create(&self) -> Box<dyn Pilot + Send + Sync>;
}
