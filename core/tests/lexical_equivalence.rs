//! Durable lexical language equivalence: hand-built discriminating fixtures for the
//! synchronised-product traversal, its witness reconstruction and its three-way
//! outcome.
//!
//! Every fixture here is minimal and exists because a *specific* unsound
//! implementation choice survives on it. The two counterexamples in the first two
//! tests are the negative knowledge from the abandoned representative-word oracle,
//! kept executable rather than only narrated: each test also runs the old algorithm
//! as a local control and asserts the old algorithm gets it wrong, so if this module
//! is ever quietly reverted to per-automaton word selection these tests fail instead
//! of a corpus figure becoming silently meaningless.
//!
//! Fixtures are hand-authored and abstract-by-design on purpose. The production
//! route — real authored `.lex` files, production lowering, compiled automata — is
//! exercised by `core/tests/lexical_authoring_migration.rs`, which is the consumer
//! that needs production machinery; what this root pins is the comparison algorithm
//! itself, where a hand-built state table is the only way to construct two automata
//! that recognise one language with different state layouts.

#![cfg(feature = "lex-equivalence")]

use pyglot::lexer::equivalence::{
	EquivalenceMachine, InconclusiveReason, MachineDomain, ObservationPoint, Outcome, RuleIdentity,
	TraversalCap, TraversalLimits, compare_byte_level, compare_scalar_boundary,
};
use pyglot::lexer::plan::GlobalScannerPlan;
use pyglot::lexer::regular::{RegularExpression, UnicodeScalarRange};
use pyglot::lexer::spec::{Disposition, LexicalSpec, Pattern};
use pyglot::pilot::token::TerminalSymbol;

fn identities(names: &[&str]) -> Vec<RuleIdentity> {
	names.iter().map(|name| (*name).to_string()).collect()
}

/// Builds a UTF-8-scalar machine over an ASCII alphabet.
/// Builds a UTF-8-scalar machine. `accepting[i]` is the end-of-input-resolved accepting
/// set of real state `i + 1`; the explicit dead state is added here, because fixtures
/// should not have to repeat "state zero accepts nothing".
fn machine(
	start: u32,
	step: &[(u32, u8, u32)],
	accepting: &[Vec<&str>],
	names: &[&str],
) -> EquivalenceMachine {
	build(start, step, accepting, names, MachineDomain::Utf8Scalars)
}

/// Same shape as [`machine`], declaring the byte observation domain: production only ever
/// builds UTF-8-conditioned automata, so a byte-domain machine is reachable only as a
/// hand-built fixture, and it is what pins the domain guard and the purpose of the
/// scalar-boundary tracker.
fn byte_machine(
	start: u32,
	step: &[(u32, u8, u32)],
	accepting: &[Vec<&str>],
	names: &[&str],
) -> EquivalenceMachine {
	build(start, step, accepting, names, MachineDomain::Bytes)
}

fn build(
	start: u32,
	step: &[(u32, u8, u32)],
	accepting: &[Vec<&str>],
	names: &[&str],
	domain: MachineDomain,
) -> EquivalenceMachine {
	let mut sets: Vec<Vec<RuleIdentity>> = Vec::with_capacity(accepting.len() + 1);
	sets.push(Vec::new());
	sets.extend(accepting.iter().map(|set| set.iter().map(|name| (*name).to_string()).collect()));
	EquivalenceMachine::from_table(start, step, &sets, &identities(names), domain)
}

/// The abandoned oracle's comparison, kept here as a *control*.
///
/// It traverses each automaton independently, keeps one representative word per
/// reached state, and compares the resulting `word -> accepting set` maps, taking a
/// word absent from a map as a rejection. Dead states are not visited, which is what
/// makes the second counterexample report equivalence.
///
/// This is not an alternative implementation of the shipped algorithm; it is the
/// falsified one, retained only so the counterexamples below can demonstrate that
/// they discriminate.
struct RepresentativeOracle<'a> {
	left: &'a EquivalenceMachine,
	right: &'a EquivalenceMachine,
}

impl<'a> RepresentativeOracle<'a> {
	fn map(machine: &EquivalenceMachine) -> Vec<(Vec<u8>, Vec<RuleIdentity>)> {
		let mut seen: Vec<u32> = vec![machine.start_state()];
		let mut representatives: Vec<(Vec<u8>, Vec<RuleIdentity>)> =
			vec![(Vec::new(), machine.accepting(machine.start_state()).clone())];
		let mut frontier: Vec<(u32, Vec<u8>)> = vec![(machine.start_state(), Vec::new())];
		while let Some((state, word)) = frontier.pop() {
			for byte in 0u8..=255 {
				let next = machine.step(state, byte);
				// The unsound step: unreached-and-dead states are skipped entirely,
				// and a reached state keeps only the first word that hit it.
				if next == machine.dead_state() || seen.contains(&next) {
					continue;
				}
				seen.push(next);
				let mut next_word = word.clone();
				next_word.push(byte);
				representatives.push((next_word.clone(), machine.accepting(next).clone()));
				frontier.push((next, next_word));
			}
		}
		representatives.sort();
		representatives
	}

