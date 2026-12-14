//! Callback semantics of the ordinary role-fold entry, `ParserPlan::fold_with_roles`.
//!
//! The entry composes three existing primitives — `RoleAwareSemanticFold::new`,
//! `ParserPlan::parse_observed` and `RoleAwareSemanticFold::into_value` — on the plan
//! that owns both halves of the pairing, so what needs pinning is the contract the
//! composition inherits plus the one thing it adds (a refusal that costs nothing). Five
//! properties, one test each; the exhaustive provenance enumeration of *absent* role
//! evidence stays with its owner, `role_fold_evidence_absent.rs`, and each documented
//! provenance bullet appears here once, only to show the refusal is free:
//!
//! * a missing capability is refused before the token source or either callback is
//!   touched, so the refusal is observable against a source that counts acquisitions;
//! * a rejected parse commits no value and invalidates an earlier one, while the
//!   callbacks it already ran keep their effects;
//! * children arrive moved, in authored order, with no `Clone` or `Default` bound, and an
//!   optional position whose callee was invoked empty still contributes a child value;
//! * per-owner projection outcomes reach the reducer unchanged, checked against the
//!   plan's own projection API rather than a transcription, and a role-free owner's
//!   `NotDeclared` is not suppressed by its role-bearing sibling;
//! * repeated roles report one ordered binding per bound child, and a zero-arity
//!   reduction reports its own shape — a proven empty binding set, distinct from
//!   `Unavailable`.
//!
//! The last test pins the evidence behind the pairing obligation, not a behaviour to
//! rely on: two grammars differing only in the authored order of two role labels are
//! indistinguishable to every observation a mismatched pairing could compare, which is
//! why the ordinary entry pairs a plan with itself. It asserts the indistinguishability
//! and each plan's own correct answer, and deliberately does **not** pin what feeding
//! one plan's evidence through the other's fold produces — that cross-driven route is
//! permissive by design and is not under contract.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use pyglot::graph::grammar::{
	BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	NodeId, RuleId,
};
use pyglot::graph::symbol::SimpleSymbol;
use pyglot::parser::{ParseFailureKind, ParserPlan, SourceParseEvent, SourceParseObserver};
use pyglot::pilot::token::{TargetSpan, TerminalSymbol};
use pyglot::pilot::types::TokenSource;
use pyglot::pilot::value::{FoldError, RoleAwareSemanticFold};
use pyglot::roles::{RoleChildKind, RoleId, RoleProjectionOutcome};

/// One owner with two distinct roles over two same-kind children: the binding matters,
/// so a role resolved against the wrong child changes the folded value, and the grammar
/// stays small enough that every test here pays one tiny lowering.
const PAIR_SOURCE: &str = "axiom Pair; Pair = @left ITEM @right ITEM; ITEM = \"x\";";

/// An optional callee that can be invoked at zero width: the `@empty` position is still
/// one child of `Root` when the input omits the `a`.
const NULLABLE_SOURCE: &str = "axiom Root; Root = @empty Empty @suffix \"z\"; Empty = \"a\"?;";

/// The same shape with a role on the nullable owner as well, so the empty invocation has
/// to report an outcome of its own instead of borrowing its caller's.
const NULLABLE_ROLLED_SOURCE: &str =
	"axiom Root; Root = @empty Empty @suffix \"z\"; Empty = @inner \"a\"?;";

/// A role with an unbounded lower bound: one role id binds every child, so the binding
/// list's length and order are the observable shape — and the empty input makes the owner
/// itself a zero-arity reduction.
const STAR_SOURCE: &str = "axiom Bag; Bag = @item Item*; Item = \"x\";";

/// Fixed already-tokenized input. These tests are about the fold's callback contract, not
/// about scanning, and a source that supplies no locations additionally pins that an
/// absent span is reported as absent.
struct VecSource {
	tokens: Vec<TerminalSymbol>,
	at: usize,
}

fn tokens(names: &[&str]) -> VecSource {
	VecSource { tokens: names.iter().map(|name| TerminalSymbol::terminal(*name)).collect(), at: 0 }
}

impl TokenSource for VecSource {
	fn peek(&self) -> Option<TerminalSymbol> { self.tokens.get(self.at).cloned() }

	fn bump(&mut self) {
		if self.at < self.tokens.len() {
			self.at += 1;
		}
	}
}

