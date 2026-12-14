//! Source-facing structural views and declarative queries over observed parses.
//!
//! This initial component projection is intentionally derived from the public
//! parser event contract. It preserves component kinds, terminal kinds, child
//! order, and supplied terminal spans; it does not reconstruct authored EBNF
//! occurrences, skipped trivia, or locations that the token source omitted.
//!
//! Query failures carry a typed [`QueryFailureCause`] separately from their
//! human-readable message. Work exhaustion, exceeding the completed-result cap,
//! and unavailable authored-role evidence are distinct outcomes; other pattern
//! and schema rejections use `Other`. In particular, a role-qualified query does
//! not turn missing projection evidence into an empty match set. Consumers that
//! branch on failure kind should use [`QueryError::cause`], not message text.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use crate::graph::symbol::Symbol;
use crate::lex::{GlobalScanner, GlobalScannerPlan};
use crate::parser::{ParseFailure, ParserPlan, SourceParseEvent, SourceParseObserver};
use crate::pilot::token::TargetSpan;
use crate::pilot::types::TokenSource;
use crate::roles::{
	AuthoredRoleDescriptor, RoleBinding, RoleChildKind, RoleId, RoleProjectionOutcome,
	RoleProjectionPlan,
};

/// One node in a successfully observed parse. Child indices refer to nodes in
/// the same immutable [`StructuralTree`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructuralNode {
	kind_id: usize,
	child_start: usize,
	child_len: usize,
	role_start: usize,
	role_len: usize,
	role_state: RoleProjectionState,
	span: Option<TargetSpan>,
}

/// Per-node status distinguishes a proven empty field set from failed evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RoleProjectionState {
	NotPrepared,
	Available,
	Unavailable,
}

impl StructuralNode {
	/// Compact node-kind identity, meaningful only with its owning tree's schema.
	pub fn kind_id(&self) -> usize { self.kind_id }
	/// Target-input bounding span when all contributing child spans are known
	/// and ordered. Gaps may contain skipped text; empty reductions have no span.
	pub fn span(&self) -> Option<TargetSpan> { self.span }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SchemaKind {
	name_id: usize,
	terminal: bool,
}

/// Component and terminal names derived once from a parser's canonical grammar.
/// Equal spellings in different categories have distinct compact kind IDs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StructuralSchema {
	names: Vec<Arc<str>>,
	name_ids: BTreeMap<Arc<str>, usize>,
	kinds: Vec<SchemaKind>,
	kind_ids: BTreeMap<(usize, bool), usize>,
	roles: BTreeMap<usize, Vec<ResolvedRole>>,
	authored_role_projection: Option<Arc<RoleProjectionPlan>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedRole {
	name: String,
	target_kind: usize,
	child_index: usize,
	optional: bool,
}

/// Opt-in mapping from an authored component's immediate child position to a
/// named structural field. Only use positions whose meaning is stable in the
/// grammar; runtime lookup fails closed when the observed child kind disagrees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructuralRole {
	owner: String,
	name: String,
	target: String,
	target_terminal: bool,
	child_index: usize,
	optional: bool,
}

impl StructuralRole {
	/// Define one single-valued role over a checked immediate-child position.
	pub fn new(
		owner: impl Into<String>,
		name: impl Into<String>,
		target: impl Into<String>,
		target_terminal: bool,
		child_index: usize,
		optional: bool,
	) -> Self {
		Self {
			owner: owner.into(),
			name: name.into(),
			target: target.into(),
			target_terminal,
			child_index,
			optional,
		}
	}
}

impl StructuralSchema {
	fn from_parser_plan(plan: &ParserPlan) -> Self {
		let grammar = plan.grammar_model();
		let mut pairs = BTreeSet::new();
		let mut rules = BTreeSet::new();
		for key in grammar.node_keys() {
			rules.insert(key.rule);
			if let Some(node) = grammar.node(key) {
				for edge in node.out_edges() {
					if grammar.rule_id_for_symbol(edge.symbol()).is_none() {
						pairs.insert((edge.symbol().name().to_owned(), true));
					}
				}
			}
		}
		for rule in rules {
			if let Some(symbol) = grammar.symbol_of_rule(rule) {
				pairs.insert((symbol.name().to_owned(), false));
			}
		}
		let unique_names = pairs.iter().map(|(name, _)| name.clone()).collect::<BTreeSet<_>>();
		let names: Vec<Arc<str>> = unique_names.into_iter().map(Arc::from).collect();
		let name_ids: BTreeMap<Arc<str>, usize> =
			names.iter().cloned().enumerate().map(|(id, name)| (name, id)).collect();
		let mut kinds = Vec::new();
		let mut kind_ids = BTreeMap::new();
		for (name, terminal) in pairs {
			let name_id = name_ids[name.as_str()];
			let id = kinds.len();
			kinds.push(SchemaKind { name_id, terminal });
			kind_ids.insert((name_id, terminal), id);
		}
		Self {
			names,
			name_ids,
			kinds,
			kind_ids,
			roles: BTreeMap::new(),
			// Pick up authored roles when the parser was built with them;
			// `StructuralPlan::new(&parser)` carries authored fields iff
			// the plan was compiled with `authored_roles: true`.
			authored_role_projection: plan.authored_roles().cloned(),
		}
	}

	fn kind_id(&self, name: &str, terminal: bool) -> Option<usize> {
		let name_id = *self.name_ids.get(name)?;
		self.kind_ids.get(&(name_id, terminal)).copied()
	}

	/// Number of distinct component/terminal kinds catalogued by this schema,
	/// used for retained-storage accounting.
	pub fn kind_count(&self) -> usize { self.kinds.len() }

	fn resolve(&self, name: &str, category: Option<bool>) -> Result<Vec<usize>, QueryError> {
		let Some(&name_id) = self.name_ids.get(name) else {
			return Err(QueryError::other(format!("unknown node kind {name:?} in this grammar schema")));
		};
		let ids = [Some(false), Some(true)]
			.into_iter()
			.flatten()
			.filter(|terminal| category.is_none_or(|expected| expected == *terminal))
			.filter_map(|terminal| self.kind_ids.get(&(name_id, terminal)).copied())
			.collect::<Vec<_>>();
		if ids.is_empty() {
			let category = if category == Some(true) { "terminal" } else { "component" };
			return Err(QueryError::other(format!(
				"unknown {category} kind {name:?} in this grammar schema"
			)));
		}
		Ok(ids)
	}