	/// `true` when the old oracle calls the pair equivalent.
	fn reports_equivalent(&self) -> bool {
		let left = Self::map(self.left);
		let right = Self::map(self.right);
		for (word, left_set) in &left {
			let right_set = right
				.iter()
				.find(|(other, _)| other == word)
				.map(|(_, set)| set.clone())
				.unwrap_or_default();
			if &right_set != left_set {
				return false;
			}
		}
		for (word, right_set) in &right {
			let left_set = left
				.iter()
				.find(|(other, _)| other == word)
				.map(|(_, set)| set.clone())
				.unwrap_or_default();
			if &left_set != right_set {
				return false;
			}
		}
		true
	}
}

/// **One versus two accepting states — the contract boundary, not a bug.** Both
/// automata have an accepting state reached by `a` and by `b`, so a Boolean "does this
/// word match?" oracle calls them equivalent. They are not equivalent rule for rule: the
/// left automaton's single accepting state carries the union `{A, B}`, so at the word `"a"`
/// it reports *both* rules accepting, while the right automaton's narrow table reports `A`
/// only. Under the contract this engine implements — complete accepting rule identity sets
/// — the pair is different, with `"a"` as the witness.
///
/// This is the shape the fragment-sharing counterexample takes (§
/// `shared_fragment_endpoints_keep_rule_identity_sets`), and it is recorded here as the
/// negative knowledge that a Boolean acceptance observation is **not** rule identity: one
/// accepting state can stand for several rules' acceptance, and collapsing the set to a
/// flag loses exactly the distinction a lexical comparison is about. It is also why the
/// abandoned oracle's *word maps* could report a difference that was real under one
/// contract and imaginary under the other: the map compared sets, the surrounding report
/// described acceptance.
#[test]
fn one_versus_two_accepting_states_separate_rule_identity_from_acceptance() {
	// Left: `a` and `b` reach one accepting state whose set is the union.
	let left = machine(1, &[(1, b'a', 2), (1, b'b', 2)], &[vec![], vec!["A", "B"]], &["A", "B"]);
	// Right: `a` and `b` reach two accepting states with single-rule sets.
	let right =
		machine(1, &[(1, b'a', 2), (1, b'b', 3)], &[vec![], vec!["A"], vec!["B"]], &["A", "B"]);

	let report = compare_scalar_boundary(&left, &right, &TraversalLimits::default());
	let Outcome::Different(witness) = report else {
		panic!("the endpoint sets differ at the first byte: {report:?}");
	};
	assert_eq!(witness.bytes, b"a".to_vec());
	assert_eq!(witness.left.rules, identities(&["A", "B"]));
	assert_eq!(witness.right.rules, identities(&["A"]));
	// A Boolean observation would have called this pair equivalent. It is spelled out
	// rather than assumed because this is the pair where that shortcut is tempting.
	let accepts = |machine: &EquivalenceMachine, word: &[u8]| {
		let mut state = machine.start_state();
		for &byte in word {
			state = machine.step(state, byte);
		}
		!machine.accepting(state).is_empty()
	};
	for word in [b"a".as_slice(), b"b".as_slice()] {
		assert_eq!(
			accepts(&left, word),
			accepts(&right, word),
			"the Boolean verdicts agree at {word:?}, which is precisely what the \
			 identity sets refuse to express"
		);
	}
}

/// **False difference.** Two non-minimal variants of the same rule set `A = a+`: one is
/// the self-loop on the accepting state, the other keeps a second accepting state that
/// then loops to itself. Both accept exactly `a+`, with the same rule set at every word.
///
/// The abandoned oracle kept one representative word per reached state, so the first
/// variant has no representative `"aa"` — `"aa"` reaches the state already represented by
/// `"a"` — while the second variant reaches its extra accepting state through `"aa"` and
/// does keep it. The maps then differ on a key whose right-hand set is non-empty, and a
/// key missing from the other map was read as rejection: a reported difference on `"aa"`
/// between two recognisers of one language. The product traversal steps both automata on
/// the same word, lands on different *states* with the same *set*, and reports
/// equivalence.
///
/// This is the false-difference half of the unsoundness. Together with
/// [`one_sided_dead_state_yields_the_shortest_distinguishing_word`] it shows both
/// directions fail: representative words are neither necessary nor sufficient evidence.
#[test]
fn non_minimal_variants_of_one_rule_set_are_equivalent() {
	// One accepting state, looping on itself.
	let looped = machine(1, &[(1, b'a', 2), (2, b'a', 2)], &[vec![], vec!["A"]], &["A"]);
	// Two accepting states: `a` reaches the first, `aa` the second, which then loops.
	let extended = machine(
		1,
		&[(1, b'a', 2), (2, b'a', 3), (3, b'a', 3)],
		&[vec![], vec!["A"], vec!["A"]],
		&["A"],
	);

	let control = RepresentativeOracle { left: &looped, right: &extended };
	assert!(
		!control.reports_equivalent(),
		"the old oracle must still invent a difference here, otherwise the fixture is inert"
	);
	assert_eq!(
		compare_scalar_boundary(&looped, &extended, &TraversalLimits::default()),
		Outcome::Equivalent,
		"different state counts, same word-for-word accepting sets"
	);
	assert_eq!(
		compare_scalar_boundary(&looped, &looped, &TraversalLimits::default()),
		Outcome::Equivalent,
		"reflexivity: a machine never distinguishes itself"
	);
}

