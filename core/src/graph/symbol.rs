#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum SimpleSymbolKind {
	Terminal,
	Nonterminal,
	EndOfInput,
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SimpleSymbol {
	name: String,
	kind: SimpleSymbolKind,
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
			kind: if terminal { SimpleSymbolKind::Terminal } else { SimpleSymbolKind::Nonterminal },
		}
	}
	pub fn terminal<N: Into<String>>(name: N) -> Self { Self::new(name, true) }
	pub fn non_terminal<N: Into<String>>(name: N) -> Self { Self::new(name, false) }
	/// Creates the grammar-owned end-of-input identity, distinct from authored terminals.
	pub fn end_of_input<N: Into<String>>(name: N) -> Self {
		Self { name: name.into(), kind: SimpleSymbolKind::EndOfInput }
	}

	/// True when this is the grammar-owned end-of-input identity.
	///
	/// Note: [`Symbol::is_terminal`] is true for both authored terminals and the
	/// end-of-input marker; use this to distinguish the two.
	pub fn is_end_of_input(&self) -> bool { matches!(self.kind, SimpleSymbolKind::EndOfInput) }
}

impl Symbol for SimpleSymbol {
	fn is_terminal(&self) -> bool { !matches!(self.kind, SimpleSymbolKind::Nonterminal) }
	fn name(&self) -> &str { &self.name }
}
