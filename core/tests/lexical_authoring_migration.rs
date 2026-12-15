//! Consumer root for the migration-scoped comparison: hand-authored `.lex` fixtures run
//! through the real authored frontend and production lowering on **both** authoring
//! routes, compared by [`pyglot::lexer::equivalence`].
//!
//! This is the demonstrated consumer of
//! [`pyglot::lexer::equivalence::migration`]. The fixtures are *minimal discriminating
//! shapes*, not a copied corpus: the authored authority for real `.lex` files lives in
//! `pyglot-examples` and `pyglot-languages`, and a copy here would drift into a second
//! authority. End-to-end verification of real authored files belongs to those
//! repositories, which call the same public surface.
//!
//! # Contracts
//!
//! Every verdict below is contract-1 evidence: raw-automaton acceptance equivalence of
//! complete accepting rule identity sets. Nothing here speaks to lexical selection
//! (dominance, dispositions, contexts) or to parser languages. The one implication that
//! does hold is stated in the engine's module header: for a fixed grammar, identical
//! complete token acquisition behaviour under the same policy implies identical
//! deterministic parser execution.
//!
//! # Reading the results
//!
//! ```text
//! cargo test --offline -p pyglot --features lex-equivalence \
//!   --test lexical_authoring_migration -- --nocapture
//! ```
//!
//! Each fixture prints one summary line naming its outcome class, its state counts and
//! the domain of each published count. The authoritative count is always the
//! **scalar-boundary** one; the byte-level traversal is printed next to it as the
//! stronger claim, never as the headline number, and never merged into the aggregate.
//! Aggregate counts are split three ways — equivalent, different, inconclusive — and
//! inconclusive is never counted as equivalent.
//!
//! # Cost measurement (kept out of the normal cycle)
//!
//! ```text
//! cargo test --offline -p pyglot --features lex-equivalence \
//!   --test lexical_authoring_migration -- --ignored --nocapture
//! ```
//!
//! That is the only place the exhaustive per-fixture traversal-cost figures are produced;
//! see [`measures_traversal_cost_and_byte_class_refinement_headroom`] for what it prints
//! and for the byte-class refinement decision it settles.

#![cfg(feature = "lex-equivalence")]

use std::collections::BTreeSet;
use std::time::Instant;

use pyglot::lexer::equivalence::migration::{
	FileReport, GapKind, compare_specs, gap_kinds, report_file, translate_regex,
};
use pyglot::lexer::equivalence::{
	EquivalenceMachine, InconclusiveReason, Outcome, TraversalCap, TraversalLimits,
	compare_byte_level, compare_scalar_boundary, machine_of_plan,
};
use pyglot::lexer::plan::GlobalScannerPlan;
use pyglot::lexer::spec::{LexicalSpec, Pattern};
use pyglot::lexer::{GlobalScanner, RegularExpression, UnicodePropertyQuery};
use pyglot::pilot::types::TokenSource;
use pyglot::syntax::lexer;

/// `.` is the most common class in the surveyed authored rules, and the one the native
/// model can only name by enumerating its complement, so it is also the fixture that
/// proves an *enumeration* gap does not block an equivalence verdict.
const DOT: &str = "ANY = /a.b/\nWS = /[ \t\r\n]+/ -> skip\n";

/// Alternation and escaped metacharacters: the shapes a spelling conversion most often
/// gets wrong, with a competing identifier rule resolved by authored dominance.
const ALTERNATION: &str =
	"KW = /if|else|while/\nDOT = /\\./\nID = /[A-Za-z_][A-Za-z0-9_]*/\nKW > ID\n";

/// Bounded repetition and nested groups, including a repetition *inside* a group inside a
/// repetition — the recursion in the conversion, and the surface counted repetition
/// changes.
const BOUNDED: &str = "HEX = /0[xX][0-9a-fA-F]{4}/\nOPT = /([a-z](0|1))?c/\n";

/// A negated class, which natively must be enumerated as the complement over scalars.
const NEGATED: &str = "STR = /\"[^\"]*\"/\n";

/// Escapes that are literals or single-point classes after translation.
const ESCAPES: &str = "BS = /\\\\/\nNL = /\\n/\nTAB = /\\t/\nBRACE = /\\{/\n";

/// A Unicode property class: thousands of scalars, so the native form enumerates ranges
/// and the comparison says whether that enumeration is faithful.
const PROPERTY: &str = "IDENT = /\\p{L}[\\p{L}\\p{Nd}_]*/\n";

/// A literal containing a metacharacter. A translation that treats the spelling as a
/// pattern instead of as literal bytes changes the language here, so the fixture exists
/// to be uninteresting: equivalent with no gaps at all.
const LITERAL_META: &str = "BAR = /\"|\"/\n";