	/// Name for a schema-local kind ID.
	pub fn kind_name(&self, id: usize) -> Option<&str> {
		let kind = self.kinds.get(id)?;
		self.names.get(kind.name_id).map(AsRef::as_ref)
	}
	/// Whether the schema-local kind ID denotes a terminal.
	pub fn is_terminal(&self, id: usize) -> Option<bool> {
		self.kinds.get(id).map(|kind| kind.terminal)
	}
	/// Authored component names in the compiled grammar.
	pub fn components(&self) -> impl Iterator<Item = &str> + '_ {
		self
			.kinds
			.iter()
			.filter(|kind| !kind.terminal)
			.filter_map(|kind| self.names.get(kind.name_id).map(AsRef::as_ref))
	}
	/// Authored terminal names in the compiled grammar.
	pub fn terminals(&self) -> impl Iterator<Item = &str> + '_ {
		self
			.kinds
			.iter()
			.filter(|kind| kind.terminal)
			.filter_map(|kind| self.names.get(kind.name_id).map(AsRef::as_ref))
	}

	/// Grammar-derived role descriptors for one component, if role preparation
	/// was explicitly enabled on the bound plan
	/// ([`ParserPlan::build_with_roles`] or
	/// [`BuildOptions::authored_roles`](crate::source_environment::BuildOptions::authored_roles)
	/// through [`compile_with`](crate::source_environment::compile_with)). Empty
	/// when the plan carries no authored projection — the absent-evidence case a
	/// role-qualified query refuses, distinct from an owner that declares roles
	/// none of which matched.
	pub fn authored_roles<'a>(
		&'a self,
		owner: &'a str,
	) -> impl Iterator<Item = &'a AuthoredRoleDescriptor> + 'a {
		self
			.authored_role_projection
			.as_deref()
			.into_iter()
			.flat_map(|projection| projection.roles_for(owner))
	}

	/// The immutable projection program bound to this schema, when prepared.
	pub fn role_projection_plan(&self) -> Option<&RoleProjectionPlan> {
		self.authored_role_projection.as_deref()
	}
}

/// Optional structural preparation bound to one parser plan.
/// Constructing it builds and interns the grammar schema once; ordinary
/// recognition plans remain unchanged and do not pay this preparation cost.
#[derive(Clone)]
pub struct StructuralPlan<'parser> {
	parser: &'parser ParserPlan,
	schema: Arc<StructuralSchema>,
}

impl<'parser> StructuralPlan<'parser> {
	/// Prepare structural interpretation for a compiled parser without regenerating it.
	///
	/// The schema takes the authored role projection carried by this exact plan
	/// when it has one, so a role-capable plan needs no separate pairing step and
	/// a recognition-only or graph-built plan stays role-agnostic — the absence is
	/// visible as `authored_roles()` empty and a refused role-qualified query, not
	/// as a type the consumer must obtain from a specific constructor. Schema and
	/// documents derive from this plan, so role-space compatibility is established
	/// by the schema/plan pairing itself rather than by a wrapper type. Two
	/// different points enforce that, and they are worth keeping apart: *names* are
	/// checked at preparation, where a role-qualified child is looked up in this
	/// schema's authored projection and a name it does not declare is refused
	/// there, and the prepared query then shares this schema by `Arc`; the *pairing*
	/// of a prepared query with a document is identity-checked at query execution
	/// (`Arc::ptr_eq` of the two schema arcs, reported as a query error). Both
	/// points are reachable only through a plan, so there is no route by which a
	/// schema built from some other plan names this plan's documents — and no route
	/// by which a schema is rebuilt per query, because `schema()` hands out the
	/// same interned schema the prepared queries share.
	pub fn new(parser: &'parser ParserPlan) -> Self {
		Self { parser, schema: Arc::new(StructuralSchema::from_parser_plan(parser)) }
	}

	/// Prepare structural interpretation with optional checked field-role metadata.
	/// Role child indices are schema contracts supplied by the caller, not authored
	/// occurrence provenance; only register them when the grammar proves that mapping.
	///
	/// These two role sources answer two different questions and are not
	/// interchangeable. A registered position serves [`field`](StructuralNodeView::field)
	/// lookups on nodes of the owner kind; a role-qualified *query* child resolves
	/// against the plan's authored projection only, so a name that exists here and
	/// was never authored is refused at preparation as an unknown authored role
	/// (pinned by `positional_role_metadata_does_not_resolve_an_authored_field_query`).
	/// Widening query eligibility to caller-declared positions is a design decision
	/// with its own acceptance evidence, not a consequence of this constructor.
	pub fn with_roles(
		parser: &'parser ParserPlan,
		roles: impl IntoIterator<Item = StructuralRole>,
	) -> Result<Self, RoleError> {
		let mut schema = StructuralSchema::from_parser_plan(parser);
		for role in roles {
			let owner = schema
				.kind_id(&role.owner, false)
				.ok_or_else(|| RoleError(format!("unknown component kind {:?}", role.owner)))?;
			let target = schema
				.kind_id(&role.target, role.target_terminal)
				.ok_or_else(|| RoleError(format!("unknown role target kind {:?}", role.target)))?;
			let owner_roles = schema.roles.entry(owner).or_default();
			if owner_roles.iter().any(|existing| existing.name == role.name) {
				return Err(RoleError(format!(
					"duplicate role {:?} for component {:?}",
					role.name, role.owner
				)));
			}
			owner_roles.push(ResolvedRole {
				name: role.name,
				target_kind: target,
				child_index: role.child_index,
				optional: role.optional,
			});
		}
		Ok(Self { parser, schema: Arc::new(schema) })
	}

	/// The immutable schema shared by documents and prepared queries from this plan.
	pub fn schema(&self) -> &StructuralSchema { &self.schema }

	/// Parse and compile a query once for reuse across documents from this plan.
	pub fn compile_query(&self, source: &str) -> Result<StructuralQuery, QueryError> {
		let pattern = compile_query(source)?;
		self.prepare_query(&pattern)
	}

	/// Resolve a syntax-compiled query against this reusable grammar schema.
	pub fn prepare_query(&self, pattern: &QueryPattern) -> Result<StructuralQuery, QueryError> {
		let pattern = resolve_pattern(&self.schema, pattern, None)?;
		Ok(StructuralQuery { schema: Arc::clone(&self.schema), pattern })
	}
}

/// Query compiled against one structural schema; reusable without parser regeneration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructuralQuery {
	schema: Arc<StructuralSchema>,
	pattern: ResolvedPattern,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedPattern {
	kind_ids: Vec<usize>,
	field_role_id: Option<RoleId>,
	children: Vec<ResolvedPattern>,
	capture: Option<String>,
}

