//! Direct graph construction of reusable parser plans.
//!
//! `ParserPlan::from_grammar` is the graph-shaped entry to the single
//! canonical ELR(1) construction; `from_canonical_grammar_bytes` and
//! `from_artifact_bytes` decode into it. This test pins the three properties
//! that make the direct route a real semantic authority rather than a
//! convenience wrapper:
//!
//! * the direct route and the byte route (encode then decode the same graph)
//!   produce plans with identical executable bytes and identical recognition;
//! * the order in which a caller added a node's edges is not observable at all:
//!   a multi-edge node reaches the deployed artifact in the graph's canonical
//!   `(symbol, target)` order on every route, with identical derivation events and
//!   identical probe answers;
//! * invalid caller-supplied graphs are refused with typed
//!   `ParserBuildError::GraphValidation` payloads carrying the canonical
//!   `Elr1ValidationError` — never `Internal` with a debug-rendered string;
//! * a raw programmatic graph gains no authored roles, spans or diagnostic
//!   evidence through construction — the capabilities stay honestly absent.

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::parser::{
	ParseFailureKind, ParserBuildError, ParserConflictKind, ParserPlan, SourceParseEvent,
	SourceParseObserver,
};
use pyglot::pilot::elr1::pilot::Elr1ValidationError;
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::TokenSource;

fn node(id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
}
fn key(rule: RuleId, node_id: u32) -> GrammarNodeKey { GrammarNodeKey::new(rule, NodeId(node_id)) }
fn edge(graph: &mut BasicGrammar, rule: RuleId, from: u32, symbol: &SimpleSymbol, to: u32) {
	graph.add_edge(key(rule, from), symbol.clone(), key(rule, to)).expect("edge endpoints exist");
}
fn terminal(name: &str) -> SimpleSymbol { SimpleSymbol::terminal(name) }
fn nonterminal(name: &str) -> SimpleSymbol { SimpleSymbol::non_terminal(name) }

/// `S0 --NUMBER--> S1(reducible)`, axiom `S`: accepts exactly one `NUMBER`.
fn number_graph() -> BasicGrammar {
	let axiom = nonterminal("S");
	let mut graph = BasicGrammar::new();
	let rule = graph.add_rule(BasicGrammarRule::new(axiom.clone(), node(0, false)).unwrap()).unwrap();
	graph.add_node(rule, node(1, true)).unwrap();
	edge(&mut graph, rule, 0, &terminal("NUMBER"), 1);
	graph.set_axiom(&axiom).unwrap();
	graph
}

/// The same topology with every explicit axiom-selection step removed. Rule
/// registration never selects the axiom, so construction must refuse rather
/// than guess a starting component.
fn no_axiom_graph() -> BasicGrammar {
	let mut graph = BasicGrammar::new();
	let rule =
		graph.add_rule(BasicGrammarRule::new(nonterminal("S"), node(0, false)).unwrap()).unwrap();
	graph.add_node(rule, node(1, true)).unwrap();
	edge(&mut graph, rule, 0, &terminal("NUMBER"), 1);
	graph
}

/// `S0 --Q--> S1(reducible)` where `Q` names no registered rule.
fn unresolved_call_graph() -> BasicGrammar {
	let axiom = nonterminal("S");
	let mut graph = BasicGrammar::new();
	let rule = graph.add_rule(BasicGrammarRule::new(axiom.clone(), node(0, false)).unwrap()).unwrap();
	graph.add_node(rule, node(1, true)).unwrap();
	edge(&mut graph, rule, 0, &nonterminal("Q"), 1);
	graph.set_axiom(&axiom).unwrap();
	graph
}