/// Acceptance at end of input versus interior acceptance, as two authored files sharing
/// one rule identity. This is a *paired* comparison, not a raw-versus-native one: putting
/// both spellings in one file would be a lexical conflict between two competing rules,
/// which is the scanner's business and not this oracle's.
const END_OF_INPUT_LEFT: &str = "AB = /a|ab/\n";
const END_OF_INPUT_RIGHT: &str = "AB = /a|ab|ac/\n";

/// A look-around assertion: both authoring routes reject it, so no traversal can run and
/// the file must be reported inconclusive rather than equivalent.
const ASSERTION: &str = "LOOK = /a(?=b)/\n";

/// A byte-mode class. The native model names ranges of scalars, so this language has no
/// native expression at all; the file must be inconclusive, and no comparison may proceed
/// with the rule dropped.
const BYTE_MODE: &str = "RAW = /(?-u)[a\\x80]+/\n";

/// Every fixture that goes through the whole-file comparison, with the label a reader
/// reconciles against the taxonomy table in the migration module's header.
const FIXTURES: &[(&str, &str)] = &[
	("dot_matches_every_scalar_but_line_feed", DOT),
	("alternation_and_escape_spellings", ALTERNATION),
	("bounded_repetition_and_nested_groups", BOUNDED),
	("negated_class_and_escape_spellings", NEGATED),
	("escape_classes_are_ranges", ESCAPES),
	("property_class_translates_to_scalar_ranges", PROPERTY),
	("literal_rule_is_untouched_by_translation", LITERAL_META),
	("assertions_are_reported_inconclusive_not_equivalent", ASSERTION),
	("byte_classes_are_reported_inconclusive_not_equivalent", BYTE_MODE),
];

/// Compares one authored fixture through both routes, prints its line, and pins its
/// outcome class. A fixture whose class changes is a migration-semantics change, which is
/// why the class is asserted rather than only printed.
fn fixture(label: &str, source: &str, expected: &str) -> FileReport {
	let report = report_file(label, source);
	let line = report.summary_line();
	println!("{label}\n    {line}");
	assert_eq!(report.outcome_class(), expected, "{label}: {line}");
	report
}

/// The batch view of every fixture: per-file lines plus the three-way aggregate with the
/// domain of each count spelled out. Asserted so the aggregate cannot quietly drift into
/// counting inconclusive files as equivalent.
#[test]
fn every_fixture_reports_its_own_outcome_class() {
	let reports: Vec<FileReport> =
		FIXTURES.iter().map(|(label, source)| report_file(label, source)).collect();
	let mut equivalent = 0;
	let mut different = 0;
	let mut inconclusive = 0;
	for report in &reports {
		let line = report.summary_line();
		println!("{:<52} {line}", report.authored_path);
		match report.outcome_class() {
			"equivalent" => equivalent += 1,
			"different" => different += 1,
			"inconclusive" => inconclusive += 1,
			other => panic!("unknown outcome class {other:?}"),
		}
	}
	println!(
		"\naggregate over {} fixtures (authoritative domain: scalar boundary; byte level is \
		 the stronger claim and is reported per file, never as this count)\n  equivalent   \
		 = {equivalent}\n  different    = {different}\n  inconclusive = {inconclusive}",
		reports.len()
	);
	println!("recorded gap kinds: {:?}", gap_kinds(&reports));
	// The kinds above are an inventory of what the conversion had to work around. Which of
	// them is a limitation *of the native model* is a separate question, and the two sets are
	// not equal: a Unicode property class is enumerated by this conversion, because the HIR it
	// reads has already expanded the class into ranges, while the native model can name that
	// class with a property query. Printing both sets is what keeps a wide class from being
	// read as a native gap just because it appears in the inventory above.
	let limitations: BTreeSet<String> = reports
		.iter()
		.flat_map(|report| report.gaps.iter())
		.filter(|gap| gap.kind.is_native_limitation())
		.map(|gap| format!("{:?}", gap.kind))
		.collect();
	println!("kinds that limit the native model: {limitations:?}");

	// Two fixtures cannot be compared at all, and they must not be quietly folded into
	// the equivalent count: look-around is rejected by both routes, and a byte-mode class
	// has no native expression to compare against.
	assert_eq!(inconclusive, 2, "look-around and byte-mode classes block traversal");
	// A faithful translation of a raw spelling must never differ from it, so a nonzero
	// count here is by definition a migration defect. The `Different` machinery is not
	// untested for that reason: it is exercised by the paired-spec fixtures, which compare
	// two *different* authored rule sets — a merged fragment exit and an end-of-input
	// superset — through the same production lowering.
	assert_eq!(different, 0, "no faithful translation differs from its raw spelling");
	assert_eq!(equivalent, reports.len() - 2, "the rest translate faithfully");
}

#[test]
fn dot_matches_every_scalar_but_line_feed() {
	let report = fixture("dot_matches_every_scalar_but_line_feed", DOT, "equivalent");
	// The native model has no dot; it must enumerate the complement. That is a native
	// limitation, not an inexpressibility, so the verdict is still equivalence — with the
	// enumeration recorded rather than hidden.
	assert!(
		gap_kinds(std::slice::from_ref(&report)).contains("dot-complement-enumeration"),
		"the dot enumeration must be recorded: {:?}",
		report.gaps
	);
	assert!(report.pair.is_some(), "the traversal ran");
}

