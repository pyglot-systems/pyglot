//! Lexical language equivalence: synchronised-product comparison of two
//! recognisers, with shortest distinguishing witnesses.
//!
//! # The capability
//!
//! This module answers one question about two lexical rule sets: **do they accept
//! the same language, rule-for-rule under one authored identity?** When they do
//! not, it produces a *concrete shortest distinguishing input* together with the
//! complete accepting rule set each side reports at that point, so the claim that
//! failed is readable rather than inferred.
//!
//! The capability outlives the migration that motivated it. The migration-specific
//! part — the mechanical conversion of a raw regex spelling into a native
//! [`RegularExpression`] — is confined to [`migration`] and is deleted together
//! with the raw-regex authoring route. Everything else here (the product
//! construction, accepting-rule completeness, dead-state handling, witness
//! reconstruction, the three-way outcome) is grammar-engineering infrastructure:
//! "do these two authored expressions recognise one language, and show me the
//! word that proves they do not" is a question worth asking after the raw route is
//! gone.
//!
//! # Why this module exists inside the crate at all
//!
//! Comparing two *Pyglot* rule sets honestly requires comparing what Pyglot
//! actually recognises. The native-expression lowering route and the compiled
//! automaton are deliberately crate-private: `RegularResolver::lower_rule`
//! (`crate::lexer::regular`, the single native-expression-to-HIR lowering) is reached
//! only from `RecognizerPlan::compile` (`crate::lexer::recognizer`), the plan type is
//! `pub(crate)` with `dfa()` and `start_state()` `pub(crate)`, and `crate::lexer::mod`
//! declares `mod recognizer;` privately while re-exporting only `Limits` from it.
//! An out-of-crate reimplementation therefore cannot reach the recognizer and would
//! have to ship its *own* native lowering — a second authority over what a native
//! expression means, which can drift from the first one silently and would certify
//! the translation against itself instead of against production. The feature gate
//! exists so that one module inside the crate can use production lowering and
//! production's compiled DFA directly ([`machine_of_plan`]) without adding any
//! public surface to the default build.
//!
//! # Complete accepting-rule identity sets, never a Boolean
//!
//! Every comparison point compares the **complete normalised set of accepting
//! authored rule identities**, obtained through the end-of-input transition
//! (`dfa.next_eoi_state`). Two other observations are available at a DFA state and
//! both are rejected as comparison values:
//!
//! - a Boolean "is this a match state?" loses exactly the information the
//!   migration can break — equal-endpoint competition is about *which* rules
//!   accept together, and two rule sets can be Boolean-equivalent while their
//!   accepting sets differ at the same endpoint;
//! - the state's own match set is *delayed by one byte*: the combined anchored DFA
//!   reports a match only after the byte following the lexeme is consumed, so the
//!   set at a state is the accepting set of the word with its last byte removed
//!   (`crate::lexer::plan`'s validation and `crate::lexer::recognizer`'s scan walks
//!   both depend on that). Comparing delayed sets against a word mislocates every
//!   lexeme by one byte.
//!
//! The end-of-input transition is the only observation that is the exact accepting
//! set of the word that reached the state, which is why it is the only observation
//! taken here. Terminal *names* are not used either: several rules may emit one
//! terminal, and the migration preserves rule identity, not terminal identity.
//!
//! # Why the comparison is a synchronised product (negative knowledge)
//!
//! An earlier revision of this oracle traversed each automaton independently, kept
//! one representative word per reached state, and compared the resulting
//! `word -> accepting set` maps, treating a word missing from a map as rejected.
//! That is unsound in two directions at once, and both were reproduced as
//! executable tests (`core/tests/lexical_equivalence.rs`):
//!
//! 1. **False difference.** Two non-minimal variants of one rule set `A = a+`: one
//!    recognises it with a self-loop on its accepting state, the other with a second
//!    accepting state that then loops to itself (`a` reaches the first, `aa` the second).
//!    Both accept exactly `a+`, with the same rule set at every word. Representative
//!    selection on the first variant drops `"aa"`, which reaches the state already
//!    represented by `"a"`, while the second variant keeps `"aa"` as the representative
//!    of its extra state. The maps then differ on a key whose set is non-empty on one
//!    side and *absent* on the other, and absence was read as rejection: a reported
//!    difference between two recognisers of one language.
//! 2. **False equivalence.** One automaton recognises `a+` through an accepting
//!    self-loop; another recognises exactly `a`. With dead states omitted from the
//!    walk, both maps contain `"a"` as the only accepted word and nothing else, so
//!    the comparison reports equivalence. The distinguishing word is `"aa"`, and
//!    it is reachable only by stepping *both* automata from the same word — the
//!    left side stays accepting while the right side falls into its dead state.
//!
//! A missing representative word does not imply rejection, and two recognisers with
//! identical word-for-word behaviour can have different state counts. Both facts are
//! properties of the *representation*, not of the language, so no per-automaton word
//! selection can repair the approach. The product traversal is what makes the comparison
//! sound: a product component `(left_state, right_state)` is visited by one shared
//! input prefix, so an observation compared at that component is an observation of
//! both automata on the same word.
//!
//! A third fact sits beside these two and is *not* an unsoundness; it is recorded here
//! because it is the reason the observation is a rule set rather than a flag. One
//! automaton can reach a single accepting state with both `a` and `b`, its set the union
//! `{A, B}`, while another reaches two accepting states with `{A}` and `{B}`. Every
//! Boolean verdict agrees — both accept `a`, both accept `b` — and the identity sets
//! differ already at `"a"`. A language-only oracle has to call that pair equivalent, and
//! would be blind to exactly the defect a merged fragment endpoint produces, where every
//! valid word still looks accepted while its accepting rule set has been inflated. Under
//! the rule-for-rule contract this engine implements, the pair is different.
//!
//! # Dead states are product components, not short-circuits
//!
//! A state that exists on one side only is still a product component: when one side
//! falls into its dead state and the other does not, that component is where a real
//! difference is observed (counterexample 2 above). Only the component where *both*
//! sides are dead is pruned, and it is pruned because it is provably observation
//! free: from a pair of dead states no continuation can make either side accept, so
//! no accepting set can ever differ there. That is the sole pruning rule, and it is
//! a statement about observations, not about reachability.
//!
//! The extraction has a counterpart trap with the opposite sign, and it was hit: backend
//! states are *not* partitioned into "normal" and "dead", they are partitioned into
//! special (start, match, accelerate, dead, quit) and normal, and a **match state is not a
//! dead end**. Collapsing every special state to the dead component — an obvious-looking
//! first extraction — truncates the language exactly where acceptance is delayed:
//! `AB = /ab?/` reaches a match state on the `b` of `"ab"`, so the truncation reports
//! `"ab"` as rejected and `AB = /a/` compares **equivalent** to `AB = /ab?/`. That is a
//! false equivalence manufactured by the oracle's own representation, which is the failure
//! mode this whole module exists to avoid; the executable control is
//! `tests/lexical_authoring_migration.rs::a_delayed_match_state_is_not_extracted_as_a_dead_end`.
//! Say the asymmetry out loud, because it is why this module's failures are graded the way
//! they are: **a false equivalence is cheap to produce and expensive to notice.** Every
//! shortcut in this design - collapsing a state, skipping a frontier entry, keeping one
//! representative word per state, trusting a cap to be out of range - moves in that
//! direction, and none of them ever raises an error. A false *difference* at least surfaces:
//! someone reads the witness and goes looking. A false *equivalence* surfaces nowhere, and an
//! equivalence-only test suite is structurally blind to it, because every such shortcut adds
//! equivalences while removing none. The discriminating fixtures are therefore all
//! `Different` or `Inconclusive` cases with a concrete witness: a non-ASCII distinguishing
//! word, a one-sided dead state, a delayed match state, a merged fragment exit, a difference
//! deeper than the witness bound. An `Equivalent` fixture is evidence of nothing on its own.
//!
//! Only the dead state collapses. A reachable quit state aborts machine extraction with
//! [`InconclusiveReason::Compilation`], because past a quit state the backend defines no
//! observation to model; the scanner as configured never reaches one, so that branch is
//! covered by a synthetic automaton rather than by a production fixture.
//!
//! # Valid-UTF-8 semantics live inside the product
//!
//! A UTF-8 automaton built from scalar classes has transitions conditioned on
//! continuation bytes, so a word that is not valid UTF-8 can be accepted by one
//! side and rejected by the other at byte positions no scanner can ever reach: Pyglot
//! source is `&str`, so an invalid UTF-8 byte string is not something the production
//! pipeline can present. The instance pinned by
//! `tests/lexical_equivalence.rs::a_byte_only_difference_is_reported_but_never_as_the_authoritative_verdict`
//! is two byte-domain rule sets, `ID = a | 0x80` against `ID = a`, which differ on
//! exactly one byte string, `0x80`. That difference is real, and it is not a scanner
//! difference.
//!
//! It is worth stating what is *not* an instance, because the claim is tempting and
//! was made here once before being measured: raw-regex and native spellings of one
//! scalar class do **not** differ in the byte domain. Both routes lower through the
//! same `regex-syntax` HIR into a UTF-8-conditioned automaton, so for `[a-zA-Z]+` the
//! two byte tables are the same automaton and the byte-level traversal agrees with the
//! scalar one. Byte-domain disagreement needs automaton families whose byte behaviour
//! actually diverges — which is exactly why the domain of every reported count has to
//! travel with the count.
//!
//! The tracker is therefore part of the product state — the component is
//! `(left_state, right_state, utf8_state)` — and observations are taken **only at
//! complete scalar boundaries** (`utf8_state == Complete`), which is what a scanner
//! can observe. Post-hoc filtering of witnesses for UTF-8 validity is *not*
//! sufficient and is not what happens here: without the tracker in the component,
//! the traversal would mark a state visited via a mid-scalar path through one
//! representative byte and would never re-enter it through a valid scalar sequence,
//! so it could miss differences that are observable. Both traversals are reported
//! ([`PairReport`]) and never collapsed: the byte-level traversal is strictly more
//! discriminating in principle and is published as the stronger claim where it
//! disagrees, while the scalar-boundary result is the authoritative one because it is
//! the only one a scanner can confirm.
//!
//! # Three contracts, and the one implication that is true
//!
//! ```text
//! contract 1  raw automaton acceptance equivalence   this module
//!             complete accepting rule-identity sets over the synchronised product,
//!             plus a shortest distinguishing witness. No contexts, no dominance,
//!             no disposition, no terminal identity participates.
//!
//! contract 2  lexical selection equivalence          not this module
//!             the selected (rule, terminal, extent) under real scanner contexts
//!             and the explicit dominance relation. contract 1 does not imply it:
//!             dominance arbitrates equal endpoints, so identical accepting sets
//!             can still be selected differently once contexts participate.
//!
//! contract 3  parser-language equivalence            not this module
//!             which sentences a grammar accepts over emitted terminals. Neither
//!             contract 1 nor contract 2 implies it, and neither is implied by it.
//! ```
//!
//! Keeping these separate in names and types is not hedging about a fuzzy
//! boundary. One precise implication *does* hold and is worth stating: for a fixed
//! grammar, if two lexical routes produce **identical complete token acquisition
//! behaviour under the same policy** — the same token, the same extent, the same
//! failure cause at every committed offset — then deterministic parser execution is
//! identical, because the parser's only input is that acquisition sequence. That is
//! an implication from contract 2's fully strengthened form to contract 3, and it
//! is not an implication from contract 1 to anything. Contract 1 alone says nothing
//! about selection or parsing, and this module never reports otherwise.
//!
//! # Cost
//!
//! The product is bounded by `|L| * |R| * 8` components (8 UTF-8 decoder states)
//! over a 256-byte alphabet, so a 100-state pair is up to 25.6M edges. Every
//! traversal is capped ([`TraversalLimits`]) and **either** cap firing - the product
//! component bound or the witness-length bound - produces
//! [`InconclusiveReason::TraversalLimit`] naming which one, never a weaker claim: an
//! equivalence verdict requires that the frontier drained by itself, with nothing left
//! unexpanded. Measured costs for
//! the in-repository fixtures, including the widest authored classes, are recorded
//! in the commit that introduced each fixture set and reproducible with the command
//! named there.

