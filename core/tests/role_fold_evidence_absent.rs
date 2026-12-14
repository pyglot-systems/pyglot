//! Absence evidence for the fallible role-fold entry.
//!
//! [`RoleAwareSemanticFold::new`] takes its projection out of the plan it is handed
//! ([`ParserPlan::authored_roles`]) and answers `Option<Self>`: a plan with no
//! authored-role evidence yields `None`. The fold therefore has one behavior to pin
//! on the absence side and it must be pinned per provenance route, because every
//! route reaches the same `None` through a different constructor and a fold that
//! fabricated a projection would look identical on any single one of them.
//!
//! The enumeration below is the one the constructor's rustdoc gives — *a
//! recognition-only build, a plan built from a programmatic graph, or one
//! reimported from a canonical grammar artifact* — with each documented bullet
//! realized through every public entry that reaches it:
//!
//! * recognition-only build: [`ParserPlan::build`], [`ParserPlan::build_with_diagnostics`]
//!   and the default combined product [`TextLanguage::build`] all lower the plan with
//!   no role preparation, so each is pinned (`compile_with` with
//!   `authored_roles: false` is the same construction as the default product).
//! * programmatic graph: [`ParserPlan::from_grammar`].
//! * reimported grammar: the canonical grammar artifact
//!   ([`ParserPlan::from_canonical_grammar_bytes`] and its stream form
//!   [`ParserPlan::from_canonical_grammar_reader`]) and the parser-plan envelope
//!   ([`ParserPlan::from_artifact_bytes`] and its stream form
//!   [`ParserPlan::from_artifact_reader`]). All four decode into `from_grammar`, so
//!   they are the same documented bullet reached through two byte formats and their
//!   two read paths; the stream forms are pinned too because a bounded read that
//!   mis-fragments the input would otherwise reach `from_grammar` with different
//!   bytes than the byte form sees.
//!
//! There is no fourth route through a runtime artifact. `runtime_artifact_bytes`
//! decodes to a `runtime::RuntimePlan`, which is the generator-free execution
//! product and not a `ParserPlan`: the fold cannot be handed one, and no public
//! entry turns runtime bytes back into a plan. The fold's absence surface is
//! therefore exactly the three bullets above.
//!
//! One control closes the reading: the same fixture authored through the role route
//! constructs the fold and binds each authored role to the child its authored
//! position produced — the two children carry distinct arrival numbers, so a binding
//! resolved to the wrong child index changes the folded value. Without it, `None`
//! everywhere would be equally consistent with a constructor that never succeeds.
//! The companion suites pin the same absence one level down, at
//! [`ParserPlan::authored_roles`] itself (`authored_roles.rs`,
//! `parser_from_grammar.rs`, `syntax_environment.rs`); this file pins it at the
//! consumer that can only report role bindings by replaying a projection.

use std::io::Cursor;

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::TerminalSymbol;
use pyglot::pilot::types::TokenSource;
use pyglot::pilot::value::RoleAwareSemanticFold;
use pyglot::roles::RoleProjectionOutcome;
use pyglot::syntax::environment::{BuildOptions, TextLanguage};

/// The authored fixture: one owner with two roles over two same-kind children. The
/// roles matter and the grammar stays tiny, so every route here pays one small
/// lowering and nothing needs shared immutable preparation.
const PAIR_SOURCE: &str = "axiom Pair; Pair = @left ITEM @right ITEM; ITEM = \"a\";";

/// The same shape in the combined `lexer`/`parser` spelling used by the combined
/// source environment. Section headers must sit at column 0, hence a line list.
fn pair_combined_source() -> String {
	[
		"lexer",
		"NUMBER = [0-9]+ -> NUMBER",
		"WS = [\\x20]+ -> skip",
		"parser",
		"axiom Pair",
		"Pair = @left NUMBER @right NUMBER",
	]
	.into_iter()
	.flat_map(|line| [line, "\n"])
	.collect()
}

/// A token source over precomputed terminal identities: the fold reads source-facing
/// events from any `TokenSource`, and the fixture only needs `Pair` to complete.
struct FixedTokens {
	tokens: Vec<TerminalSymbol>,
	at: usize,
}

impl FixedTokens {
	fn new(names: &[&str]) -> Self {
		Self { tokens: names.iter().copied().map(TerminalSymbol::terminal).collect(), at: 0 }
	}
}

impl TokenSource for FixedTokens {
	fn peek(&self) -> Option<TerminalSymbol> { self.tokens.get(self.at).cloned() }
	fn bump(&mut self) {
		if self.at < self.tokens.len() {
			self.at += 1;
		}
	}
}

/// Constructs a fold over `plan` with inert closures: absence evidence is a property
/// of the plan's provenance, so the callers here never need to run a parse.
fn fold_for(plan: &ParserPlan) -> Option<RoleAwareSemanticFold<'_, 'static, String>> {
	RoleAwareSemanticFold::new(
		plan,
		|terminal, _span| terminal.to_owned(),
		|component, children, _projection| format!("{component}({})", children.join(",")),
	)
}