#[test]
fn alternation_and_escape_spellings() {
	fixture("alternation_and_escape_spellings", ALTERNATION, "equivalent");
}

#[test]
fn bounded_repetition_and_nested_groups() {
	fixture("bounded_repetition_and_nested_groups", BOUNDED, "equivalent");
}

#[test]
fn negated_class_and_escape_spellings() {
	let report = fixture("negated_class_and_escape_spellings", NEGATED, "equivalent");
	assert!(
		gap_kinds(std::slice::from_ref(&report)).contains("negated-class-enumeration"),
		"the complement enumeration must be recorded: {:?}",
		report.gaps
	);
}

#[test]
fn escape_classes_are_ranges() {
	let report = fixture("escape_classes_are_ranges", ESCAPES, "equivalent");
	assert!(report.gaps.is_empty(), "escapes need no enumeration: {:?}", report.gaps);
}

#[test]
fn property_class_translates_to_scalar_ranges() {
	let report = fixture("property_class_translates_to_scalar_ranges", PROPERTY, "equivalent");
	let gap = report
		.gaps
		.iter()
		.find(|gap| matches!(gap.kind, GapKind::WideClassEnumeration))
		.expect("a property class must be recorded as a wide enumeration");
	assert!(gap.ranges > 8, "the recorded range count is the enumeration cost: {}", gap.ranges);
}

#[test]
fn literal_rule_is_untouched_by_translation() {
	let report = fixture("literal_rule_is_untouched_by_translation", LITERAL_META, "equivalent");
	assert!(report.gaps.is_empty(), "{:?}", report.gaps);
}

/// Two authored files, one rule identity, one language that is a superset of the other at
/// end of input. Through production lowering this is the shape that separates "accepts at
/// the end of the word" from "accepts somewhere inside a longer word": `a|ab` versus
/// `a|ab|ac` agree on `a` and `ab` and differ at `ac`, which is only visible if the
/// observation is the end-of-input-resolved accepting set of the word that reached the
/// state.
#[test]
fn end_of_input_acceptance_is_compared_through_production() {
	let left = parse(END_OF_INPUT_LEFT);
	let right = parse(END_OF_INPUT_RIGHT);
	let report = compare_specs(&left, &right).expect("both rule sets compile");
	println!(
		"end-of-input superset\n    scalar boundary: {}\n    byte level:      {}",
		report.scalar_boundary.describe(),
		report.byte_level.describe()
	);
	let pyglot::lexer::equivalence::Outcome::Different(witness) = &report.scalar_boundary else {
		panic!("a superset language must be different: {:?}", report.scalar_boundary);
	};
	assert_eq!(witness.bytes, b"ac".to_vec(), "the shortest distinguishing word is `ac`");
	assert!(witness.left.rules.is_empty(), "`a|ab` rejects `ac`");
	assert_eq!(witness.right.rules, vec!["AB".to_string()], "`a|ab|ac` accepts it as AB");
	// Same authored identity on both sides, so the identity lists agree and the verdict is
	// about language, not bookkeeping.
	assert_eq!(left.rules()[0].provenance.as_deref(), Some("AB"));
	assert_eq!(right.rules()[0].provenance.as_deref(), Some("AB"));
}

#[test]
fn assertions_are_reported_inconclusive_not_equivalent() {
	let report =
		fixture("assertions_are_reported_inconclusive_not_equivalent", ASSERTION, "inconclusive");
	assert!(report.pair.is_none(), "no traversal ran, so no equivalence is claimed");
	// An assertion is refused before an expression tree exists, by the same AST parser both
	// authoring routes use, so the named blocker is "neither route compiles this spelling"
	// rather than a limitation of the native model — and the detail carries that it was
	// look-around. `GapKind::AssertionUnsupportedByBothRoutes` is the same fact recorded
	// from the lowering side, for a construct that does reach an expression tree.
	let kinds = gap_kinds(std::slice::from_ref(&report));
	assert!(kinds.contains("spelling-rejected-both-routes"), "{kinds:?}");
	assert!(report.gaps[0].detail.contains("look-around"), "{:?}", report.gaps);
	assert!(report.gaps.iter().all(|gap| !gap.kind.is_native_limitation()));
}