/// A source that counts every acquisition attempt, so a refusal that must not touch the
/// input can be shown not to have touched it. `peek` takes `&self`, hence the shared cell.
struct CountingTokens {
	inner: VecSource,
	acquisitions: Rc<Cell<usize>>,
}

impl TokenSource for CountingTokens {
	fn peek(&self) -> Option<TerminalSymbol> {
		self.acquisitions.set(self.acquisitions.get() + 1);
		self.inner.peek()
	}

	fn bump(&mut self) {
		self.acquisitions.set(self.acquisitions.get() + 1);
		self.inner.bump();
	}
}

/// Move-only child values: no `Clone` and no `Default`, so the fold can only be built by
/// moving each child exactly once.
#[derive(Debug, PartialEq, Eq)]
struct Owned(String);

/// Shared sink for the spans a token callback observed, so the annotation below stays a
/// name rather than a four-level generic.
type SpanLog = Rc<RefCell<Vec<Option<(usize, usize)>>>>;

/// One reduction exactly as its reducer saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SawReduction {
	component: String,
	children: Vec<String>,
	projection: RoleProjectionOutcome,
}

/// Shared sinks for the two callbacks: call counts plus the reduction log. The `FnMut`s
/// must stay `FnMut`-only, so the state travels in `Rc`d cells rather than in `&mut`
/// locals the closures would have to borrow.
struct Recorder {
	token_calls: Rc<Cell<usize>>,
	reductions: Rc<RefCell<Vec<SawReduction>>>,
}

impl Recorder {
	fn new() -> Self {
		Self { token_calls: Rc::new(Cell::new(0)), reductions: Rc::new(RefCell::new(Vec::new())) }
	}

	/// The token callback: counts the call and yields the terminal's own spelling.
	fn token_value(&self) -> impl FnMut(&str, Option<TargetSpan>) -> Owned {
		let calls = Rc::clone(&self.token_calls);
		move |terminal, _span| {
			calls.set(calls.get() + 1);
			Owned(terminal.to_owned())
		}
	}

	/// The reducer: logs the shape, then returns the component's own spelling so the root
	/// value identifies the axiom reduction without any of the children being retained.
	fn reduce(&self) -> impl FnMut(&str, Vec<Owned>, RoleProjectionOutcome) -> Owned {
		let reductions = Rc::clone(&self.reductions);
		move |component, children, projection| {
			let children = children.into_iter().map(|child| child.0).collect::<Vec<_>>();
			reductions.borrow_mut().push(SawReduction {
				component: component.to_owned(),
				children,
				projection,
			});
			Owned(component.to_owned())
		}
	}

	fn seen(&self, component: &str) -> Option<SawReduction> {
		self.reductions.borrow().iter().rev().find(|seen| seen.component == component).cloned()
	}

	fn count(&self) -> usize { self.reductions.borrow().len() }
}

// ---------------------------------------------------------------------------
// 1. A missing capability costs nothing and touches nothing.
// ---------------------------------------------------------------------------

/// The refusal must be observable without any input work: the plan is asked for a role
/// space it never authored, and that answer is complete before a token is acquired or a
/// callback runs. One route per documented provenance bullet is enough here; the
/// route-by-route absence enumeration is owned by `role_fold_evidence_absent.rs`.
#[test]
fn a_missing_projection_is_refused_before_any_token_or_callback() {
	let recognition_only = ParserPlan::build(PAIR_SOURCE).expect("recognition build");
	let programmatic = ParserPlan::from_grammar(pair_graph()).expect("programmatic graph builds");
	let authored = ParserPlan::build_with_roles(PAIR_SOURCE).expect("authored build");
	let reimported = ParserPlan::from_canonical_grammar_bytes(&authored.canonical_grammar_bytes())
		.expect("canonical bytes redecode");

	for (route, plan) in
		[("build", &recognition_only), ("from_grammar", &programmatic), ("reimport", &reimported)]
	{
		let acquisitions = Rc::new(Cell::new(0));
		let mut source =
			CountingTokens { inner: tokens(&["x", "x"]), acquisitions: Rc::clone(&acquisitions) };
		let recorder = Recorder::new();

		let outcome = plan.fold_with_roles(&mut source, recorder.token_value(), recorder.reduce());

		assert_eq!(outcome.err(), Some(FoldError::RolesNotPrepared), "{route} route");
		assert_eq!(acquisitions.get(), 0, "{route} route acquired input before refusing");
		assert_eq!(recorder.token_calls.get(), 0, "{route} route invoked the token callback");
		assert_eq!(recorder.count(), 0, "{route} route invoked the reducer");
	}
}