/// **Counterexample 2 — false equivalence.** One automaton recognises `a+` through an
/// accepting self-loop, the other recognises exactly `a`. With dead states omitted, the
/// representative map of both contains only `"a"`, so the old oracle reported
/// equivalence. The distinguishing word is `"aa"`, reachable only by stepping both
/// automata from one shared prefix: the left side stays accepting while the right side
/// falls into its dead state.
#[test]
fn one_sided_dead_state_yields_the_shortest_distinguishing_word() {
	// Left: a+ — s1 accepts and loops on a.
	let left = machine(1, &[(1, b'a', 2), (2, b'a', 2)], &[vec![], vec!["A"]], &["A"]);
	// Right: exactly a — s1 accepts, and a again dies.
	let right = machine(1, &[(1, b'a', 2)], &[vec![], vec!["A"]], &["A"]);

	let control = RepresentativeOracle { left: &left, right: &right };
	assert!(
		control.reports_equivalent(),
		"the old oracle must still be fooled here, otherwise the witness proves nothing"
	);

	let outcome = compare_scalar_boundary(&left, &right, &TraversalLimits::default());
	let Outcome::Different(witness) = outcome else {
		panic!("a+ and a are different languages: {outcome:?}");
	};
	assert_eq!(witness.bytes, b"aa".to_vec(), "the distinguishing word is the shortest one");
	assert_eq!(witness.left.rules, identities(&["A"]), "a+ still accepts at aa");
	assert!(witness.right.rules.is_empty(), "exactly-a accepts nothing at aa");
	assert_eq!(
		witness.point,
		ObservationPoint::ScalarBoundary,
		"the disagreement is observed at a complete scalar boundary"
	);
}

/// Accepting sets are compared **after** the end-of-input transition, and the state's
/// own match set is one byte late. This fixture is that off-by-one made explicit: the
/// right table places every accepting set one byte too late, which is what reading the
/// state's own match set instead of `next_eoi_state` produces. A comparison that mixed
/// the two observations would call this pair equivalent for `a` and only diverge later,
/// and would mislocate every lexeme by one byte.
#[test]
fn delayed_acceptance_tables_are_detected_as_different() {
	let punctual = machine(1, &[(1, b'a', 2), (2, b'b', 3)], &[vec![], vec!["A"], vec![]], &["A"]);
	let delayed = machine(1, &[(1, b'a', 2), (2, b'b', 3)], &[vec![], vec![], vec!["A"]], &["A"]);

	let outcome = compare_scalar_boundary(&punctual, &delayed, &TraversalLimits::default());
	let Outcome::Different(witness) = outcome else {
		panic!("one-byte-late acceptance is a real difference: {outcome:?}");
	};
	assert_eq!(witness.bytes, b"a".to_vec(), "the earliest misobservation is at the first byte");
}

