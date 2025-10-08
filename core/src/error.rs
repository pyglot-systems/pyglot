use thiserror::Error;

#[derive(Debug, Error)]
pub enum PyError {
	#[error("duplicate rule for nonterminal")]
	DuplicateRule,

	#[error("Unknown symbol: {name}")]
	UnknownSymbol { name: String },

	#[error("Undefined grammar rule: {rule}")]
	UndefinedRule { rule: String },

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