#[test]
fn byte_classes_are_reported_inconclusive_not_equivalent() {
	let report =
		fixture("byte_classes_are_reported_inconclusive_not_equivalent", BYTE_MODE, "inconclusive");
	assert!(report.pair.is_none(), "no traversal ran, so nothing is claimed equivalent");
	// The blocker is named, and named *correctly*: the byte-mode spelling is refused by
	// the translator both routes go through, so the file does not compile on either side.
	// That is `spelling-rejected-both-routes`, not a native limitation — `GapKind::
	// NonUtf8ByteLanguage` stays reserved for a byte language that does translate into an
	// expression tree, which this translator refuses before reaching.
	let kinds = gap_kinds(std::slice::from_ref(&report));
	assert_eq!(kinds.len(), 1, "{:?}", report.gaps);
	assert!(kinds.contains("spelling-rejected-both-routes"), "{kinds:?}");
	assert!(
		report.summary_line().contains("spelling-rejected-both-routes"),
		"the reason travels into the summary line: {}",
		report.summary_line()
	);
	assert!(report.gaps.iter().all(|gap| !gap.kind.is_native_limitation()));
}

#[test]
fn byte_mode_translation_is_never_silently_approximated() {
	// Translation level, independent of whether the production plan builder accepts byte
	// mode: the conversion must not produce a *plausible* native expression for a language
	// of bytes, and the reason it stops must be the real one — a spelling neither route
	// compiles, not a native-model limitation dressed up as one.
	let translated = translate_regex("RAW", r"(?-u)[a\x80]+");
	assert!(translated.expression.is_none(), "{:?}", translated.expression);
	assert_eq!(translated.gaps.len(), 1, "{:?}", translated.gaps);
	assert_eq!(translated.gaps[0].kind, GapKind::SpellingRejectedByBothRoutes);
	assert!(!translated.gaps[0].detail.is_empty(), "the refusal carries the translator error");
	println!("byte-mode translation gap: {:?}", translated.gaps[0]);
}

/// Authored fragments, compared through production lowering against the same rules with
/// the fragment spelled out, and against the same rules with a **merged fragment exit**.
///
/// The first comparison is the positive claim: the resolver inlines a shared fragment, and
/// per-endpoint accepting rule identity sets survive that inlining, so sharing is a
/// representation choice and not a semantic one. The second is the counterexample the
/// representation must make impossible: `F = "a"`, `R1 = "x" F ("b" | "c")`,
/// `R2 = "y" F "c"` gives the shared exit both suffix bytes, so `xac` is admitted as an
/// `R1` match while the shared-fragment rule set rejects it. The witness is three bytes
/// long and carries the *identity* that accepted, which is what a Boolean endpoint marker
/// could not express.
#[test]
fn shared_fragment_exits_keep_rule_identity_sets() {
	let shared = parse("fragment F = \"a\"\nR1 = \"x\" F \"b\"\nR2 = \"y\" F \"c\"\n");
	let spelled_out = parse("R1 = \"x\" \"a\" \"b\"\nR2 = \"y\" \"a\" \"c\"\n");
	let merged = parse("fragment F = \"a\"\nR1 = \"x\" F (\"b\" | \"c\")\nR2 = \"y\" F \"c\"\n");
	assert_eq!(shared.definitions().len(), 1, "the fixture really authors a fragment");
	assert_eq!(shared.rules().len(), 2);

	let report = compare_specs(&shared, &spelled_out).expect("both rule sets compile");
	println!(
		"shared fragment versus spelled out\n    scalar boundary: {}\n    byte level:      {}",
		report.scalar_boundary.describe(),
		report.byte_level.describe()
	);
	assert!(
		report.equivalent(),
		"fragment inlining must preserve per-endpoint identity sets: {:?}",
		report.scalar_boundary
	);

	let merged_report = compare_specs(&shared, &merged).expect("both rule sets compile");
	let pyglot::lexer::equivalence::Outcome::Different(witness) = &merged_report.scalar_boundary
	else {
		panic!(
			"a merged fragment exit admits `xac`, which the shared fragment rejects: {:?}",
			merged_report.scalar_boundary
		);
	};
	println!(
		"shared fragment versus merged exit\n    witness: {} -> {} | {}",
		witness.rendered(),
		witness.left.rules.join("+"),
		witness.right.rules.join("+")
	);
	assert_eq!(witness.len(), 3, "the earliest admission is one whole lexeme long");
	assert!(witness.left.rules.is_empty(), "the shared-fragment rule set rejects it");
	assert_eq!(witness.right.rules, vec!["R1".to_string()], "the merged exit admits it as R1");
	// The byte-level traversal agrees here, and saying so is what keeps "byte level is
	// stronger" from being a blanked assertion: all three rule sets are scalar-authored.
	assert!(merged_report.byte_level.is_different(), "byte level agrees on this difference");
}