/// Pins that the fold entry answered exactly `None` for a plan on a documented
/// absence route. Written as a match rather than an `unwrap`-style probe so a leak
/// names the route that fabricated a projection instead of failing opaquely.
fn assert_fold_refuses(plan: &ParserPlan, route: &str) {
	match fold_for(plan) {
		None => {}
		Some(_) => panic!("the fold fabricated a role projection for {route}, expected None"),
	}
}

/// `Pair = ITEM ITEM; ITEM = "a"` as a programmatically built machine net, the shape
/// `ParserPlan::from_grammar` accepts without any authored frontend involved. It
/// recognizes the same language as `PAIR_SOURCE`, which is what makes the fold's
/// refusal here about provenance rather than about grammar shape.
fn pair_graph() -> BasicGrammar {
	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}
	fn key(rule: RuleId, node_id: u32) -> GrammarNodeKey {
		GrammarNodeKey::new(rule, NodeId(node_id))
	}
	fn edge(graph: &mut BasicGrammar, rule: RuleId, from: u32, symbol: &str, to: u32) {
		let symbol = if symbol == "a" {
			SimpleSymbol::terminal(symbol)
		} else {
			SimpleSymbol::non_terminal(symbol)
		};
		graph.add_edge(key(rule, from), symbol, key(rule, to)).expect("edge endpoints exist");
	}

	let axiom = SimpleSymbol::non_terminal("Pair");
	let mut graph = BasicGrammar::new();
	let pair_rule =
		graph.add_rule(BasicGrammarRule::new(axiom.clone(), node(0, false)).unwrap()).unwrap();
	graph.add_node(pair_rule, node(1, false)).unwrap();
	graph.add_node(pair_rule, node(2, true)).unwrap();
	edge(&mut graph, pair_rule, 0, "ITEM", 1);
	edge(&mut graph, pair_rule, 1, "ITEM", 2);
	let item_rule = graph
		.add_rule(BasicGrammarRule::new(SimpleSymbol::non_terminal("ITEM"), node(0, false)).unwrap())
		.unwrap();
	graph.add_node(item_rule, node(1, true)).unwrap();
	edge(&mut graph, item_rule, 0, "a", 1);
	graph.set_axiom(&axiom).unwrap();
	graph
}

/// Documented route 1 (grammar-source front end): the ordinary and the
/// diagnostic-bearing recognition-only builds prepare no role projection, so the
/// fold must refuse. Both plans still compile an executable artifact, so the refusal
/// cannot be explained by a half-built plan; `authored_roles.rs` pins that these same
/// plans produce byte-identical canonical recognition bytes to the role route.
#[test]
fn the_fold_refuses_an_authored_recognition_only_plan() {
	let recognition_only = ParserPlan::build(PAIR_SOURCE).expect("grammar compiles");
	assert_fold_refuses(&recognition_only, "ParserPlan::build");
	assert!(
		recognition_only.runtime_artifact_bytes().is_ok(),
		"the refused plan is still executable"
	);

	// Diagnostics and authored roles are independent optional evidence: enabling one
	// sidecar does not quietly supply the other.
	let diagnostics_only =
		ParserPlan::build_with_diagnostics(PAIR_SOURCE).expect("grammar compiles with diagnostics");
	assert!(
		!diagnostics_only.diagnostic_entries().is_empty(),
		"the fixture must actually exercise a plan that carries one evidence kind and not roles"
	);
	assert_fold_refuses(&diagnostics_only, "ParserPlan::build_with_diagnostics");
}

/// Documented route 1 (combined-source front end): the default product is
/// recognition-only, and flipping `authored_roles` on the identical source is what
/// makes the fold construct — so within one test the option, not the grammar, is the
/// discriminator.
#[test]
fn the_fold_refuses_a_recognition_only_combined_product() {
	let source = pair_combined_source();
	let plain = TextLanguage::build(&source).expect("default combined build");
	assert_fold_refuses(plain.parser(), "the default combined product");
	assert!(plain.parser().runtime_artifact_bytes().is_ok(), "the refused plan is still executable");

	let with_roles =
		TextLanguage::build_with(&source, BuildOptions { authored_roles: true, diagnostics: false })
			.expect("evidence-enabled combined build");
	assert!(
		fold_for(with_roles.parser()).is_some(),
		"the same source with authored roles constructs"
	);
}

/// Documented route 2: a raw programmatic graph attests to topology only. No authored
/// occurrence spans exist for it, so the fold has nothing to replay and must refuse
/// even though the graph recognizes exactly the authored fixture's language.
#[test]
fn the_fold_refuses_a_graph_route_plan() {
	let graph_route = ParserPlan::from_grammar(pair_graph()).expect("normalized graph builds a plan");
	let mut tokens = FixedTokens::new(&["a", "a"]);
	assert!(graph_route.parse(&mut tokens).is_ok(), "the graph plan recognizes the fixture input");
	let mut short = FixedTokens::new(&["a"]);
	assert!(
		graph_route.parse(&mut short).is_err(),
		"one child is not a completed Pair, so the recognition claim above is discriminating"
	);
	assert_fold_refuses(&graph_route, "ParserPlan::from_grammar");
}