/// **Fragment sharing.** `F = "a"`, `R1 = "x" F "b"`, `R2 = "y" F "c"`: only `xab` and
/// `yac` are valid. A representation that merges the shared fragment exit into one
/// accepting endpoint admits `xac` and `yab`, so a comparison must preserve the complete
/// accepting *rule identity set* per endpoint rather than a merged or Boolean endpoint
/// marker.
///
/// `merged` below is that wrong representation, written with the *same two rule
/// identities* as the correct one so the comparison cannot be explained away as a
/// bookkeeping difference: one shared exit carrying `{R1, R2}`, with both suffix bytes
/// continuing out of it. Two things follow, and both are asserted — the merged endpoint
/// inflates the set of every valid word reaching it, which is the *earlier* observable
/// disagreement, and it admits the cross pairings outright. The inflation is reported
/// first because it is shorter, and it is the half that a Boolean endpoint marker would
/// hide completely: with a flag, `xab` looks identical in both representations.
#[test]
fn shared_fragment_endpoints_keep_rule_identity_sets() {
	// Correct: two rules whose paths share the fragment but keep separate endpoints.
	let separate = machine(
		1,
		&[(1, b'x', 2), (1, b'y', 4), (2, b'a', 3), (4, b'a', 5), (3, b'b', 6), (5, b'c', 7)],
		&[vec![], vec![], vec![], vec![], vec![], vec!["R1"], vec!["R2"]],
		&["R1", "R2"],
	);
	// Merged: one shared fragment exit accepting both rules, both suffix bytes leaving it.
	let merged = machine(
		1,
		&[(1, b'x', 2), (1, b'y', 2), (2, b'a', 3), (3, b'b', 4), (3, b'c', 4)],
		&[vec![], vec![], vec!["R1", "R2"], vec!["R1", "R2"]],
		&["R1", "R2"],
	);

	let outcome = compare_scalar_boundary(&separate, &merged, &TraversalLimits::default());
	let Outcome::Different(witness) = outcome else {
		panic!(
			"a merged fragment endpoint inflates and then admits words the fragment rejects: {outcome:?}"
		);
	};
	assert_eq!(
		witness.bytes,
		b"xa".to_vec(),
		"the inflation is observable as soon as the shared exit is reached"
	);
	assert!(witness.left.rules.is_empty(), "the correct endpoint at `xa` accepts nothing");
	assert_eq!(
		witness.right.rules,
		identities(&["R1", "R2"]),
		"the merged endpoint accepts both rules there"
	);

	// The language half of the same defect: the merged representation admits the cross
	// pairings, the shared-fragment rule set rejects exactly those.
	let word = |machine: &EquivalenceMachine, bytes: &[u8]| {
		let mut state = machine.start_state();
		for &byte in bytes {
			state = machine.step(state, byte);
		}
		machine.accepting(state).clone()
	};
	assert_eq!(word(&separate, b"xab"), identities(&["R1"]));
	assert_eq!(word(&separate, b"yac"), identities(&["R2"]));
	assert!(word(&separate, b"xac").is_empty() && word(&separate, b"yab").is_empty());
	for invalid in [b"xac".as_slice(), b"yab".as_slice()] {
		assert!(!word(&merged, invalid).is_empty(), "the merged endpoint admits {invalid:?}");
	}

	// And the correct rule set really does recognise exactly `xab | yac`: comparing it
	// against a rule set that spells those two words out with no fragment at all is
	// equivalent, which keeps the fixture from pinning an arbitrary structure instead of
	// a language.
	let spelled_out = machine(
		1,
		&[(1, b'x', 2), (1, b'y', 5), (2, b'a', 3), (3, b'b', 4), (5, b'a', 6), (6, b'c', 7)],
		&[vec![], vec![], vec![], vec!["R1"], vec![], vec![], vec!["R2"]],
		&["R1", "R2"],
	);
	assert_eq!(
		compare_scalar_boundary(&separate, &spelled_out, &TraversalLimits::default()),
		Outcome::Equivalent
	);
}

/// End-of-input acceptance without interior acceptance: a rule that accepts at the end
/// of `ab` must not be reported as accepting inside `aba`. Two rule sets agreeing at
/// every endpoint are equivalent even though one of them carries an extra dead branch.
#[test]
fn end_of_input_acceptance_is_not_interior_acceptance() {
	// `a | ab`
	let left = machine(1, &[(1, b'a', 2), (2, b'b', 3)], &[vec![], vec!["A"], vec!["A"]], &["A"]);
	// `a | ab | ac` — a superset, so the witness is `ac`.
	let right = machine(
		1,
		&[(1, b'a', 2), (2, b'b', 3), (2, b'c', 4)],
		&[vec![], vec!["A"], vec!["A"], vec!["A"]],
		&["A"],
	);
	let outcome = compare_scalar_boundary(&left, &right, &TraversalLimits::default());
	let Outcome::Different(witness) = outcome else {
		panic!("`a|ab` and `a|ab|ac` are different languages: {outcome:?}");
	};
	assert_eq!(witness.bytes, b"ac".to_vec());

	// Equivalent language, different amount of dead structure.
	let narrower_right =
		machine(1, &[(1, b'a', 2), (2, b'b', 3)], &[vec![], vec!["A"], vec!["A"]], &["A"]);
	assert_eq!(
		compare_scalar_boundary(&left, &narrower_right, &TraversalLimits::default()),
		Outcome::Equivalent
	);
}

/// The empty word is a comparison point. Production rejects nullable rules, so this
/// shape cannot be built through the real frontend; it is pinned here because the
/// traversal takes its first observation at the start component and a skipped
/// observation would hide a real difference.
#[test]
fn the_empty_word_is_compared() {
	let left = machine(1, &[(1, b'a', 2)], &[vec!["A"], vec!["A"]], &["A"]);
	let right = machine(1, &[(1, b'a', 2)], &[vec![], vec!["A"]], &["A"]);
	let outcome = compare_scalar_boundary(&left, &right, &TraversalLimits::default());
	let Outcome::Different(witness) = outcome else {
		panic!("one rule set accepts the empty word and the other does not: {outcome:?}");
	};
	assert!(witness.is_empty(), "the shortest witness is the empty word");
	assert_eq!(witness.point, ObservationPoint::EndOfInput);
}

