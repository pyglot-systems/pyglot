// Authored roles: one vertical slice, then role eligibility filtering, then the three
// field outcomes.
//
// Section one demonstrates one vertical slice: an authored grammar carrying `@name` role
// labels, a plan built through the role-preserving entry point, and two queries over one
// parsed document, an unqualified child pattern and a field-qualified one. It shows that a
// repeated owner and a qualified pattern both enumerate one embedding per observed child
// occurrence, and which of present, absent and unavailable the field API reports for a role
// that was authored but never observed.
//
// Section two demonstrates eligibility filtering on an owner whose five same-kind children
// carry two role labels at two authored positions. It prints the ordered distinct embeddings
// of one unqualified two-child pattern and of two written orderings of the same two
// qualified children, so the qualified sets are visibly strict subsets of the unqualified
// set, each role contributes only the position it is bound to, and the reversed written
// order yields no embedding at all because the subsequence contract is ordered.
//
// Section three demonstrates the field outcomes of an optional labelled part, observed and
// not observed, so present and provably absent are printed as the two different words the
// API returns, plus the word the API returns for a name this owner never authored.
//
// It deliberately does not claim that roles survive canonical recognition bytes, that
// labels constrain multiplicity or target kinds at query time, or that an absent field
// result proves the authored child cannot occur. Those distinctions are exercised in the
// authored-role test suite, not here. It does not demonstrate Unavailable arising for a
// field name this owner did author: every role an owner authored answers with Present or
// Absent, so Unavailable is shown only as a name outside the authored namespace, and the
// eligibility answer for authored role evidence a runtime could not resolve has no
// executable evidence through this API. Every value printed below is what the public API
// returned for this input; an unsupported step exits with the error text it produced.

use std::process::ExitCode;

use pyglot::lex::regular::UnicodePropertyQuery;
use pyglot::lex::{GlobalScannerPlan, LexicalSpec, RegularExpression};
use pyglot::parser::ParserPlan;
use pyglot::structural::{FieldOutcome, StructuralDocument, StructuralPlan, query};

/// Whitespace between tokens, as a native expression: one or more scalars carrying the
/// Unicode `White_Space` property.
///
/// Each section's scanner needs this one non-literal rule, and it is authored as an
/// expression rather than as a regex spelling because the expression tree is the form a
/// consumer composes — a fragment can be named, reused and extended — where a spelling is
/// opaque text resolved at plan time. The two authoring forms denote the same language, and
/// that claim is checked rather than asserted: see
/// `the_authored_roles_whitespace_rule_matches_the_regex_spelling` in
/// `core/tests/lexical_authoring_migration.rs`, which compares this exact rule against the
/// regex spelling `\s+` through production lowering.
fn whitespace() -> RegularExpression {
	RegularExpression::unicode_property(UnicodePropertyQuery::property("White_Space")).one_or_more()
}

const GRAMMAR: &str = r#"
axiom Bag;
terminal NAME;
terminal NUMBER;
Bag = "{" @item Item+ "}";
Item = @key NAME ":" @value Value;
Value = NUMBER | NAME;
"#;

fn main() -> ExitCode {
	if run_bag().is_err() {
		return ExitCode::FAILURE;
	}
	if run_eligibility().is_err() {
		return ExitCode::FAILURE;
	}
	if run_field_outcomes().is_err() {
		return ExitCode::FAILURE;
	}
	ExitCode::SUCCESS
}