use std::collections::{HashMap, VecDeque};

use regex_automata::dfa::Automaton;
use regex_automata::dfa::dense;
use regex_automata::util::primitives::StateID;

use crate::lexer::plan::GlobalScannerPlan;
use crate::lexer::spec::{LexicalRule, LexicalRuleId, LexicalSpec};

pub mod migration;

/// Authored lexical rule identity used in a comparison.
///
/// This is authored provenance (the name the author wrote), not backend
/// `PatternID` order and not the emitted terminal: several rules may emit one
/// terminal, and backend coordinates are derived machinery.
pub type RuleIdentity = String;

/// The complete set of authored rule identities accepting at one observation
/// point, ascending and deduplicated.
pub type RuleSet = Vec<RuleIdentity>;

/// Which observation domain a machine's transitions live in.
///
/// Derived from the compiled automaton (`Automaton::is_utf8`), never asserted by
/// the caller. A UTF-8 automaton's language is a set of valid scalar sequences; a
/// byte automaton's may contain sequences that are not valid UTF-8 at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MachineDomain {
	/// Every accepted byte string is a valid UTF-8 scalar sequence.
	Utf8Scalars,
	/// Transitions are raw bytes; accepted byte strings need not be valid UTF-8.
	Bytes,
}

impl MachineDomain {
	/// Stable label for reports.
	pub fn label(self) -> &'static str {
		match self {
			MachineDomain::Utf8Scalars => "utf8-scalar",
			MachineDomain::Bytes => "byte",
		}
	}
}

