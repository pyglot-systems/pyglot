//! Authored role specifications: snapshot-bound descriptors and child-kind projection.
//!
//! A role ID identifies a schema field, an occurrence ID identifies its authored
//! atomic expression, and a child index identifies one runtime child instance in
//! one completed component reduction. Those identities intentionally do not
//! collapse, especially when one annotated atom sits inside a repetition.
//!
//! This module owns the *specification and projection* half of that model, plus
//! the source-to-projection bridge for the authored grammar frontend (the
//! `grammar` submodule); the fold that *interprets* a projection is a
//! parser/pilot entry
//! ([`ParserPlan::fold_with_roles`](crate::parser::ParserPlan::fold_with_roles)),
//! and structural queries consume role evidence through
//! [`structural`](crate::structural). Recognition never reads any of it: a plan
//! without authored roles recognizes identically, and role-qualified queries report
//! unavailable evidence rather than an empty match set.

/// Source-to-projection bridge for the authored grammar frontend: compiles
/// `@role` labels of one lowered source-position net into a [`RoleProjectionPlan`].
pub(crate) mod grammar;

use std::collections::BTreeMap;

use crate::syntax::grammar::Span;

/// Schema-local identity of one authored role declaration.
///
/// This is neither a source occurrence ID nor a node ID from a parsed document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoleId(usize);

impl RoleId {
	pub(crate) fn new(index: usize) -> Self { Self(index) }
	/// Index in the immutable role schema that prepared this ID.
	pub fn index(self) -> usize { self.0 }
}

/// Snapshot-local identity of one authored expression occurrence.
///
/// This is distinct from [`RoleId`] and from a runtime child index; numeric
/// values are meaningful only in the grammar snapshot that prepared the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AuthoredOccurrenceId(usize);

impl AuthoredOccurrenceId {
	pub(crate) fn new(index: usize) -> Self { Self(index) }
	/// Snapshot-local occurrence index, not a persistent grammar identifier.
	pub fn index(self) -> usize { self.0 }
}

/// Exact category and identity of one immediate child kind.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RoleChildKind {
	Component(String),
	Terminal(String),
}

impl RoleChildKind {
	/// Identify a completed authored component child.
	pub fn component(name: impl Into<String>) -> Self { Self::Component(name.into()) }
	/// Identify an authored terminal child.
	pub fn terminal(name: impl Into<String>) -> Self { Self::Terminal(name.into()) }

	pub(crate) fn name(&self) -> &str {
		match self {
			Self::Component(name) | Self::Terminal(name) => name,
		}
	}

	pub(crate) fn is_terminal(&self) -> bool { matches!(self, Self::Terminal(_)) }
}

/// Syntactic lower and upper bounds on one role's occurrence count.
///
/// `None` for `maximum` means unbounded. These bounds describe the authored
/// expression's operators, not reachability of every branch in target input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleCardinality {
	minimum: usize,
	maximum: Option<usize>,
}

impl RoleCardinality {
	pub(crate) fn new(minimum: usize, maximum: Option<usize>) -> Self { Self { minimum, maximum } }
	/// Minimum authored occurrences along any structural expression path.
	pub fn minimum(self) -> usize { self.minimum }
	/// Maximum authored occurrences, or `None` when repetition is unbounded.
	pub fn maximum(self) -> Option<usize> { self.maximum }
}

/// Authored schema contract for one role name within one owner component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthoredRoleDescriptor {
	pub(crate) id: RoleId,
	pub(crate) owner: String,
	pub(crate) name: String,
	pub(crate) allowed_target_kinds: Vec<RoleChildKind>,
	pub(crate) cardinality: RoleCardinality,
	pub(crate) declaration_span: Span,
	pub(crate) target_span: Span,
}