/// Disposition and dominance are preserved by the whole-file translation, and are *not*
/// what the equivalence verdict is about: the verdict is the accepting rule sets.
#[test]
fn translation_copies_the_whole_rule_not_just_its_language() {
	let authored = lexer::parse(ALTERNATION).expect("fixture parses");
	let translated = pyglot::lexer::equivalence::migration::translate_spec(&authored);
	let native = pyglot::lexer::equivalence::migration::native_spec(&authored, &translated)
		.expect("every rule translates");
	assert_eq!(authored.rules().len(), native.rules().len());
	for (index, rule) in authored.rules().iter().enumerate() {
		let native_rule = &native.rules()[index];
		assert_eq!(native_rule.provenance, rule.provenance, "authored name survives");
		// `Disposition` carries no `PartialEq` in the spec model — it is a payload enum
		// whose identity is never tested by the lexer — so preservation is compared
		// structurally through its debug form rather than by widening that contract here.
		assert_eq!(
			format!("{:?}", native_rule.disposition),
			format!("{:?}", rule.disposition),
			"disposition survives"
		);
		assert!(
			matches!(native_rule.pattern, Pattern::Regular(_)),
			"the native route carries a native expression, got {:?}",
			native_rule.pattern
		);
		assert!(matches!(rule.pattern, Pattern::Regex(_)), "the authored rule is raw");
	}
	assert_eq!(
		authored.dominance().len(),
		native.dominance().len(),
		"dominance is copied, so a lexical-selection question could later be asked of the \
		 same pair — and it is a different contract, which is why this test asserts only \
		 that the relation survived and not what it selects"
	);
}

/// Positive control on the extraction of the compared machine itself, independent of any
/// comparison: the scanner's acceptance is delayed by one byte, so after `"ab"` the
/// backend for `AB = /ab?/` sits in a **match state**, and a match state has real
/// outgoing transitions. The first version of `machine_of_plan` collapsed every special
/// backend state — dead, start, *and match* — to its dead component, which made
/// `AB = /ab?/` accept only `"a"`. Under that extraction `AB = /a/` and `AB = /ab?/`
/// compared **equivalent**: a false equivalence caused by the oracle's own representation,
/// not by the automata.
#[test]
fn a_delayed_match_state_is_not_extracted_as_a_dead_end() {
	let required = parse("AB = /ab?/\n");
	let plan = GlobalScannerPlan::build_default(&required).expect("fixture compiles");
	let machine = machine_of_plan(&required, &plan).expect("machine extracts");
	let walk = |word: &str| {
		let mut state = machine.start_state();
		for byte in word.bytes() {
			state = machine.step(state, byte);
		}
		machine.accepting(state).clone()
	};
	assert_eq!(walk("a"), vec!["AB".to_string()], "the optional form accepts `a`");
	assert_eq!(walk("ab"), vec!["AB".to_string()], "and it really accepts `ab`");
	assert_eq!(walk("abb"), Vec::<String>::new(), "but not two of them");

	// The pair that the truncating extraction called equivalent.
	let shorter = parse("AB = /a/\n");
	let report = compare_specs(&shorter, &required).expect("both compile");
	let pyglot::lexer::equivalence::Outcome::Different(witness) = &report.scalar_boundary else {
		panic!("`AB = /a/` and `AB = /ab?/` are different recognisers: {:?}", report.scalar_boundary);
	};
	assert_eq!(witness.bytes, b"ab".to_vec(), "the shortest word the optional form adds");
	assert!(witness.left.rules.is_empty() && witness.right.rules == vec!["AB".to_string()]);
	// And the extraction is not simply inventing differences: the same machine against
	// itself is equivalent.
	assert!(compare_specs(&required, &required).expect("compares").equivalent());
}

/// A non-ASCII distinguishing word, found through production lowering on both routes.
///
/// This is the fixture the mid-scalar traversal defect made invisible. `é` is two bytes, so
/// the disagreement is reachable only through a component whose UTF-8 decoder is mid-scalar;
/// the first version of the scalar traversal marked such a component visited and never
/// expanded it, which restricted the walk to single-byte words. Every fixture in this file
/// that was written before that fix uses an ASCII distinguishing word, so **all of them
/// passed against the defective traversal** — an equivalence-only, ASCII-only suite cannot
/// see this failure, which is why the discriminating fixtures here deliberately include a
/// non-ASCII word.
#[test]
fn a_non_ascii_word_distinguishes_two_rule_sets_through_production() {
	let wider = parse("AB = /a|é/\n");
	let narrower = parse("AB = /a/\n");
	let report = compare_specs(&wider, &narrower).expect("both rule sets compile");
	println!(
		"non-ASCII discriminator\n    scalar boundary: {}\n    byte level:      {}",
		report.scalar_boundary.describe(),
		report.byte_level.describe()
	);
	let pyglot::lexer::equivalence::Outcome::Different(witness) = &report.scalar_boundary else {
		panic!("`a|é` accepts a word `a` does not: {:?}", report.scalar_boundary);
	};
	assert_eq!(witness.bytes, "é".as_bytes().to_vec(), "the witness is the two-byte scalar");
	assert_eq!(witness.text.as_deref(), Some("é"));
	assert_eq!(witness.len(), 2, "two bytes, one scalar");
	assert_eq!(witness.left.rules, vec!["AB".to_string()], "the wider set accepts `é`");
	assert!(witness.right.rules.is_empty(), "the narrower set rejects it");
	assert!(report.byte_level.is_different(), "byte level agrees on this difference");
}