/// Where a pair of accepting rule sets was observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservationPoint {
	/// End of input: the word is complete and nothing follows it.
	EndOfInput,
	/// A complete scalar boundary inside a longer word.
	ScalarBoundary,
}

/// One side's observation at a comparison point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
	/// Complete accepting authored rule identities, ascending.
	pub rules: RuleSet,
}

impl Observation {
	/// True when no rule accepts here.
	pub fn is_empty(&self) -> bool { self.rules.is_empty() }
}

/// A concrete input on which the two machines disagree, plus what each side
/// reports there.
///
/// The word is shortest by construction: the product walk is breadth-first over
/// single steps and records predecessors, so the first product component at which
/// an observation differs is reached by a shortest distinguishing word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Witness {
	/// The distinguishing input as bytes.
	pub bytes: Vec<u8>,
	/// The same input rendered as text when it is a valid scalar sequence.
	/// Invalid-UTF-8 witnesses exist only in the byte-level comparison.
	pub text: Option<String>,
	/// The observation point the disagreement was found at.
	pub point: ObservationPoint,
	/// Left machine's complete accepting set there.
	pub left: Observation,
	/// Right machine's complete accepting set there.
	pub right: Observation,
}

impl Witness {
	/// Word length in bytes.
	pub fn len(&self) -> usize { self.bytes.len() }

	/// True for a zero-length witness (only reachable through an empty rule).
	pub fn is_empty(&self) -> bool { self.bytes.is_empty() }

	/// Byte string rendered for a report: text when possible, escaped bytes when
	/// the witness is not valid UTF-8.
	pub fn rendered(&self) -> String {
		match &self.text {
			Some(text) => format!("{text:?}"),
			None => format!(
				"<bytes {}>",
				self.bytes.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join(" ")
			),
		}
	}
}

/// Why a comparison did not produce an equivalence verdict.
///
/// Every variant here is a statement about the *comparison*, not about the two
/// languages: an inconclusive result must never be summarised, counted or printed
/// as equivalence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InconclusiveReason {
	/// The two sides do not declare the same authored rule identities in the same
	/// order. Rule-for-rule acceptance equivalence is undefined then, and
	/// comparing anyway would silently compare unrelated rules.
	IdentityMismatch {
		/// Left identities in pattern order.
		left: RuleSet,
		/// Right identities in pattern order.
		right: RuleSet,
	},
	/// One side is a UTF-8 automaton and the other a byte automaton, so the pair
	/// has no single observation domain. A cross-domain verdict would either
	/// invent phantom differences or hide real ones.
	DomainMismatch {
		/// Left domain label.
		left: &'static str,
		/// Right domain label.
		right: &'static str,
	},
	/// A traversal cap fired, so the observation set is partial: components were left
	/// unexpanded and any difference past the bound was never observable.
	TraversalLimit {
		/// Which cap bit.
		cap: TraversalCap,
		/// The configured bound.
		limit: usize,
		/// How far the traversal got: components reached for the product bound, the
		/// witness depth at which expansion stopped for the length bound.
		reached: usize,
	},
	/// One side's authored rule identities are not unique, so rule-for-rule equivalence is
	/// undefined: two rules sharing a name collapse into a single observation and any
	/// difference between them becomes invisible. The authored `.lex` frontend refuses
	/// duplicate rule names; the programmatic builder does not, which is why this is a
	/// checked condition and not an assumed one.
	AmbiguousIdentities {
		/// Identities occurring more than once, ascending.
		duplicates: RuleSet,
	},
	/// One side could not be compiled into a recogniser at all, so there is no
	/// behaviour to compare.
	Compilation(String),
}

impl InconclusiveReason {
	/// One-line description for a report.
	pub fn describe(&self) -> String {
		match self {
			InconclusiveReason::IdentityMismatch { left, right } => {
				format!("rule identities differ: {left:?} vs {right:?}")
			}
			InconclusiveReason::DomainMismatch { left, right } => {
				format!("observation domains differ: {left} vs {right}")
			}
			InconclusiveReason::TraversalLimit { cap, limit, reached } => match cap {
				TraversalCap::ProductStates => {
					format!("traversal capped at {limit} product components ({reached} reached)")
				}
				TraversalCap::WitnessBytes => format!(
					"traversal capped at {limit}-byte witnesses: entries at that depth were left \
					 unexpanded ({reached}-byte bound), so a deeper difference was never observable"
				),
			},
			InconclusiveReason::AmbiguousIdentities { duplicates } => {
				format!("authored rule identities are not unique: {duplicates:?}")
			}
			InconclusiveReason::Compilation(detail) => {
				format!("no compiled recogniser: {detail}")
			}
		}
	}
}

/// Which bound of [`TraversalLimits`] stopped a traversal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraversalCap {
	/// The product-component bound, including the bound on extracted automaton states.
	ProductStates,
	/// The witness-length bound.
	WitnessBytes,
}

impl TraversalCap {
	/// Stable label for a report.
	pub fn label(self) -> &'static str {
		match self {
			TraversalCap::ProductStates => "product-components",
			TraversalCap::WitnessBytes => "witness-bytes",
		}
	}
}

/// The three-way result of one comparison.
///
/// `Equivalent` is reachable **only** from a completed traversal whose observation sets
/// agreed. A traversal that was refused, capped - either the product-component bound or the
/// witness-length bound - or whose domains mismatch is `Inconclusive`, so the absence of a
/// found difference can never become an equivalence claim: a frontier left unexpanded is a
/// recorded cap, not an agreement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
	/// Every comparable observation agreed over a completed traversal.
	Equivalent,
	/// At least one observation differed; the witness is shortest.
	Different(Witness),
	/// No verdict was produced, for the stated reason.
	Inconclusive(InconclusiveReason),
}

impl Outcome {
	/// True only for a completed agreeing traversal.
	pub fn is_equivalent(&self) -> bool { matches!(self, Outcome::Equivalent) }