fn resolve_pattern(
	schema: &StructuralSchema,
	pattern: &QueryPattern,
	parent_kind_ids: Option<&[usize]>,
) -> Result<ResolvedPattern, QueryError> {
	let mut kind_ids = schema.resolve(&pattern.kind, pattern.category)?;
	let field_role_id = if let Some(field) = &pattern.field {
		let Some(parent_kind_ids) = parent_kind_ids else {
			return Err(QueryError::other("a role field cannot qualify the query root".into()));
		};
		if parent_kind_ids.len() != 1 {
			return Err(QueryError::other(
				"role fields require one category-resolved component owner".into(),
			));
		}
		let owner_id = parent_kind_ids[0];
		if schema.is_terminal(owner_id) != Some(false) {
			return Err(QueryError::other("role fields are declared only on components".into()));
		}
		let owner =
			schema.kind_name(owner_id).ok_or_else(|| QueryError::other("invalid owner kind".into()))?;
		let projection = schema.authored_role_projection.as_ref().ok_or_else(|| {
			QueryError::other(format!("unknown authored role {field:?} for component {owner:?}"))
		})?;
		let role_id = projection.role_id(owner, field).ok_or_else(|| {
			QueryError::other(format!("unknown authored role {field:?} for component {owner:?}"))
		})?;
		let role = projection
			.descriptor(role_id)
			.ok_or_else(|| QueryError::other("role schema ID is absent from its projection".into()))?;
		let allowed = role
			.allowed_target_kinds()
			.iter()
			.filter_map(|kind| schema.kind_id(kind.name(), kind.is_terminal()))
			.collect::<Vec<_>>();
		kind_ids.retain(|kind| allowed.contains(kind));
		if kind_ids.is_empty() {
			return Err(QueryError::other(format!(
				"role {field:?} of component {owner:?} cannot target query kind {:?}",
				pattern.kind
			)));
		}
		Some(role_id)
	} else {
		None
	};
	let children = pattern
		.children
		.iter()
		.map(|child| resolve_pattern(schema, child, Some(&kind_ids)))
		.collect::<Result<_, _>>()?;
	Ok(ResolvedPattern { kind_ids, field_role_id, children, capture: pattern.capture.clone() })
}

/// Complete source-facing tree for one accepted parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructuralTree {
	nodes: Vec<StructuralNode>,
	child_edges: Vec<usize>,
	role_edges: Vec<RoleBinding>,
	root: usize,
	input_len: usize,
	schema: Arc<StructuralSchema>,
}

impl StructuralTree {
	/// Parse and fold source-facing events into a tree. `input_len` is the UTF-8
	/// byte length of the exact target snapshot addressed by any supplied token
	/// spans. A failed parse, malformed event sequence, or non-singleton stack is rejected.
	pub fn parse(
		plan: &StructuralPlan<'_>,
		tokens: &mut dyn TokenSource,
		input_len: usize,
	) -> Result<Self, StructuralError> {
		let schema = Arc::clone(&plan.schema);
		let mut builder = TreeBuilder {
			nodes: Vec::new(),
			child_edges: Vec::new(),
			role_edges: Vec::new(),
			stack: Vec::new(),
			schema: &schema,
			input_len,
			accepted: false,
			malformed: None,
		};
		let parse_result = plan.parser.parse_observed(tokens, &mut builder);
		if let Err(error) = parse_result {
			return Err(StructuralError::Parse(error));
		}
		if let Some(reason) = builder.malformed {
			return Err(StructuralError::InvalidEventSequence(reason));
		}
		if !builder.accepted {
			return Err(StructuralError::InvalidEventSequence(
				"parse event stream has no acceptance event",
			));
		}
		if builder.stack.len() != 1 {
			return Err(StructuralError::InvalidEventSequence(
				"accepted parse did not produce exactly one root",
			));
		}
		Ok(Self {
			nodes: builder.nodes,
			child_edges: builder.child_edges,
			role_edges: builder.role_edges,
			root: builder.stack[0],
			input_len,
			schema,
		})
	}

	/// Index of the root node.
	pub fn root(&self) -> usize { self.root }
	/// Node by tree-local index.
	pub fn node(&self, id: usize) -> Option<&StructuralNode> { self.nodes.get(id) }
	/// Authored terminal/component name for a tree-local node.
	pub fn kind(&self, id: usize) -> Option<&str> {
		let node = self.nodes.get(id)?;
		self.schema.kind_name(node.kind_id)
	}
	/// Whether the tree-local node denotes a terminal.
	pub fn is_terminal(&self, id: usize) -> Option<bool> {
		let node = self.nodes.get(id)?;
		self.schema.is_terminal(node.kind_id)
	}
	/// Ordered immediate children of a tree-local node.
	pub fn child_ids(&self, id: usize) -> Option<&[usize]> {
		let node = self.nodes.get(id)?;
		self.child_edges.get(node.child_start..node.child_start + node.child_len)
	}
	/// Nodes in postorder creation order.
	pub fn nodes(&self) -> &[StructuralNode] { &self.nodes }
	/// Original input length in bytes, used for checked source access.
	pub fn input_len(&self) -> usize { self.input_len }
}

/// A parse tree bound to the exact immutable input buffer used to create it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructuralDocument {
	source: String,
	tree: StructuralTree,
}

impl StructuralDocument {
	/// Scan and parse one source snapshot, retaining its text for checked capture access.
	pub fn parse(
		plan: &StructuralPlan<'_>,
		scanner_plan: &GlobalScannerPlan,
		source: impl Into<String>,
	) -> Result<Self, StructuralError> {
		let source = source.into();
		let mut scanner = GlobalScanner::new(&source, scanner_plan);
		let tree = StructuralTree::parse(plan, &mut scanner, source.len())?;
		Ok(Self { source, tree })
	}

	/// The accepted parse's structural view.
	pub fn tree(&self) -> &StructuralTree { &self.tree }
	/// The component/terminal catalog derived from this document's parser plan.
	pub fn schema(&self) -> &StructuralSchema { &self.tree.schema }
	/// A lifetime-bound view of the root node, independent of query execution.
	pub fn root_node(&self) -> StructuralNodeView<'_> {
		StructuralNodeView { document: self, id: self.tree.root }
	}
	/// A lifetime-bound view for a tree-local node ID from this document.
	pub fn node_view(&self, id: usize) -> Option<StructuralNodeView<'_>> {
		self.tree.node(id)?;
		Some(StructuralNodeView { document: self, id })
	}
	/// The exact source snapshot associated with all returned spans.
	pub fn source(&self) -> &str { &self.source }
	/// Resolve a node span to text only when it is a valid UTF-8 byte range.
	pub fn text(&self, node: usize) -> Option<&str> {
		let span = self.tree.node(node)?.span()?;
		self.source.get(span.start..span.end)
	}
}

/// Outcome of a named-role field lookup on a structural node.
///
/// The three outcomes are deliberately distinct:
/// - `Present`: a child at the declared position was observed and its kind
///   matches the role contract;
/// - `Absent`: the role is optional and the observed node genuinely has no
///   child at that position;
/// - `Unavailable`: role metadata does not cover this node kind, or the
///   observed child disagrees with the declared kind. Absence of evidence is
///   not evidence of absence, so callers must not treat this as `Absent`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldOutcome<'a> {
	Present(StructuralNodeView<'a>),
	/// Ordered runtime children for one role occurrence enclosed by repetition.
	Many(RoleValueIter<'a>),
	Absent,
	Unavailable,
}

/// Borrowed ordered view of repeated role-bound child instances.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleValueIter<'a> {
	document: &'a StructuralDocument,
	bindings: &'a [RoleBinding],
	children: &'a [usize],
	role_id: RoleId,
	cursor: usize,
	remaining: usize,
}

impl<'a> Iterator for RoleValueIter<'a> {
	type Item = StructuralNodeView<'a>;