/// Documented route 3a: the canonical grammar artifact is a recognition encoding, so
/// reimporting a role-carrying plan's own bytes returns a plan whose recognition
/// content is bit-identical and whose authored evidence is gone. Recognition identity
/// plus fold refusal is the pair that shows the loss is authored evidence, not a
/// different grammar.
#[test]
fn the_fold_refuses_a_plan_reimported_from_canonical_grammar_bytes() {
	let authored = ParserPlan::build_with_roles(PAIR_SOURCE).expect("role grammar compiles");
	assert!(fold_for(&authored).is_some(), "the authored plan carries the projection to replay");

	let grammar_bytes = authored.canonical_grammar_bytes();
	let reimported = ParserPlan::from_canonical_grammar_bytes(&grammar_bytes)
		.expect("canonical grammar bytes reimport");
	assert_eq!(
		reimported.canonical_grammar_bytes(),
		grammar_bytes,
		"the reimported plan is the same recognition grammar whose authored form constructs"
	);
	assert_fold_refuses(&reimported, "ParserPlan::from_canonical_grammar_bytes");

	let streamed = ParserPlan::from_canonical_grammar_reader(&mut Cursor::new(&grammar_bytes))
		.expect("the same bytes through the bounded stream reader reimport");
	assert_eq!(
		streamed.canonical_grammar_bytes(),
		grammar_bytes,
		"the stream reader decodes the identical grammar, so a refusal there is not a decoding artifact"
	);
	assert_fold_refuses(&streamed, "ParserPlan::from_canonical_grammar_reader");
}

/// Documented route 3b: the parser-plan envelope is lossless for recognition — it
/// re-exports byte-identically — and still carries no authored projection, because
/// envelope import regenerates the backend from the embedded grammar instead of
/// resurrecting evidence that was never in the envelope.
#[test]
fn the_fold_refuses_a_plan_reimported_from_a_parser_artifact_envelope() {
	let authored = ParserPlan::build_with_roles(PAIR_SOURCE).expect("role grammar compiles");
	let envelope = authored.artifact_bytes();

	let reimported = ParserPlan::from_artifact_bytes(&envelope).expect("envelope reimports");
	assert_eq!(reimported.artifact_bytes(), envelope, "the envelope round-trips losslessly");
	assert_fold_refuses(&reimported, "ParserPlan::from_artifact_bytes");

	let streamed = ParserPlan::from_artifact_reader(&mut Cursor::new(&envelope))
		.expect("the same envelope through the bounded stream reader reimports");
	assert_eq!(streamed.artifact_bytes(), envelope, "both read paths decode one envelope");
	assert_fold_refuses(&streamed, "ParserPlan::from_artifact_reader");
}

/// Control: the fold constructs for a plan that carries authored evidence, and each
/// authored role binds the immediate child its authored position produced, so every
/// `None` above pins absent capability rather than an entry point that never
/// succeeds.
///
/// The token values carry their arrival number, which is what makes the expected
/// order sensitive to each binding's child index: with two same-kind children folded
/// from identical values, any child-index resolution bug produces the same string, so
/// an unnumbered fixture could not tell a correct replay from one that binds both
/// roles to the first child. Scope kept to what is asserted here: this control says
/// nothing about occurrence identity, about a role the owner never authored, or about
/// the bounded-withholding path — those have their own owners.
#[test]
fn the_fold_constructs_for_an_authored_plan_that_carries_roles() {
	let plan = ParserPlan::build_with_roles(PAIR_SOURCE).expect("role grammar compiles");
	let projection = plan.authored_roles().expect("the role route embeds the projection");
	let left = projection.role("Pair", "left").expect("left is authored").id();
	let right = projection.role("Pair", "right").expect("right is authored").id();

	let mut arrival = 0usize;
	let mut fold = match RoleAwareSemanticFold::new(
		&plan,
		|terminal, _span| {
			arrival += 1;
			format!("{terminal}{arrival}")
		},
		move |component, children, projection| {
			if component != "Pair" {
				return children.into_iter().next().expect("ITEM has one child");
			}
			let RoleProjectionOutcome::Available(bindings) = projection else {
				panic!("the fold was built from the plan that authored these roles: {projection:?}");
			};
			let child_at = |role| {
				bindings
					.iter()
					.find(|binding| binding.role_id() == role)
					.unwrap_or_else(|| panic!("no binding for role {role:?}"))
					.child_index()
			};
			format!("{}:{}", children[child_at(left)], children[child_at(right)])
		},
	) {
		Some(fold) => fold,
		None => panic!("an authored plan with roles must construct the fold"),
	};

	let mut tokens = FixedTokens::new(&["a", "a"]);
	plan.parse_observed(&mut tokens, &mut fold).expect("the fixture input is accepted");
	assert_eq!(
		fold.value().map(|value| value.as_str()),
		Some("a1:a2"),
		"left binds the first child and right binds the second"
	);
}