impl AuthoredRoleDescriptor {
	/// Snapshot-local role identity.
	pub fn id(&self) -> RoleId { self.id }
	/// Authored component that owns this role namespace.
	pub fn owner(&self) -> &str { &self.owner }
	/// Authored role name, independent of grammar-reference and query-capture names.
	pub fn name(&self) -> &str { &self.name }
	/// Component or terminal kinds this atomic role may target.
	pub fn allowed_target_kinds(&self) -> &[RoleChildKind] { &self.allowed_target_kinds }
	/// Syntactic multiplicity bounds computed over the owner's authored RHS.
	pub fn cardinality(&self) -> RoleCardinality { self.cardinality }
	/// Half-open grammar-source byte span covering `@name`.
	pub fn declaration_span(&self) -> Span { self.declaration_span }
	/// Half-open grammar-source byte span of the annotated atomic target.
	pub fn target_span(&self) -> Span { self.target_span }
}

/// One association between a schema role and an immediate runtime child instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleBinding {
	role_id: RoleId,
	child_index: usize,
	// The same authored position can be reached repeatedly by a runtime loop.
	// Retaining that source occurrence separately prevents role IDs from
	// pretending to identify either grammar positions or runtime child instances.
	occurrence: AuthoredOccurrenceId,
}

impl RoleBinding {
	/// Schema-local role identity.
	pub fn role_id(self) -> RoleId { self.role_id }
	/// Index in the completed owner's ordered immediate-child list.
	pub fn child_index(self) -> usize { self.child_index }
	/// Snapshot-local atomic expression occurrence responsible for this binding.
	pub fn occurrence(self) -> AuthoredOccurrenceId { self.occurrence }
}

