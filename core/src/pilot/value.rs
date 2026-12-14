//! Consumer-side semantic fold over derivation [`ParseEvent`]s.
//!
//! This is the semantic-value mechanism: a caller supplies a `token_value`
//! (how to turn a read terminal into a value) and a `reduce` (how to combine a
//! production's child values into one), and [`SemanticFold`] reconstructs the
//! root value bottom-up from the derivation-level event stream:
//!
//! - `TerminalRead` -> push `token_value(terminal, span)`
//! - `ProductionReduced{arity}` -> pop `arity` children, push `reduce(node, children)`
//! - `Accepted` -> the root value is the top of the value stack
//! - `Failed` -> no value
//!
//! The direct [`SemanticFold`] reads only engine-agnostic `ParseEvent`s and never
//! mechanism events, so it is independent of the ELR runtime. Those lower-level
//! reductions carry a grammar node and arity, not the complete authored child-kind
//! path required to assign grammar roles; this fold therefore remains role-agnostic.
//! [`RoleAwareSemanticFold`] is a separate opt-in source-observer path that has the
//! source-facing immediate child kinds and replays the role projection carried by
//! the parser plan it was built from, without forcing structural-tree
//! materialization.
//!
//! The ordinary way to fold authored roles is [`ParserPlan::fold_with_roles`], which
//! composes these primitives on the plan that owns both halves of the pairing: its
//! own authored projection and its own parse. [`RoleAwareSemanticFold`] stays public
//! as the source observer behind that entry, because driving it directly is
//! independently useful — a consumer that owns its observation pipeline, or that
//! attaches the fold to a parse performed elsewhere, has no need for the
//! convenience entry and inherits the pairing obligation the type documents.

use std::boxed::Box;

use crate::graph::symbol::SimpleSymbol;
use crate::parser::{ParseFailure, ParserPlan, SourceParseEvent, SourceParseObserver};
use crate::pilot::token::TargetSpan;
use crate::pilot::types::{ItemKey, ParseEvent, ParseObserver, TokenSource};
use crate::roles::{RoleChildKind, RoleProjectionOutcome};

type TokenValue<'a, V> = Box<dyn FnMut(&SimpleSymbol, Option<TargetSpan>) -> V + 'a>;
type Reduce<'a, V> = Box<dyn FnMut(ItemKey, Vec<V>) -> V + 'a>;

/// Bottom-up semantic fold over [`ParseEvent`].
///
/// Generic over the value type `V` and over the caller's borrow lifetime (`'a`)
/// so a `token_value` closure may borrow the target source buffer to slice a
/// lexeme by span without copying.
pub struct SemanticFold<'a, V> {
	stack: Vec<V>,
	token_value: TokenValue<'a, V>,
	reduce: Reduce<'a, V>,
	result: Option<V>,
}

impl<'a, V> SemanticFold<'a, V> {
	/// Constructs a fold with the caller's token-value and reduce functions.
	pub fn new(
		token_value: impl FnMut(&SimpleSymbol, Option<TargetSpan>) -> V + 'a,
		reduce: impl FnMut(ItemKey, Vec<V>) -> V + 'a,
	) -> Self {
		Self {
			stack: Vec::new(),
			token_value: Box::new(token_value),
			reduce: Box::new(reduce),
			result: None,
		}
	}

	/// The root semantic value produced at `Accepted`, if the parse succeeded.
	pub fn value(&self) -> Option<&V> { self.result.as_ref() }

	/// Moves the accepted root value out of a reusable fold.
	pub fn take_value(&mut self) -> Option<V> { self.result.take() }

	/// Consumes the fold and returns its accepted root value.
	pub fn into_value(self) -> Option<V> { self.result }
}