	fn next(&mut self) -> Option<Self::Item> {
		while self.cursor < self.bindings.len() {
			let binding = self.bindings[self.cursor];
			self.cursor += 1;
			if binding.role_id() == self.role_id {
				let child = *self.children.get(binding.child_index())?;
				self.remaining -= 1;
				return self.document.node_view(child);
			}
		}
		None
	}

	fn size_hint(&self) -> (usize, Option<usize>) { (self.remaining, Some(self.remaining)) }
}

impl ExactSizeIterator for RoleValueIter<'_> {}

/// Lifetime-bound typed access to one node of a [`StructuralDocument`].
/// Node IDs remain tree-local; the view carries the document so kind names,
/// child traversal, spans and checked source text stay bound to the exact
/// schema and input snapshot that produced them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StructuralNodeView<'a> {
	document: &'a StructuralDocument,
	id: usize,
}

impl<'a> StructuralNodeView<'a> {
	/// Tree-local node id, valid only for this view's document.
	pub fn id(&self) -> usize { self.id }
	/// Authored component/terminal name of this node.
	pub fn kind(&self) -> &str {
		// `node_view` and `root_node` only construct views for valid ids.
		self.document.tree.kind(self.id).unwrap_or("<invalid>")
	}
	/// Bounding span over the document's exact source snapshot, if known.
	pub fn span(&self) -> Option<TargetSpan> { self.document.tree.node(self.id)?.span() }
	/// Checked source text for this node's span, when the span is known and valid.
	pub fn text(&self) -> Option<&str> { self.document.text(self.id) }
	/// Ordered immediate children as bound views.
	pub fn children(&self) -> impl Iterator<Item = StructuralNodeView<'a>> + 'a {
		// Copy the document reference first so the iterator borrows the
		// document ('a), not the transient `&self` borrow.
		let document = self.document;
		document.tree.child_ids(self.id).unwrap_or(&[]).iter().map(move |&id| Self { document, id })
	}

	/// Resolve one named role field declared for this node's kind.
	///
	/// Authored roles are recovered only from a complete, accepting replay of the
	/// owner's immediate child-kind handle. Caller-supplied positional roles keep
	/// their separate checked contract; neither path guesses from a matching kind
	/// elsewhere in the tree. Repeated authored atoms return borrowed values in
	/// source order, while unsupported evidence remains `Unavailable`.
	///
	/// When one plan carries both — an authored projection from a role build *and*
	/// a caller-declared position registered for the same owner and name — the
	/// authored field answers and the positional declaration is not consulted:
	/// authored evidence is bound to the source snapshot, so a caller-supplied
	/// position does not override what the grammar says. The shadowing is silent,
	/// because [`with_roles`](StructuralPlan::with_roles) validates kind identity and
	/// owner-local duplicate names, and has no authored projection to compare
	/// against. A caller who registers a name its authored grammar also declares
	/// therefore receives the authored answer, and its own position only where the
	/// projection declares nothing under that name
	/// (`an_authored_field_answers_a_name_both_role_sources_declare`).
	pub fn field(&self, name: &str) -> FieldOutcome<'a> {
		let Some(node) = self.document.tree.node(self.id) else {
			return FieldOutcome::Unavailable;
		};
		let Some(children) = self.document.tree.child_ids(self.id) else {
			return FieldOutcome::Unavailable;
		};
		let schema = &self.document.tree.schema;
		let Some(owner_name) = schema.kind_name(node.kind_id) else {
			return FieldOutcome::Unavailable;
		};
		if let Some(projection) = schema.authored_role_projection.as_ref() {
			if let Some(role) = projection.role(owner_name, name) {
				return self.authored_field(node, role, children);
			}
		}

		let Some(roles) = schema.roles.get(&node.kind_id) else {
			return FieldOutcome::Unavailable;
		};
		let Some(role) = roles.iter().find(|role| role.name == name) else {
			return FieldOutcome::Unavailable;
		};
		match children.get(role.child_index) {
			Some(&child) => {
				if self.document.tree.nodes[child].kind_id == role.target_kind {
					FieldOutcome::Present(Self { document: self.document, id: child })
				} else {
					FieldOutcome::Unavailable
				}
			}
			None if role.optional => FieldOutcome::Absent,
			None => FieldOutcome::Unavailable,
		}
	}

	fn authored_field(
		&self,
		node: &StructuralNode,
		role: &AuthoredRoleDescriptor,
		children: &'a [usize],
	) -> FieldOutcome<'a> {
		if node.role_state != RoleProjectionState::Available {
			return FieldOutcome::Unavailable;
		}
		let Some(end) = node.role_start.checked_add(node.role_len) else {
			return FieldOutcome::Unavailable;
		};
		let Some(bindings) = self.document.tree.role_edges.get(node.role_start..end) else {
			return FieldOutcome::Unavailable;
		};
		let mut count = 0usize;
		let mut first_child = None;
		for binding in bindings.iter().filter(|binding| binding.role_id() == role.id()) {
			let Some(&child_id) = children.get(binding.child_index()) else {
				return FieldOutcome::Unavailable;
			};
			let Some(child) = self.document.tree.nodes.get(child_id) else {
				return FieldOutcome::Unavailable;
			};
			let Some(child_name) = self.document.tree.schema.kind_name(child.kind_id) else {
				return FieldOutcome::Unavailable;
			};
			let Some(terminal) = self.document.tree.schema.is_terminal(child.kind_id) else {
				return FieldOutcome::Unavailable;
			};
			if !role
				.allowed_target_kinds()
				.iter()
				.any(|target| target.name() == child_name && target.is_terminal() == terminal)
			{
				return FieldOutcome::Unavailable;
			}
			first_child.get_or_insert(child_id);
			count += 1;
		}
		let cardinality = role.cardinality();
		if count == 0 {
			return if cardinality.minimum() == 0 {
				FieldOutcome::Absent
			} else {
				FieldOutcome::Unavailable
			};
		}
		if count < cardinality.minimum() || cardinality.maximum().is_some_and(|max| count > max) {
			return FieldOutcome::Unavailable;
		}
		if count == 1 {
			return first_child.map_or(FieldOutcome::Unavailable, |id| {
				FieldOutcome::Present(Self { document: self.document, id })
			});
		}
		FieldOutcome::Many(RoleValueIter {
			document: self.document,
			bindings,
			children,
			role_id: role.id(),
			cursor: 0,
			remaining: count,
		})
	}
}

/// Prepared structural plan rejected one role contract against the grammar schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleError(pub String);

impl std::fmt::Display for RoleError {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str(&self.0)
	}
}
impl std::error::Error for RoleError {}

#[derive(Debug)]
pub enum StructuralError {
	/// The underlying parse failed; no complete structural document was produced.
	Parse(ParseFailure),
	/// The event stream could not be folded into one complete root.
	InvalidEventSequence(&'static str),
}

impl std::fmt::Display for StructuralError {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Parse(error) => {
				write!(formatter, "parse failed while constructing structural view: {error:?}")
			}
			Self::InvalidEventSequence(message) => {
				write!(formatter, "invalid parser event sequence: {message}")
			}
		}
	}
}
impl std::error::Error for StructuralError {}