/// The graph-shaped twin of [`PAIR_SOURCE`] (`S = ITEM ITEM`, `ITEM = "x"`), built with no
/// authored role evidence because a raw programmatic graph carries none: `Pair` becomes
/// `S` and the labels are simply absent rather than empty.
fn pair_graph() -> BasicGrammar {
	let axiom = SimpleSymbol::non_terminal("S");
	let item = SimpleSymbol::non_terminal("ITEM");
	let mut graph = BasicGrammar::new();
	let rule = graph.add_rule(BasicGrammarRule::new(axiom.clone(), node(0, false)).unwrap()).unwrap();
	graph.add_node(rule, node(1, false)).unwrap();
	graph.add_node(rule, node(2, true)).unwrap();
	let item_rule =
		graph.add_rule(BasicGrammarRule::new(item.clone(), node(0, false)).unwrap()).unwrap();
	graph.add_node(item_rule, node(1, true)).unwrap();
	edge(&mut graph, rule, 0, &item, 1);
	edge(&mut graph, rule, 1, &item, 2);
	edge(&mut graph, item_rule, 0, &SimpleSymbol::terminal("x"), 1);
	graph.set_axiom(&axiom).unwrap();
	graph
}

fn node(id: usize, reducible: bool) -> BasicGrammarNode {
	BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
}

fn edge(graph: &mut BasicGrammar, rule: RuleId, from: u32, symbol: &SimpleSymbol, to: u32) {
	let from = GrammarNodeKey::new(rule, NodeId(from));
	let to = GrammarNodeKey::new(rule, NodeId(to));
	graph.add_edge(from, symbol.clone(), to).expect("edge endpoints exist");
}

// ---------------------------------------------------------------------------
// 2. Acceptance commits the value, and only the value.
// ---------------------------------------------------------------------------

/// A reused fold is where "commit" has to be defined: a rejected parse releases this
/// derivation's partial values *and* invalidates a root an earlier parse committed, while
/// the callbacks that rejected parse already ran keep their effects. The same sequence
/// through the ordinary entry shows the entry has no cross-call state to leak: a refused
/// input returns `Err`, an accepted one returns its value, and nothing else is observable.
#[test]
fn a_rejected_parse_commits_no_value_and_keeps_no_stale_one() {
	let plan = ParserPlan::build_with_roles(PAIR_SOURCE).expect("authored build");
	let recorder = Recorder::new();
	let mut fold = RoleAwareSemanticFold::new(&plan, recorder.token_value(), recorder.reduce())
		.expect("this plan authored its roles");

	// A: accepted. The root is committed and its callbacks ran.
	plan.parse_observed(&mut tokens(&["x", "x"]), &mut fold).expect("two items complete Pair");
	assert_eq!(fold.value().map(|value| &value.0), Some(&"Pair".to_string()));
	assert_eq!(recorder.token_calls.get(), 2, "one token callback per read terminal");
	assert_eq!(recorder.count(), 3, "two ITEM reductions and the Pair root");
	let after_a = (recorder.token_calls.get(), recorder.count());

	// B: one token short. Nothing commits, and A's root is gone — even though B's own
	// token callback ran and that effect stays.
	let failure =
		plan.parse_observed(&mut tokens(&["x"]), &mut fold).expect_err("one item is early EOF");
	assert_eq!(failure.kind, ParseFailureKind::EarlyEof);
	assert_eq!(fold.value(), None, "a rejected parse must not leave a value behind");
	assert_eq!(fold.take_value(), None, "the cleared root is not retrievable either");
	assert_eq!(
		recorder.token_calls.get(),
		after_a.0 + 1,
		"the rejected parse did run a token callback"
	);
	assert_eq!(recorder.count(), after_a.1, "an early EOF reduces nothing");

	// B': rejected *after* a reduction happened — the shape where "callbacks ran but
	// nothing committed" is observable instead of trivially true. The third token is
	// rejected at the peek, after one ITEM has already been reduced.
	let failure = plan
		.parse_observed(&mut tokens(&["x", "x", "x"]), &mut fold)
		.expect_err("a third item is rejected");
	assert_eq!(failure.kind, ParseFailureKind::UnexpectedToken);
	assert_eq!(fold.value(), None, "the abandoned derivation's values are released too");
	assert!(
		recorder.count() > after_a.1,
		"the failed parse still reduced a child: {:?}",
		recorder.reductions.borrow()
	);

	// C: accepted again from the cleared state.
	plan
		.parse_observed(&mut tokens(&["x", "x"]), &mut fold)
		.expect("the same input is accepted again");
	assert_eq!(fold.into_value().map(|value| value.0), Some("Pair".to_string()));

	// The ordinary entry over the same inputs: refusal and value, with no residue between
	// calls because each call owns its fold.
	let short = plan.fold_with_roles(
		&mut tokens(&["x"]),
		|terminal, _span| Owned(terminal.to_owned()),
		|component, _children, _projection| Owned(component.to_owned()),
	);
	assert_eq!(short.as_ref().err().map(error_kind), Some(ParseFailureKind::EarlyEof));
	let accepted = plan.fold_with_roles(
		&mut tokens(&["x", "x"]),
		|terminal, _span| Owned(terminal.to_owned()),
		|component, _children, _projection| Owned(component.to_owned()),
	);
	assert_eq!(accepted.map(|value| value.0), Ok("Pair".to_string()));
}