/// Result of replaying a completed component's ordered immediate child kinds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoleProjectionOutcome {
	/// This component has no authored role declarations.
	NotDeclared,
	/// Every accepting path agrees on each child's role membership.
	///
	/// Paths may differ internally; only the observable child-index projection
	/// must be unique before bindings are published.
	Available(Vec<RoleBinding>),
	/// No accepting path exists, membership differs across accepting paths, or
	/// the bounded source-correlated proof is otherwise unavailable.
	Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RoleTransition {
	pub(crate) destination: usize,
	pub(crate) occurrence: AuthoredOccurrenceId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RoleOwnerProgram {
	pub(crate) entry: usize,
	pub(crate) transitions: Vec<BTreeMap<RoleChildKind, Vec<RoleTransition>>>,
	pub(crate) accepting: Vec<bool>,
	pub(crate) occurrence_roles: BTreeMap<AuthoredOccurrenceId, RoleId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RoleOwnerSchema {
	pub(crate) role_ids: Vec<RoleId>,
	pub(crate) program: Option<RoleOwnerProgram>,
}

/// Immutable role interpretation prepared from one authored source snapshot and
/// its exact lowered parser grammar. Recognition-only plans do not construct it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoleProjectionPlan {
	pub(crate) descriptors: Vec<AuthoredRoleDescriptor>,
	pub(crate) owners: BTreeMap<String, RoleOwnerSchema>,
}

// Replay allocates a product over one completed owner's immediate-child offset
// and source-program state, not over the document or parser runtime. This cap
// bounds that optional projection work; crossing it withholds role evidence for
// the handle without changing parse acceptance. Consumers must distinguish that
// missing evidence from a proven non-match (the structural query API reports a
// typed RoleEvidenceUnavailable failure).
const MAX_ROLE_PRODUCT_CELLS: usize = 1_000_000;

impl RoleProjectionPlan {
	/// All authored fields declared by one component, in source order.
	pub fn roles_for(&self, owner: &str) -> impl Iterator<Item = &AuthoredRoleDescriptor> {
		self
			.owners
			.get(owner)
			.into_iter()
			.flat_map(|schema| schema.role_ids.iter())
			.filter_map(|id| self.descriptors.get(id.0))
	}

	/// Lookup a schema descriptor by its owner-local authored name.
	pub fn role(&self, owner: &str, name: &str) -> Option<&AuthoredRoleDescriptor> {
		self.roles_for(owner).find(|role| role.name == name)
	}

	/// Projects one completed handle over its immediate ordered child kinds.
	///
	/// The lowered per-rule net can have several source-correlated edges with the
	/// same child kind (for example, an optional same-kind prefix followed by a
	/// required occurrence). Replay therefore operates on the bounded product of
	/// source state and child offset. Forward reachability plus backward
	/// co-reachability identifies edges on complete accepting paths; a binding is
	/// published only when every accepting path gives that child the same role
	/// membership. This preserves a unique projection across differing derivations
	/// while rejecting ambiguous or non-accepting evidence. Nullable bypasses are
	/// already represented by the lowered position net's direct consuming edges;
	/// an accepting entry handles a zero-child handle.
	pub fn project(&self, owner: &str, children: &[RoleChildKind]) -> RoleProjectionOutcome {
		let Some(owner_schema) = self.owners.get(owner) else {
			return RoleProjectionOutcome::NotDeclared;
		};
		let Some(program) = owner_schema.program.as_ref() else {
			return RoleProjectionOutcome::Unavailable;
		};
		let state_count = program.transitions.len();
		let Some(layer_count) = children.len().checked_add(1) else {
			return RoleProjectionOutcome::Unavailable;
		};
		let Some(product_cells) = layer_count.checked_mul(state_count) else {
			return RoleProjectionOutcome::Unavailable;
		};
		if state_count == 0
			|| product_cells > MAX_ROLE_PRODUCT_CELLS
			|| program.entry >= state_count
			|| program.accepting.len() != state_count
		{
			return RoleProjectionOutcome::Unavailable;
		}

		let mut forward = vec![vec![false; state_count]; layer_count];
		forward[0][program.entry] = true;
		for (child_at, child_kind) in children.iter().enumerate() {
			for state in 0..state_count {
				if !forward[child_at][state] {
					continue;
				}
				if let Some(edges) = program.transitions[state].get(child_kind) {
					for edge in edges {
						if edge.destination >= state_count {
							return RoleProjectionOutcome::Unavailable;
						}
						forward[child_at + 1][edge.destination] = true;
					}
				}
			}
		}

		let mut backward = vec![vec![false; state_count]; layer_count];
		backward[children.len()].copy_from_slice(&program.accepting);
		for child_at in (0..children.len()).rev() {
			for state in 0..state_count {
				if let Some(edges) = program.transitions[state].get(&children[child_at]) {
					for edge in edges {
						if edge.destination >= state_count {
							return RoleProjectionOutcome::Unavailable;
						}
						if backward[child_at + 1][edge.destination] {
							backward[child_at][state] = true;
							break;
						}
					}
				}
			}
		}
		if !backward[0][program.entry] {
			return RoleProjectionOutcome::Unavailable;
		}

		let mut bindings = Vec::new();
		for (child_index, child_kind) in children.iter().enumerate() {
			let mut membership: Option<Option<(RoleId, AuthoredOccurrenceId)>> = None;
			for state in 0..state_count {
				if !forward[child_index][state] {
					continue;
				}
				let Some(edges) = program.transitions[state].get(child_kind) else {
					continue;
				};
				for edge in edges {
					if edge.destination >= state_count || !backward[child_index + 1][edge.destination] {
						continue;
					}
					let current = program
						.occurrence_roles
						.get(&edge.occurrence)
						.map(|role_id| (*role_id, edge.occurrence));
					if membership.is_some_and(|known| known != current) {
						return RoleProjectionOutcome::Unavailable;
					}
					membership = Some(current);
				}
			}
			let Some(Some((role_id, occurrence))) = membership else {
				continue;
			};
			bindings.push(RoleBinding { role_id, child_index, occurrence });
		}
		RoleProjectionOutcome::Available(bindings)
	}

	pub(crate) fn has_owner(&self, owner: &str) -> bool { self.owners.contains_key(owner) }

	pub(crate) fn role_id(&self, owner: &str, name: &str) -> Option<RoleId> {
		self.role(owner, name).map(|descriptor| descriptor.id)
	}

	pub(crate) fn descriptor(&self, role_id: RoleId) -> Option<&AuthoredRoleDescriptor> {
		self.descriptors.get(role_id.0)
	}
}

#[cfg(test)]
mod tests {
	use std::collections::BTreeMap;

	use super::{
		AuthoredOccurrenceId, RoleBinding, RoleChildKind, RoleId, RoleOwnerProgram, RoleOwnerSchema,
		RoleProjectionOutcome, RoleProjectionPlan, RoleTransition,
	};

	fn plan(program: RoleOwnerProgram) -> RoleProjectionPlan {
		RoleProjectionPlan {
			descriptors: Vec::new(),
			owners: BTreeMap::from([(
				"S".to_owned(),
				RoleOwnerSchema { role_ids: Vec::new(), program: Some(program) },
			)]),
		}
	}

	fn edge(destination: usize, occurrence: usize) -> RoleTransition {
		RoleTransition { destination, occurrence: AuthoredOccurrenceId::new(occurrence) }
	}

	#[test]
	fn complete_product_paths_select_the_only_accepting_optional_prefix_binding() {
		let a = RoleChildKind::component("A");
		let target_role = RoleId::new(0);
		let mut entry = BTreeMap::new();
		entry.insert(a.clone(), vec![edge(1, 0), edge(2, 1)]);
		let mut optional_prefix = BTreeMap::new();
		optional_prefix.insert(a.clone(), vec![edge(2, 1)]);
		let plan = plan(RoleOwnerProgram {
			entry: 0,
			transitions: vec![entry, optional_prefix, BTreeMap::new()],
			accepting: vec![false, false, true],
			occurrence_roles: BTreeMap::from([(AuthoredOccurrenceId::new(1), target_role)]),
		});

		for (children, expected_index) in [(vec![a.clone()], 0), (vec![a.clone(), a], 1)] {
			let RoleProjectionOutcome::Available(bindings) = plan.project("S", &children) else {
				panic!("the complete handle has one role projection")
			};
			assert_eq!(
				bindings,
				vec![RoleBinding {
					role_id: target_role,
					child_index: expected_index,
					occurrence: AuthoredOccurrenceId::new(1),
				}]
			);
		}
	}

	#[test]
	fn different_accepting_derivations_are_allowed_only_when_membership_agrees() {
		let a = RoleChildKind::component("A");
		let role = RoleId::new(0);
		let occurrence = AuthoredOccurrenceId::new(1);
		let mut entry = BTreeMap::new();
		entry.insert(a.clone(), vec![edge(1, 1), edge(2, 1)]);
		let same_projection = plan(RoleOwnerProgram {
			entry: 0,
			transitions: vec![entry.clone(), BTreeMap::new(), BTreeMap::new()],
			accepting: vec![false, true, true],
			occurrence_roles: BTreeMap::from([(occurrence, role)]),
		});
		assert!(matches!(
			same_projection.project("S", &[a.clone()]),
			RoleProjectionOutcome::Available(bindings)
				if bindings.len() == 1 && bindings[0].role_id() == role
		));

		let left_role = RoleId::new(0);
		let right_role = RoleId::new(1);
		let mut ambiguous_entry = BTreeMap::new();
		ambiguous_entry.insert(a.clone(), vec![edge(1, 1), edge(2, 2)]);
		let ambiguous = plan(RoleOwnerProgram {
			entry: 0,
			transitions: vec![ambiguous_entry, BTreeMap::new(), BTreeMap::new()],
			accepting: vec![false, true, true],
			occurrence_roles: BTreeMap::from([
				(AuthoredOccurrenceId::new(1), left_role),
				(AuthoredOccurrenceId::new(2), right_role),
			]),
		});
		assert_eq!(ambiguous.project("S", &[a]), RoleProjectionOutcome::Unavailable);
	}

	#[test]
	fn empty_acceptance_is_available_and_nonaccepting_or_mismatched_paths_are_unavailable() {
		let empty = plan(RoleOwnerProgram {
			entry: 0,
			transitions: vec![BTreeMap::new()],
			accepting: vec![true],
			occurrence_roles: BTreeMap::new(),
		});
		assert_eq!(empty.project("S", &[]), RoleProjectionOutcome::Available(Vec::new()));
		assert_eq!(
			empty.project("S", &[RoleChildKind::terminal("unexpected")]),
			RoleProjectionOutcome::Unavailable,
		);
	}
}