/// Why a structural query failed. This classification is independent of the
/// human-readable message. The enum is non-exhaustive; external matches must
/// include a wildcard arm.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryFailureCause {
	/// The search-work budget ran out while the match set was still being
	/// built. Nothing partial is reportable, so an empty answer and this
	/// failure are different outcomes. A root whose completed embeddings already
	/// exceed the result cap is reported as
	/// [`Self::CompletedMatchLimitExceeded`] instead, because the cap makes the
	/// rest of that root's enumeration irrelevant; this cause is for a search the
	/// cap could not settle.
	SearchWorkBudgetExhausted,
	/// One more completed match than the caller-selected result limit allows
	/// exists in the document. The cap is enforced while collecting: the next
	/// root is asked for one embedding more than the results still missing, so a
	/// document that admits more embeddings than the cap allows is reported here
	/// even when enumerating all of them would also have exhausted the
	/// search-work budget. See [`query_with_budgets`].
	CompletedMatchLimitExceeded,
	/// A role-qualified query encountered an owner handle whose authored
	/// projection is unavailable. This is not a non-match: without that evidence,
	/// the query cannot determine whether the role binds a candidate child.
	RoleEvidenceUnavailable,
	/// Other rejected operations, including invalid patterns or schemas. This
	/// category does not identify one particular rejection reason.
	Other,
}

/// Structural query failure carrying a typed cause and a human-readable message.
/// Use [`QueryError::cause`] for classification and [`QueryError::message`] for
/// display; message wording is not a stable classification contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryError(pub String, QueryFailureCause);

impl QueryError {
	/// The typed reason to branch on. It crosses the public boundary unchanged
	/// and is never recomputed from the message.
	pub fn cause(&self) -> QueryFailureCause { self.1 }

	/// The human-readable message, identical to the `Display` rendering. It is
	/// presentation for a log or an interface: classify a failure with
	/// [`QueryError::cause`], never by comparing this text, which may be reworded
	/// without changing what a failure means.
	pub fn message(&self) -> &str { &self.0 }

	/// A rejection that is not a limit exhaustion. The name keeps every
	/// non-exhaustion call site a one-token edit, so the message literal stays
	/// the only semantic text under review at those sites.
	pub(crate) fn other(message: String) -> Self { Self(message, QueryFailureCause::Other) }
}

impl std::fmt::Display for QueryError {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str(&self.0)
	}
}
impl std::error::Error for QueryError {}

/// The parser callback emits postorder events, so each stack entry is the root
/// of one complete subtree and a reduction consumes exactly its last `arity`
/// entries. This fold does not need parser-state or authored-occurrence IDs.
struct TreeBuilder<'a> {
	nodes: Vec<StructuralNode>,
	child_edges: Vec<usize>,
	role_edges: Vec<RoleBinding>,
	stack: Vec<usize>,
	schema: &'a StructuralSchema,
	input_len: usize,
	accepted: bool,
	malformed: Option<&'static str>,
}
impl SourceParseObserver for TreeBuilder<'_> {
	fn on_event(&mut self, event: SourceParseEvent<'_>) {
		match event {
			SourceParseEvent::TerminalRead { terminal, span } => {
				let Some(kind_id) = self.schema.kind_id(terminal, true) else {
					self.malformed = Some("terminal event name is absent from the prepared grammar schema");
					return;
				};
				let valid = match span {
					Some(span) if span.start > span.end || span.end > self.input_len => {
						self.malformed = Some("terminal span is reversed or outside the target snapshot");
						None
					}
					other => other,
				};
				let id = self.nodes.len();
				self.nodes.push(StructuralNode {
					kind_id,
					child_start: self.child_edges.len(),
					child_len: 0,
					role_start: self.role_edges.len(),
					role_len: 0,
					role_state: RoleProjectionState::NotPrepared,
					span: valid,
				});
				self.stack.push(id);
			}
			SourceParseEvent::ComponentReduced { component, arity } => {
				let Some(kind_id) = self.schema.kind_id(component, false) else {
					self.malformed = Some("component event name is absent from the prepared grammar schema");
					return;
				};
				if arity > self.stack.len() {
					self.malformed = Some("reduction arity exceeds available subtree roots");
					return;
				}
				let start = self.stack.len() - arity;
				let span = hull(&self.stack[start..], &self.nodes);

				// Role replay is an opt-in projection over this reduction's immediate
				// ordered child kinds. It uses no token spans or descendants, and a
				// failed/non-accepting replay leaves the parse tree valid but the role
				// evidence unavailable.
				let mut role_state = RoleProjectionState::NotPrepared;
				let role_start = self.role_edges.len();
				if let Some(projection) = self
					.schema
					.authored_role_projection
					.as_ref()
					.filter(|projection| projection.has_owner(component))
				{
					let mut child_kinds = Vec::with_capacity(arity);
					for &child_id in &self.stack[start..] {
						let Some(child) = self.nodes.get(child_id) else {
							self.malformed = Some("role replay child is absent from the structural node store");
							return;
						};
						let Some(name) = self.schema.kind_name(child.kind_id) else {
							self.malformed = Some("role replay child kind is absent from the prepared schema");
							return;
						};
						let Some(terminal) = self.schema.is_terminal(child.kind_id) else {
							self.malformed =
								Some("role replay child category is absent from the prepared schema");
							return;
						};
						child_kinds.push(if terminal {
							RoleChildKind::terminal(name)
						} else {
							RoleChildKind::component(name)
						});
					}
					match projection.project(component, &child_kinds) {
						RoleProjectionOutcome::Available(bindings) => {
							role_state = RoleProjectionState::Available;
							self.role_edges.extend(bindings);
						}
						RoleProjectionOutcome::Unavailable => role_state = RoleProjectionState::Unavailable,
						RoleProjectionOutcome::NotDeclared => {}
					}
				}
				let role_len = self.role_edges.len() - role_start;
				let child_start = self.child_edges.len();
				self.child_edges.extend(self.stack.drain(start..));
				let id = self.nodes.len();
				self.nodes.push(StructuralNode {
					kind_id,
					child_start,
					child_len: arity,
					role_start,
					role_len,
					role_state,
					span,
				});
				self.stack.push(id);
			}
			SourceParseEvent::Accepted => self.accepted = true,
			SourceParseEvent::Failed { .. } => self.accepted = false,
		}
	}
}

// This is a bounding source range, not a lossless token/trivia representation:
// gaps may include skipped whitespace/comments. One unknown child makes the
// parent range unknown, and an empty reduction has no boundary witness here.
fn hull(children: &[usize], nodes: &[StructuralNode]) -> Option<TargetSpan> {
	let mut iter = children.iter();
	let first = nodes.get(*iter.next()?)?.span?;
	let mut end = first.end;
	for id in iter {
		let span = nodes.get(*id)?.span?;
		if span.start < end {
			return None;
		}
		end = span.end;
	}
	Some(TargetSpan { start: first.start, end })
}