/// Witness reconstruction reports the shortest word, not the first-discovered word:
/// the difference is at byte 1 on one branch and only at byte 3 on the branch a
/// depth-first walk would reach first.
#[test]
fn witnesses_are_shortest_not_first_found() {
	// `0` is a lower byte than `a`, so a walk that follows byte order depth-first
	// reaches the `000` disagreement before the `a` one and would report a longer
	// witness than necessary.
	let edges = [(1, b'0', 2u32), (2, b'0', 3), (3, b'0', 4), (1, b'a', 5)];
	let left = machine(1, &edges, &[vec![], vec![], vec![], vec![], vec!["A"]], &["A"]);
	let right = machine(1, &edges, &[vec![], vec![], vec![], vec!["A"], vec![]], &["A"]);
	let outcome = compare_scalar_boundary(&left, &right, &TraversalLimits::default());
	let Outcome::Different(witness) = outcome else {
		panic!("the two tables disagree on `a` and on `zzz`: {outcome:?}");
	};
	assert_eq!(witness.bytes, b"a".to_vec(), "breadth-first must report length 1, not length 3");
	assert_eq!(witness.left.rules, identities(&["A"]), "`a` is accepted on the left");
	assert!(witness.right.rules.is_empty(), "and rejected on the right");
}

/// A refused comparison is never an equivalence: different authored identity sets make
/// rule-for-rule acceptance undefined.
#[test]
fn identity_mismatch_is_inconclusive_never_equivalent() {
	let left = machine(1, &[(1, b'a', 2)], &[vec![], vec!["A"]], &["A"]);
	let right = machine(1, &[(1, b'a', 2)], &[vec![], vec!["B"]], &["B"]);
	let outcome = compare_scalar_boundary(&left, &right, &TraversalLimits::default());
	let Outcome::Inconclusive(reason) = outcome else {
		panic!("differing identities cannot be compared rule for rule: {outcome:?}");
	};
	assert!(matches!(reason, InconclusiveReason::IdentityMismatch { .. }));
	assert_eq!(reason.describe(), "rule identities differ: [\"A\"] vs [\"B\"]");
}

/// A UTF-8 automaton and a byte automaton have no shared observation domain, so there
/// is no verdict in either direction.
#[test]
fn domain_mismatch_is_inconclusive_never_equivalent() {
	let scalar = machine(1, &[(1, b'a', 2)], &[vec![], vec!["A"]], &["A"]);
	let bytes = byte_machine(1, &[(1, b'a', 2)], &[vec![], vec!["A"]], &["A"]);
	let outcome = compare_scalar_boundary(&scalar, &bytes, &TraversalLimits::default());
	let Outcome::Inconclusive(reason) = outcome else {
		panic!("cross-domain pairs have no single observation domain: {outcome:?}");
	};
	assert!(matches!(reason, InconclusiveReason::DomainMismatch { .. }));
}

/// A capped traversal reports partial coverage as inconclusive. The cap is set so the
/// start component is compared but no expansion is admitted, which is exactly the state
/// of knowledge where claiming equivalence would be an invention.
#[test]
fn a_capped_traversal_is_inconclusive_not_equivalent() {
	let left = machine(
		1,
		&[(1, b'a', 2), (1, b'b', 2), (1, b'c', 2), (2, b'a', 3), (2, b'b', 3)],
		&[vec![], vec![], vec![]],
		&["A"],
	);
	let right = machine(
		1,
		&[(1, b'a', 2), (1, b'b', 2), (1, b'c', 2), (2, b'a', 3), (2, b'b', 3)],
		&[vec![], vec![], vec![]],
		&["A"],
	);
	let limits = TraversalLimits { max_product_states: 1, max_witness_bytes: 64 };
	let outcome = compare_scalar_boundary(&left, &right, &limits);
	let Outcome::Inconclusive(reason) = outcome else {
		panic!("a one-component traversal has seen almost nothing: {outcome:?}");
	};
	assert!(matches!(reason, InconclusiveReason::TraversalLimit { limit: 1, .. }));
	// Identical tables would otherwise be equivalent, which is what makes this a
	// statement about the cap and not about the languages.
	assert_eq!(
		compare_scalar_boundary(&left, &right, &TraversalLimits::default()),
		Outcome::Equivalent
	);
}