/// Bottom-up semantic fold that exposes authored role bindings without building a tree.
///
/// This is an independently opt-in source-event path: the caller supplies the
/// token-value conversion and a reducer that receives the original child values
/// plus role-to-child-index bindings. The value type is moved, never cloned; a
/// consumer can therefore fold non-`Clone` values and borrow them by role while
/// computing the parent's result. `Unavailable` remains distinct from `NotDeclared`
/// and from an accepted optional role with no bindings. A nullable callee invoked at
/// an empty position is still one child: its own reduction has arity zero and
/// contributes one child value to its caller.
///
/// [`ParserPlan::fold_with_roles`] is the ordinary route: it builds this fold from a
/// plan and immediately drives it with that same plan's parse. Constructing and
/// driving the fold by hand is the advanced route, and it is where the plan-pairing
/// obligation described by [`Self::new`] has to be maintained by the caller.
pub struct RoleAwareSemanticFold<'plan, 'value, V> {
	role_projection: &'plan crate::roles::RoleProjectionPlan,
	stack: Vec<RoleFoldValue<V>>,
	token_value: Box<dyn FnMut(&str, Option<TargetSpan>) -> V + 'value>,
	reduce: Box<dyn FnMut(&str, Vec<V>, RoleProjectionOutcome) -> V + 'value>,
	result: Option<V>,
}

struct RoleFoldValue<V> {
	kind: RoleChildKind,
	value: V,
}

impl<'plan, 'value, V> RoleAwareSemanticFold<'plan, 'value, V> {
	/// Construct a fold whose role projection is the one carried by `parser`.
	///
	/// Returns `None` when the plan carries no authored role projection at all: a
	/// recognition-only build, a plan built from a programmatic graph, or one
	/// reimported from a canonical grammar artifact. That is the absent-capability
	/// case, kept distinct — as everywhere else in the role API — from an owner
	/// that declares no matching role: with no projection there is nothing to
	/// replay, and a fold would have to invent one.
	///
	/// The pairing is by construction and not by enforcement. The fold reads role
	/// evidence from the plan taken here, while the observer interface lets a caller
	/// drive it through a parse performed by any parser plan, so nothing in this type
	/// notices being fed observations from a different grammar. Driving a fold from a
	/// plan other than `parser` mixes two unrelated role spaces and stays the
	/// caller's invariant to maintain; the fold neither checks it nor can recover
	/// once it is broken. [`ParserPlan::fold_with_roles`] is the route where that
	/// invariant cannot be broken, because one plan supplies both halves.
	///
	/// The counterexample that makes this a real obligation and not a formality:
	/// `Pair = @left "x" @right "x"` and `Pair = @right "x" @left "x"` compile to
	/// identical recognition products — equal canonical grammar bytes and equal
	/// artifact bytes — and emit an identical source-event stream for the input `x x`
	/// (`TerminalRead "x"`, `TerminalRead "x"`, `ComponentReduced Pair` with arity 2,
	/// `Accepted`), because authored role annotations contribute nothing that
	/// recognition reports. Feed a fold built from the first plan a parse run by the
	/// second and, with the token values numbered `1, 2` by arrival order, the reducer
	/// reads `left = 1`; the authored answer for the plan that actually parsed is
	/// `left = 2`. No digest, node coordinate, arity or schema comparison can catch
	/// the mix: the two plans have the same recognition identity, the same ordered
	/// child kinds, and the same set of owner/label pairs replayed by isomorphic
	/// programs. The one distinguishing fact is the authored position at which each
	/// label was written, and the event stream carries authored position nowhere.
	pub fn new(
		parser: &'plan ParserPlan,
		token_value: impl FnMut(&str, Option<TargetSpan>) -> V + 'value,
		reduce: impl FnMut(&str, Vec<V>, RoleProjectionOutcome) -> V + 'value,
	) -> Option<Self> {
		let role_projection = parser.authored_roles()?;
		Some(Self {
			role_projection,
			stack: Vec::new(),
			token_value: Box::new(token_value),
			reduce: Box::new(reduce),
			result: None,
		})
	}