	/// True only for a found difference.
	pub fn is_different(&self) -> bool { matches!(self, Outcome::Different(_)) }

	/// True only for a refused or partial comparison.
	pub fn is_inconclusive(&self) -> bool { matches!(self, Outcome::Inconclusive(_)) }

	/// One-line description for a report.
	pub fn describe(&self) -> String {
		match self {
			Outcome::Equivalent => "equivalent".to_string(),
			Outcome::Different(witness) => format!(
				"different at {} {}: {} vs {}",
				witness.rendered(),
				match witness.point {
					ObservationPoint::EndOfInput => "end-of-input",
					ObservationPoint::ScalarBoundary => "scalar boundary",
				},
				witness.left.rules.join("+"),
				witness.right.rules.join("+")
			),
			Outcome::Inconclusive(reason) => format!("inconclusive: {}", reason.describe()),
		}
	}
}

/// Both traversals of one machine pair, kept separate because they answer
/// different questions and neither implies the other's verdict.
#[derive(Clone, Debug)]
pub struct PairReport {
	/// Comparison over valid scalar sequences only, with observations taken at
	/// complete scalar boundaries. This is the comparison that corresponds to what
	/// a scanner over `&str` source can observe, and is the authoritative result.
	pub scalar_boundary: Outcome,
	/// Comparison over all byte strings, observations at every byte position. A
	/// difference here that is absent above is real but unobservable in Pyglot
	/// source; equivalence here is the strictly stronger claim.
	pub byte_level: Outcome,
}

impl PairReport {
	/// True only when the authoritative scalar-boundary comparison completed and
	/// agreed. Byte-level results never change this.
	pub fn equivalent(&self) -> bool { self.scalar_boundary.is_equivalent() }
}

/// Bounds on one product traversal.
///
/// These make partial coverage explicit instead of letting an unfinished walk look
/// like a verdict.
#[derive(Clone, Copy, Debug)]
pub struct TraversalLimits {
	/// Maximum product components visited before the comparison is abandoned.
	pub max_product_states: usize,
	/// Maximum witness length in bytes. A component at this depth is not expanded, and
	/// if any component is still queued when the frontier drains the outcome is
	/// `Inconclusive` with [`TraversalCap::WitnessBytes`]: a difference deeper than the
	/// bound is never evidence of equivalence, so there is no silent cliff at this depth.
	pub max_witness_bytes: usize,
}

impl Default for TraversalLimits {
	fn default() -> Self { Self { max_product_states: 2_000_000, max_witness_bytes: 4096 } }
}

/// A comparison-ready deterministic machine with an explicit dead state.
///
/// This is a normalised view of a compiled recogniser: states are renumbered from
/// `1`, state `0` is the explicit dead state, and each state's accepting set is the
/// **end-of-input-resolved** set of authored rule identities. The dead state is a
/// component like any other, with an empty accepting set, which is what lets the
/// product distinguish "rejects" from "never reached".
#[derive(Clone, Debug)]
pub struct EquivalenceMachine {
	/// One greater than the highest real state index; index `0` is dead.
	states: usize,
	/// `state * 256 + byte -> next state`, with `0` for dead.
	step: Vec<u32>,
	/// End-of-input-resolved accepting set per state (dead state: empty).
	accepting: Vec<RuleSet>,
	/// The anchored start state index (never `0`).
	start: u32,
	/// Authored rule identities in pattern order.
	identities: RuleSet,
	/// Observation domain derived from the compiled automaton.
	domain: MachineDomain,
}

impl EquivalenceMachine {
	/// Number of states including the explicit dead state.
	pub fn state_count(&self) -> usize { self.states }

	/// Number of states reachable from the start state over all 256 bytes, dead state
	/// excluded.
	///
	/// A size signal for cost reporting: the traversal cost of one machine is
	/// proportional to its *reachable* states, not to the table length, and the product
	/// traversal is bounded by the product of the two reachable counts times the UTF-8
	/// tracker width. Extraction keeps the full table, so an unreachable tail would be
	/// invisible in [`Self::state_count`] and would make a cost figure misleading.
	pub fn reachable_state_count(&self) -> usize {
		let mut seen = vec![false; self.states];
		let mut queue = vec![self.start];
		seen[usize::try_from(self.start).expect("start state in range")] = true;
		let mut reached = 1usize;
		while let Some(state) = queue.pop() {
			for byte in 0..=u8::MAX {
				let next = self.step(state, byte);
				if next == self.dead_state() {
					continue;
				}
				let slot = &mut seen[usize::try_from(next).expect("successor in range")];
				if !*slot {
					*slot = true;
					reached += 1;
					queue.push(next);
				}
			}
		}
		reached
	}

	/// The anchored start state index.
	pub fn start_state(&self) -> u32 { self.start }

	/// Authored rule identities in pattern order.
	pub fn identities(&self) -> &[RuleIdentity] { &self.identities }

	/// Observation domain.
	pub fn domain(&self) -> MachineDomain { self.domain }

	/// Explicit dead state index.
	pub fn dead_state(&self) -> u32 { 0 }

	/// Successor of `state` on `byte`.
	///
	/// # Panics
	///
	/// If `state` is not a valid state index.
	pub fn step(&self, state: u32, byte: u8) -> u32 {
		self.step[usize::try_from(state).expect("state index in range") * 256 + usize::from(byte)]
	}

	/// End-of-input-resolved accepting set of `state`.
	///
	/// # Panics
	///
	/// If `state` is not a valid state index.
	pub fn accepting(&self, state: u32) -> &RuleSet {
		&self.accepting[usize::try_from(state).expect("state index in range")]
	}

	/// Builds a machine from a state table, for fixtures and hand-built witnesses.
	///
	/// `start` and every `step` target must be `< states`; `accepting[pair.0]` is
	/// the accepting set of state `pair.0` (index `0` is the dead state and its set
	/// must be empty, which is enforced here). `alphabet` bytes are the only ones
	/// with meaningful transitions; every other byte transitions to the dead state.
	pub fn from_table(
		start: u32,
		step: &[(u32, u8, u32)],
		accepting: &[RuleSet],
		identities: &[RuleIdentity],
		domain: MachineDomain,
	) -> Self {
		let states = accepting.len();
		let mut table = vec![0u32; states * 256];
		for &(from, byte, to) in step {
			assert!(
				(1..states).contains(&(from as usize)) && (to as usize) < states,
				"table transition {from} -{byte}-> {to} leaves the state set 1..{states}"
			);
			table[usize::try_from(from).expect("state index in range") * 256 + usize::from(byte)] = to;
		}
		let mut accepting = accepting.to_vec();
		assert!(
			accepting.first().is_none_or(RuleSet::is_empty),
			"the dead state (index 0) must accept nothing"
		);
		if accepting.is_empty() {
			accepting.push(RuleSet::new());
		}
		let states = accepting.len();
		table.resize(states * 256, 0);
		let duplicates = duplicate_identities(identities);
		assert!(
			duplicates.is_empty(),
			"rule identities must be unique to compare rule for rule: {duplicates:?}"
		);
		Self { states, step: table, accepting, start, identities: identities.to_vec(), domain }
	}

