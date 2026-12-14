//! Independent bounded grammar-symbol-language oracle for component lowering.
//!
//! Nonterminal references are atomic grammar symbols here. This checks the
//! regular language of an individual component right-hand side; it does not
//! validate the recursively expanded terminal language of the complete
//! machine net.
//!
//! Whole-net call/return semantics are checked separately by the bounded
//! terminal-language reference semantics in the sibling `whole_net_oracle` test
//! module. This component oracle intentionally does not use production
//! source-position relations.
use std::collections::BTreeSet;

use super::super::ast::{Expression, ExpressionKind};
use super::super::candidate::{ComponentCandidate, PositionSymbol};
use super::super::parse_and_resolve;
use super::super::publish::lower;
use super::super::span::SourceRuleId;

const BOUND: usize = 4;
type Language = BTreeSet<Vec<String>>;

fn join(left: &Language, right: &Language) -> Language {
	left
		.iter()
		.flat_map(|a| {
			right.iter().filter_map(move |b| {
				let mut word = a.clone();
				word.extend(b.clone());
				(word.len() <= BOUND).then_some(word)
			})
		})
		.collect()
}
fn oracle(expr: &Expression) -> Language {
	match &expr.kind {
		ExpressionKind::Literal(value) => BTreeSet::from([vec![format!("T:{value}")]]),
		ExpressionKind::Reference { name, .. } => BTreeSet::from([vec![format!("N:{name}")]]),
		ExpressionKind::Group(inner) => oracle(inner),
		ExpressionKind::Alternation(parts) => parts.iter().flat_map(oracle).collect(),
		ExpressionKind::Sequence(parts) => {
			parts.iter().fold(BTreeSet::from([Vec::new()]), |words, part| join(&words, &oracle(part)))
		}
		ExpressionKind::Optional(inner) => {
			let mut words = oracle(inner);
			words.insert(Vec::new());
			words
		}
		ExpressionKind::ZeroOrMore(inner) => {
			let unit = oracle(inner);
			let mut all = BTreeSet::from([Vec::new()]);
			let mut layer = all.clone();
			for _ in 0..BOUND {
				layer = join(&layer, &unit);
				all.extend(layer.iter().cloned());
			}
			all
		}
		ExpressionKind::OneOrMore(inner) => {
			let unit = oracle(inner);
			let mut all = BTreeSet::new();
			let mut layer = unit.clone();
			for _ in 0..BOUND {
				all.extend(layer.iter().cloned());
				layer = join(&layer, &unit);
			}
			all
		}
		ExpressionKind::Atom(_) | ExpressionKind::Repeat { .. } => {
			unreachable!("grammar source has no domain atoms or counted repetition")
		}
	}
}
fn candidate_language(candidate: &ComponentCandidate) -> Language {
	let mut result = BTreeSet::new();
	let mut work = vec![(candidate.entry, Vec::new())];
	while let Some((state, word)) = work.pop() {
		if candidate.finals.contains(&state) {
			result.insert(word.clone());
		}
		if word.len() == BOUND {
			continue;
		}
		for edge in candidate.transitions.iter().filter(|edge| edge.from == state) {
			let mut next = word.clone();
			let symbol = candidate.states[edge.to].symbol.as_ref().unwrap();
			next.push(match symbol {
				PositionSymbol::Terminal(value) => format!("T:{value}"),
				PositionSymbol::Nonterminal { name, .. } => format!("N:{name}"),
			});
			work.push((edge.to, next));
		}
	}
	result
}
#[test]
fn independent_oracle_agrees_with_supported_position_components() {
	for text in [
		"axiom A; A = \"a\";",
		"axiom A; A = \"a\" \"b\";",
		"axiom A; A = \"a\" | \"b\";",
		"axiom A; A = \"a\"?;",
		"axiom A; A = \"a\"*;",
		"axiom A; A = \"a\"+;",
		"axiom A; A = (\"a\" | \"b\")*;",
		"axiom A; A = (\"a\" | \"b\")+;",
		"axiom A; A = (\"a\" \"b\")+;",
		"axiom A; A = \"a\" (\"b\" \"c\")?;",
		"axiom A; A = \"x\" \"x\";",
		"axiom A; A = B \"x\"; B = \"y\";",
	] {
		let source = parse_and_resolve(text).unwrap();
		let candidate =
			ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
				.unwrap();
		assert_eq!(oracle(&source.rules[0].expression), candidate_language(&candidate), "{text}");
	}
}
#[test]
fn oracle_confirms_language_before_duplicate_symbol_rejection() {
	let source = parse_and_resolve("axiom A; A = \"x\" | \"x\";").unwrap();
	let candidate =
		ComponentCandidate::construct_for(SourceRuleId(0), &source.rules[0], &source.references)
			.unwrap();
	assert_eq!(oracle(&source.rules[0].expression), candidate_language(&candidate));
	assert!(lower(&source).is_err());
}