/// A deterministic normalized machine net that is not ELR(1), in the
/// shift/reduce family: `X`'s entry node is already reducible (X can complete
/// at the call position) and `b` follows the call site inside `S`, while `b`
/// also continues inside `X` itself (`X = b*`). At the start position `b` is
/// therefore both a completion and a continuation of `X` — the same terminal
/// admits a reduction of `X` and a shift — a genuine ambiguity of the graph,
/// not an artifact of the construction.
///
/// Negative knowledge from fixture derivation: the naive optional-tail chain
/// `S0 --a--> S1(reducible) --b--> S2(reducible)` is *not* a conflict.
/// Canonical lookahead flows through call sites via `Ini`/nullable
/// propagation, not through LR-style continuation `FIRST` sets, so `LA(S1)`
/// is `{<eof>}` alone and the shift of `b` stays separated from the reduce.
/// A reducible candidate must inherit its lookahead terminal from an actual
/// call context — hence the explicit `X` component here.
fn conflicting_graph() -> BasicGrammar {
	let axiom = nonterminal("S");
	let component = nonterminal("X");
	let mut graph = BasicGrammar::new();
	let s_rule =
		graph.add_rule(BasicGrammarRule::new(axiom.clone(), node(0, false)).unwrap()).unwrap();
	graph.add_node(s_rule, node(1, true)).unwrap();
	graph.add_node(s_rule, node(2, true)).unwrap();
	edge(&mut graph, s_rule, 0, &component, 1);
	edge(&mut graph, s_rule, 1, &terminal("b"), 2);
	let x_rule = graph.add_rule(BasicGrammarRule::new(component, node(0, true)).unwrap()).unwrap();
	graph.add_node(x_rule, node(1, true)).unwrap();
	edge(&mut graph, x_rule, 0, &terminal("b"), 1);
	graph.set_axiom(&axiom).unwrap();
	graph
}

/// A second conflicting net in the reduce/reduce family: `S` can complete
/// either by calling `X` (both sides spelled by the single terminal `a`), so
/// at end-of-input after `a` two different rules are reducible from the same
/// state. Asserting both families proves the conflict payload is genuinely
/// projected per construction, not a fixed string.
fn reduce_reduce_graph() -> BasicGrammar {
	let axiom = nonterminal("S");
	let component = nonterminal("X");
	let mut graph = BasicGrammar::new();
	let s_rule =
		graph.add_rule(BasicGrammarRule::new(axiom.clone(), node(0, false)).unwrap()).unwrap();
	graph.add_node(s_rule, node(1, true)).unwrap();
	graph.add_node(s_rule, node(2, true)).unwrap();
	edge(&mut graph, s_rule, 0, &component, 1);
	edge(&mut graph, s_rule, 0, &terminal("a"), 2);
	let x_rule = graph.add_rule(BasicGrammarRule::new(component, node(0, false)).unwrap()).unwrap();
	graph.add_node(x_rule, node(1, true)).unwrap();
	edge(&mut graph, x_rule, 0, &terminal("a"), 1);
	graph.set_axiom(&axiom).unwrap();
	graph
}

/// `S0 --A--> S1(reducible)` and `S0 --B--> S2(reducible)` with the two outgoing
/// edges of the entry node added in either insertion order: `reverse == false`
/// adds them in canonical `(symbol, target)` order, `reverse == true` in the
/// opposite order. This is the smallest graph that can tell an edge *insertion*
/// order apart from the canonical edge order: the one-edge `number_graph()`
/// cannot, because a single edge has nothing to be permuted against.
///
/// The topology is deterministic and normalized (two distinct terminal labels
/// out of one node, both targets reducible), so both orders describe the same
/// logical machine net and both must reach the same deployed bytes.
fn multi_edge_graph(reverse: bool) -> BasicGrammar {
	let axiom = nonterminal("S");
	let mut graph = BasicGrammar::new();
	let rule = graph.add_rule(BasicGrammarRule::new(axiom.clone(), node(0, false)).unwrap()).unwrap();
	graph.add_node(rule, node(1, true)).unwrap();
	graph.add_node(rule, node(2, true)).unwrap();
	let edges = if reverse { [("B", 2_u32), ("A", 1)] } else { [("A", 1), ("B", 2)] };
	for (name, to) in edges {
		edge(&mut graph, rule, 0, &terminal(name), to);
	}
	graph.set_axiom(&axiom).unwrap();
	graph
}

/// A pretokenized terminal-name source; absent spans stay absent.
struct Names<'a> {
	names: &'a [&'a str],
	position: usize,
}

impl TokenSource for Names<'_> {
	fn peek(&self) -> Option<TerminalSymbol> {
		self.names.get(self.position).map(|name| TerminalSymbol::terminal(*name))
	}

	fn bump(&mut self) { self.position += 1; }
}

/// Recognition outcomes for the `NUMBER`-sentence battery, as one comparable
/// vector so route comparisons are one assertion.
fn recognition(parser: &ParserPlan) -> Vec<(String, Result<(), ParseFailureKind>)> {
	let cases: &[&[&str]] =
		&[&["NUMBER"], &["OTHER"], &[], &["NUMBER", "NUMBER"], &["number"], &["NUMBER", "OTHER"]];
	cases
		.iter()
		.map(|names| {
			let result = parser.parse(&mut Names { names, position: 0 });
			(names.join("+"), result.map_err(|failure| failure.kind))
		})
		.collect()
}