	/// Compares against `right` over both observation domains.
	pub fn compare(&self, right: &EquivalenceMachine) -> PairReport {
		self.compare_with(right, &TraversalLimits::default())
	}

	/// Compares against `right` over both observation domains with explicit caps.
	pub fn compare_with(&self, right: &EquivalenceMachine, limits: &TraversalLimits) -> PairReport {
		PairReport {
			scalar_boundary: compare_scalar_boundary(self, right, limits),
			byte_level: compare_byte_level(self, right, limits),
		}
	}
}

/// Builds the equivalence machine of a compiled plan through **production
/// lowering**.
///
/// The machine is extracted from the automaton that the production scanner
/// actually runs on — the same `RecognizerPlan` a `GlobalScanner` walks — so a
/// comparison built from it is a claim about Pyglot's recognizer, not about a
/// reimplementation of it.
///
/// The accepting set of a state is the match set of `dfa.next_eoi_state(state)`,
/// which is the exact accepting set of the word reaching `state`; the state's own
/// delayed match set is deliberately not used. `match_len` and `match_pattern` are
/// read only behind `is_match_state`, because both are documented to panic or produce an
/// incorrect result for a non-match state. Of the backend's special states **only the dead
/// state is collapsed**, into the explicit dead component here: a match state stays a node
/// whose successors are explored, a quit state aborts extraction with
/// [`InconclusiveReason::Compilation`], and start and accelerate states are ordinary
/// transition rows.
///
/// `identities` are the authored rule identities in rule order; use
/// [`authored_identities`] to derive them from the same spec the plan was built
/// from.
pub fn machine_of_plan(
	spec: &LexicalSpec,
	plan: &GlobalScannerPlan,
) -> Result<EquivalenceMachine, InconclusiveReason> {
	let identities = authored_identities(spec);
	let recognizer = plan.recognizer();
	let dfa = recognizer.dfa();
	let pattern_count = dfa.pattern_len();
	if pattern_count != identities.len() {
		return Err(InconclusiveReason::Compilation(format!(
			"{pattern_count} backend patterns for {} authored rules",
			identities.len()
		)));
	}
	// Pattern position -> authored identity, resolved through the plan's own mapping rather
	// than by assuming the order is preserved by the backend. `crate::lexer::plan` resolves the
	// same pattern-to-rule relation for the scanner's own winner selection; that helper is
	// private to its module and takes the crate-internal `RecognizerPlan`, so the walk is
	// repeated here through the public plan accessor. Both walks go through
	// `RecognizerPlan::rule_of_pattern`, which is the single authority: the invariant this
	// module needs is that a pattern's rule is the rule whose authored identity is reported at
	// that endpoint, and any change to that resolution belongs in the recognizer, not in a
	// mirror of it here.
	//
	// The authored identity itself comes from exactly one place, [`rule_identity`], shared
	// with the migration conversion: two independent spellings of the no-provenance fallback
	// would drift apart and present themselves as an identity mismatch.
	let mut positions: HashMap<LexicalRuleId, usize> = HashMap::new();
	for (index, rule) in spec.rules().iter().enumerate() {
		positions.insert(rule.id, index);
	}
	let mut pattern_identity = Vec::with_capacity(pattern_count);
	for pattern in 0..pattern_count {
		let pattern_id = regex_automata::util::primitives::PatternID::new(pattern)
			.map_err(|error| InconclusiveReason::Compilation(format!("pattern id: {error}")))?;
		let rule = recognizer.rule_of_pattern(pattern_id);
		let index = *positions
			.get(&rule)
			.ok_or_else(|| InconclusiveReason::Compilation("pattern maps to an unknown rule".into()))?;
		pattern_identity.push(identities[index].clone());
	}
	machine_of_dfa(&identities, &pattern_identity, dfa, recognizer.start_state())
}

