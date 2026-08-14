use thiserror::Error;

#[derive(Debug, Error)]
pub enum PyError {
	#[error("duplicate rule for nonterminal")]
	DuplicateRule,

	#[error("grammar component symbol must be nonterminal: {name}")]
	InvalidComponentSymbol { name: String },

	#[error("Unknown symbol: {name}")]
	UnknownSymbol { name: String },

	#[error("Undefined grammar rule: {rule}")]
	UndefinedRule { rule: String },

	/// A source node ID cannot be represented by the canonical `NodeId`.
	#[error("node ID {node_id} exceeds the maximum representable value ({max})")]
	NodeIdOutOfRange { node_id: usize, max: u32 },

	#[error("Grammar inconsistency: {0}")]
	Grammar(String),

	#[error("Unexpected token: {token} (expected: {expected})")]
	UnexpectedToken { token: String, expected: String },

	#[error("Parse failure: {0}")]
	Parse(String),

	#[error("Invalid state: {0}")]
	InvalidState(String),

	#[error(transparent)]
	Io(#[from] std::io::Error),

	#[error("Unsupported feature: {0}")]
	Unsupported(String),

	#[error("{0}")]
	Msg(String),
}

impl PyError {
	pub fn msg<S: Into<String>>(s: S) -> Self { PyError::Msg(s.into()) }
}

/// Convenient alias for results throughout Pyglot.
pub type Result<T> = std::result::Result<T, PyError>;