/// Query pattern over node kinds, ordered immediate-child subsequences, and
/// optional authored-field constraints. Every child pattern occupies one position of
/// the same ordered, distinct subsequence; a `field:` constraint only restricts which
/// positions are eligible, so a qualified child can bind no sibling that its role does
/// not bind. Captures bind node indices within each match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryPattern {
	kind: String,
	category: Option<bool>,
	field: Option<String>,
	children: Vec<QueryPattern>,
	capture: Option<String>,
}

/// One query match, preserving capture grouping and deterministic tree order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryMatch {
	/// Root node matched by this query, local to the source tree.
	pub root: usize,
	/// Nodes that satisfied the pattern, in root-first pattern traversal order.
	/// This distinguishes different embeddings even when some nodes are uncaptured.
	pub matched_nodes: Vec<usize>,
	/// Ordered `(capture name, node id)` bindings within this one match.
	pub captures: Vec<(String, usize)>,
}

struct PartialMatch {
	matched_nodes: Vec<usize>,
	captures: Vec<(String, usize)>,
}

/// Compile a small Pyglot S-expression query such as
/// `(Range end: (component:Expression) @last)`. Unqualified nested forms constrain
/// an ordered subsequence of immediate children; `field:` constrains an authored
/// role child exactly. This syntax is Pyglot-specific, not a Tree-sitter query
/// compatibility claim. Descendant, wildcard, predicates, and schema validation
/// are intentionally not implicit.
pub fn compile_query(text: &str) -> Result<QueryPattern, QueryError> {
	if text.len() > 16_384 {
		return Err(QueryError::other("query exceeds 16 KiB limit".into()));
	}
	let tokens = lex_query(text)?;
	let mut cursor = 0;
	let pattern = parse_pattern(&tokens, &mut cursor, 0)?;
	if cursor != tokens.len() {
		return Err(QueryError::other("unexpected trailing query input".into()));
	}
	Ok(pattern)
}

/// Validate every query kind against a grammar schema before processing inputs.
pub fn validate_query(schema: &StructuralSchema, pattern: &QueryPattern) -> Result<(), QueryError> {
	resolve_pattern(schema, pattern, None).map(|_| ())
}

const DEFAULT_QUERY_RESULT_LIMIT: usize = 10_000;
const DEFAULT_QUERY_WORK_BUDGET: usize = 100_000;

/// Find every matching embedding in deterministic tree order. A prepared query
/// is tied to one structural schema and can be reused across its documents.
pub fn query(
	tree: &StructuralTree,
	prepared: &StructuralQuery,
) -> Result<Vec<QueryMatch>, QueryError> {
	query_with_limit(tree, prepared, DEFAULT_QUERY_RESULT_LIMIT)
}

/// Query with a caller-selected maximum number of completed matches.
/// Intermediate embeddings pruned by an enclosing pattern do not consume this cap.
/// The cap is enforced while collecting, not after a root's embedding set has been
/// built; [`query_with_budgets`] states how it and the search-work budget interact.
pub fn query_with_limit(
	tree: &StructuralTree,
	prepared: &StructuralQuery,
	result_limit: usize,
) -> Result<Vec<QueryMatch>, QueryError> {
	query_with_budgets(tree, prepared, result_limit, DEFAULT_QUERY_WORK_BUDGET)
}

/// Query with separate completed-result and search-work limits.
/// Work exhaustion is explicit; partial results are never returned as complete.
///
/// # How the two limits interact
///
/// Both limits stop the search at the first moment their own condition is met,
/// and neither is allowed to make the search do work the other one has already
/// ruled out.
///
/// - The completed-result cap is enforced *while* collecting, before a root's
///   embedding set is built. A root is asked for at most one embedding more than
///   the results still missing, so the intermediate set of one root never
///   outgrows the caller's cap by more than the one embedding that proves the
///   cap is hit; see `match_node` (private recursive enumeration) for why that question is
///   decidable from the preflight plus a capped prefix.
/// - The search-work budget is charged by everything that is actually searched:
///   the root iteration, the feasibility memo, every candidate position and role
///   binding inspected, and every embedding the enumeration constructs.
///
/// So when a root admits more embeddings than the cap still allows, the cap wins
/// and is reported as
/// [`QueryFailureCause::CompletedMatchLimitExceeded`] even if the remaining
/// embeddings of that root would have needed more work than the budget has left.
/// Work exhaustion is reported for a root the search reached and had to give up
/// on *while searching it* — either in its preflight or in the part of its
/// enumeration the cap had not yet made irrelevant. The cap is not a work bound,
/// and an exhausted work budget is not a truncated answer: an unsearchable query
/// fails, it never returns the prefix it happened to reach.
pub fn query_with_budgets(
	tree: &StructuralTree,
	prepared: &StructuralQuery,
	result_limit: usize,
	work_limit: usize,
) -> Result<Vec<QueryMatch>, QueryError> {
	if !Arc::ptr_eq(&tree.schema, &prepared.schema) {
		return Err(QueryError::other(
			"prepared query and tree belong to different structural schemas".into(),
		));
	}
	let mut feasibility = Feasibility { nodes: HashMap::new(), remaining_work: work_limit };
	let mut matches = Vec::new();
	for id in 0..tree.nodes.len() {
		feasibility.charge()?;
		if !feasibility.node(tree, id, &prepared.pattern)? {
			continue;
		}
		// The loop invariant `matches.len() <= result_limit` makes this subtraction
		// total, and the feasibility preflight above guarantees this root contributes
		// at least one embedding, so asking for one more than the allowance still
		// leaves a short answer unambiguous: fewer than the requested embeddings means
		// the root's whole set, exactly as many means the cap is what stopped the
		// enumeration. The ask saturates because a caller may pass `usize::MAX` for
		// "no cap", where one more than the allowance is not a representable count.
		let allowance = result_limit - matches.len();
		let embeddings =
			match_node(tree, id, &prepared.pattern, &mut feasibility, allowance.saturating_add(1))?;
		if embeddings.len() > allowance {
			return Err(QueryError(
				"query completed-match limit exceeded".into(),
				QueryFailureCause::CompletedMatchLimitExceeded,
			));
		}
		matches.extend(embeddings.into_iter().map(|partial| QueryMatch {
			root: id,
			matched_nodes: partial.matched_nodes,
			captures: partial.captures,
		}));
	}
	Ok(matches)
}

/// Budgeted feasibility preflight and work ledger of one query.
///
/// The memo answers one question only — *can* this node host this resolved
/// pattern at all — so an impossible child subsequence is refused before the
/// enumerator builds a single embedding of it. It holds no embeddings, and that
/// boundary is deliberate: a per-node answer is one bit, while the embeddings of
/// one node are a combinatorial set, so the only way the budget can bound the
/// materialized set is by charging every embedding the enumeration constructs.
/// Enforcing the completed-result cap during collection is therefore the
/// enumerator's job, not the preflight's — see [`match_node`]. The memo is keyed
/// by the address of the resolved pattern inside one prepared query and is not
/// carried across calls, so a repeated query pays the same search again instead
/// of getting cheaper.
struct Feasibility {
	nodes: HashMap<(usize, usize), bool>,
	remaining_work: usize,
}