#[test]
fn direct_route_and_byte_route_agree_on_bytes_and_recognition() {
	// The byte route is an encoding of the same construction: one graph encoded
	// with `to_bytes` and decoded must reach a plan indistinguishable from the
	// direct one. If the routes ever diverge on executable bytes or on any
	// recognition outcome, one of them is no longer the same authority.
	//
	// This equality is asserted for one *graph* through two routes, and that
	// scope is the claim: the equivalence class is a graph's coordinates plus the
	// canonical-byte route. Two differently constructed graphs that merely
	// recognize the same language may legitimately encode different table bytes
	// (different components, node coordinates and state topology), so byte
	// equality is never implied across *topologies*. Edge addition order is not
	// such a distinction: `multi_edge_graph_round_trips_to_identical_bytes_through_both_routes`
	// pins that the graph owner normalizes it away.
	let direct = ParserPlan::from_grammar(number_graph()).expect("normalized graph builds a plan");
	let routed_through_bytes = ParserPlan::from_canonical_grammar_bytes(&number_graph().to_bytes())
		.expect("the same graph via its canonical bytes");

	assert_eq!(
		direct.canonical_grammar_bytes(),
		routed_through_bytes.canonical_grammar_bytes(),
		"canonical grammar content must be identical across routes"
	);
	assert_eq!(
		direct.runtime_artifact_bytes().unwrap(),
		routed_through_bytes.runtime_artifact_bytes().unwrap(),
		"executable artifact bytes must be identical across routes"
	);
	assert_eq!(
		recognition(&direct),
		recognition(&routed_through_bytes),
		"recognition must be identical across routes"
	);
}

#[test]
fn direct_route_recognizes_exactly_the_terminal_sentence() {
	let parser = ParserPlan::from_grammar(number_graph()).expect("normalized graph builds a plan");
	let expected: Vec<(String, Result<(), ParseFailureKind>)> = vec![
		("NUMBER".into(), Ok(())),
		("OTHER".into(), Err(ParseFailureKind::UnexpectedToken)),
		(String::new(), Err(ParseFailureKind::EarlyEof)),
		("NUMBER+NUMBER".into(), Err(ParseFailureKind::UnexpectedToken)),
		("number".into(), Err(ParseFailureKind::UnexpectedToken)),
		("NUMBER+OTHER".into(), Err(ParseFailureKind::UnexpectedToken)),
	];
	assert_eq!(
		recognition(&parser),
		expected,
		"terminal identity is exact (no case folding) and end-of-input is genuine"
	);
}

#[test]
fn missing_axiom_is_a_typed_graph_validation_refusal() {
	assert_eq!(
		ParserPlan::from_grammar(no_axiom_graph()).err(),
		Some(ParserBuildError::GraphValidation(Elr1ValidationError::MissingAxiom)),
		"an axiom-less graph must name the missing axiom as the refusal"
	);
}

#[test]
fn byte_route_reports_the_same_typed_graph_refusal_as_the_direct_route() {
	// The encoded grammar round-trips faithfully (no axiom is fabricated by the
	// codec), so the byte route must refuse with the identical typed error.
	// Before the direct constructor existed this family collapsed into
	// `ParserBuildError::Internal` with a debug-rendered validation error.
	let refusal = ParserPlan::from_canonical_grammar_bytes(&no_axiom_graph().to_bytes())
		.err()
		.expect("an encoded axiom-less graph cannot build a plan");
	assert_eq!(refusal, ParserBuildError::GraphValidation(Elr1ValidationError::MissingAxiom));
}

#[test]
fn unresolved_call_is_a_typed_graph_validation_refusal_with_the_offending_symbol() {
	let refusal = ParserPlan::from_grammar(unresolved_call_graph())
		.err()
		.expect("a call to an unregistered rule cannot build a plan");
	let ParserBuildError::GraphValidation(Elr1ValidationError::UnresolvedCall { symbol, .. }) =
		refusal
	else {
		panic!("expected the typed unresolved-call refusal, got {refusal:?}");
	};
	assert_eq!(symbol, nonterminal("Q"), "the refusal carries the unresolved nonterminal");
}