/// A difference sitting **behind** a multi-byte prefix, not merely on one: `AB = /ab|éb/`
/// against `AB = /ab/` needs the traversal to carry a mid-scalar decoder component, consume
/// the continuation byte, and then take a further `b` transition before the accepting sets
/// diverge. A traversal that expands only byte-complete components stops at the `é` and
/// reports equivalence; a traversal that expands it finds the three-byte word.
#[test]
fn a_difference_behind_a_multi_byte_prefix_is_found_through_production() {
	let wider = parse("AB = /ab|éb/\n");
	let narrower = parse("AB = /ab/\n");
	let report = compare_specs(&wider, &narrower).expect("both rule sets compile");
	let Outcome::Different(witness) = &report.scalar_boundary else {
		panic!("`ab|éb` accepts `éb`, which `ab` does not: {:?}", report.scalar_boundary);
	};
	println!("multi-byte prefix\n    witness: {}", witness.rendered());
	assert_eq!(witness.bytes, "éb".as_bytes().to_vec());
	assert_eq!(witness.len(), 3, "three bytes, two scalars: the prefix and the suffix byte");
	assert_eq!(witness.left.rules, vec!["AB".to_string()], "the wider set accepts `éb`");
	assert!(witness.right.rules.is_empty(), "the narrower set does not");
}

/// The witness-length bound, reached through production automata rather than a hand-built
/// table: bounded repetition puts the shortest distinguishing word past any small bound, and
/// the traversal must say it could not get there instead of reporting equivalence. This is not
/// hypothetical — authored rules whose repetition counts exceed the default 4 096-byte bound
/// are ordinary, and a traversal that walks to the bound, drains its queue and stops has seen
/// nothing past it: the honest verdict is inconclusive, naming the bound.
#[test]
fn a_difference_past_the_witness_bound_is_inconclusive_through_production() {
	let shorter = parse("AB = /a{20}/\n");
	let longer = parse("AB = /a{21}/\n");
	let shorter_plan = GlobalScannerPlan::build_default(&shorter).expect("fixture compiles");
	let longer_plan = GlobalScannerPlan::build_default(&longer).expect("fixture compiles");
	let left = machine_of_plan(&shorter, &shorter_plan).expect("extractable");
	let right = machine_of_plan(&longer, &longer_plan).expect("extractable");

	let capped = TraversalLimits { max_product_states: 1_000_000, max_witness_bytes: 8 };
	let outcome = compare_scalar_boundary(&left, &right, &capped);
	let Outcome::Inconclusive(reason) = &outcome else {
		panic!("an eight-byte bound cannot see a twenty-one-byte difference: {outcome:?}");
	};
	assert!(
		matches!(
			reason,
			InconclusiveReason::TraversalLimit { cap: TraversalCap::WitnessBytes, limit: 8, .. }
		),
		"the reason names the witness bound, not the component bound: {reason:?}"
	);
	println!("capped production pair: {}", reason.describe());

	// With the default bound the same pair is simply different, and the shortest witness is the
	// *shorter* run: twenty `a`s is accepted by one rule set and not the other, so acceptance
	// itself already differs there. The cap was the only thing missing, not the languages.
	let Outcome::Different(witness) =
		compare_scalar_boundary(&left, &right, &TraversalLimits::default())
	else {
		panic!("a run of twenty `a`s and a run of twenty-one differ on twenty-one");
	};
	assert_eq!(witness.len(), 20, "twenty repetitions is where the two bounded rules diverge");
	assert_eq!(witness.bytes, vec![b'a'; 20]);
}

/// Two equally short distinguishing words exist across production automata, so the reported
/// witness is a tie and must be reproducible byte for byte: a report a reviewer cannot
/// regenerate is not evidence, and a visited-set `HashMap` sitting behind the reconstruction
/// is exactly where such nondeterminism would enter.
#[test]
fn a_tied_witness_is_reproducible_through_production() {
	let left = parse("AB = /a/\n");
	let right = parse("AB = /b/\n");
	let mut reported: Vec<Vec<u8>> = Vec::new();
	for _ in 0..32 {
		let report = compare_specs(&left, &right).expect("both rule sets compile");
		let Outcome::Different(witness) = &report.scalar_boundary else {
			panic!("each side accepts a word the other rejects: {:?}", report.scalar_boundary);
		};
		reported.push(witness.bytes.clone());
		assert_eq!(witness.len(), 1, "both witnesses are one byte");
	}
	assert!(
		reported.iter().all(|word| word == b"a"),
		"the tie resolved differently across runs: {:?}",
		&reported[..reported.len().min(4)]
	);
}

