pub trait NodeLike: Send + Sync {
  type Payload: Send + Sync;
  type Edges: Send + Sync;
  fn payload(&self) -> &Self::Payload;
  fn edges(&self) -> &Self::Edges;
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct Node<P: Send + Sync, E: Send + Sync> {
  payload: P,
  edges: E,
}

impl<P: Send + Sync, E: Send + Sync> Node<P, E> {
  pub fn new(payload: P, edges: E) -> Self { Self { payload, edges } }
}

impl<P: Send + Sync, E: Send + Sync> NodeLike for Node<P, E> {
  type Payload = P;
  type Edges = E;
  fn payload(&self) -> &Self::Payload { &self.payload }
  fn edges(&self) -> &Self::Edges { &self.edges }
}