impl Feasibility {
	/// Charges one unit of search work. Every search step the query really takes is
	/// charged here: each root iteration, each uncached node/pattern feasibility
	/// question, each candidate child position inspected, each role binding read
	/// while deciding a role-qualified position, and each embedding constructed.
	/// Charging every constructed embedding is what keeps the materialized
	/// intermediate set bounded by the same budget that bounds the search,
	/// independently of the completed-result cap.
	fn charge(&mut self) -> Result<(), QueryError> {
		if self.remaining_work == 0 {
			return Err(QueryError(
				"query search-work budget exceeded".into(),
				QueryFailureCause::SearchWorkBudgetExhausted,
			));
		}
		self.remaining_work -= 1;
		Ok(())
	}

	fn node(
		&mut self,
		tree: &StructuralTree,
		id: usize,
		pattern: &ResolvedPattern,
	) -> Result<bool, QueryError> {
		let key = (id, pattern as *const ResolvedPattern as usize);
		if let Some(&known) = self.nodes.get(&key) {
			return Ok(known);
		}
		self.charge()?;
		let Some(node) = tree.node(id) else {
			self.nodes.insert(key, false);
			return Ok(false);
		};
		if !pattern.kind_ids.contains(&node.kind_id) {
			self.nodes.insert(key, false);
			return Ok(false);
		}
		let children =
			tree.child_ids(id).ok_or_else(|| QueryError::other("invalid child-edge range".into()))?;
		let mut states = HashMap::new();
		let possible = self.children(tree, id, children, &pattern.children, 0, 0, &mut states)?;
		self.nodes.insert(key, possible);
		Ok(possible)
	}

	fn children(
		&mut self,
		tree: &StructuralTree,
		owner_id: usize,
		children: &[usize],
		patterns: &[ResolvedPattern],
		child_at: usize,
		pattern_at: usize,
		states: &mut HashMap<(usize, usize), bool>,
	) -> Result<bool, QueryError> {
		let state = (child_at, pattern_at);
		if let Some(&known) = states.get(&state) {
			return Ok(known);
		}
		self.charge()?;
		if pattern_at == patterns.len() {
			states.insert(state, true);
			return Ok(true);
		}
		// Every child pattern consumes one position of the ordered subsequence, so a
		// suffix shorter than the remaining patterns cannot embed no matter how the role
		// constraints are distributed. Roles filter which positions are eligible; they
		// never free a pattern from needing a distinct position of its own.
		let remaining = patterns.len() - pattern_at;
		if children.len().saturating_sub(child_at) < remaining {
			states.insert(state, false);
			return Ok(false);
		}

		let pattern = &patterns[pattern_at];
		for index in child_at..=children.len() - remaining {
			// Every candidate position examined is search work even when the node memo
			// makes the inspection itself free: a failing trailing pattern can rescan the
			// remaining suffix once per candidate.
			self.charge()?;
			if self.position_allows(tree, owner_id, pattern, index)?
				&& self.node(tree, children[index], pattern)?
				&& self.children(tree, owner_id, children, patterns, index + 1, pattern_at + 1, states)?
			{
				states.insert(state, true);
				return Ok(true);
			}
		}
		states.insert(state, false);
		Ok(false)
	}

	/// Whether the owner's child at `child_index` may host `pattern` in the ordered
	/// subsequence that this embedding is building.
	///
	/// A field constraint narrows the eligible positions instead of selecting outside
	/// the subsequence: an unqualified pattern may occupy any remaining child, a
	/// qualified one only a child the owner's authored projection binds to that role.
	/// The preflight and the enumerator ask this one question, so a "some embedding
	/// exists" answer cannot disagree with the embeddings that enumeration produces.
	fn position_allows(
		&mut self,
		tree: &StructuralTree,
		owner_id: usize,
		pattern: &ResolvedPattern,
		child_index: usize,
	) -> Result<bool, QueryError> {
		let Some(role_id) = pattern.field_role_id else {
			return Ok(true);
		};
		self.role_binds(tree, owner_id, role_id, child_index)
	}

	/// Whether one completed owner handle binds the child position `child_index` to
	/// `role_id`.
	///
	/// A handle whose replay failed has no eligibility answer to give, so it fails
	/// the whole query with [`QueryFailureCause::RoleEvidenceUnavailable`] rather
	/// than answering `false`. `false` there becomes a zero-match answer, which a
	/// consumer reads as proof the pattern is absent, and the projection bound that
	/// produces it is reachable on large valid input for supported grammars.
	///
	/// A handle that never entered replay keeps its ordinary non-match answer: a
	/// terminal parent has no reduction to project and a plan carrying no authored
	/// projection publishes no field evidence, and in both cases the pattern's own
	/// child positions still decide the result. Failing closed over published
	/// evidence is what keeps a role query from quietly matching a same-kind
	/// sibling, and a binding outside the owner's child list is likewise never a
	/// candidate position, so a damaged handle cannot produce a match either.
	fn role_binds(
		&mut self,
		tree: &StructuralTree,
		owner_id: usize,
		role_id: RoleId,
		child_index: usize,
	) -> Result<bool, QueryError> {
		let Some(node) = tree.node(owner_id) else {
			return Err(QueryError::other("invalid role-query owner node".into()));
		};
		if node.role_state == RoleProjectionState::Unavailable {
			return Err(QueryError(
				"role-qualified query has no available projection for the owner handle".into(),
				QueryFailureCause::RoleEvidenceUnavailable,
			));
		}
		if node.role_state != RoleProjectionState::Available {
			return Ok(false);
		}
		let end = node
			.role_start
			.checked_add(node.role_len)
			.ok_or_else(|| QueryError::other("invalid role-edge range".into()))?;
		let bindings = tree
			.role_edges
			.get(node.role_start..end)
			.ok_or_else(|| QueryError::other("invalid role-edge range".into()))?;
		// Every binding inspected is search work, including bindings for other roles:
		// filtering still requires reading those edges, and charging only matching-role
		// entries would make the budget depend on an inspection the counter ignores.
		debug_assert!(
			bindings.windows(2).all(|pair| pair[0].child_index() <= pair[1].child_index()),
			"role bindings for one handle must be emitted in non-decreasing child order"
		);
		for binding in bindings.iter() {
			self.charge()?;
			if binding.role_id() == role_id && binding.child_index() == child_index {
				return Ok(true);
			}
		}
		Ok(false)
	}
}