	/// The accepted root value, if this fold observed a successful parse.
	pub fn value(&self) -> Option<&V> { self.result.as_ref() }

	/// Moves the accepted root value out of a reusable fold.
	pub fn take_value(&mut self) -> Option<V> { self.result.take() }

	/// Consumes the fold and returns its accepted root value.
	pub fn into_value(self) -> Option<V> { self.result }
}

impl<V> SourceParseObserver for RoleAwareSemanticFold<'_, '_, V> {
	fn on_event(&mut self, event: SourceParseEvent<'_>) {
		match event {
			SourceParseEvent::TerminalRead { terminal, span } => {
				let value = (self.token_value)(terminal, span);
				self.stack.push(RoleFoldValue { kind: RoleChildKind::terminal(terminal), value });
			}
			SourceParseEvent::ComponentReduced { component, arity } => {
				assert!(arity <= self.stack.len(), "reduction arity exceeds the role-fold value stack");
				let split = self.stack.len() - arity;
				let children = self.stack.split_off(split);
				// Role replay sees child kinds and positions only. It borrows no
				// semantic value, so each non-Clone value can be moved exactly once
				// into the caller's reducer after the source projection is complete.
				let child_kinds = children.iter().map(|child| child.kind.clone()).collect::<Vec<_>>();
				let role_bindings = self.role_projection.project(component, &child_kinds);
				let child_values = children.into_iter().map(|child| child.value).collect();
				let value = (self.reduce)(component, child_values, role_bindings);
				self.stack.push(RoleFoldValue { kind: RoleChildKind::component(component), value });
			}
			SourceParseEvent::Accepted => {
				assert_eq!(self.stack.len(), 1, "accepted derivation must have exactly one root value");
				self.result = self.stack.pop().map(|root| root.value);
			}
			SourceParseEvent::Failed { .. } => {
				// A rejected parse commits nothing: this derivation's partial values
				// are released and any root from an earlier parse is invalidated, so
				// a reused fold cannot hand back a stale value after a failure. The
				// inverse direction is not the fold's job — callbacks already invoked
				// for this abandoned derivation keep whatever external effects they
				// had, which is why a reducer contributes only through its return
				// value (see [`ParserPlan::fold_with_roles`]).
				self.stack.clear();
				self.result = None;
			}
		}
	}
}

/// Why one [`ParserPlan::fold_with_roles`] call produced no value.
///
/// The two variants are the two genuinely distinct refusals of that entry and stay
/// distinguishable: the first is a property of the plan — no authored role
/// projection was ever prepared — reported before the token source or either
/// callback is touched; the second is a property of the input and carries the plan's
/// own typed parse failure. A consumer's own failure inside a callback is not part
/// of this taxonomy: callbacks are infallible, so it travels inside the folded value
/// with the parse accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FoldError {
	/// The plan carries no authored role projection, so a reducer would have no role
	/// space to read. Same provenance enumeration as [`RoleAwareSemanticFold::new`]:
	/// a recognition-only build, a plan built from a programmatic graph, or one
	/// reimported from a grammar or artifact encoding. This is the absent-capability
	/// case and stays distinct from owners that declare no roles at all: such a plan
	/// folds normally and hands every reducer [`RoleProjectionOutcome::NotDeclared`].
	RolesNotPrepared,
	/// The parse was rejected, so no root value exists. The payload is exactly what
	/// [`ParserPlan::parse_observed`] reports for that token source. The fold's
	/// callbacks may already have been invoked for the terminals and reductions of
	/// the abandoned derivation.
	Parse(ParseFailure),
}