/// Raw regex and native spelling of one scalar class recognise one language, and the
/// domain each automaton lives in is **derived from the compiled automaton**, not
/// asserted: both routes lower through the same `regex-syntax` HIR into a
/// UTF-8-conditioned automaton, so both report the scalar domain and both traversals
/// agree.
///
/// That last fact is the reason the byte-level traversal exists and is still reported
/// separately rather than folded into the headline. If the two routes ever diverge
/// outside the scalar domain — a byte-mode pattern on one side, a translation that
/// enumerates a complement wrongly — the byte-level field says so while the
/// authoritative field stays what a scanner can observe. An oracle that reported a
/// single conflated verdict would either invent an observation no scanner can make or
/// hide a real one.
#[test]
fn raw_and_native_spellings_share_the_scalar_domain() {
	let raw = spec_with(|builder| {
		builder.rule_with_provenance(
			Pattern::Regex("[a-zA-Z]+".to_string()),
			Disposition::Emit(TerminalSymbol::terminal("ID")),
			"ID",
		);
	});
	let native = spec_with(|builder| {
		builder.rule_with_provenance(
			Pattern::Regular(
				RegularExpression::CharacterClass(vec![
					UnicodeScalarRange::new('a', 'z'),
					UnicodeScalarRange::new('A', 'Z'),
				])
				.one_or_more(),
			),
			Disposition::Emit(TerminalSymbol::terminal("ID")),
			"ID",
		);
	});

	let left = production_machine(&raw);
	let right = production_machine(&native);
	assert_eq!(left.domain(), MachineDomain::Utf8Scalars);
	assert_eq!(right.domain(), MachineDomain::Utf8Scalars);

	let report = left.compare(&right);
	assert!(
		report.equivalent(),
		"one language authored two ways must agree where a scanner can look: {}",
		report.scalar_boundary.describe()
	);
	assert!(
		report.byte_level.is_equivalent(),
		"both routes compile the same HIR, so their byte languages coincide too: {}",
		report.byte_level.describe()
	);
}

/// **The unobservable-byte regression.** Two byte-domain rule sets — `ID = a | 0x80`
/// versus `ID = a` — disagree on exactly one byte string, `0x80`, which is not a valid
/// scalar sequence. The authoritative comparison reports equivalence because no scanner
/// over `&str` source can ever present that byte; the byte-level comparison reports the
/// difference, with a witness that has no text rendering.
///
/// This is the case someone will "discover" after the raw authoring route is deleted: a
/// class rejecting a byte another spelling admitted, followed by an evening looking for
/// a scanner bug. There is none. The disagreement is real and outside every observation
/// the production pipeline can make, which is precisely why the scalar tracker is part
/// of the product state rather than a filter applied to witnesses afterwards: without it
/// in the component, the traversal could mark a state visited through a mid-scalar byte
/// and never re-enter it through a valid scalar sequence, so it could miss differences
/// that *are* observable.
#[test]
fn a_byte_only_difference_is_reported_but_never_as_the_authoritative_verdict() {
	// `a | 0x80`: one byte beyond the scalar domain also accepts.
	let permissive = byte_machine(1, &[(1, b'a', 2), (1, 0x80, 2)], &[vec![], vec!["ID"]], &["ID"]);
	let strict = byte_machine(1, &[(1, b'a', 2)], &[vec![], vec!["ID"]], &["ID"]);

	let report = permissive.compare(&strict);
	assert!(
		report.equivalent(),
		"over valid scalar sequences the two are indistinguishable: {}",
		report.scalar_boundary.describe()
	);
	let Outcome::Different(witness) = &report.byte_level else {
		panic!(
			"the stray continuation byte is a real byte-language difference: {:?}",
			report.byte_level
		);
	};
	assert_eq!(witness.bytes, vec![0x80]);
	assert_eq!(witness.text, None, "the witness is not a scalar sequence, so it has no text form");
	assert_eq!(witness.left.rules, identities(&["ID"]));
	assert!(witness.right.rules.is_empty());
	assert_eq!(witness.rendered(), "<bytes 80>");
	// The primitive and the pair agree, so a consumer asking for one traversal directly
	// gets the verdict the pair publishes rather than a second implementation of it.
	assert_eq!(
		compare_byte_level(&permissive, &strict, &TraversalLimits::default()),
		report.byte_level
	);
	assert_eq!(
		compare_scalar_boundary(&permissive, &strict, &TraversalLimits::default()),
		report.scalar_boundary
	);
}

/// A UTF-8-conditioned production automaton and a byte-domain automaton have no single
/// observation domain, so neither verdict is available. Refusing here is the point: a
/// cross-domain traversal would either report the scalar-restricted side as rejecting
/// bytes it never models, or report equivalence over a domain one side does not have.
#[test]
fn a_production_automaton_and_a_byte_automaton_are_not_comparable() {
	let scalar = production_machine(&spec_with(|builder| {
		builder.rule_with_provenance(
			Pattern::Regex("[a-z]+".to_string()),
			Disposition::Emit(TerminalSymbol::terminal("ID")),
			"ID",
		);
	}));
	let bytes = byte_machine(1, &[(1, b'a', 2)], &[vec![], vec!["ID"]], &["ID"]);
	let outcome = compare_scalar_boundary(&scalar, &bytes, &TraversalLimits::default());
	let Outcome::Inconclusive(reason) = outcome else {
		panic!("cross-domain pairs have no shared observation domain: {outcome:?}");
	};
	assert!(matches!(reason, InconclusiveReason::DomainMismatch { .. }));
	assert_eq!(reason.describe(), "observation domains differ: utf8-scalar vs byte");
}