#[test]
fn conflicting_graph_is_a_typed_conflict_refusal_with_rule_participants() {
	// A conflicting graph is NOT a validation refusal: it is a valid normalized
	// machine net the ELR(1) class cannot execute deterministically, so it
	// must arrive as `Conflict` with projected diagnostics naming the
	// conflicting terminal and the rule participants by authored name.
	let refusal = ParserPlan::from_grammar(conflicting_graph())
		.err()
		.expect("a non-ELR(1) graph cannot build a deterministic plan");
	let ParserBuildError::Conflict { diagnostics } = refusal else {
		panic!("expected the typed conflict refusal, got {refusal:?}");
	};
	assert_eq!(
		diagnostics.len(),
		1,
		"the fixture authors exactly one conflicting terminal, got {diagnostics:?}"
	);
	let conflict = &diagnostics[0];
	assert_eq!(conflict.kind, ParserConflictKind::ShiftReduce);
	assert_eq!(conflict.lookahead, "b", "the conflicting terminal must be named");
	assert_eq!(
		conflict.participants,
		vec!["X".to_string()],
		"participants project to the authored rule name of the conflicted component"
	);
}

#[test]
fn reduce_reduce_conflict_is_reported_as_its_own_kind_with_both_participants() {
	// The second family projects differently (no single conflicting symbol,
	// end-of-input lookahead, two rule participants), so the refusal carries
	// the real per-construction conflict data rather than a fixed shape.
	let refusal = ParserPlan::from_grammar(reduce_reduce_graph())
		.err()
		.expect("an ambiguous graph cannot build a deterministic plan");
	let ParserBuildError::Conflict { diagnostics } = refusal else {
		panic!("expected the typed conflict refusal, got {refusal:?}");
	};
	assert_eq!(diagnostics.len(), 1, "exactly one ambiguous reduction position: {diagnostics:?}");
	let conflict = &diagnostics[0];
	assert_eq!(conflict.kind, ParserConflictKind::ReduceReduce);
	assert_eq!(conflict.lookahead, "<eof>");
	assert_eq!(conflict.participants, vec!["S".to_string(), "X".to_string()]);
}

#[test]
fn programmatic_graph_gains_no_authored_provenance() {
	// A raw graph carries no authored occurrence roles or spans; construction
	// must report both evidence capabilities as absent rather than invent a
	// zero-span or synthetic role for programmatic input.
	let parser = ParserPlan::from_grammar(number_graph()).expect("normalized graph builds a plan");
	assert!(parser.authored_roles().is_none());
	assert!(parser.diagnostic_entries().is_empty());
}

#[test]
fn multi_edge_graph_round_trips_to_identical_bytes_through_both_routes() {
	// The one-edge `number_graph()` above cannot discriminate edge order at all,
	// so this is the discriminating case for the route-equivalence claim in
	// `ParserPlan::from_grammar`: a graph and its own canonical bytes must yield
	// identical executable bytes. The canonical codec writes outgoing edges in
	// `(symbol, target)` order, so a graph whose edges were added in another
	// order reaches the byte route as a *differently ordered* adjacency list, and
	// any projection that deploys raw insertion order then emits different bytes
	// for the same logical machine net.
	for reverse in [false, true] {
		let graph = multi_edge_graph(reverse);
		let bytes = graph.to_bytes();
		let direct = ParserPlan::from_grammar(graph).expect("normalized graph builds a plan");
		let roundtrip = ParserPlan::from_canonical_grammar_bytes(&bytes)
			.expect("the same graph via its canonical bytes");
		assert_eq!(
			direct.canonical_grammar_bytes(),
			roundtrip.canonical_grammar_bytes(),
			"canonical grammar bytes differ for edge insertion order {reverse:?}"
		);
		assert_eq!(
			direct.runtime_artifact_bytes().unwrap(),
			roundtrip.runtime_artifact_bytes().unwrap(),
			"executable artifact bytes differ for edge insertion order {reverse:?}"
		);
	}
}

/// The deployed runtime edge array, in deployed order, as comparable triples.
///
/// `ValidatedPlan::as_plan` makes `grammar.edges` public, so this order is
/// observable by any consumer reading an exported artifact: it is part of what
/// "identical bytes" claims, not an internal detail.
fn deployed_edges(parser: &ParserPlan) -> Vec<(u32, String, u32)> {
	use pyglot::recognizer::{RuntimeSymbol, ValidatedPlan};

	let bytes = parser.runtime_artifact_bytes().expect("plan exports executable artifact bytes");
	let decoded = ValidatedPlan::from_bytes(&bytes).expect("exported bytes decode and validate");
	decoded
		.as_plan()
		.grammar
		.edges
		.iter()
		.map(|edge| {
			(
				edge.from,
				match &edge.symbol {
					RuntimeSymbol::Terminal(name) => name.clone(),
					RuntimeSymbol::Nonterminal(rule) => format!("<rule {rule}>"),
				},
				edge.to,
			)
		})
		.collect()
}

