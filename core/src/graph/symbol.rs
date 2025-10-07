#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SimpleSymbol {
	name: String,
	terminal: bool,
}

/// A grammar symbol (terminal or non-terminal).
pub trait Symbol: Send + Sync {
	fn is_terminal(&self) -> bool;
	fn name(&self) -> &str;
}

impl SimpleSymbol {
	pub fn new<N: Into<String>>(name: N, terminal: bool) -> Self {
		Self {
			name: name.into(),
			terminal,
		}
	}
	pub fn terminal<N: Into<String>>(name: N) -> Self {
		Self::new(name, true)
	}
	pub fn non_terminal<N: Into<String>>(name: N) -> Self {
		Self::new(name, false)
	}
}

impl Symbol for SimpleSymbol {
	fn is_terminal(&self) -> bool {
		self.terminal
	}
	fn name(&self) -> &str {
		&self.name
	}
}