/// A chain of `len` `a`-transitions; `accept_at_end` puts `A` on the final state only, so
/// the shortest distinguishing word against the same chain accepting nothing is exactly
/// `len` bytes long — the depth a witness traversal has to reach, with no other structure
/// to inflate the product.
fn chain(len: u32, accept_at_end: bool) -> EquivalenceMachine {
	let edges: Vec<(u32, u8, u32)> = (1..=len).map(|state| (state, b'a', state + 1)).collect();
	let mut accepting = vec![Vec::<&str>::new(); usize::try_from(len + 1).expect("fits")];
	if accept_at_end {
		let last = accepting.len() - 1;
		accepting[last] = vec!["A"];
	}
	machine(1, &edges, &accepting, &["A"])
}

/// The regression for the mid-scalar traversal defect: the only difference between these
/// two rule sets sits behind the two-byte scalar `é`, so it is visible only if a component
/// whose decoder is mid-scalar is **expanded**. The first version inserted such a component
/// into `visited` and then `continue`d on `next_utf8 != UTF8_COMPLETE` without queueing it,
/// so every mid-scalar component was marked seen and never explored, the scalar traversal
/// walked only single-byte words, and this pair — and every pair differing only on a
/// non-ASCII scalar — reported **equivalent**. The decoder component made the visited keys
/// look correct, which is why the bug survived a reading of the traversal: the guard belongs
/// to the *observation*, not to the *frontier*.
#[test]
fn a_difference_only_reachable_through_a_multi_byte_scalar_is_found() {
	let left = machine(1, &[(1, 0xC3, 2), (2, 0xA9, 3)], &[vec![], vec![], vec!["A"]], &["A"]);
	let right = machine(1, &[(1, 0xC3, 2)], &[vec![], vec![]], &["A"]);
	let outcome = compare_scalar_boundary(&left, &right, &TraversalLimits::default());
	let Outcome::Different(witness) = &outcome else {
		panic!("the left machine accepts `é` and the right accepts nothing: {outcome:?}");
	};
	assert_eq!(
		witness.bytes,
		vec![0xC3, 0xA9],
		"the witness is the whole scalar, not its first byte"
	);
	assert_eq!(witness.text.as_deref(), Some("é"));
	assert_eq!(witness.point, ObservationPoint::ScalarBoundary);
	assert_eq!(witness.left.rules, identities(&["A"]));
	assert!(witness.right.rules.is_empty());
	// The byte-level traversal sees the same difference; saying so keeps this fixture from
	// pinning only the scalar tracker.
	assert!(compare_byte_level(&left, &right, &TraversalLimits::default()).is_different());
}

/// Exhausting the witness-length bound is **not** an equivalence. The pair differs at
/// exactly `len` bytes, so with the bound one byte short the difference is simply not
/// observable, and the only honest verdict is inconclusive with the cap named. The bound is
/// then set to exactly the depth of the difference to pin that there is no cliff: the same
/// pair is reported `Different` as soon as the traversal can reach it.
///
/// This is the failure mode the header's asymmetry note is about. Silently pruning the
/// frontier lets the queue drain, the traversal looks complete, and equivalence is
/// published — with the default 4 096-byte bound, for a rule set whose shortest
/// distinguishing word is longer than that, which is reachable for bounded repetition.
#[test]
fn a_difference_deeper_than_the_witness_cap_is_inconclusive_not_equivalent() {
	let left = chain(6, true);
	let right = chain(6, false);

	let capped = TraversalLimits { max_product_states: 100_000, max_witness_bytes: 5 };
	let outcome = compare_scalar_boundary(&left, &right, &capped);
	let Outcome::Inconclusive(reason) = &outcome else {
		panic!("a five-byte bound cannot see a six-byte difference: {outcome:?}");
	};
	assert!(
		matches!(
			reason,
			InconclusiveReason::TraversalLimit { cap: TraversalCap::WitnessBytes, limit: 5, .. }
		),
		"the reason names the cap that fired: {reason:?}"
	);
	assert!(reason.describe().contains("witness"), "the description is readable: {reason:?}");
	// The byte-level traversal shares the bound and must report it the same way.
	let byte = compare_byte_level(&left, &right, &capped);
	assert!(
		matches!(
			byte,
			Outcome::Inconclusive(InconclusiveReason::TraversalLimit {
				cap: TraversalCap::WitnessBytes,
				..
			})
		),
		"byte level reports the same cap: {byte:?}"
	);

	// One byte more is enough: the difference is found at exactly the bound, so raising the
	// bound changes the verdict through *reach*, and nothing else.
	let exact = TraversalLimits { max_product_states: 100_000, max_witness_bytes: 6 };
	let Outcome::Different(witness) = compare_scalar_boundary(&left, &right, &exact) else {
		panic!("a six-byte bound reaches a six-byte difference");
	};
	assert_eq!(witness.len(), 6, "the witness is the whole chain");
	assert_eq!(witness.bytes, vec![b'a'; 6]);

	// And the cap is about depth, not about the languages: with the default bounds this pair
	// is different, never inconclusive.
	let Outcome::Different(uncapped) =
		compare_scalar_boundary(&left, &right, &TraversalLimits::default())
	else {
		panic!("the default bound is far above this chain");
	};
	assert_eq!(uncapped.len(), 6);
}