/// The parse failure inside a fold refusal, for kind-level assertion without unwrapping
/// the taxonomy.
fn error_kind(error: &FoldError) -> ParseFailureKind {
	match error {
		FoldError::RolesNotPrepared => panic!("the plan authored its roles"),
		FoldError::Parse(failure) => failure.kind.clone(),
	}
}

// ---------------------------------------------------------------------------
// 3. Child values are moved, ordered, and complete at optional positions.
// ---------------------------------------------------------------------------

#[test]
fn children_arrive_moved_in_order_and_empty_callees_still_contribute() {
	let plan = ParserPlan::build_with_roles(NULLABLE_SOURCE).expect("authored build");
	let schema = plan.authored_roles().expect("the role route embeds the projection");
	let empty = schema.role("Root", "empty").expect("@empty is authored").id();
	let suffix = schema.role("Root", "suffix").expect("@suffix is authored").id();
	let spans: SpanLog = Rc::new(RefCell::new(Vec::new()));
	let spans_for_closure = Rc::clone(&spans);
	let reductions: Rc<RefCell<Vec<SawReduction>>> = Rc::new(RefCell::new(Vec::new()));
	let reductions_for_closure = Rc::clone(&reductions);

	let root = plan
		.fold_with_roles(
			&mut tokens(&["z"]),
			|terminal, span| {
				spans_for_closure.borrow_mut().push(span.map(|span| (span.start, span.end)));
				Owned(terminal.to_owned())
			},
			|component, children, projection| {
				let children = children.into_iter().map(|child| child.0).collect::<Vec<_>>();
				reductions_for_closure.borrow_mut().push(SawReduction {
					component: component.to_owned(),
					children: children.clone(),
					projection: projection.clone(),
				});
				Owned(component.to_owned())
			},
		)
		.expect("a bare z is accepted: Empty is invoked at zero width");
	assert_eq!(root.0, "Root", "the root value is the axiom reduction's value");

	let seen = reductions.borrow();
	let root_seen = seen.iter().rev().find(|seen| seen.component == "Root").expect("Root reduced");
	let empty_seen = seen.iter().find(|seen| seen.component == "Empty").expect("Empty reduced");
	// The optional position contributes a child even though its callee consumed nothing:
	// the empty invocation is a real zero-arity reduction whose value sits in the list.
	assert_eq!(root_seen.children.len(), 2, "an empty callee invocation is still one child");
	assert_eq!(empty_seen.children, Vec::<String>::new(), "the empty invocation is zero-arity");
	let RoleProjectionOutcome::Available(bindings) = &root_seen.projection else {
		panic!("this plan authored the Root roles: {:?}", root_seen.projection);
	};
	let child_of = |role: RoleId| {
		bindings
			.iter()
			.find(|binding| binding.role_id() == role)
			.unwrap_or_else(|| panic!("no binding for role {role:?}"))
			.child_index()
	};
	// The authored order puts the empty callee first, and its value — not a placeholder —
	// is what sits at that index.
	assert_eq!(child_of(empty), 0);
	assert_eq!(child_of(suffix), 1);
	assert_eq!(root_seen.children[child_of(empty)], "Empty");
	assert_eq!(root_seen.children[child_of(suffix)], "z");

	// A source that supplies no locations yields absent spans: never fabricated into
	// coordinates, and the child order above is unaffected by their absence.
	assert_eq!(spans.borrow().as_slice(), &[None]);
}