/// Section one: the labelled Bag grammar, its role-preserving plan, and two queries plus one
/// field probe over one parsed document. A rejected step is reported with its own error text
/// and fails the program, because a substituted grammar or query would describe a different
/// schema than the one being shown.
fn run_bag() -> Result<(), ()> {
	let parser = match ParserPlan::build_with_roles(GRAMMAR) {
		Ok(parser) => parser,
		Err(error) => {
			eprintln!("role grammar build failed: {error:?}");
			return Err(());
		}
	};
	let structural = StructuralPlan::with_authored_roles(&parser);

	let mut spec = LexicalSpec::builder();
	spec.emit_literal("NUMBER", "NUMBER");
	spec.emit_literal("NAME", "NAME");
	for punctuation in ["{", "}", ":"] {
		spec.emit_literal(punctuation, punctuation);
	}
	spec.skip(whitespace());
	let scanner = match GlobalScannerPlan::build_default(&spec.build()) {
		Ok(scanner) => scanner,
		Err(error) => {
			eprintln!("scanner build failed: {error:?}");
			return Err(());
		}
	};

	// A repeated owner with three occurrences: the unqualified child pattern and the
	// repeated-owner field lookup both resolve to three occurrences, never to one merged
	// role value, because role identity is per runtime child, not per authored label.
	let source = "{ NAME: NUMBER NAME: NAME NAME: NUMBER }";
	let document = match StructuralDocument::parse(&structural, &scanner, source) {
		Ok(document) => document,
		Err(error) => {
			eprintln!("parse failed: {error:?}");
			return Err(());
		}
	};

	// Authored role names, printed per owner. Cardinality is a grammar-side bound only;
	// nothing here reads it to decide what a query or field lookup returns.
	let owner_names = ["Bag", "Item", "Value"];
	for owner in owner_names {
		let rendered = structural
			.schema()
			.authored_roles(owner)
			.map(|role| role.name().to_string())
			.collect::<Vec<_>>()
			.join(" ");
		println!("authored {owner}: {rendered}");
	}

	print_embeddings(&structural, &document, "unqualified", "(component:Bag (component:Item) @item)");
	print_embeddings(
		&structural,
		&document,
		"field-qualified",
		"(component:Bag item:(component:Item (terminal:NAME) @key (component:Value) @value))",
	);

	let root = document.root_node();
	match root.field("item") {
		FieldOutcome::Many(values) => {
			let texts =
				values.map(|value| value.text().unwrap_or("<none>").to_string()).collect::<Vec<_>>();
			println!("field item: many {}", texts.len());
			for text in &texts {
				println!("  {text}");
			}
		}
		FieldOutcome::Present(value) => {
			println!("field item: present {}", value.text().unwrap_or("<none>"))
		}
		FieldOutcome::Absent => println!("field item: absent"),
		FieldOutcome::Unavailable => println!("field item: unavailable"),
	}

	// `key` and `value` are authored on Item, so asking Bag for them is not a question
	// this schema can answer: Unavailable, not Absent. Absence of evidence is not
	// evidence of absence, and a namespace miss must not be read as a non-observation.
	let probes = ["key", "value", "role_that_was_never_authored"];
	for probe in probes {
		let outcome = match root.field(probe) {
			FieldOutcome::Present(_) => "present",
			FieldOutcome::Many(_) => "many",
			FieldOutcome::Absent => "absent",
			FieldOutcome::Unavailable => "unavailable",
		};
		println!("probe {probe}: {outcome}");
	}

	Ok(())
}

