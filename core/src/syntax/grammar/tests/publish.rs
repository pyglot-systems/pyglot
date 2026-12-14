use super::super::ast::ExpressionKind;

use super::super::parse_and_resolve;
use super::super::positions::RelationCause;
use super::super::publish::lower;
use super::super::semantics::SourceEntityKind;
use crate::graph::grammar::Grammar;
use crate::graph::symbol::SimpleSymbol;
use crate::pilot::elr0::builder::build_elr_0;

#[test]
fn publication_builds_a_graph_transactionally() {
	let source = parse_and_resolve("axiom A; A = \"x\";").unwrap();
	let lowered = lower(&source).unwrap();
	assert_eq!(lowered.grammar.rules().len(), 1);
	assert_eq!(lowered.rules.len(), 1);
	assert_eq!(lowered.source_to_rule.len(), 1);
	assert_eq!(lowered.rule_to_source.len(), 1);
	assert_eq!(lowered.states.len(), 1);
	assert_eq!(lowered.state_origins.len(), 1);
	assert_eq!(lowered.finals.len(), 1);
	assert_eq!(lowered.entries.len(), 1);
	assert_eq!(lowered.entry_origins.len(), 1);
	assert_eq!(lowered.transitions.len(), 1);
}

#[test]
fn publication_witnesses_non_first_axiom_and_nullable_finals_exactly() {
	let source = parse_and_resolve("axiom B; A = \"a\"; B = A \"b\";").unwrap();
	let lowered = lower(&source).unwrap();
	let a = super::super::span::SourceRuleId(0);
	let b = super::super::span::SourceRuleId(1);
	let a_rule = lowered.source_to_rule[&a];
	let b_rule = lowered.source_to_rule[&b];
	assert_eq!(lowered.rule_to_source[&a_rule], a);
	assert_eq!(lowered.rule_to_source[&b_rule], b);
	assert_eq!(lowered.grammar.start_node_key().unwrap().rule, b_rule);
	assert_eq!(lowered.grammar.symbol_of_rule(b_rule).unwrap(), &SimpleSymbol::non_terminal("B"));
	let b_entry = lowered.entries[&b];
	assert_eq!(lowered.entry_origins[&b_entry].source_rule, b);
	assert_eq!(lowered.entry_origins[&b_entry].span, source.rules[1].name_span);
	let ExpressionKind::Sequence(parts) = &source.rules[1].expression.kind else { panic!() };
	let call = &parts[0];
	let literal = &parts[1];
	let call_node = lowered.states[&call.id];
	let literal_node = lowered.states[&literal.id];
	assert_eq!(lowered.state_origins[&call_node].occurrence, Some(call.id));
	assert_eq!(lowered.state_origins[&call_node].span, call.span);
	assert_eq!(
		lowered.state_origins[&call_node].symbol,
		Some(super::super::candidate::PositionSymbol::Nonterminal { name: "A".into(), target: a })
	);
	assert_eq!(
		lowered.state_origins[&literal_node].symbol,
		Some(super::super::candidate::PositionSymbol::Terminal("b".into()))
	);
	let optional = lower(&parse_and_resolve("axiom A; A = \"a\"?;").unwrap()).unwrap();
	let entry = optional.entries[&super::super::span::SourceRuleId(0)];
	assert_eq!(optional.finals[&entry][0].kind, super::super::candidate::FinalKind::NullableEntry);
}