/// The ordinary composition of the fold primitives on the plan that owns both halves
/// of the pairing.
///
/// This is a separate `impl` block in the fold's own module rather than in the
/// parser boundary: the composition is defined entirely by what this module already
/// provides, and keeping it here puts the callback contract, the failure semantics
/// and the pairing argument next to the fold they describe.
impl ParserPlan {
	/// Folds one token source into a semantic value with this plan's own authored
	/// role projection.
	///
	/// This is the ordinary composition of the primitives the parser boundary and
	/// this module already expose — [`RoleAwareSemanticFold::new`],
	/// [`ParserPlan::parse_observed`] and [`RoleAwareSemanticFold::into_value`] —
	/// with the pairing performed by construction: `self` supplies both the
	/// projection the reducer reads and the derivation that drives it, so the
	/// cross-plan mismatch [`RoleAwareSemanticFold::new`] documents cannot be formed
	/// on this route. The parse result is checked before the root value is exposed,
	/// which is why this entry answers `Result` while the primitives it composes
	/// answer `Option`.
	///
	/// **Capability.** A plan carrying no authored projection returns
	/// [`FoldError::RolesNotPrepared`] before `tokens` is touched and before either
	/// callback runs, so a refusal is observable against a source that counts
	/// acquisitions and costs nothing beyond the check. Branch on
	/// [`ParserPlan::authored_roles`] up front when the caller needs to; a plan that
	/// carries the projection while its owners declare no roles folds normally and
	/// passes [`RoleProjectionOutcome::NotDeclared`] to every reducer.
	///
	/// **What a failure leaves behind.** Acceptance commits the root value and
	/// nothing else. A rejected parse commits nothing — the fold's partial stack and
	/// any earlier root are cleared, and the result is
	/// `Err(FoldError::Parse(failure))` — but the callbacks are not undone: whichever
	/// terminals and reductions of the abandoned derivation were delivered before the
	/// failure keep their effects, and how many that is depends on where the parse
	/// stopped. A reducer therefore contributes through its return value, not by
	/// publishing into shared state. Callbacks are infallible by design, so a
	/// consumer whose own reduce step can fail carries that error inside `V` (or a
	/// captured cell) and inspects it after the call: a parse failure arrives as
	/// `Err`, a consumer failure as `Ok` with the parse accepted, and the two never
	/// share a channel.
	///
	/// **No third error case.** The executor emits `Accepted` exactly when it
	/// accepts, and the fold turns that event into exactly one root value or fails on
	/// the arity invariant, so an accepted parse always yields a root. A typed
	/// "accepted but valueless" variant would be unreachable and is deliberately
	/// absent from this taxonomy.
	///
	/// **Callback contract.** Identical to [`RoleAwareSemanticFold`]: `token_value`
	/// runs once per read terminal, in derivation order, with the authored terminal
	/// name and the optional target span the token source supplied — `None` is never
	/// fabricated into a coordinate; `reduce` runs once per completed authored
	/// component with its children in authored order, moved, so `V` needs no `Clone`
	/// or `Default`, plus that owner's [`RoleProjectionOutcome`]. A nullable callee
	/// invoked at an empty position is still one child: its own reduction has arity
	/// zero, contributes one child value, and reports the outcome its authored
	/// position supports — a proven empty binding set is `Available([])`, kept
	/// distinct from the `Unavailable` of a projection that could not be published.
	/// Repeated roles report one binding per bound child, in child order.
	///
	/// ```
	/// use pyglot::pilot::vec_token_source::VecTokenSource;
	/// use pyglot::parser::ParserPlan;
	/// use pyglot::pilot::token::TerminalSymbol;
	/// use pyglot::roles::RoleProjectionOutcome;
	///
	/// let plan =
	///     ParserPlan::build_with_roles("axiom Pair; Pair = @left ITEM @right ITEM; ITEM = \"x\";")
	///         .expect("authored grammar compiles");
	/// let schema = plan.authored_roles().expect("the role route embeds the projection");
	/// let left = schema.role("Pair", "left").expect("left is authored").id();
	/// // The two children are the same component and the same terminal, so the token
	/// // callback stamps arrival order into the value: without it both children carry
	/// // `"x"` and a binding resolved to the wrong child would go unnoticed.
	/// let mut arrival = 0usize;
	/// let mut tokens =
	///     VecTokenSource::new(vec![TerminalSymbol::terminal("x"), TerminalSymbol::terminal("x")]);
	/// let folded = plan
	///     .fold_with_roles(
	///         &mut tokens,
	///         |terminal, _span| {
	///             arrival += 1;
	///             format!("{terminal}{arrival}")
	///         },
	///         |component, children, projection| {
	///             if component != "Pair" {
	///                 return children.into_iter().next().expect("ITEM has one child");
	///             }
	///             let RoleProjectionOutcome::Available(bindings) = projection else {
	///                 unreachable!("this plan authored the Pair roles")
	///             };
	///             let left_child = bindings
	///                 .iter()
	///                 .find(|binding| binding.role_id() == left)
	///                 .expect("left binds a child")
	///                 .child_index();
	///             format!("{}/{}", children[left_child], children.len())
	///         },
	///     )
	///     .expect("the input is accepted");
	/// assert_eq!(folded, "x1/2");
	/// ```
	pub fn fold_with_roles<'v, V>(
		&self,
		tokens: &mut dyn TokenSource,
		token_value: impl FnMut(&str, Option<TargetSpan>) -> V + 'v,
		reduce: impl FnMut(&str, Vec<V>, RoleProjectionOutcome) -> V + 'v,
	) -> Result<V, FoldError> {
		// The order is the contract: the capability check reads only the plan, so a
		// refusal acquires no token and invokes neither callback, and no caller work
		// is spent on a plan that can never report a role binding.
		let mut fold =
			RoleAwareSemanticFold::new(self, token_value, reduce).ok_or(FoldError::RolesNotPrepared)?;
		self.parse_observed(tokens, &mut fold).map_err(FoldError::Parse)?;
		// Reached only after `Accepted` was observed, which the fold turns into
		// exactly one root value or fails on: see the contract note above.
		Ok(fold.into_value().expect("an accepted role fold holds its root value"))
	}
}

