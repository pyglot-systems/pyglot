use pyglot_runtime::{
	RuntimeCandidate, RuntimeDispatch, RuntimeEvent, RuntimeGrammar, RuntimeInitialSet,
	RuntimeLookahead, RuntimeNode, RuntimePlan, RuntimeReduction, RuntimeRule, RuntimeState,
	RuntimeTokenSource, RuntimeObserver, Terminal,
};

struct Tokens(Vec<Terminal>, usize);
impl RuntimeTokenSource for Tokens {
	fn peek(&mut self) -> Option<&str> { self.0.get(self.1).map(Terminal::name) }
	fn bump(&mut self) { self.1 += 1; }
}

#[derive(Default)]
struct Events(Vec<RuntimeEvent>);
impl RuntimeObserver for Events {
	fn on_event(&mut self, event: RuntimeEvent) { self.0.push(event); }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
	// A one-rule nullable plan exercises the runtime codec and executor without
	// linking or invoking pyglot's grammar frontend or generator.
	let plan = RuntimePlan {
		grammar: RuntimeGrammar {
			rules: vec![RuntimeRule { name: "Start".into(), entry_node: 0 }],
			nodes: vec![RuntimeNode { rule: 0, reducible: true }],
			edges: vec![],
			axiom_rule: 0,
		},
		start_state: 0,
		states: vec![RuntimeState {
			id: 0,
			candidates: vec![RuntimeCandidate { node: 0, lookahead: vec![RuntimeLookahead::EndOfInput] }],
			base_nodes: vec![],
		}],
		transitions: vec![],
		dispatch: RuntimeDispatch {
			terminals: vec![],
			nonterminals: vec![],
			action_codes: vec![2],
			terminal_targets: vec![],
			nonterminal_targets: vec![],
			reductions: vec![RuntimeReduction { node: 0, initial: true, lhs_rule: 0, dispatch_id: None, flow_id: None }],
		},
		initial_terminals: vec![RuntimeInitialSet { node: 0, terminals: vec![], nullable: true }],
		candidate_flows: vec![],
		closure_recipes: vec![],
	};
	let mut args = std::env::args_os().skip(1);
	let bytes = match args.next() {
		Some(path) => std::fs::read(path)?,
		None => plan.to_bytes()?,
	};
	let token_names: Vec<_> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
	let loaded = RuntimePlan::from_bytes(&bytes)?;
	let mut input = Tokens(token_names.iter().map(|name| Terminal::new(name.clone())).collect(), 0);
	let mut events = Events::default();
	loaded.parse(&mut input, Some(&mut events))?;
	if token_names.is_empty() {
		assert_eq!(events.0, vec![
			RuntimeEvent::ComponentReduced { component: "Start".into(), arity: 0 },
			RuntimeEvent::Accepted,
		]);
	}
	println!("loaded {} bytes; events={:?}", bytes.len(), events.0);
	Ok(())
}