/// Builds an equivalence machine from a compiled bounded anchored dense DFA and
/// its pattern-to-authored-identity mapping.
///
/// The extraction is a pure function of the backend artifact: the production
/// plan ([`machine_of_plan`]) and any other candidate recognition artifact —
/// the experimental scanner bridge's candidate DFA — both observe their DFA
/// through exactly this one routine, so a comparison between two construction
/// routes can never disagree because of two extraction walks. The extraction
/// semantics (delayed-match EOI resolving, dead-state collapsing, match-state
/// retention, quit-state refusal, traversal cap) are documented on
/// [`machine_of_plan`] and are unchanged by this split.
///
/// `identities` are the authored rule identities in rule order (see
/// [`authored_identities`]); `pattern_identity[p]` is the authored identity of
/// the rule that backend pattern `p` recognises, resolved by the caller
/// through the artifact's own pattern-to-rule mapping.
pub(crate) fn machine_of_dfa(
	identities: &[RuleIdentity],
	pattern_identity: &[RuleIdentity],
	dfa: &dense::DFA<Vec<u32>>,
	start_id: StateID,
) -> Result<EquivalenceMachine, InconclusiveReason> {
	// Rule-for-rule equivalence is only meaningful when each observation names one rule.
	// Duplicate authored identities make two rules share a name, and a difference between
	// those two rules then compares equal: an equivalence claim manufactured by the identity
	// mapping rather than by the automata.
	let duplicates = duplicate_identities(identities);
	if !duplicates.is_empty() {
		return Err(InconclusiveReason::AmbiguousIdentities { duplicates });
	}
	if pattern_identity.len() != identities.len() {
		return Err(InconclusiveReason::Compilation(format!(
			"{} pattern identities for {} authored rules",
			pattern_identity.len(),
			identities.len()
		)));
	}
	let mut index_of: HashMap<StateID, u32> = HashMap::new();
	index_of.insert(start_id, 1);
	let mut ids: Vec<StateID> = vec![start_id];
	let mut queue: VecDeque<u32> = VecDeque::new();
	queue.push_back(1);
	let mut transitions: Vec<(u32, u8, u32)> = Vec::new();
	let mut truncated = false;

	while let Some(current) = queue.pop_front() {
		let current_id = ids[usize::try_from(current).expect("state index in range") - 1];
		for byte in 0u8..=255 {
			let next_id = dfa.next_state(current_id, byte);
			// Only the *dead* state collapses to the explicit dead component. A **match
			// state is not a dead end**, and treating every special state as one — the
			// first version of this extraction did — truncates the language and yields
			// false equivalence: acceptance is delayed by one byte, so `AB = /ab?/`
			// reaches a match state on the `b` of `"ab"`, and collapsing it hides that
			// `"ab"` is accepted while leaving `"a"` accepted through the end-of-input
			// transition, which makes `/a/` and `/ab?/` look identical. Match-state rows
			// are genuine transition rows (`AB = /ab+/` loops to its own match state on
			// `b`), so a match state is kept as a node and its successors are explored;
			// what a match state's *own* match set means is deliberately not consulted —
			// whole-word acceptance is taken from the end-of-input successor below.
			if dfa.is_quit_state(next_id) {
				// The scanner configures no quit bytes, so this is unreachable. It is
				// checked rather than assumed because a quit state is a state where the
				// backend *gave up*: no observation past it is defined, so modelling it
				// as dead could invent equivalence. The comparison stops and says why.
				return Err(InconclusiveReason::Compilation(format!(
					"backend DFA reaches a quit state on byte {byte}; the machine has no \
					 defined observation beyond it"
				)));
			}
			if dfa.is_dead_state(next_id) {
				transitions.push((current, byte, 0));
				continue;
			}
			let known = index_of.get(&next_id).copied();
			let next = match known {
				Some(next) => next,
				None => {
					if ids.len() + 1 >= MAX_EXTRACTED_STATES {
						truncated = true;
						continue;
					}
					let next = u32::try_from(ids.len() + 1).expect("state count fits u32");
					index_of.insert(next_id, next);
					ids.push(next_id);
					queue.push_back(next);
					next
				}
			};
			transitions.push((current, byte, next));
		}
	}
	if truncated {
		return Err(InconclusiveReason::TraversalLimit {
			cap: TraversalCap::ProductStates,
			limit: MAX_EXTRACTED_STATES,
			reached: ids.len(),
		});
	}

	// End-of-input-resolved accepting sets, one per real state.
	let mut accepting: Vec<RuleSet> = vec![RuleSet::new(); ids.len() + 1];
	for (offset, state_id) in ids.iter().enumerate() {
		let eoi = dfa.next_eoi_state(*state_id);
		if !dfa.is_match_state(eoi) {
			continue;
		}
		let mut set = RuleSet::new();
		for match_index in 0..dfa.match_len(eoi) {
			let pattern = dfa.match_pattern(eoi, match_index).as_usize();
			set.push(pattern_identity[pattern].clone());
		}
		set.sort();
		set.dedup();
		accepting[offset + 1] = set;
	}

	Ok(EquivalenceMachine::from_table(
		1,
		&transitions,
		&accepting,
		&identities,
		if dfa.is_utf8() { MachineDomain::Utf8Scalars } else { MachineDomain::Bytes },
	))
}

/// Upper bound on automaton states accepted into a comparison machine.
const MAX_EXTRACTED_STATES: usize = 200_000;

/// The authored identity of one rule: the single place this identity is spelled.
///
/// Authored provenance is the identity a migration must preserve. Rules without authored
/// provenance fall back to a debug rendering of the opaque rule id, which is stable within
/// one spec and is explicitly *not* an authored name. This module and the migration
/// conversion both derive identities from here, because two spellings of the same fallback
/// drift apart silently and present themselves as an identity mismatch.
pub fn rule_identity(rule: &LexicalRule) -> RuleIdentity {
	rule.provenance.clone().unwrap_or_else(|| format!("rule-{0:?}", rule.id))
}

/// Authored rule identities in rule order. See [`rule_identity`].
pub fn authored_identities(spec: &LexicalSpec) -> RuleSet {
	spec.rules().iter().map(rule_identity).collect()
}

/// Identities occurring more than once, ascending; empty when they are all unique.
fn duplicate_identities(identities: &[RuleIdentity]) -> RuleSet {
	let mut sorted = identities.to_vec();
	sorted.sort();
	let mut counts: Vec<(&RuleIdentity, usize)> = Vec::new();
	for identity in &sorted {
		if counts.last().is_some_and(|(last, _)| *last == identity) {
			counts.last_mut().expect("checked non-empty").1 += 1;
		} else {
			counts.push((identity, 1));
		}
	}
	counts.into_iter().filter(|(_, count)| *count > 1).map(|(identity, _)| identity.clone()).collect()
}

/// Guard shared by both traversals: identical authored identities and a single
/// observation domain, or no traversal happens at all.
fn preflight(
	left: &EquivalenceMachine,
	right: &EquivalenceMachine,
) -> Result<(), InconclusiveReason> {
	if left.identities != right.identities {
		return Err(InconclusiveReason::IdentityMismatch {
			left: left.identities.clone(),
			right: right.identities.clone(),
		});
	}
	if left.domain != right.domain {
		return Err(InconclusiveReason::DomainMismatch {
			left: left.domain.label(),
			right: right.domain.label(),
		});
	}
	Ok(())
}

/// A visited product component, keyed by `(left, right, utf8_state)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Component {
	left: u32,
	right: u32,
	/// UTF-8 decoder state; always [`UTF8_TRACKER_DISABLED`] for the byte-level
	/// traversal, so the same component type serves both.
	utf8: u8,
}

/// One product edge's effect, recorded to reconstruct a shortest witness.
struct Reached {
	component: Component,
	/// The byte consumed to get here from `predecessor`.
	byte: u8,
	predecessor: usize,
}