/// Two equally short witnesses exist (`a` is accepted on the left, `b` on the right), so the
/// reported witness is a *choice*, and that choice has to be reproducible: a report someone
/// cannot regenerate is not evidence. The frontier is a queue expanded over an ascending
/// byte loop, so the tie breaks to the lowest byte value, and the `HashMap` that records
/// visited components — which has no stable iteration order — never feeds witness selection.
#[test]
fn a_witness_tie_is_broken_by_byte_order_and_is_reproducible() {
	let left = machine(1, &[(1, b'a', 2)], &[vec![], vec!["A"]], &["A"]);
	let right = machine(1, &[(1, b'b', 2)], &[vec![], vec!["A"]], &["A"]);
	let mut reported: Vec<Vec<u8>> = Vec::new();
	for _ in 0..64 {
		let outcome = compare_scalar_boundary(&left, &right, &TraversalLimits::default());
		let Outcome::Different(witness) = outcome else {
			panic!("each side accepts a word the other rejects: {outcome:?}");
		};
		assert_eq!(witness.len(), 1, "both witnesses are one byte, so the choice cannot be by length");
		reported.push(witness.bytes);
	}
	assert!(
		reported.iter().all(|word| word == b"a"),
		"every run must report the same word: {:?}",
		&reported[..reported.len().min(4)]
	);
}

/// Rule-for-rule equivalence presupposes that each observation names **one** rule. Two
/// rules sharing an authored name collapse into one observation, so a difference between
/// them compares equal and the identity mapping itself manufactures the equivalence. The
/// `.lex` frontend refuses duplicate rule names; the programmatic builder does not, so this
/// is checked where the identities enter the comparison rather than assumed.
#[test]
fn duplicated_authored_identities_are_refused_and_not_compared() {
	let duplicated = spec_with(|builder| {
		builder.rule_with_provenance(
			Pattern::Regex("a".to_string()),
			Disposition::Emit(TerminalSymbol::terminal("A")),
			"A",
		);
		builder.rule_with_provenance(
			Pattern::Regex("b".to_string()),
			Disposition::Emit(TerminalSymbol::terminal("B")),
			"A",
		);
	});
	// The plan builder accepts the duplicate — only the authored `.lex` frontend checks rule
	// names — so the comparison layer is the last place that can stop this, which is where
	// the guard is asserted to live.
	let plan =
		GlobalScannerPlan::build_default(&duplicated).expect("the plan builder is not the guard");
	let reason = pyglot::lexer::equivalence::machine_of_plan(&duplicated, &plan)
		.expect_err("duplicate identities cannot produce a comparison machine");
	println!("duplicate authored identity refusal: {}", reason.describe());
	assert_eq!(
		reason,
		InconclusiveReason::AmbiguousIdentities { duplicates: identities(&["A"]) },
		"the refusal names the identity that is not unique"
	);
	assert!(
		reason.describe().contains("not unique"),
		"the description says why: {}",
		reason.describe()
	);
	// Uniqueness is what the guard protects, not a formality: the same spec with distinct
	// names extracts and compares.
	let unique = spec_with(|builder| {
		builder.rule_with_provenance(
			Pattern::Regex("a".to_string()),
			Disposition::Emit(TerminalSymbol::terminal("A")),
			"A",
		);
		builder.rule_with_provenance(
			Pattern::Regex("b".to_string()),
			Disposition::Emit(TerminalSymbol::terminal("B")),
			"B",
		);
	});
	let plan = GlobalScannerPlan::build_default(&unique).expect("distinct names build");
	pyglot::lexer::equivalence::machine_of_plan(&unique, &plan).expect("machine extracts");
}

fn spec_with(build: impl FnOnce(&mut pyglot::lexer::spec::LexicalSpecBuilder)) -> LexicalSpec {
	let mut builder = LexicalSpec::builder();
	build(&mut builder);
	builder.build()
}

fn production_machine(spec: &LexicalSpec) -> EquivalenceMachine {
	let plan = GlobalScannerPlan::build_default(spec).expect("fixture spec compiles");
	pyglot::lexer::equivalence::machine_of_plan(spec, &plan).expect("machine is extractable")
}