/// Source-facing derivation events for one sentence, rendered to one vector.
struct EventRecorder(Vec<String>);

impl SourceParseObserver for EventRecorder {
	fn on_event(&mut self, event: SourceParseEvent<'_>) {
		self.0.push(match event {
			SourceParseEvent::TerminalRead { terminal, span } => match span {
				Some(span) => format!("read {terminal} {}..{}", span.start, span.end),
				None => format!("read {terminal}"),
			},
			SourceParseEvent::ComponentReduced { component, arity } => {
				format!("reduce {component}/{arity}")
			}
			SourceParseEvent::Accepted => "accept".to_owned(),
			SourceParseEvent::Failed { kind } => format!("fail {kind:?}"),
		});
	}
}

fn events(parser: &ParserPlan, names: &[&str]) -> Vec<String> {
	let mut recorder = EventRecorder(Vec::new());
	let mut source = Names { names, position: 0 };
	let _ = parser.parse_observed(&mut source, &mut recorder);
	recorder.0
}

/// Every candidate atom's consumability at one consumed prefix, taken from the
/// exported artifact — the probe surface a generator-free consumer actually sees.
fn probe_answers(parser: &ParserPlan, prefix: &[&str]) -> pyglot::recognizer::ProbeBatch {
	use pyglot::recognizer::{ValidatedPlan, probe_batch_consumability};

	let bytes = parser.runtime_artifact_bytes().expect("plan exports executable artifact bytes");
	let decoded = ValidatedPlan::from_bytes(&bytes).expect("exported bytes decode and validate");
	probe_batch_consumability(&decoded, prefix).expect("empty and one-token prefixes stay in budget")
}

#[test]
fn deployed_edge_array_is_canonical_for_every_insertion_order_and_route() {
	// Byte equality alone says the deployments agree; this pins *which* order they
	// agree on: the canonical `(symbol, target)` order the graph owns. Anything
	// else — including the caller's addition order — must not be observable through
	// the exported artifact at all, on any of the three construction routes.
	let expected = vec![(0, "A".to_string(), 1), (0, "B".to_string(), 2)];
	let mut plans = Vec::new();
	for reverse in [false, true] {
		let graph = multi_edge_graph(reverse);
		let canonical_bytes = graph.to_bytes();
		let envelope = ParserPlan::from_grammar(graph.clone())
			.expect("normalized graph builds a plan")
			.artifact_bytes();
		plans.push((
			"from_grammar",
			ParserPlan::from_grammar(graph).expect("normalized graph builds a plan"),
		));
		plans.push((
			"from_canonical_grammar_bytes",
			ParserPlan::from_canonical_grammar_bytes(&canonical_bytes)
				.expect("the same graph via its canonical bytes"),
		));
		plans.push((
			"from_artifact_bytes",
			ParserPlan::from_artifact_bytes(&envelope)
				.expect("the same graph via its exported parser-plan envelope"),
		));
	}
	let reference = deployed_edges(&plans[0].1);
	assert_eq!(reference, expected, "the deployed edge array must be in canonical order");
	let reference_bytes = plans[0].1.runtime_artifact_bytes().unwrap();
	for (route, plan) in &plans {
		assert_eq!(reference, deployed_edges(plan), "deployed edge order differs for {route}");
		assert_eq!(
			reference_bytes,
			plan.runtime_artifact_bytes().unwrap(),
			"deployed bytes differ for {route}"
		);
	}
}

#[test]
fn edge_insertion_order_never_changes_derivation_events_or_probe_answers() {
	// The byte-level agreement must not be bought at the cost of behavior: the same
	// sentence through either route yields the same event stream, and the same
	// prefix through either route yields the same probe answers *and* the same
	// charged work. A reordering that changed which edge a diagnostic joined would
	// show up here as an evidence or outcome drift, not only as different bytes.
	for reverse in [false, true] {
		let graph = multi_edge_graph(reverse);
		let direct = ParserPlan::from_grammar(graph.clone()).expect("normalized graph builds a plan");
		let routed = ParserPlan::from_canonical_grammar_bytes(&graph.to_bytes())
			.expect("the same graph via its canonical bytes");
		for names in [&["A"][..], &["B"], &[], &["A", "B"], &["C"]] {
			assert_eq!(
				events(&direct, names),
				events(&routed, names),
				"derivation events differ for {names:?} at insertion order {reverse:?}"
			);
		}
		for prefix in [&[][..], &["A"][..]] {
			assert_eq!(
				probe_answers(&direct, prefix),
				probe_answers(&routed, prefix),
				"probe answers differ for prefix {prefix:?} at insertion order {reverse:?}"
			);
		}
	}
}