impl<V> ParseObserver for SemanticFold<'_, V> {
	fn on_event(&mut self, event: ParseEvent<'_>) {
		match event {
			ParseEvent::TerminalRead { terminal, span } => {
				let value = (self.token_value)(terminal, span);
				self.stack.push(value);
			}
			ParseEvent::ProductionReduced { node, arity } => {
				assert!(arity <= self.stack.len(), "reduction arity exceeds the semantic value stack");
				let split = self.stack.len() - arity;
				let children = self.stack.split_off(split);
				let value = (self.reduce)(node, children);
				self.stack.push(value);
			}
			ParseEvent::Accepted => {
				assert_eq!(self.stack.len(), 1, "accepted derivation must have exactly one root value");
				self.result = self.stack.pop();
			}
			ParseEvent::Failed { .. } => {
				self.stack.clear();
				self.result = None;
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::{RoleAwareSemanticFold, SemanticFold};
	use crate::graph::grammar::NodeId;
	use crate::graph::grammar::{
		BasicGrammar, BasicGrammarNode, BasicGrammarNodePayload, BasicGrammarRule, GrammarNodeKey,
	};
	use crate::graph::symbol::{SimpleSymbol, Symbol};
	use crate::pilot::driver::recognize_elr0;
	use crate::pilot::elr0::builder::build_elr_0;
	use crate::pilot::elr0::pilot_graph::PilotGraph;
	use crate::pilot::types::TokenSource;

	fn node(id: usize, reducible: bool) -> BasicGrammarNode {
		BasicGrammarNode::new(BasicGrammarNodePayload::new(id, reducible))
	}

	/// S -> "a" "b" : one reduction of arity 2.
	fn ab_pilot() -> PilotGraph {
		let s = SimpleSymbol::non_terminal("S");
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");
		let mut rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		rule.add_node(node(1, false)).unwrap();
		rule.add_node(node(2, true)).unwrap();
		let mut g = BasicGrammar::new();
		let id = g.add_rule(rule).unwrap();
		g.set_axiom(&s).unwrap();
		g.add_edge(GrammarNodeKey::new(id, NodeId(0)), a.clone(), GrammarNodeKey::new(id, NodeId(1)))
			.unwrap();
		g.add_edge(GrammarNodeKey::new(id, NodeId(1)), b.clone(), GrammarNodeKey::new(id, NodeId(2)))
			.unwrap();
		build_elr_0(&g)
	}

	/// S -> A "b" ; A -> "a" : A reduces (arity 1), then S reduces (arity 2).
	fn nested_pilot() -> PilotGraph {
		let s = SimpleSymbol::non_terminal("S");
		let a_nt = SimpleSymbol::non_terminal("A");
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");
		let mut s_rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		s_rule.add_node(node(1, false)).unwrap();
		s_rule.add_node(node(2, true)).unwrap();
		let mut a_rule = BasicGrammarRule::new(a_nt.clone(), node(0, false)).unwrap();
		a_rule.add_node(node(1, true)).unwrap();
		let mut g = BasicGrammar::new();
		let s_id = g.add_rule(s_rule).unwrap();
		let a_id = g.add_rule(a_rule).unwrap();
		g.set_axiom(&s).unwrap();
		g.add_edge(
			GrammarNodeKey::new(s_id, NodeId(0)),
			a_nt.clone(),
			GrammarNodeKey::new(s_id, NodeId(1)),
		)
		.unwrap();
		g.add_edge(
			GrammarNodeKey::new(s_id, NodeId(1)),
			b.clone(),
			GrammarNodeKey::new(s_id, NodeId(2)),
		)
		.unwrap();
		g.add_edge(
			GrammarNodeKey::new(a_id, NodeId(0)),
			a.clone(),
			GrammarNodeKey::new(a_id, NodeId(1)),
		)
		.unwrap();
		build_elr_0(&g)
	}

	struct SymbolVec(Vec<SimpleSymbol>, usize);
	impl TokenSource for SymbolVec {
		fn peek(&self) -> Option<crate::pilot::token::TerminalSymbol> {
			let symbol: Option<SimpleSymbol> = self.0.get(self.1).cloned();
			symbol.map(|symbol| {
				crate::pilot::token::TerminalSymbol::from_terminal(symbol)
					.expect("TokenSource fixture contains only authored terminals")
			})
		}
		fn bump(&mut self) {
			if self.1 < self.0.len() {
				self.1 += 1;
			}
		}
	}

	#[test]
	fn role_aware_fold_uses_child_indices_with_non_clone_values_without_a_tree() {
		struct OwnedValue(String);

		let plan = crate::parser::ParserPlan::build_with_roles(
			"axiom Pair; Pair = @left Item @right Item; Item = \"x\";",
		)
		.unwrap();
		let roles = plan.authored_roles().expect("build_with_roles embeds the projection");
		let left = roles.role("Pair", "left").unwrap().id();
		let right = roles.role("Pair", "right").unwrap().id();
		let mut tokens = SymbolVec(vec![SimpleSymbol::terminal("x"), SimpleSymbol::terminal("x")], 0);
		let mut fold = RoleAwareSemanticFold::new(
			&plan,
			|terminal, _span| OwnedValue(terminal.to_owned()),
			move |component, children, projection| {
				if component == "Item" {
					return children.into_iter().next().unwrap();
				}
				let crate::roles::RoleProjectionOutcome::Available(bindings) = projection else {
					panic!("Pair role projection must be available")
				};
				let child_at =
					|role| bindings.iter().find(|binding| binding.role_id() == role).unwrap().child_index();
				OwnedValue(format!("{}:{}", children[child_at(left)].0, children[child_at(right)].0))
			},
		)
		.expect("the plan carries an authored projection");
		plan.parse_observed(&mut tokens, &mut fold).unwrap();
		assert_eq!(fold.value().unwrap().0, "x:x");
	}

	#[test]
	fn fold_reconstructs_the_root_value_bottom_up() {
		let pilot = ab_pilot();
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");

		let mut fold = SemanticFold::new(
			move |s: &SimpleSymbol, _span| {
				let _ = s;
				match s.name() {
					"a" => 1u32,
					"b" => 2,
					_ => 0,
				}
			},
			|_node, children: Vec<u32>| children.iter().sum(),
		);

		let mut tokens = SymbolVec(vec![a, b], 0);
		recognize_elr0(&pilot, &mut tokens, Some(&mut fold)).unwrap();
		assert_eq!(fold.value(), Some(&3), "a(1) + b(2) reduced with arity 2");
		assert_eq!(fold.take_value(), Some(3), "accepted values can be moved without cloning");
		assert_eq!(fold.value(), None);
	}

	#[test]
	#[should_panic(expected = "reduction arity exceeds the semantic value stack")]
	fn fold_rejects_an_impossible_reduction_arity() {
		use crate::pilot::types::{ParseEvent, ParseObserver};

		let mut fold = SemanticFold::new(
			|_terminal: &SimpleSymbol, _span| String::new(),
			|_node, children: Vec<String>| children.concat(),
		);
		let terminal = SimpleSymbol::terminal("a");
		fold.on_event(ParseEvent::TerminalRead { terminal: &terminal, span: None });
		fold.on_event(ParseEvent::ProductionReduced {
			node: GrammarNodeKey::new(crate::graph::grammar::RuleId(0), NodeId(0)),
			arity: 2,
		});
	}

	#[test]
	fn fold_over_unconsumed_or_failed_parse_has_no_value() {
		let pilot = ab_pilot();
		let a = SimpleSymbol::terminal("a");
		let mut fold =
			SemanticFold::new(|_s: &SimpleSymbol, _span| 1u32, |_node, _children: Vec<u32>| 0);
		// Incomplete input: only "a", then EOF -> EarlyEof.
		let mut tokens = SymbolVec(vec![a], 0);
		assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut fold)).is_err());
		assert_eq!(fold.value(), None, "a failed parse must not yield a value");
	}

	#[test]
	fn failed_reuse_clears_prior_result_and_partial_stack() {
		let pilot = ab_pilot();
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");

		let mut fold = SemanticFold::new(
			|s: &SimpleSymbol, _span| match s.name() {
				"a" => 1u32,
				"b" => 2,
				_ => 0,
			},
			|_node, children: Vec<u32>| children.iter().sum(),
		);

		let mut success = SymbolVec(vec![a.clone(), b.clone()], 0);
		recognize_elr0(&pilot, &mut success, Some(&mut fold)).unwrap();
		assert_eq!(fold.value(), Some(&3));

		// Reuse the observer for an incomplete parse. This reads `a` and then
		// fails at EOF, so both the prior successful result and this parse's
		// partial semantic stack must be discarded by Failed.
		let mut failure = SymbolVec(vec![a.clone()], 0);
		assert!(recognize_elr0(&pilot, &mut failure, Some(&mut fold)).is_err());
		assert_eq!(fold.value(), None, "Failed must invalidate a prior successful result");

		// The cleared fold remains reusable after failure.
		let mut success_again = SymbolVec(vec![a, b], 0);
		recognize_elr0(&pilot, &mut success_again, Some(&mut fold)).unwrap();
		assert_eq!(fold.value(), Some(&3));
	}

	#[test]
	fn failed_parse_drops_partial_semantic_values() {
		use std::cell::Cell;
		use std::rc::Rc;

		struct TrackedValue(Rc<Cell<usize>>);

		impl Drop for TrackedValue {
			fn drop(&mut self) { self.0.set(self.0.get() + 1); }
		}

		let pilot = ab_pilot();
		let drops = Rc::new(Cell::new(0));
		let token_drops = Rc::clone(&drops);

		let mut fold = SemanticFold::new(
			move |_s: &SimpleSymbol, _span| TrackedValue(Rc::clone(&token_drops)),
			|_node, _children: Vec<TrackedValue>| {
				panic!("incomplete input must fail before a production reduction")
			},
		);

		// S -> "a" "b", but only "a" is present. TerminalRead creates one
		// semantic value and EarlyEof then emits Failed. The partial value must be
		// released by that Failed event, not retained inside the observer.
		let mut tokens = SymbolVec(vec![SimpleSymbol::terminal("a")], 0);
		assert!(recognize_elr0(&pilot, &mut tokens, Some(&mut fold)).is_err());
		assert_eq!(
			drops.get(),
			1,
			"Failed must release semantic values belonging to the abandoned derivation"
		);
		assert!(fold.value().is_none());
	}

	#[test]
	fn fold_handles_nested_reduction_arities() {
		let pilot = nested_pilot();
		let a = SimpleSymbol::terminal("a");
		let b = SimpleSymbol::terminal("b");

		let mut fold = SemanticFold::new(
			move |s: &SimpleSymbol, _span| match s.name() {
				"a" => 3u32,
				"b" => 4,
				_ => 0,
			},
			|_node, children: Vec<u32>| children.iter().sum::<u32>(),
		);

		let mut tokens = SymbolVec(vec![a, b], 0);
		recognize_elr0(&pilot, &mut tokens, Some(&mut fold)).unwrap();
		// A (arity 1) over "a" -> 3; S (arity 2) over [A, "b"] -> 3 + 4 = 7.
		assert_eq!(fold.value(), Some(&7));
	}

	/// S -> NUMBER '+' NUMBER : a direct-evaluation calculator slice. The
	/// handwritten calculator lexer supplies a named `NUMBER` terminal with a
	/// byte span; `token_value` slices the source by span, and the fold sums the
	/// operands. Terminal spans slice the source for the digits.
	#[test]
	fn calculator_direct_evaluation() {
		use crate::lexer::reference::calculator::CalculatorLexer;

		let s = SimpleSymbol::non_terminal("S");
		let number = SimpleSymbol::terminal("NUMBER");
		let plus = SimpleSymbol::terminal("+");
		let mut rule = BasicGrammarRule::new(s.clone(), node(0, false)).unwrap();
		rule.add_node(node(1, false)).unwrap();
		rule.add_node(node(2, false)).unwrap();
		rule.add_node(node(3, true)).unwrap();
		let mut g = BasicGrammar::new();
		let id = g.add_rule(rule).unwrap();
		g.set_axiom(&s).unwrap();
		g.add_edge(
			GrammarNodeKey::new(id, NodeId(0)),
			number.clone(),
			GrammarNodeKey::new(id, NodeId(1)),
		)
		.unwrap();
		g.add_edge(
			GrammarNodeKey::new(id, NodeId(1)),
			plus.clone(),
			GrammarNodeKey::new(id, NodeId(2)),
		)
		.unwrap();
		g.add_edge(GrammarNodeKey::new(id, NodeId(2)), number, GrammarNodeKey::new(id, NodeId(3)))
			.unwrap();
		let pilot = build_elr_0(&g);

		let source = "12+34".to_string();
		let source_for_value = source.clone();
		let mut fold = SemanticFold::new(
			move |s: &SimpleSymbol, span: Option<crate::pilot::token::TargetSpan>| -> u64 {
				if s.name() == "NUMBER" {
					if let Some(sp) = span {
						return source_for_value[sp.start..sp.end].parse().unwrap_or(0);
					}
				}
				0
			},
			|_node, children: Vec<u64>| children.iter().sum(),
		);

		let mut lexer = CalculatorLexer::new(&source);
		recognize_elr0(&pilot, &mut lexer, Some(&mut fold)).unwrap();
		// 12 + 34 = 46; the "+" leaf contributes 0; the S reduction is arity 3.
		assert_eq!(fold.value(), Some(&46));
	}
}