#[test]
fn transition_and_final_witnesses_preserve_exact_causes() {
	let source = parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::Sequence(parts) = &root.kind else { panic!() };
	let lowered = lower(&source).unwrap();
	let entry = lowered.entries[&super::super::span::SourceRuleId(0)];
	let a = lowered.states[&parts[0].id];
	let b = lowered.states[&parts[1].id];
	assert_eq!(
		lowered.transitions[&(entry, super::super::candidate::PositionSymbol::Terminal("a".into()), a)],
		vec![RelationCause::RootFirst { occurrence: parts[0].id, span: root.span }]
	);
	assert_eq!(
		lowered.transitions[&(a, super::super::candidate::PositionSymbol::Terminal("b".into()), b)],
		vec![RelationCause::SequenceBoundary {
			operator: root.id,
			span: root.span,
			from: parts[0].id,
			to: parts[1].id
		}]
	);
	assert_eq!(lowered.finals[&b][0].kind, super::super::candidate::FinalKind::PositionLast);
	let source = parse_and_resolve("axiom A; A = \"a\"*;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::ZeroOrMore(inner) = &root.kind else { panic!() };
	let lowered = lower(&source).unwrap();
	let entry = lowered.entries[&super::super::span::SourceRuleId(0)];
	let node = lowered.states[&inner.id];
	assert_eq!(
		lowered.transitions
			[&(entry, super::super::candidate::PositionSymbol::Terminal("a".into()), node)],
		vec![
			RelationCause::RootFirst { occurrence: inner.id, span: root.span },
			RelationCause::RepeatEnclosure { operator: root.id, span: root.span, occurrence: inner.id },
		]
	);
	assert_eq!(
		lowered.transitions
			[&(node, super::super::candidate::PositionSymbol::Terminal("a".into()), node)],
		vec![RelationCause::RepeatLoop {
			operator: root.id,
			span: root.span,
			from: inner.id,
			to: inner.id
		}]
	);
	assert_eq!(
		lowered.finals[&entry].iter().map(|record| &record.kind).collect::<Vec<_>>(),
		vec![&super::super::candidate::FinalKind::NullableEntry]
	);
	assert_eq!(
		lowered.finals[&node].iter().map(|record| &record.kind).collect::<Vec<_>>(),
		vec![&super::super::candidate::FinalKind::PositionLast]
	);
}

#[test]
fn publication_preserves_supported_source_shapes() {
	for text in [
		"axiom A; A = \"a\" \"b\";",
		"axiom A; A = \"a\" | \"b\";",
		"axiom A; A = \"a\"?;",
		"axiom A; A = \"a\"*;",
		"axiom A; A = \"a\"+;",
		"axiom A; A = (\"a\" \"b\")+;",
		"axiom A; A = (\"a\" | \"b\")+;",
		"axiom A; A = (\"a\");",
		"axiom A; A = B; B = \"x\";",
		"axiom B; A = \"a\"; B = A \"b\";",
		"axiom A; A = \"$\";",
	] {
		let lowered = lower(&parse_and_resolve(text).unwrap()).unwrap();
		assert!(!lowered.finals.is_empty(), "{text}");
		assert_eq!(lowered.source_to_rule.len(), lowered.rule_to_source.len(), "{text}");
	}
}

#[test]
fn source_lowering_connects_to_elr0_for_supported_components() {
	for text in [
		"axiom A; A = \"a\";",
		"axiom A; A = \"a\" \"b\";",
		"axiom A; A = \"a\" | \"b\";",
		"axiom A; A = \"a\"?;",
		"axiom A; A = \"a\"*;",
		"axiom A; A = \"a\"+;",
		"axiom A; A = (\"a\" \"b\")+;",
		"axiom A; A = (\"a\" | \"b\")+;",
		"axiom A; A = (\"a\");",
		"axiom A; A = B; B = \"x\";",
		"axiom B; A = \"a\"; B = A \"b\";",
		"axiom A; A = B; B = A? \"x\";",
	] {
		let lowered = lower(&parse_and_resolve(text).unwrap()).unwrap();
		let pilot = build_elr_0(&lowered.grammar);
		assert!(!pilot.states.is_empty(), "{text}");
		assert!(!pilot.edges.is_empty(), "{text}");
	}
}

#[test]
fn lowered_components_expose_exact_authored_pilot_symbols() {
	for (text, symbols) in [
		("axiom A; A = \"a\" \"b\";", vec![SimpleSymbol::terminal("a"), SimpleSymbol::terminal("b")]),
		("axiom A; A = \"a\" | \"b\";", vec![SimpleSymbol::terminal("a"), SimpleSymbol::terminal("b")]),
		(
			"axiom A; A = B; B = \"x\";",
			vec![SimpleSymbol::non_terminal("B"), SimpleSymbol::terminal("x")],
		),
		(
			"axiom A; A = B; B = A? \"x\";",
			vec![
				SimpleSymbol::non_terminal("A"),
				SimpleSymbol::non_terminal("B"),
				SimpleSymbol::terminal("x"),
			],
		),
	] {
		let lowered = lower(&parse_and_resolve(text).unwrap()).unwrap();
		let pilot = build_elr_0(&lowered.grammar);
		for symbol in symbols {
			assert!(pilot.edges.iter().any(|edge| edge.payload.symbol == symbol), "{text}");
		}
	}
}

#[test]
fn lowered_eof_like_spelling_remains_an_elr_transition() {
	let lowered = lower(&parse_and_resolve("axiom A; A = \"$\";").unwrap()).unwrap();
	let pilot = build_elr_0(&lowered.grammar);
	let authored = SimpleSymbol::terminal("$");
	assert!(pilot.edges.iter().any(|edge| edge.payload.symbol == authored));
}

#[test]
fn publication_does_not_escape_unsupported_source() {
	let source = parse_and_resolve("axiom A; A = \"x\" | \"x\";").unwrap();
	assert!(lower(&source).is_err());
}

#[test]
fn publication_keeps_nullable_alternatives_as_distinct_final_origins() {
	let lowered = lower(&parse_and_resolve("axiom A; A = \"a\"? | \"b\"?;").unwrap()).unwrap();
	let entry = lowered.entries[&super::super::span::SourceRuleId(0)];
	let origin = lowered.semantics.finals[&entry];
	assert_eq!(lowered.semantics.justifications.alternatives(origin).len(), 2);
	let entities = lowered.semantics.justifications.entities(origin);
	let branches = entities
		.iter()
		.filter(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
		.collect::<Vec<_>>();
	assert_eq!(branches.len(), 2);
	assert!(lowered.semantics.entries.contains_key(&entry));
	assert_eq!(lowered.semantics.states.len(), 2);
	assert_eq!(lowered.semantics.transitions.len(), 2);
}

#[test]
fn publication_lowers_one_or_more_directly_without_helper_rules_or_synthetic_structure() {
	// `("a" "b")+` must publish as exactly one rule with two authored states and
	// the direct sequence-boundary plus one-or-more back loop. No helper rule is
	// created and the authored occurrence set is not duplicated.
	let source = parse_and_resolve("axiom A; A = (\"a\" \"b\")+;").unwrap();
	let lowered = lower(&source).unwrap();
	assert_eq!(lowered.grammar.rules().len(), 1, "no helper rule for one-or-more");
	assert_eq!(lowered.source_to_rule.len(), 1);
	let root = &source.rules[0].expression;
	let ExpressionKind::OneOrMore(group) = &root.kind else { panic!() };
	let ExpressionKind::Group(sequence) = &group.kind else { panic!() };
	let ExpressionKind::Sequence(parts) = &sequence.kind else { panic!() };
	let (a, b) = (&parts[0], &parts[1]);
	assert_eq!(lowered.states.len(), 2, "authored literals a and b, no synthetic copies");
	let entry = lowered.entries[&super::super::span::SourceRuleId(0)];
	let a_node = lowered.states[&a.id];
	let b_node = lowered.states[&b.id];
	let terminal = |name: &str| super::super::candidate::PositionSymbol::Terminal(name.into());
	assert_eq!(
		lowered.transitions[&(entry, terminal("a"), a_node)],
		vec![
			RelationCause::RootFirst { occurrence: a.id, span: root.span },
			RelationCause::GroupEnclosure { operator: group.id, span: group.span, occurrence: a.id },
			RelationCause::OneOrMoreEnclosure { operator: root.id, span: root.span, occurrence: a.id },
		]
	);
	assert_eq!(
		lowered.transitions[&(a_node, terminal("b"), b_node)],
		vec![RelationCause::SequenceBoundary {
			operator: sequence.id,
			span: sequence.span,
			from: a.id,
			to: b.id
		}]
	);
	assert_eq!(
		lowered.transitions[&(b_node, terminal("a"), a_node)],
		vec![RelationCause::OneOrMoreLoop { operator: root.id, span: root.span, from: b.id, to: a.id }]
	);
	// The one-or-more operator adds the loop but its own provenance is the
	// `OneOrMoreLoop`, never a `RepeatLoop` pretending the author wrote `*`.
	assert!(
		lowered
			.transitions
			.values()
			.flatten()
			.all(|cause| !matches!(cause, RelationCause::RepeatLoop { .. }))
	);
	assert!(
		lowered.finals[&b_node]
			.iter()
			.any(|record| matches!(record.kind, super::super::candidate::FinalKind::PositionLast))
	);
}

#[test]
fn publication_lowers_one_or_more_alternative_cross_product_loop() {
	let source = parse_and_resolve("axiom A; A = (\"a\" | \"b\")+;").unwrap();
	let root = &source.rules[0].expression;
	let ExpressionKind::OneOrMore(group) = &root.kind else { panic!() };
	let ExpressionKind::Group(alternative) = &group.kind else { panic!() };
	let ExpressionKind::Alternation(parts) = &alternative.kind else { panic!() };
	let (a, b) = (&parts[0], &parts[1]);
	let lowered = lower(&source).unwrap();
	let a_node = lowered.states[&a.id];
	let b_node = lowered.states[&b.id];
	let terminal = |name: &str| super::super::candidate::PositionSymbol::Terminal(name.into());
	for (from, to) in [(a_node, a_node), (a_node, b_node), (b_node, a_node), (b_node, b_node)] {
		let (from, to) = (from, to);
		let symbol = if to == a_node { terminal("a") } else { terminal("b") };
		assert!(
			lowered
				.transitions
				.get(&(from, symbol, to))
				.map(|causes| causes
					.iter()
					.any(|cause| matches!(cause, RelationCause::OneOrMoreLoop { .. })))
				.unwrap_or(false),
			"expected one-or-more loop edge {from:?}->{to:?}"
		);
	}
}

#[test]
fn publication_maps_cross_component_competitors_to_distinct_call_origins() {
	let lowered =
		lower(&parse_and_resolve("axiom S; S = A | B; A = \"x\"; B = \"x\";").unwrap()).unwrap();
	let s = super::super::span::SourceRuleId(0);
	let s_entry = lowered.entries[&s];
	let call_origins = lowered
		.semantics
		.transitions
		.iter()
		.filter(|((from, _, _), _)| *from == s_entry)
		.map(|(_, origin)| *origin)
		.collect::<Vec<_>>();
	assert_eq!(call_origins.len(), 2);
	assert_ne!(call_origins[0], call_origins[1]);
	for origin in call_origins {
		assert!(
			lowered
				.semantics
				.justifications
				.entities(origin)
				.iter()
				.any(|entity| matches!(entity.kind, SourceEntityKind::AlternativeBranch { .. }))
		);
	}
}

#[test]
fn transition_origins_distinguish_root_sequence_and_repeat_relations() {
	let literal = lower(&parse_and_resolve("axiom A; A = \"a\";").unwrap()).unwrap();
	assert_eq!(literal.semantics.transitions.len(), 1);
	let sequence = lower(&parse_and_resolve("axiom A; A = \"a\" \"b\";").unwrap()).unwrap();
	let sequence_origin = *sequence.semantics.transitions.values().last().unwrap();
	assert!(
		sequence
			.semantics
			.justifications
			.entities(sequence_origin)
			.iter()
			.any(|entity| matches!(entity.kind, SourceEntityKind::SequenceBoundary { .. }))
	);
	let repeat = lower(&parse_and_resolve("axiom A; A = \"a\"*;").unwrap()).unwrap();
	let origins = repeat.semantics.transitions.values().copied().collect::<Vec<_>>();
	assert_eq!(origins.len(), 2);
	assert_ne!(origins[0], origins[1]);
	assert!(
		repeat
			.semantics
			.justifications
			.entities(origins[1])
			.iter()
			.any(|entity| matches!(entity.kind, SourceEntityKind::RepeatLoop { .. }))
	);
}

#[test]
fn transition_origins_retain_exact_enclosure_and_branch_kinds() {
	for (text, expected) in [
		("axiom A; A = \"a\" | \"b\";", "alternative"),
		("axiom A; A = (\"a\");", "group"),
		("axiom A; A = \"a\"?;", "optional"),
		("axiom A; A = \"a\"*;", "repeat"),
		("axiom A; A = \"a\"+;", "one-or-more"),
	] {
		let lowered = lower(&parse_and_resolve(text).unwrap()).unwrap();
		let kinds = lowered
			.semantics
			.transitions
			.values()
			.flat_map(|origin| lowered.semantics.justifications.entities(*origin))
			.map(|entity| entity.kind)
			.collect::<Vec<_>>();
		let found = match expected {
			"alternative" => {
				kinds.iter().any(|kind| matches!(kind, SourceEntityKind::AlternativeBranch { .. }))
			}
			"group" => kinds.iter().any(|kind| matches!(kind, SourceEntityKind::GroupEnclosure { .. })),
			"optional" => {
				kinds.iter().any(|kind| matches!(kind, SourceEntityKind::OptionalEnclosure { .. }))
			}
			"repeat" => kinds.iter().any(|kind| matches!(kind, SourceEntityKind::RepeatEnclosure { .. })),
			"one-or-more" => {
				kinds.iter().any(|kind| matches!(kind, SourceEntityKind::OneOrMoreEnclosure { .. }))
			}
			_ => unreachable!(),
		};
		assert!(found, "{text}");
	}
}

#[test]
fn named_target_token_appears_as_a_terminal_in_the_pilot() {
	let source = parse_and_resolve("axiom S; terminal NUMBER; S = NUMBER \"+\" NUMBER;").unwrap();
	assert_eq!(
		source.named_terminals.iter().map(|nt| nt.name.as_str()).collect::<Vec<_>>(),
		["NUMBER"]
	);
	let lowered = lower(&source).unwrap();
	let pilot = build_elr_0(&lowered.grammar);
	let number = SimpleSymbol::terminal("NUMBER");
	let plus = SimpleSymbol::terminal("+");
	assert!(
		pilot.edges.iter().any(|edge| edge.payload.symbol == number),
		"named target-token must appear as a terminal edge"
	);
	assert!(
		pilot.edges.iter().any(|edge| edge.payload.symbol == plus),
		"literal terminal must still appear"
	);
}

// ---------------------------------------------------------------------
// Relation-cause budget on the grammar publication route.
//
// This is the third relation-deriving route (after the authored lexical
// component stage and the experimental shared-position route) governed by the
// shared `position_relation_causes` budget. The tests below mirror the wording
// and count-semantics discipline of the lexical budget tests
// (`lexer::scanner_bridge`) because the gate, the charge and the saturated count
// are the shared algebra's, not route inventions.
// ---------------------------------------------------------------------

use super::super::candidate::POSITION_RELATION_CAUSE_BUDGET;
use super::super::candidate::{CandidateError, ComponentCandidate};
use super::super::positions::PositionRelations;
use super::super::span::SourceRuleId;
use crate::component;
use crate::lexer::Limits;
use crate::parser::{ParserBuildError, ParserPlan, ParserResourceDimension};

/// Grammar source for one rule of `rungs` optional positions behind one
/// mandatory position: `"a" "b"? "b"? …`. The sequence frontier crosses the
/// mandatory head and every earlier nullable rung, so rungs `n` charge
/// `1 + 2 + … + n = n(n+1)/2` boundary cause memberships — the grammar-native
/// analogue of the lexical optional ladder, and the cheapest discriminating
/// quadratic shape this domain has (no count syntax exists here).
fn ladder_rule_source(rungs: usize) -> String {
	let mut source = String::from("axiom S\nS = \"a\"");
	for _ in 0..rungs {
		source.push_str(" \"b\"?");
	}
	source.push('\n');
	source
}

/// The grammar route reuses the shared lexical default rather than a
/// route-invented number. `Limits::default` is not a `const fn`, so the
/// compiler cannot express the link in the constant's initializer; this test is
/// the executable form of it. A future divergence between the grammar route's
/// budget and the shared default is exactly what this pins against.
#[test]
fn grammar_route_budget_is_the_shared_lexical_default() {
	assert_eq!(
		POSITION_RELATION_CAUSE_BUDGET,
		Limits::default().position_relation_causes,
		"the grammar route budget must track the shared default documented in recognizer.rs"
	);
}

/// A 447-rung optional ladder charges 447·448/2 = 100 128 memberships and must
/// be refused before the first position pair exists — at the candidate stage
/// with the typed rule-scoped refusal, and on the public build path as the
/// resource-refusal class carrying the whole payload: authored rule, refused
/// dimension, crossed budget, saturated lower bound and authored rule-name span.
#[test]
fn relation_cause_budget_refuses_a_wide_rule_on_the_grammar_publication_route() {
	let rungs = 447usize;
	let exact = rungs * (rungs + 1) / 2;
	assert_eq!(exact, 100_128, "the ladder charge is triangular, one rung per frontier crossing");
	let text = ladder_rule_source(rungs);
	let source = parse_and_resolve(&text).unwrap();

	let error = {
		component::probes::reset();
		ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
			.expect_err("a ladder past the default budget must refuse, not construct")
	};
	assert_eq!(
		error,
		CandidateError::RelationCauseLimitExceeded {
			rule: "S".into(),
			rule_name_span: source.rules[0].name_span,
			causes: 100_001,
			limit: 100_000
		},
		"the refusal reports the rule identity, its authored name span and the saturated count min(exact, limit+1)"
	);
	// Per-site pin (construction site): the typed refusal alone cannot show
	// that *this* site consulted the budget — `PositionRelations::derive` is
	// `derive_bounded` at `usize::MAX`, so reverting this site to the uncapped
	// derive changes only the operation counts: the relation materialises
	// first (frontier visits) and the byte-identical refusal then comes from
	// the embedded certification's re-derivation (a second walk). The counters
	// show this site's own bounded walk and nothing else: exactly one postorder
	// walk of the authored tree (sequence + literal + one optional-and-leaf
	// pair per rung), the route's shared default as the requested limit, and
	// zero eager frontier work — pre-materialisation refusal through the route.
	assert_eq!(
		component::probes::preflight(),
		(2 * rungs + 2, POSITION_RELATION_CAUSE_BUDGET),
		"the construction site must run exactly one preflight walk, at the route budget"
	);
	assert_eq!(
		component::probes::frontier_children(),
		0,
		"the refusal must precede any eager pair materialisation"
	);

	// The same refusal through the public construction: an expected resource
	// refusal classifies as the resource kind, with the whole refusal payload —
	// the refused dimension, the budget it crossed, the gate's saturated lower
	// bound and the authored rule-name span — and never as an internal
	// malfunction. Consumers match the variant and its fields, not rendered text.
	let build_error =
		ParserPlan::build(&text).err().expect("the public route must refuse the same rule");
	assert_eq!(
		build_error,
		ParserBuildError::ResourceLimit {
			rule: "S".into(),
			dimension: ParserResourceDimension::RelationCauseMembership,
			limit: POSITION_RELATION_CAUSE_BUDGET,
			observed: 100_001,
			span: Some(source.rules[0].name_span),
		},
		"the public route must classify the budget refusal as a resource refusal and carry the full payload"
	);
	// The span claim is about the author's text, not about a plumbing value: the
	// refused rule's authored name is what the reported byte range selects.
	assert_eq!(&text[source.rules[0].name_span.start..source.rules[0].name_span.end], "S");

	// Boundary semantics at the gate itself: one membership below the exact
	// charge refuses with the *exact* count (unsaturated), and the exact count
	// admits — so the refusal at the default above is saturation, not
	// approximation, and the grammar route consults the shared budget rather
	// than a route-local heuristic. Derive-level because the boundary is a
	// property of the gate; the wiring into the construction stage is pinned by
	// the two default-budget refusals above.
	let refused_short = PositionRelations::derive_bounded(
		&source.rules[0].expression,
		source.references.len(),
		exact - 1,
	)
	.expect_err("one membership below the exact charge must refuse");
	assert_eq!(
		refused_short,
		crate::component::PositionAlgebraError::RelationCauseLimitExceeded {
			causes: exact,
			limit: exact - 1
		},
		"below the saturation point the refusal reports the exact membership count"
	);
	PositionRelations::derive_bounded(&source.rules[0].expression, source.references.len(), exact)
		.expect("the exact membership count admits");
}

/// The construction site and the certification site are pinned independently
/// on the admitted path. The refusal fixture above cannot distinguish them:
/// `construct_for` derives the rule's relation and then its `validate`
/// certification re-derives the same one, so the two sites raise byte-identical
/// errors and each fires first in turn — reverting either single site to the
/// uncapped `derive` kept the whole suite green (the construction revert visible
/// only as materialisation cost, the certification revert not at all). The
/// counters separate them per site: every derive site's walk must latch this
/// route's shared default, on a rule the route admits.
#[test]
fn relation_cause_budget_governs_each_derivation_site_on_the_admitted_ladder() {
	let rungs = 4usize;
	let node_count = 2 * rungs + 2;
	let source = parse_and_resolve(&ladder_rule_source(rungs)).expect("the small ladder resolves");
	let rule = &source.rules[0];

	// Construction site plus its embedded certification: exactly two walks,
	// the most recent (the certification) latching the route budget, and the
	// eager frontier processing every sequence child once per admitted derive —
	// two admitted derivations, so the derivation genuinely ran rather than
	// being skipped. On the admitted rule this path is insensitive to a
	// construction-site revert (an uncapped small ladder admits identically);
	// that mutation is killed by the refusal-path pin above, where the revert
	// materialises the refused relation and doubles the walk count.
	component::probes::reset();
	let candidate = ComponentCandidate::construct_for(SourceRuleId(0), rule, &source.references)
		.expect("the small ladder is far below the shared default");
	assert_eq!(
		component::probes::preflight(),
		(2 * node_count, POSITION_RELATION_CAUSE_BUDGET),
		"construction plus embedded certification must be exactly two walks, the last at the route budget"
	);
	assert_eq!(
		component::probes::frontier_children(),
		2 * (rungs + 1),
		"each admitted derivation processes every sequence child exactly once"
	);

	// Certification site, driven directly: its own walk with the route budget.
	// A revert of this site to the uncapped `derive` still walks (the uncapped
	// delegation preflights at `usize::MAX`), so the visit count alone passes
	// under that mutation — the latched budget is what kills it.
	component::probes::reset();
	candidate
		.validate(SourceRuleId(0), rule, &source.references)
		.expect("the certified candidate validates at the route budget");
	assert_eq!(
		component::probes::preflight(),
		(node_count, POSITION_RELATION_CAUSE_BUDGET),
		"the certification site must consult the route budget, not the uncapped delegation"
	);
}

/// Upper bound measured across the real authored `.pyglot` grammars this
/// repository's grammar-path tests build — `json.pyglot` (the JSON facade and
/// the differential/oracle roots), `libtest.pyglot` (the benchmark plan) and
/// `calculator.pyglot` (the runtime-artifact example) — in structural FOLLOW
/// cause memberships of one rule: 8, `Harness` in `libtest.pyglot` — sequence
/// boundaries crossing its two nullable loop suffixes (1+2+3) plus the two
/// loop closures (2); `json.pyglot` and `calculator.pyglot` stay below it.
/// Measured by
/// driving each authored rule through the same `derive_bounded` at a
/// `usize::MAX` budget and summing the constructed relation's `follow_causes`
/// memberships, exactly as the lexical route's constant was measured.
///
/// The four corpora named in the lexical field doc (`csharp`,
/// `lua-5.4-expanded`, `json`, `pyglot-query`) are authored *lexical* files in
/// the external language repository; only their membership accounting is
/// shared with this route, so the widest authored *grammar* rule here is
/// measured (8), not inherited from the lexical 169 — authored grammars are
/// sequences of recursive calls, whose relations stay narrow because recursion
/// — not operator nesting inside one rule — carries their repetition. This
/// constant is the pinned headroom bound a future budget change has to clear;
/// the authority for real authored files stays the repository-wide build and
/// differential coverage.
const MEASURED_AUTHORED_MAXIMUM_GRAMMAR_RELATION_CAUSES: usize = 8;

/// Every authored grammar corpus rule must (a) admit under the route budget,
/// (b) derive byte-identically under the budget as at an uncapped budget — the
/// preflight never changes the relation an admitted expression builds — and
/// (c) stay under the pinned measured per-rule maximum with at least two
/// orders of magnitude of budget headroom.
#[test]
fn relation_cause_budget_default_keeps_measured_authored_headroom() {
	let corpora = [
		("json", include_str!("../../../../tests/fixtures/json/json.pyglot")),
		("libtest", include_str!("../../../../tests/fixtures/libtest/libtest.pyglot")),
		("calculator", include_str!("../../../../../examples/runtime-artifact/calculator.pyglot")),
	];
	let mut observed_max = 0usize;
	let mut observed_max_where = (String::new(), String::new());
	for (name, text) in corpora {
		let source = parse_and_resolve(text)
			.unwrap_or_else(|error| panic!("authored {name} grammar must resolve: {error:?}"));
		// The full public route builds through the budgeted stage.
		ParserPlan::build(text)
			.unwrap_or_else(|error| panic!("authored {name} grammar must build budgeted: {error:?}"));
		for rule in &source.rules {
			let uncapped =
				PositionRelations::derive_bounded(&rule.expression, source.references.len(), usize::MAX)
					.unwrap_or_else(|error| {
						panic!("{name} {}: uncapped derive refused: {error:?}", rule.name)
					});
			let memberships = uncapped.follow_causes.values().map(|causes| causes.len()).sum::<usize>();
			if memberships > observed_max {
				observed_max = memberships;
				observed_max_where = (name.to_string(), rule.name.clone());
			}
			let budgeted = PositionRelations::derive_bounded(
				&rule.expression,
				source.references.len(),
				POSITION_RELATION_CAUSE_BUDGET,
			)
			.expect("authored corpus rules must admit at the route budget");
			assert_eq!(
				budgeted, uncapped,
				"{name} {}: the budgeted derivation must be identical, not approximated",
				rule.name
			);
		}
	}
	assert!(
		observed_max <= MEASURED_AUTHORED_MAXIMUM_GRAMMAR_RELATION_CAUSES,
		"the authored grammar corpus exceeded its pinned per-rule maximum: observed \
		 {observed_max} (widest rule {observed_max_where:?}), pinned \
		 {MEASURED_AUTHORED_MAXIMUM_GRAMMAR_RELATION_CAUSES} — re-measure and re-pin with \
		 the corpus and rule named"
	);
	assert!(
		POSITION_RELATION_CAUSE_BUDGET >= 100 * MEASURED_AUTHORED_MAXIMUM_GRAMMAR_RELATION_CAUSES,
		"the budget must keep at least two orders of magnitude over the widest authored \
		 grammar rule ({MEASURED_AUTHORED_MAXIMUM_GRAMMAR_RELATION_CAUSES}), got \
		 {POSITION_RELATION_CAUSE_BUDGET}"
	);
}

/// Dense `follow_positions` index audit on the many-rule family.
///
/// `derive_bounded` sizes its follow-position row vector from the caller's
/// occurrence space — the **snapshot-wide** authored occurrence count plus
/// generated copies — not from the deriving rule's own node count, because
/// occurrence ids are snapshot-dense. Every derivation therefore initialises
/// `Θ(snapshot)` rows even for a four-node rule, and the grammar publication
/// route derives twice per rule (construction plus embedded certification),
/// so publishing `R` rules of a `T`-occurrence snapshot initialises
/// `Θ(R·T)` rows — quadratic in snapshot width for rules that stay tiny.
/// This test pins that dimension natively with the algebra's test-only row
/// counter instead of inferring it from timing.
///
/// The audit verdict (with numbers recorded in the change description): the
/// rows are `BTreeSet` headers with no heap allocation until a pair is
/// inserted, every production consumer **iterates** the vector (construction
/// edge wiring, certification) rather than indexing a rule-local subset, and
/// the vector is shared representation with the two lexical routes — a sparse
/// representation change is neither local to this route nor a measured win,
/// so the dimension stays documented and pinned rather than refactored. The
/// repeat-validation fold removed the third derivation per rule this route
/// used to run (the old validation derived each repeated operand uncapped),
/// cutting this family's row initialization by one third at equal behavior.
#[test]
fn many_rule_publish_initialises_snapshot_sized_dense_rows_per_derivation() {
	let rules = 40usize;
	let mut text = String::from("axiom R0\n");
	for index in 0..rules {
		text.push_str(&format!("R{index} = (\"t{index}\" \"u{index}\"?)*\n"));
	}
	let source = parse_and_resolve(&text).expect("a plain many-rule grammar resolves");
	component::probes::reset();
	lower(&source).expect("a plain many-rule grammar publishes");
	let occurrences = source.references.len();
	assert_eq!(occurrences, 6 * rules, "each rule authors group, literal, literal, optional, star");
	let rows = component::probes::dense_rows();
	// Exactly two derivations per rule (construction + embedded certification),
	// each initialising `occurrences + generated loop copies` rows. The loop
	// copy count is the remaining free variable; pin the tight lower bound at
	// two derivations of the authored snapshot width and the exact observed
	// total so a third derivation (a re-added validation probe) or a sizing
	// change both fail here.
	assert!(
		rows >= 2 * rules * occurrences,
		"expected at least {} dense rows, observed {rows}",
		2 * rules * occurrences
	);
	assert_eq!(
		rows, 19_200,
		"40 rules × 2 derivations × 240 authored rows; a pure star adds no occurrence copies"
	);
}

/// The FIRST/LAST evidence dimension is separate from the FOLLOW cause budget
/// ([`crate::component::PositionRelations`]'s `RelationSummary` doc): nested
/// enclosures around an n-leaf alternation retain one FIRST and one LAST
/// witness membership per leaf per enclosing operator — `2·n·(depth+1)`
/// memberships — while charging **zero** FOLLOW cause memberships, so a
/// budget of zero admits the expression and the retained sets still scale as
/// `O(n·depth)`. This pins that allocation dimension natively; the budget
/// deliberately does not price it, and the frontend enforces no source-size or
/// nesting-depth cap, so the binding ceiling on this dimension is where parser
/// recursion stops (a crash boundary, recorded with its measured value in the
/// algebra's documentation — not a resource policy).
#[test]
fn first_last_evidence_scales_with_enclosure_depth_at_zero_follow_charge() {
	let leaves = 64usize;
	let depth = 8usize;
	let mut expression = "(".repeat(depth);
	expression.push('(');
	for leaf in 0..leaves {
		if leaf > 0 {
			expression.push_str(" | ");
		}
		expression.push_str(&format!("\"l{leaf}\""));
	}
	expression.push_str(")?");
	expression.push_str(&")".repeat(depth));
	let text = format!("axiom S\nS = {expression}\n");
	let source = parse_and_resolve(&text).expect("a deep alternation resolves");
	let relations =
		PositionRelations::derive_bounded(&source.rules[0].expression, source.references.len(), 0)
			.expect("zero FOLLOW memberships charge, so even a budget of zero admits");
	assert!(
		relations.follow_causes.is_empty()
			&& relations.follow_positions.iter().all(|row| row.is_empty()),
		"an alternation under pure enclosures crosses no sequence frontier: no FOLLOW pair"
	);
	let witnesses = |map: &std::collections::BTreeMap<_, std::collections::BTreeSet<_>>| {
		map.values().map(std::collections::BTreeSet::len).sum::<usize>()
	};
	// One witness per leaf for every operator whose FIRST set survives into
	// it: the `depth + 1` groups (the fixture opens one more than the loop
	// variable to wrap the optional), the optional, the alternation itself
	// and the root — scaling with nesting while the FOLLOW charge stays zero.
	let expected = leaves * (depth + 4);
	assert_eq!(
		witnesses(&relations.first_causes),
		expected,
		"every leaf carries one FIRST witness per set-carrying operator"
	);
	assert_eq!(witnesses(&relations.last_causes), expected, "and likewise for LAST");
}

/// Crash-boundary probe for parse recursion (ignored; one process per depth).
///
/// The grammar frontend caps neither source size nor expression nesting depth,
/// so the binding ceiling on the FIRST/LAST evidence dimension — and on
/// parsing itself — is where the recursive-descent walk runs out of stack: a
/// crash, not a typed refusal. This probe measures that boundary natively on a
/// pinned 8 MiB thread stack so the number is runner-independent:
///
/// ```text
/// for d in 4096 16384 65536 262144; do PYGLOT_PROBE_DEPTH=$d \
///   cargo test -p pyglot --lib -- --ignored --exact \
///   syntax::grammar::tests::publish::parse_recursion_depth_boundary_probe; done
/// ```
///
/// A depth whose process aborts (stack-overflow signal) proves the boundary is
/// below it; passing depths only lower-bound it. The measured survival depth is
/// recorded with build mode and date in the algebra's `RelationSummary`
/// documentation, where the resource-policy consequence is stated.
#[test]
#[ignore]
fn parse_recursion_depth_boundary_probe() {
	let depth: usize = std::env::var("PYGLOT_PROBE_DEPTH")
		.expect("PYGLOT_PROBE_DEPTH names the nesting depth")
		.parse()
		.expect("PYGLOT_PROBE_DEPTH is a number");
	let text = format!("axiom S\nS = {}\"x\"{}\n", "(".repeat(depth), ")".repeat(depth));
	let child = std::thread::Builder::new()
		.stack_size(8 << 20)
		.spawn(move || match parse_and_resolve(&text) {
			Ok(_) => println!("probe depth {depth}: parsed on the pinned 8 MiB stack"),
			Err(error) => println!("probe depth {depth}: typed frontend refusal {error:?}"),
		})
		.expect("probe thread spawns");
	child.join().expect("probe thread terminates (a stack overflow aborts the process instead)");
}
