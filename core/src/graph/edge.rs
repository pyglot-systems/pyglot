//! Edge trait and a simple implementation.
pub trait Edge: Send + Sync {
	type Node: Send + Sync;
	type Payload: Send + Sync;
	fn source(&self) -> &Self::Node;
	fn target(&self) -> &Self::Node;
	fn payload(&self) -> &Self::Payload;
}

/// Simple immutable edge.
#[derive(Clone, Debug, PartialEq)]
pub struct SimpleEdge<N: Send + Sync, P: Send + Sync> {
	source: N,
	target: N,
	payload: P,
}

impl<N: Send + Sync, P: Send + Sync> SimpleEdge<N, P> {
	pub fn new(source: N, target: N, payload: P) -> Self {
		Self {
			source,
			target,
			payload,
		}
	}
}

impl<N: Send + Sync, P: Send + Sync> Edge for SimpleEdge<N, P> {
	type Node = N;
	type Payload = P;
	fn source(&self) -> &Self::Node {
		&self.source
	}
	fn target(&self) -> &Self::Node {
		&self.target
	}
	fn payload(&self) -> &Self::Payload {
		&self.payload
	}
}