// ---------------------------------------------------------------------------
// 4. Per-owner projection outcomes reach the reducer unchanged.
// ---------------------------------------------------------------------------

/// The reducer's third argument is the plan's own projection replayed for *that* owner:
/// one owner's `NotDeclared` must not be replaced by its sibling's bindings, and an empty
/// binding set on a role-bearing owner must not be reported as missing evidence. The
/// expected values come from `RoleProjectionPlan::project` itself, so the pin is against
/// the projection API and not against a transcription of what the fold should do.
#[test]
fn per_owner_projection_outcomes_reach_the_reducer_unchanged() {
	let plan = ParserPlan::build_with_roles(NULLABLE_ROLLED_SOURCE).expect("authored build");
	let recorder = Recorder::new();
	plan
		.fold_with_roles(&mut tokens(&["a", "z"]), recorder.token_value(), recorder.reduce())
		.expect("a z after an a is accepted");

	let projection = plan.authored_roles().expect("authored projection");
	for (component, child_kinds) in [
		("Empty", vec![RoleChildKind::terminal("a")]),
		("Root", vec![RoleChildKind::component("Empty"), RoleChildKind::terminal("z")]),
	] {
		let reported = recorder.seen(component).unwrap_or_else(|| panic!("{component} reduced"));
		assert_eq!(
			reported.projection,
			projection.project(component, &child_kinds),
			"{component} outcome differs from the plan's own projection"
		);
		assert_ne!(
			reported.projection,
			RoleProjectionOutcome::Unavailable,
			"{component} has publishable evidence on this input"
		);
	}
	let empty = recorder.seen("Empty").expect("Empty reduced");
	assert!(
		matches!(&empty.projection, RoleProjectionOutcome::Available(bindings)
			if bindings.len() == 1 && bindings[0].child_index() == 0),
		"the nullable owner reports its own role binding: {:?}",
		empty.projection
	);

	// A role-free owner keeps its own `NotDeclared` in the very parse where its caller
	// reports bindings: nothing is suppressed and nothing is inferred from the sibling, so
	// the reducer — not the fold — decides what an outcome means for one owner.
	let pair = ParserPlan::build_with_roles(PAIR_SOURCE).expect("authored build");
	let recorder = Recorder::new();
	pair
		.fold_with_roles(&mut tokens(&["x", "x"]), recorder.token_value(), recorder.reduce())
		.expect("two items complete Pair");
	let item = recorder.seen("ITEM").expect("ITEM reduced");
	assert_eq!(
		item.projection,
		RoleProjectionOutcome::NotDeclared,
		"a role-free owner says so itself"
	);
	let pair = recorder.seen("Pair").expect("Pair reduced");
	assert!(
		matches!(&pair.projection, RoleProjectionOutcome::Available(bindings) if bindings.len() == 2),
		"the role-bearing owner keeps its bindings: {:?}",
		pair.projection
	);
}

// ---------------------------------------------------------------------------
// 5. Repeated roles and zero-arity owners report their own shapes.
// ---------------------------------------------------------------------------

#[test]
fn repeated_roles_are_ordered_and_zero_arity_stays_distinct_from_unknown() {
	let plan = ParserPlan::build_with_roles(STAR_SOURCE).expect("authored build");
	let item = plan
		.authored_roles()
		.expect("authored projection")
		.role("Bag", "item")
		.expect("@item is authored")
		.id();

	// Repeated role: one binding per bound child, in child order, all under one role id.
	let recorder = Recorder::new();
	plan
		.fold_with_roles(&mut tokens(&["x", "x", "x"]), recorder.token_value(), recorder.reduce())
		.expect("three items are accepted");
	let bindings = match recorder.seen("Bag").expect("Bag reduced").projection {
		RoleProjectionOutcome::Available(bindings) => bindings,
		other => panic!("the starred owner has publishable evidence: {other:?}"),
	};
	let pairs = bindings
		.iter()
		.map(|binding| (binding.role_id().index(), binding.child_index()))
		.collect::<Vec<_>>();
	assert_eq!(
		pairs,
		vec![(item.index(), 0), (item.index(), 1), (item.index(), 2)],
		"bindings follow child order under one repeated role"
	);

	// Zero arity: the same owner reduced at zero width reports a *proven* empty
	// projection, which is a different fact from `Unavailable` (no publishable evidence)
	// and from `NotDeclared` (the owner declares no roles at all).
	let recorder = Recorder::new();
	plan
		.fold_with_roles(&mut tokens(&[]), recorder.token_value(), recorder.reduce())
		.expect("the empty input is accepted by the starred owner");
	let bag = recorder.seen("Bag").expect("Bag reduced");
	assert!(bag.children.is_empty(), "the empty bag has no child values");
	assert_eq!(bag.projection, RoleProjectionOutcome::Available(Vec::new()));
	assert_ne!(bag.projection, RoleProjectionOutcome::Unavailable);
	assert_ne!(bag.projection, RoleProjectionOutcome::NotDeclared);
}

