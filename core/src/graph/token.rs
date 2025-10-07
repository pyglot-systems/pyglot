use super::symbol::Symbol;
use crate::error::{PyError, Result};

pub trait Token: Send + Sync {
	type Sym: Symbol;
	fn symbol(&self) -> &Self::Sym;
}

pub trait TokenWithPayload: Token {
	type Payload: Send + Sync;
	fn payload(&self) -> &Self::Payload;
	fn payload_mut(&mut self) -> &mut Self::Payload;
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimpleToken<S: Symbol> {
	symbol: S,
}

impl<S: Symbol> SimpleToken<S> {
	pub fn new(symbol: S) -> Self {
		Self { symbol }
	}
}

impl<S: Symbol> Token for SimpleToken<S> {
	type Sym = S;
	fn symbol(&self) -> &Self::Sym {
		&self.symbol
	}
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct PayloadToken<S: Symbol, P: Send + Sync> {
	symbol: S,
	payload: P,
}

impl<S: Symbol, P: Send + Sync> PayloadToken<S, P> {
	pub fn new(symbol: S, payload: P) -> Self {
		Self { symbol, payload }
	}
}

impl<S: Symbol, P: Send + Sync> Token for PayloadToken<S, P> {
	type Sym = S;
	fn symbol(&self) -> &Self::Sym {
		&self.symbol
	}
}

impl<S: Symbol, P: Send + Sync> TokenWithPayload for PayloadToken<S, P> {
	type Payload = P;
	fn payload(&self) -> &Self::Payload {
		&self.payload
	}
	fn payload_mut(&mut self) -> &mut Self::Payload {
		&mut self.payload
	}
}

/// Example helper that enforces a token's symbol is terminal.
pub fn ensure_terminal<T: Token>(t: &T) -> Result<()> {
	if t.symbol().is_terminal() {
		Ok(())
	} else {
		Err(PyError::Parse(format!(
			"non-terminal used where terminal expected: {}",
			t.symbol().name()
		)))
	}
}