/// Compares complete accepting sets over valid scalar sequences, observing only at
/// complete scalar boundaries.
///
/// # Algorithm
///
/// ```text
/// component := (left_state, right_state, utf8_state)
/// start     := (left.start, right.start, Complete)
/// frontier  := breadth-first, one byte per step, so the first differing
///              component reached is at shortest possible word length
/// for each component:
///     skip expansion when both sides are dead   (no observation is possible there)
///     for each of the 256 bytes:
///         utf8' := utf8_step(utf8, byte); invalid continuations are not extended
///         left' := left.step(left, byte); right' := right.step(right, byte)
///         if utf8' is Complete (a scalar boundary, i.e. a real scanner
///            observation point) compare accepting(left') vs accepting(right')
/// ```
///
/// Both automata are stepped by the *same* byte from the *same* component, so the
/// compared observations are of one word. That is the property the
/// representative-word approach lacked, and it is why one-sided dead states are
/// visited rather than skipped.
pub fn compare_scalar_boundary(
	left: &EquivalenceMachine,
	right: &EquivalenceMachine,
	limits: &TraversalLimits,
) -> Outcome {
	match preflight(left, right) {
		Ok(()) => {}
		Err(reason) => return Outcome::Inconclusive(reason),
	}
	let mut visited: HashMap<Component, usize> = HashMap::new();
	let start = Component { left: left.start, right: right.start, utf8: UTF8_COMPLETE };
	visited.insert(start, usize::MAX);
	let mut reached: Vec<Reached> = Vec::new();
	let mut queue: VecDeque<(Component, usize)> = VecDeque::new();
	queue.push_back((start, 0));
	let mut witness_cap_hit = false;

	// The empty word is a scalar boundary: production rejects nullable rules, so
	// this normally compares two empty sets, and a difference here is still a real
	// and shortest possible witness.
	if left.accepting(left.start) != right.accepting(right.start) {
		return Outcome::Different(witness_at(
			left,
			right,
			&reached,
			&visited,
			start,
			ObservationPoint::EndOfInput,
		));
	}

	while let Some((component, depth)) = queue.pop_front() {
		// Sole pruning rule: both sides dead means no continuation can produce an
		// accepting observation on either side.
		if component.left == left.dead_state() && component.right == right.dead_state() {
			continue;
		}
		if depth >= limits.max_witness_bytes {
			// This component still had unexplored continuations. Recording that is the
			// whole difference between a bounded search and a verdict: without it the
			// queue drains, the traversal looks complete, and a difference one byte
			// deeper than the cap is published as equivalence.
			witness_cap_hit = true;
			continue;
		}
		for byte in 0u8..=255 {
			let next_utf8 = utf8_step(component.utf8, byte);
			if next_utf8 == UTF8_INVALID {
				// Not a valid scalar sequence prefix, so no scanner observation can
				// exist along this path. Byte-level comparison covers it separately.
				continue;
			}
			let next = Component {
				left: left.step(component.left, byte),
				right: right.step(component.right, byte),
				utf8: next_utf8,
			};
			if visited.contains_key(&next) {
				continue;
			}
			if visited.len() >= limits.max_product_states {
				return Outcome::Inconclusive(InconclusiveReason::TraversalLimit {
					cap: TraversalCap::ProductStates,
					limit: limits.max_product_states,
					reached: visited.len(),
				});
			}
			reached.push(Reached { component: next, byte, predecessor: visited[&component] });
			let index = reached.len() - 1;
			visited.insert(next, index);
			// Queueing happens **before** the boundary gate. A mid-scalar component is
			// still a component whose successors must be explored, because its
			// continuation bytes are how a multi-byte scalar is consumed; only the
			// *observation* is boundary-gated. Marking it visited without queueing it -
			// what the first version did - left every mid-scalar component unexpanded, so
			// the scalar traversal explored only single-byte words and called two rule
			// sets differing solely on `é` equivalent. The decoder component then
			// protected the keys of visited components while the traversal still missed
			// every scalar-observable word containing a multi-byte scalar.
			queue.push_back((next, depth + 1));
			// Observation only at a complete scalar boundary.
			if next_utf8 != UTF8_COMPLETE {
				continue;
			}
			let left_set = left.accepting(next.left);
			let right_set = right.accepting(next.right);
			if left_set != right_set {
				return Outcome::Different(witness_at(
					left,
					right,
					&reached,
					&visited,
					next,
					ObservationPoint::ScalarBoundary,
				));
			}
		}
	}
	if witness_cap_hit {
		return Outcome::Inconclusive(InconclusiveReason::TraversalLimit {
			cap: TraversalCap::WitnessBytes,
			limit: limits.max_witness_bytes,
			reached: limits.max_witness_bytes,
		});
	}
	Outcome::Equivalent
}

/// Compares complete accepting sets over all byte strings, observing at every byte
/// position.
///
/// This is the strictly stronger claim: it covers inputs no scanner can present.
/// Differences that appear only here are reported as such by [`PairReport`] rather
/// than merged into the authoritative result.
pub fn compare_byte_level(
	left: &EquivalenceMachine,
	right: &EquivalenceMachine,
	limits: &TraversalLimits,
) -> Outcome {
	match preflight(left, right) {
		Ok(()) => {}
		Err(reason) => return Outcome::Inconclusive(reason),
	}
	let mut visited: HashMap<Component, usize> = HashMap::new();
	let start = Component { left: left.start, right: right.start, utf8: UTF8_TRACKER_DISABLED };
	visited.insert(start, usize::MAX);
	let mut reached: Vec<Reached> = Vec::new();
	let mut queue: VecDeque<(Component, usize)> = VecDeque::new();
	queue.push_back((start, 0));
	let mut witness_cap_hit = false;

	if left.accepting(left.start) != right.accepting(right.start) {
		return Outcome::Different(witness_at(
			left,
			right,
			&reached,
			&visited,
			start,
			ObservationPoint::EndOfInput,
		));
	}

	while let Some((component, depth)) = queue.pop_front() {
		if component.left == left.dead_state() && component.right == right.dead_state() {
			continue;
		}
		if depth >= limits.max_witness_bytes {
			// As in the scalar traversal: an unexpanded frontier is a recorded cap.
			witness_cap_hit = true;
			continue;
		}
		for byte in 0u8..=255 {
			let next = Component {
				left: left.step(component.left, byte),
				right: right.step(component.right, byte),
				utf8: UTF8_TRACKER_DISABLED,
			};
			if visited.contains_key(&next) {
				continue;
			}
			if visited.len() >= limits.max_product_states {
				return Outcome::Inconclusive(InconclusiveReason::TraversalLimit {
					cap: TraversalCap::ProductStates,
					limit: limits.max_product_states,
					reached: visited.len(),
				});
			}
			reached.push(Reached { component: next, byte, predecessor: visited[&component] });
			let index = reached.len() - 1;
			visited.insert(next, index);
			let left_set = left.accepting(next.left);
			let right_set = right.accepting(next.right);
			if left_set != right_set {
				return Outcome::Different(witness_at(
					left,
					right,
					&reached,
					&visited,
					next,
					ObservationPoint::EndOfInput,
				));
			}
			// Every newly discovered component is queued. The byte domain has no scalar
			// boundary to wait for, so omitting this leaves the traversal one byte deep and
			// turns every deeper difference into an equivalence - the same failure shape as
			// the mid-scalar gate corrected above, and the reason the byte-level assertions in
			// the discriminating fixtures are not redundant with the scalar ones.
			queue.push_back((next, depth + 1));
		}
	}
	if witness_cap_hit {
		return Outcome::Inconclusive(InconclusiveReason::TraversalLimit {
			cap: TraversalCap::WitnessBytes,
			limit: limits.max_witness_bytes,
			reached: limits.max_witness_bytes,
		});
	}
	Outcome::Equivalent
}