/// Enumerate the embeddings rooted at `id` in tree order, returning at most
/// `limit` of them.
///
/// A set shorter than `limit` is complete: the enumeration ran to its end, so a
/// caller may read it as the root's whole answer set. A set of exactly `limit`
/// is a prefix that may have been cut, and the only sound conclusion is that the
/// caller's own allowance is exhausted — which is why the caller asks for one
/// more than it can still accept. The feasibility preflight decides emptiness
/// for free, so "this root admits at least one embedding" is known before any
/// embedding is built, and one capped embedding is enough to prove a cap hit:
/// honouring a completed-result cap never needs the root's full set.
fn match_node(
	tree: &StructuralTree,
	id: usize,
	pattern: &ResolvedPattern,
	feasibility: &mut Feasibility,
	limit: usize,
) -> Result<Vec<PartialMatch>, QueryError> {
	if limit == 0 || !feasibility.node(tree, id, pattern)? {
		return Ok(Vec::new());
	}
	let children =
		tree.child_ids(id).ok_or_else(|| QueryError::other("invalid child-edge range".into()))?;
	let mut results =
		match_children(tree, id, children, &pattern.children, 0, 0, feasibility, limit)?;
	for result in &mut results {
		result.matched_nodes.insert(0, id);
		if let Some(name) = &pattern.capture {
			result.captures.push((name.clone(), id));
		}
	}
	Ok(results)
}

fn match_children(
	tree: &StructuralTree,
	owner_id: usize,
	children: &[usize],
	patterns: &[ResolvedPattern],
	child_at: usize,
	pattern_at: usize,
	feasibility: &mut Feasibility,
	limit: usize,
) -> Result<Vec<PartialMatch>, QueryError> {
	if limit == 0 {
		return Ok(Vec::new());
	}
	let mut states = HashMap::new();
	if !feasibility.children(tree, owner_id, children, patterns, child_at, pattern_at, &mut states)? {
		return Ok(Vec::new());
	}
	if pattern_at == patterns.len() {
		return Ok(vec![PartialMatch { matched_nodes: Vec::new(), captures: Vec::new() }]);
	}
	let pattern = &patterns[pattern_at];
	let mut results = Vec::new();
	// The preflight above already proved an embedding exists from this state, so the
	// enumeration walks the same candidate positions in the same order and stops at the
	// same suffix bound. A field constraint only filters positions here; enumerating a
	// role's bound children independently of the subsequence would multiply the same
	// child by itself and report self-pairs as embeddings.
	let remaining = patterns.len() - pattern_at;
	for index in child_at..=children.len() - remaining {
		feasibility.charge()?;
		if !feasibility.position_allows(tree, owner_id, pattern, index)? {
			continue;
		}
		// `limit - results.len()` is total because `results` is never grown past
		// `limit` below. Capping both recursive enumerations at what this level still
		// needs is sound because the embedding order is lexicographic: the first `want`
		// embeddings from this position are built from the first `want` embeddings of
		// the child pattern and the first `want` embeddings of the tail, so a discarded
		// embedding can never contribute to the prefix this level returns. Every
		// capped enumeration therefore yields a prefix of the same complete sequence an
		// uncapped one would, which is what lets a caller read a short answer as a
		// complete one and a full-length answer as a cap hit. That reading is strict
		// rather than optimistic: an enumeration that was cut off returned exactly what
		// its caller still needed, and one such embedding already fills that caller to
		// its own limit, so a level that ends up short consumed nothing that had been
		// cut — its answer is complete, not merely truncated.
		let want = limit - results.len();
		let submatches = match_node(tree, children[index], pattern, feasibility, want)?;
		for sub in submatches {
			let tails = match_children(
				tree,
				owner_id,
				children,
				patterns,
				index + 1,
				pattern_at + 1,
				feasibility,
				want,
			)?;
			for tail in tails {
				feasibility.charge()?;
				let mut combined =
					PartialMatch { matched_nodes: sub.matched_nodes.clone(), captures: sub.captures.clone() };
				combined.matched_nodes.extend(tail.matched_nodes);
				combined.captures.extend(tail.captures);
				results.push(combined);
				if results.len() == limit {
					return Ok(results);
				}
			}
		}
	}
	Ok(results)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
	L,
	R,
	Name(String),
	Capture(String),
}
fn lex_query(s: &str) -> Result<Vec<Token>, QueryError> {
	let mut out = Vec::new();
	let mut it = s.chars().peekable();
	while let Some(c) = it.next() {
		match c {
			c if c.is_whitespace() => {}
			'(' => out.push(Token::L),
			')' => out.push(Token::R),
			'@' => {
				let n = take_name(&mut it)?;
				out.push(Token::Capture(n));
			}
			_ => {
				let mut n = String::from(c);
				while let Some(&next) = it.peek() {
					if next.is_whitespace() || next == '(' || next == ')' || next == '@' {
						break;
					}
					n.push(it.next().unwrap());
				}
				out.push(Token::Name(n));
			}
		}
	}
	Ok(out)
}
fn take_name(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Result<String, QueryError> {
	let mut n = String::new();
	while let Some(&c) = it.peek() {
		if c.is_whitespace() || c == '(' || c == ')' || c == '@' {
			break;
		}
		n.push(it.next().unwrap());
	}
	if n.is_empty() { Err(QueryError::other("expected a name after @".into())) } else { Ok(n) }
}
fn parse_pattern(
	tokens: &[Token],
	i: &mut usize,
	depth: usize,
) -> Result<QueryPattern, QueryError> {
	if depth >= 128 {
		return Err(QueryError::other("query nesting exceeds 128 nodes".into()));
	}
	if tokens.get(*i) != Some(&Token::L) {
		return Err(QueryError::other("expected '('".into()));
	}
	*i += 1;
	let Some(Token::Name(kind)) = tokens.get(*i) else {
		return Err(QueryError::other("expected node kind".into()));
	};
	let raw_kind = kind.clone();
	let (category, kind) = if let Some(name) = raw_kind.strip_prefix("terminal:") {
		(Some(true), name.to_owned())
	} else if let Some(name) = raw_kind.strip_prefix("component:") {
		(Some(false), name.to_owned())
	} else {
		(None, raw_kind)
	};
	if kind.is_empty() {
		return Err(QueryError::other("expected a node name after category prefix".into()));
	}
	*i += 1;
	let mut children = Vec::new();
	while tokens.get(*i) != Some(&Token::R) {
		let field = if let Some(Token::Name(label)) = tokens.get(*i) {
			if let Some(name) = label.strip_suffix(':') {
				if name.is_empty() {
					return Err(QueryError::other("expected a role name before ':'".into()));
				}
				*i += 1;
				Some(name.to_owned())
			} else {
				None
			}
		} else {
			None
		};
		if !matches!(tokens.get(*i), Some(Token::L)) {
			return Err(QueryError::other(if field.is_some() {
				"expected a child pattern after role field".into()
			} else {
				"expected ')' or child pattern".into()
			}));
		}
		let mut child = parse_pattern(tokens, i, depth + 1)?;
		child.field = field;
		children.push(child);
	}
	*i += 1;
	let capture = if let Some(Token::Capture(n)) = tokens.get(*i) {
		*i += 1;
		Some(n.clone())
	} else {
		None
	};
	Ok(QueryPattern { kind, category, field: None, children, capture })
}