/// Section two: eligibility filtering. The owner has five same-kind children and two authored
/// labels bound to the third and the fifth position, so positions one, two and four match the
/// kind but answer to no role. The qualified enumerations are printed against the unqualified
/// one to show that a label filters which children are eligible for the pattern that names it,
/// while unqualified children keep ordered, distinct subsequence matching.
///
/// The printed numbers rule out two wrong implementations. A filter that unions role-bound
/// positions with kind-matching siblings would admit the unbound positions and produce nine
/// forward embeddings and six reversed ones. An enumerator that formed a product of each
/// pattern's bound sets and then sorted would report the same single pair for both written
/// orderings, because sorting discards the order the pattern was written in.
fn run_eligibility() -> Result<(), ()> {
	const ELIGIBILITY: &str = r#"
axiom Roles;
Roles = Item Item @middle Item Item @tail Item;
Item = "a";
"#;
	let parser = match ParserPlan::build_with_roles(ELIGIBILITY) {
		Ok(parser) => parser,
		Err(error) => {
			eprintln!("eligibility grammar build failed: {error:?}");
			return Err(());
		}
	};
	let structural = StructuralPlan::with_authored_roles(&parser);
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	spec.skip(whitespace());
	let scanner = match GlobalScannerPlan::build_default(&spec.build()) {
		Ok(scanner) => scanner,
		Err(error) => {
			eprintln!("eligibility scanner build failed: {error:?}");
			return Err(());
		}
	};
	let document = match StructuralDocument::parse(&structural, &scanner, "a a a a a") {
		Ok(document) => document,
		Err(error) => {
			eprintln!("eligibility parse failed: {error:?}");
			return Err(());
		}
	};
	println!();
	print_embeddings(
		&structural,
		&document,
		"unqualified pair",
		"(component:Roles (component:Item) @first (component:Item) @second)",
	);
	print_embeddings(
		&structural,
		&document,
		"middle then tail",
		"(component:Roles middle:(component:Item) @first tail:(component:Item) @second)",
	);
	print_embeddings(
		&structural,
		&document,
		"tail then middle, reversed written order",
		"(component:Roles tail:(component:Item) @first middle:(component:Item) @second)",
	);
	Ok(())
}

/// Section three: a present observation and a provably absent optional observation are two
/// different answers. The step label is authored on the owner in both runs, so its outcome is
/// read from what this document actually took, never from whether the name exists.
fn run_field_outcomes() -> Result<(), ()> {
	const RANGE: &str = r#"
axiom Range;
Range = @start Item ("?" @step Item)? "@" @end Item;
Item = "a";
"#;
	let parser = match ParserPlan::build_with_roles(RANGE) {
		Ok(parser) => parser,
		Err(error) => {
			eprintln!("range grammar build failed: {error:?}");
			return Err(());
		}
	};
	let structural = StructuralPlan::with_authored_roles(&parser);
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	spec.emit_literal("?", "?");
	spec.emit_literal("@", "@");
	spec.skip(whitespace());
	let scanner = match GlobalScannerPlan::build_default(&spec.build()) {
		Ok(scanner) => scanner,
		Err(error) => {
			eprintln!("range scanner build failed: {error:?}");
			return Err(());
		}
	};
	for source in ["a ? a @ a", "a @ a"] {
		let document = match StructuralDocument::parse(&structural, &scanner, source) {
			Ok(document) => document,
			Err(error) => {
				eprintln!("range parse failed for {source}: {error:?}");
				return Err(());
			}
		};
		println!("range {source:?}");
		let root = document.root_node();
		for field in ["start", "step", "end", "never_authored"] {
			let outcome = match root.field(field) {
				FieldOutcome::Present(_) => "present",
				FieldOutcome::Many(_) => "many",
				FieldOutcome::Absent => "absent",
				FieldOutcome::Unavailable => "unavailable",
			};
			println!("  {field}: {outcome}");
		}
	}
	Ok(())
}

/// Compile one pattern, run it, and print each embedding with its captures in the order
/// the API returned them. A query error is terminal: a workaround query would describe a
/// different schema than the one this document was parsed against.
fn print_embeddings(
	structural: &StructuralPlan<'_>,
	document: &StructuralDocument,
	label: &str,
	pattern: &str,
) {
	let compiled = match structural.compile_query(pattern) {
		Ok(compiled) => compiled,
		Err(error) => {
			eprintln!("{label} query rejected: {}", error.0);
			std::process::exit(1);
		}
	};
	let matches = match query(document.tree(), &compiled) {
		Ok(matches) => matches,
		Err(error) => {
			eprintln!("{label} query failed: {}", error.0);
			std::process::exit(1);
		}
	};
	println!("{label} embeddings: {}", matches.len());
	for (position, matched) in matches.iter().enumerate() {
		let captures = matched
			.captures
			.iter()
			.map(|(name, node)| format!("{name}={}", document.text(*node).unwrap_or("<none>")))
			.collect::<Vec<_>>()
			.join(" ");
		println!("  #{position} {captures}");
	}
}
