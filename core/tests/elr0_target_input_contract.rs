use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::pilot::TerminalSymbol;
use pyglot::pilot::driver::recognize_elr0;
use pyglot::pilot::elr0::builder::build_elr_0;
use pyglot::pilot::elr0::pilot_graph::PilotGraph;
use pyglot::pilot::types::{NodeId, ParseEvent, ParseObserver, TokenSource};

fn node(symbol: &SimpleSymbol, id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(symbol.clone(), id, reducible))
}

fn authored_eof_spelling_pilot() -> PilotGraph {
	let s = SimpleSymbol::non_terminal("S");
	let authored_dollar = SimpleSymbol::terminal("$");
	let mut s_rule = BasicGrammarRule::new("S", node(&s, 0, false)).unwrap();
	s_rule.add_node(node(&s, 1, true)).unwrap();
	let mut grammar = BasicGrammar::new(SimpleSymbol::terminal("$"));
	let s_id = grammar.add_rule(&s, s_rule).unwrap();
	grammar.set_axiom(&s).unwrap();
	grammar
		.add_edge(
			GrammarNodeKey::new(s_id, NodeId(0)),
			authored_dollar,
			GrammarNodeKey::new(s_id, NodeId(1)),
		)
		.unwrap();
	build_elr_0(&grammar)
}

struct OneToken {
	token: Option<TerminalSymbol>,
	bumps: usize,
}

impl OneToken {
	fn one(token: TerminalSymbol) -> Self { Self { token: Some(token), bumps: 0 } }
}

impl TokenSource for OneToken {
	fn peek(&self) -> Option<TerminalSymbol> { self.token.clone() }
	fn bump(&mut self) {
		self.bumps += 1;
		self.token = None;
	}
}

#[derive(Default)]
struct Recorder {
	reads: Vec<SimpleSymbol>,
	accepted: usize,
}

impl ParseObserver for Recorder {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::TerminalRead { terminal, .. } => self.reads.push(terminal.clone()),
			ParseEvent::Accepted => self.accepted += 1,
			ParseEvent::ProductionReduced { .. } | ParseEvent::Failed { .. } => {}
		}
	}
}

#[test]
fn terminal_symbol_construction_excludes_nonterminal_and_semantic_eof() {
	assert!(TerminalSymbol::from_terminal(SimpleSymbol::non_terminal("A")).is_none());
	assert!(TerminalSymbol::from_terminal(SimpleSymbol::end_of_input("$")).is_none());
}

#[test]
fn authored_terminal_equal_to_eof_spelling_remains_ordinary_input() {
	let pilot = authored_eof_spelling_pilot();
	let authored = TerminalSymbol::terminal("$");
	let mut source = OneToken::one(authored.clone());
	let mut recorder = Recorder::default();
	recognize_elr0(&pilot, &mut source, Some(&mut recorder))
		.expect("authored terminal with EOF display spelling must remain parseable");
	assert_eq!(source.bumps, 1);
	assert_eq!(recorder.reads, vec![authored.as_simple().clone()]);
	assert_eq!(recorder.accepted, 1);
}