/// Where the identity-uniqueness precondition is enforced, and why it is not enforced here.
///
/// Every rule-for-rule verdict in this module presupposes unique authored identities. The
/// authored `.lex` frontend already refuses duplicate rule names, so no *authored* file can
/// reach a comparison with a duplicated identity — which is precisely why the guard cannot be
/// tested from this root: the duplicate shape is reachable only through the programmatic
/// builder, and `lexical_equivalence::duplicated_authored_identities_are_refused_and_not_compared`
/// pins `machine_of_plan` refusing it there. What this root can and does pin is the frontend
/// half of that contract, because if it ever loosened, the builder-only guarantee would become
/// a user-facing hole.
#[test]
fn the_authored_frontend_is_what_keeps_rule_identities_unique() {
	let rejected = lexer::parse("A = /a/\nA = /b/\n");
	assert!(rejected.is_err(), "duplicate authored rule names are refused at the frontend");
	let ok = parse("A = /a/\nB = /b/\n");
	let identities = pyglot::lexer::equivalence::authored_identities(&ok);
	assert_eq!(identities, vec!["A".to_string(), "B".to_string()], "identity is authored provenance");
}

fn parse(source: &str) -> LexicalSpec { lexer::parse(source).expect("authored fixture parses") }

/// Exhaustive traversal-cost measurement over every fixture, deliberately outside the
/// normal feedback cycle: it enumerates all 256 bytes for every state of every extracted
/// automaton to report the headroom a byte-class partition would reclaim.
///
/// It prints, per fixture: table states, reachable states, the observation domain, the
/// mean number of distinct successors per state over the 256-byte alphabet, the product
/// component upper bound `left × right × 8`, and the wall time of each traversal
/// separately.
///
/// # The decision this settles
///
/// The engine enumerates the full 256-byte alphabet instead of refining a common
/// byte-class partition. Measured on this fixture set (debug profile, x86-64 Linux,
/// `-- --ignored --nocapture`): each fixture has between 1.2 and 3.1 *distinct* successors
/// per state across the alphabet, and the authoritative scalar-boundary traversal costs
/// 0.2–1.0 ms per fixture. The one hot spot is the byte-level traversal of the wide property
/// class — 618 reachable states, 50 ms against 0.3 ms for its own scalar traversal, with a
/// 3.05 M component bound — because it walks continuation bytes one at a time.
///
/// So full enumeration stays. A refined partition would collapse 80–200× of the branching
/// and pays for itself only in byte-level comparisons over wide property classes at corpus
/// scale, which the normal cycle does not run: the headroom is recorded here as the
/// identified lever, not as a speculative optimisation. Keeping the enumeration explicit is
/// The `authored-roles` example skips inter-token whitespace with a native expression,
/// `RegularExpression::unicode_property(White_Space).one_or_more()`, in place of the regex
/// spelling `\s+`. This pins that hand translation: the example's rule set once authored as a
/// spelling and once as an expression, compared through production lowering, plus an explicit
/// scalar panel so that a disagreement between our property table and the regex dialect's Perl
/// space class names the scalar rather than only reporting two differing machines.
///
/// The panel is the part that carries information. `\s` is the Unicode `White_Space` property:
/// neither the ASCII whitespace set nor "every separator-looking scalar". U+00A0 and U+2028 are
/// whitespace, while U+180E, U+200B and U+FEFF are not. A translation to `[ \t\r\n]+` would
/// leave the example's printed output untouched — its corpora contain nothing but spaces — while
/// changing its language, which is why the panel probes scalars the example never scans.
#[test]
fn the_authored_roles_whitespace_rule_matches_the_regex_spelling() {
	// The example's section-one rule set, authored both ways.
	let spelled = || {
		let mut spec = LexicalSpec::builder();
		spec.emit_literal("NUMBER", "NUMBER");
		spec.emit_literal("NAME", "NAME");
		for punctuation in ["{", "}", ":"] {
			spec.emit_literal(punctuation, punctuation);
		}
		spec.skip_regex(r"\s+");
		spec.build()
	};
	let native = || {
		let mut spec = LexicalSpec::builder();
		spec.emit_literal("NUMBER", "NUMBER");
		spec.emit_literal("NAME", "NAME");
		for punctuation in ["{", "}", ":"] {
			spec.emit_literal(punctuation, punctuation);
		}
		spec.skip(
			RegularExpression::unicode_property(UnicodePropertyQuery::property("White_Space"))
				.one_or_more(),
		);
		spec.build()
	};

	let report = compare_specs(&spelled(), &native()).expect("both rule sets compile");
	println!(
		"authored-roles whitespace rule\n    scalar boundary: {}\n    byte level:      {}",
		report.scalar_boundary.describe(),
		report.byte_level.describe()
	);
	assert!(
		report.equivalent(),
		"the example's native whitespace rule must denote the language of `\\s+`: {:?}",
		report.scalar_boundary
	);

	let spelled_plan = GlobalScannerPlan::build_default(&spelled()).expect("spelled compiles");
	let native_plan = GlobalScannerPlan::build_default(&native()).expect("native compiles");
	let scan = |plan: &GlobalScannerPlan, source: &str| {
		let mut scanner = GlobalScanner::new(source, plan);
		let mut tokens = Vec::new();
		while scanner.peek().is_some() {
			let span = scanner.token_span().expect("a token was peeked");
			tokens.push((
				scanner.current_lexeme().expect("a peeked token has a lexeme").to_string(),
				span.start,
				span.end,
			));
			scanner.bump();
		}
		tokens
	};

	let white_space = [
		'\t', '\n', '\u{b}', '\u{c}', '\r', ' ', '\u{85}', '\u{a0}', '\u{1680}', '\u{2000}',
		'\u{2004}', '\u{200a}', '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}', '\u{3000}',
	];
	let not_white_space =
		['\u{0}', '\u{1c}', '\u{1f}', '\u{84}', '\u{180e}', '\u{200b}', '\u{2060}', '\u{feff}'];

	for scalar in white_space {
		let source = format!("{scalar}NAME");
		let after = scalar.len_utf8();
		let expected = vec![("NAME".to_string(), after, after + 4)];
		assert_eq!(
			scan(&spelled_plan, &source),
			expected,
			"`{source}` is one token under the spelling"
		);
		assert_eq!(
			scan(&native_plan, &source),
			expected,
			"`{source}` is one token under the expression"
		);
	}
	// A scalar the property excludes is not skipped, so nothing matches at offset zero and the
	// scan yields no token at all on either route.
	for scalar in not_white_space {
		let source = format!("{scalar}NAME");
		assert!(
			scan(&spelled_plan, &source).is_empty(),
			"`{source}` matches nothing under the spelling"
		);
		assert!(
			scan(&native_plan, &source).is_empty(),
			"`{source}` matches nothing under the expression"
		);
	}
}