// ---------------------------------------------------------------------------
// 6. Why the ordinary entry pairs the plan with itself.
// ---------------------------------------------------------------------------

/// The two grammars differ only in which authored position each role label sits at. Every
/// fact a fold could compare across a mismatched pairing is equal — recognition bytes,
/// artifact bytes, the whole source-event stream — so a fold fed another plan's evidence
/// has nothing available to notice. What each plan answers about its *own* parse differs,
/// and that is the answer the ordinary entry is guaranteed to give.
#[test]
fn authored_role_order_is_invisible_to_everything_a_mismatch_could_reveal() {
	let left_first = ParserPlan::build_with_roles("axiom Pair; Pair = @left \"x\" @right \"x\";")
		.expect("authored build");
	let right_first = ParserPlan::build_with_roles("axiom Pair; Pair = @right \"x\" @left \"x\";")
		.expect("authored build");

	assert_eq!(
		left_first.canonical_grammar_bytes(),
		right_first.canonical_grammar_bytes(),
		"authored labels contribute nothing to the canonical grammar"
	);
	assert_eq!(
		left_first.artifact_bytes(),
		right_first.artifact_bytes(),
		"and nothing to the executable artifact either"
	);

	let mut left_events = EventLog::default();
	let mut right_events = EventLog::default();
	left_first.parse_observed(&mut tokens(&["x", "x"]), &mut left_events).expect("accepted");
	right_first.parse_observed(&mut tokens(&["x", "x"]), &mut right_events).expect("accepted");
	assert_eq!(left_events.0, right_events.0, "the event streams are indistinguishable");
	assert!(left_events.0.contains(&"Pair/2".to_string()), "both report one arity-2 reduction");

	// Each plan folds its own parse into its own authored answer. Token values are numbered
	// by arrival, so a binding resolved against the wrong authored order changes the value:
	// `1:2` and `2:1` are the two correct answers, one per plan.
	assert_eq!(fold_role_order(&left_first), "1:2");
	assert_eq!(fold_role_order(&right_first), "2:1");
}

/// Folds one plan's own parse and returns the `left:right` child values.
fn fold_role_order(plan: &ParserPlan) -> String {
	let schema = plan.authored_roles().expect("authored projection");
	let left = schema.role("Pair", "left").expect("@left is authored").id();
	let right = schema.role("Pair", "right").expect("@right is authored").id();
	let mut arrival = 0usize;
	let mut source = tokens(&["x", "x"]);
	plan
		.fold_with_roles(
			&mut source,
			|_terminal, _span| {
				arrival += 1;
				arrival.to_string()
			},
			|_component, children, projection| {
				let RoleProjectionOutcome::Available(bindings) = projection else {
					panic!("both plans authored both roles: {projection:?}");
				};
				let child_of = |role: RoleId| {
					bindings
						.iter()
						.find(|binding| binding.role_id() == role)
						.unwrap_or_else(|| panic!("no binding for role {role:?}"))
						.child_index()
				};
				format!("{}:{}", children[child_of(left)], children[child_of(right)])
			},
		)
		.expect("the input is accepted")
}

/// The comparison subject: the source-event stream a fold or any other consumer sees.
#[derive(Default, Debug, PartialEq, Eq)]
struct EventLog(Vec<String>);

impl SourceParseObserver for EventLog {
	fn on_event(&mut self, event: SourceParseEvent<'_>) {
		self.0.push(match event {
			SourceParseEvent::TerminalRead { terminal, span } => {
				format!(
					"terminal:{terminal}:{}",
					span.map_or("no-span".to_string(), |span| format!("{}..{}", span.start, span.end))
				)
			}
			SourceParseEvent::ComponentReduced { component, arity } => {
				format!("{component}/{arity}")
			}
			SourceParseEvent::Accepted => "accepted".to_string(),
			SourceParseEvent::Failed { kind } => format!("failed:{kind:?}"),
		});
	}
}