/// Reconstructs the shortest word reaching `component` and pairs it with the two
/// accepting sets at that point.
fn witness_at(
	left: &EquivalenceMachine,
	right: &EquivalenceMachine,
	reached: &[Reached],
	visited: &HashMap<Component, usize>,
	component: Component,
	point: ObservationPoint,
) -> Witness {
	let mut bytes = Vec::new();
	let mut current = component;
	while let Some(&index) = visited.get(&current) {
		if index == usize::MAX {
			break;
		}
		let step = &reached[index];
		bytes.push(step.byte);
		let predecessor = step.predecessor;
		if predecessor == usize::MAX {
			break;
		}
		current = reached[predecessor].component;
	}
	bytes.reverse();
	let text = std::str::from_utf8(&bytes).ok().map(str::to_string);
	Witness {
		bytes,
		text,
		point,
		left: Observation { rules: left.accepting(component.left).clone() },
		right: Observation { rules: right.accepting(component.right).clone() },
	}
}

// ---------------------------------------------------------------------------
// UTF-8 recognition inside the product
// ---------------------------------------------------------------------------
//
// The decoder state is part of the product component so that a mid-scalar byte can
// never stand in for a scalar boundary. Encoding the *sequence* rather than a
// remaining-count keeps the state machine small and lets restricted ranges (the
// surrogate gap and the beyond-U+10FFFF gap) be states instead of predicates.

/// No scalar-boundary tracking (the byte-level traversal).
const UTF8_TRACKER_DISABLED: u8 = u8::MAX;
/// On a complete scalar boundary.
const UTF8_COMPLETE: u8 = 0;
/// One continuation byte expected.
const UTF8_NEED_1: u8 = 1;
/// Two continuation bytes expected, no further restriction.
const UTF8_NEED_2: u8 = 2;
/// Three continuation bytes expected, no further restriction.
const UTF8_NEED_3: u8 = 3;
/// `0xE0` consumed: the next continuation byte must be `0x80..=0x9F` (the overlong
/// exclusion that keeps `U+D800..=U+DFFF` unreachable).
const UTF8_NEED_2_E0: u8 = 4;
/// `0xF0` consumed: the next continuation byte must be `0x90..=0xBF`.
const UTF8_NEED_3_F0: u8 = 5;
/// `0xF4` consumed: the next continuation byte must be `0x80..=0x8F` (the
/// `U+10FFFF` upper bound).
const UTF8_NEED_3_F4: u8 = 6;
/// Not a valid UTF-8 prefix.
const UTF8_INVALID: u8 = 7;

/// Advances the scalar-boundary tracker by one byte.
fn utf8_step(state: u8, byte: u8) -> u8 {
	match state {
		UTF8_COMPLETE => match byte {
			0x00..=0x7F => UTF8_COMPLETE,
			// 0xC0 and 0xC1 are overlong two-byte leads and never valid.
			0xC2..=0xDF => UTF8_NEED_1,
			0xE0 => UTF8_NEED_2_E0,
			0xE1..=0xEC | 0xEE..=0xEF => UTF8_NEED_2,
			0xF0 => UTF8_NEED_3_F0,
			0xF1..=0xF3 => UTF8_NEED_3,
			0xF4 => UTF8_NEED_3_F4,
			_ => UTF8_INVALID,
		},
		UTF8_NEED_1 => {
			if (0x80..=0xBF).contains(&byte) {
				UTF8_COMPLETE
			} else {
				UTF8_INVALID
			}
		}
		UTF8_NEED_2 => {
			if (0x80..=0xBF).contains(&byte) {
				UTF8_NEED_1
			} else {
				UTF8_INVALID
			}
		}
		UTF8_NEED_2_E0 => {
			if (0x80..=0x9F).contains(&byte) {
				UTF8_NEED_1
			} else {
				UTF8_INVALID
			}
		}
		UTF8_NEED_3 => {
			if (0x80..=0xBF).contains(&byte) {
				UTF8_NEED_2
			} else {
				UTF8_INVALID
			}
		}
		UTF8_NEED_3_F0 => {
			if (0x90..=0xBF).contains(&byte) {
				UTF8_NEED_2
			} else {
				UTF8_INVALID
			}
		}
		UTF8_NEED_3_F4 => {
			if (0x80..=0x8F).contains(&byte) {
				UTF8_NEED_2
			} else {
				UTF8_INVALID
			}
		}
		UTF8_INVALID => UTF8_INVALID,
		UTF8_TRACKER_DISABLED => UTF8_TRACKER_DISABLED,
		_ => UTF8_INVALID,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The tracker only reports a boundary after a whole scalar, including the
	/// restricted ranges that keep surrogates and beyond-`U+10FFFF` unreachable.
	#[test]
	fn tracker_reaches_a_boundary_only_on_complete_scalars() {
		let run = |bytes: &[u8]| {
			let mut state = UTF8_COMPLETE;
			for &byte in bytes {
				state = utf8_step(state, byte);
			}
			state
		};
		assert_eq!(run(b"a"), UTF8_COMPLETE);
		assert_eq!(run("é".as_bytes()), UTF8_COMPLETE);
		assert_eq!(run(&[0xC3]), UTF8_NEED_1);
		// Overlong two-byte lead.
		assert_eq!(run(&[0xC0, 0xAF]), UTF8_INVALID);
		// E0 9F is the last allowed continuation for E0 (D800..DFFF excluded).
		assert_eq!(run(&[0xE0, 0x9F, 0x80]), UTF8_COMPLETE);
		assert_eq!(run(&[0xE0, 0xA0, 0x80]), UTF8_INVALID);
		// U+10FFFF is the last scalar.
		assert_eq!(run(&[0xF4, 0x8F, 0xBF, 0xBF]), UTF8_COMPLETE);
		assert_eq!(run(&[0xF4, 0xA0, 0x80, 0x80]), UTF8_INVALID);
		assert_eq!(run(&[0xF5, 0x80, 0x80, 0x80]), UTF8_INVALID);
		// A lone continuation byte is never a prefix.
		assert_eq!(run(&[0x80]), UTF8_INVALID);
	}
}