/// also what makes the byte-domain result trustworthy enough to publish at all.
#[test]
#[ignore = "exhaustive per-state byte enumeration over every fixture; keep out of the normal cycle"]
fn measures_traversal_cost_and_byte_class_refinement_headroom() {
	let limits = TraversalLimits::default();
	let mut total_scalar = 0u128;
	let mut total_byte = 0u128;
	println!(
		"{:<48} {:>6} {:>6} {:>14} {:>10} {:>12} {:>12} {:>14}",
		"fixture", "states", "reach", "domain", "succ/state", "scalar µs", "byte µs", "bound"
	);
	for (label, source) in FIXTURES {
		let Ok(authored) = lexer::parse(source) else {
			println!("{label:<48} (does not parse; no traversal)");
			continue;
		};
		let translated = pyglot::lexer::equivalence::migration::translate_spec(&authored);
		let Some(native_spec) =
			pyglot::lexer::equivalence::migration::native_spec(&authored, &translated)
		else {
			println!("{label:<48} (inexpressible natively; no traversal)");
			continue;
		};
		let (Ok(raw_plan), Ok(native_plan)) =
			(GlobalScannerPlan::build_default(&authored), GlobalScannerPlan::build_default(&native_spec))
		else {
			println!("{label:<48} (rejected by production; no traversal)");
			continue;
		};
		let (Ok(raw), Ok(native)) =
			(machine_of_plan(&authored, &raw_plan), machine_of_plan(&native_spec, &native_plan))
		else {
			println!("{label:<48} (machine extraction refused; no traversal)");
			continue;
		};

		let started = Instant::now();
		let scalar = compare_scalar_boundary(&raw, &native, &limits);
		let scalar_us = started.elapsed().as_micros();
		let started = Instant::now();
		let byte = compare_byte_level(&raw, &native, &limits);
		let byte_us = started.elapsed().as_micros();
		total_scalar += scalar_us;
		total_byte += byte_us;
		println!(
			"{:<48} {:>6} {:>6} {:>14} {:>10.1} {:>12} {:>12} {:>14}",
			label,
			raw.state_count(),
			raw.reachable_state_count(),
			raw.domain().label(),
			successor_headroom(&raw),
			scalar_us,
			byte_us,
			raw.reachable_state_count() * native.reachable_state_count() * 8,
		);
		println!("    scalar: {} | byte: {}", scalar.describe(), byte.describe());
	}
	println!(
		"\ntotals over {} fixtures: scalar-boundary {} µs, byte-level {} µs",
		FIXTURES.len(),
		total_scalar,
		total_byte
	);
}

/// Mean number of distinct successors a state has across the 256-byte alphabet. A refined
/// byte-class partition cannot do better than this per state, so the ratio `256 / this`
/// is the branching factor a refinement would reclaim — and the times above are what it
/// would spend its partition-building cost against.
fn successor_headroom(machine: &EquivalenceMachine) -> f64 {
	if machine.state_count() == 0 {
		return 0.0;
	}
	let mut distinct_total = 0usize;
	for state in 0..machine.state_count() as u32 {
		let mut successors: Vec<u32> = (0..=u8::MAX).map(|byte| machine.step(state, byte)).collect();
		successors.sort_unstable();
		successors.dedup();
		distinct_total += successors.len();
	}
	distinct_total as f64 / machine.state_count() as f64
}