/// The shift/reduce fixture above with a **second** outgoing edge on the node that
/// carries the conflict (`S1`), added in either order. A single-edge node cannot
/// show whether the diagnostic join uses the true deployed ordinal or an ordinal
/// derived from the caller's addition order; two edges out of the conflicted node
/// can, because the two orders permute the deployed ordinals of that node.
fn conflicting_multi_edge_graph(reverse: bool) -> BasicGrammar {
	let axiom = nonterminal("S");
	let component = nonterminal("X");
	let mut graph = BasicGrammar::new();
	let s_rule =
		graph.add_rule(BasicGrammarRule::new(axiom.clone(), node(0, false)).unwrap()).unwrap();
	graph.add_node(s_rule, node(1, true)).unwrap();
	graph.add_node(s_rule, node(2, true)).unwrap();
	graph.add_node(s_rule, node(3, true)).unwrap();
	edge(&mut graph, s_rule, 0, &component, 1);
	let tails = if reverse { [("c", 3_u32), ("b", 2)] } else { [("b", 2), ("c", 3)] };
	for (name, to) in tails {
		edge(&mut graph, s_rule, 1, &terminal(name), to);
	}
	let x_rule = graph.add_rule(BasicGrammarRule::new(component, node(0, true)).unwrap()).unwrap();
	graph.add_node(x_rule, node(1, true)).unwrap();
	edge(&mut graph, x_rule, 0, &terminal("b"), 1);
	graph.set_axiom(&axiom).unwrap();
	graph
}

#[test]
fn conflict_diagnostics_do_not_depend_on_edge_insertion_order() {
	// A conflicted graph with a multi-edge node must report the same typed refusal
	// whichever order its edges were added in, and it must still report the
	// conflict: a canonicalization that reordered the diagnostic join would either
	// drop the conflicting terminal or attribute it to the wrong node.
	let forward = ParserPlan::from_grammar(conflicting_multi_edge_graph(false))
		.err()
		.expect("a non-ELR(1) graph cannot build a deterministic plan");
	let reverse = ParserPlan::from_grammar(conflicting_multi_edge_graph(true))
		.err()
		.expect("a non-ELR(1) graph cannot build a deterministic plan");
	assert_eq!(forward, reverse, "conflict diagnostics must not depend on edge addition order");
	let ParserBuildError::Conflict { diagnostics } = &forward else {
		panic!("expected the typed conflict refusal, got {forward:?}");
	};
	assert!(!diagnostics.is_empty(), "the multi-edge fixture must still report its conflict");
	assert!(
		diagnostics
			.iter()
			.any(|conflict| conflict.kind == ParserConflictKind::ShiftReduce && conflict.lookahead == "b"),
		"the conflicting terminal must survive the second outgoing edge: {diagnostics:?}"
	);
}

#[test]
fn exported_artifact_reexecutes_with_identical_recognition() {
	// The in-memory plan and the generator-free decoded artifact are the two
	// deployment halves of the same validated content: recognition must match
	// case by case, including the genuine-EOF and wrong-terminal rejections.
	use pyglot::recognizer::{RuntimeTokenSource, ValidatedPlan, parse_runtime_plan};

	struct RuntimeNames<'a> {
		names: &'a [&'a str],
		position: usize,
	}
	impl RuntimeTokenSource for RuntimeNames<'_> {
		fn peek(&mut self) -> Option<&str> { self.names.get(self.position).copied() }
		fn bump(&mut self) { self.position += 1; }
	}

	let parser = ParserPlan::from_grammar(number_graph()).expect("normalized graph builds a plan");
	let bytes = parser.runtime_artifact_bytes().expect("plan exports executable artifact bytes");
	let loaded = ValidatedPlan::from_bytes(&bytes).expect("exported bytes decode and validate");

	for (names, expected) in
		[(&["NUMBER"][..], true), (&["OTHER"], false), (&[], false), (&["NUMBER", "NUMBER"], false)]
	{
		let mut source = RuntimeNames { names, position: 0 };
		let result = parse_runtime_plan(&loaded, &mut source, None);
		assert_eq!(result.is_ok(), expected, "runtime-route recognition drift for {names:?}");
	}
}
