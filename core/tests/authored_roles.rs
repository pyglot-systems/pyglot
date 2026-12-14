use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::parser::{ParserPlan, SourceParseEvent, SourceParseObserver};
use pyglot::roles::AuthoredRoleDescriptor;
use pyglot::structural::{
	FieldOutcome, StructuralDocument, StructuralPlan, StructuralRole, query, query_with_budgets,
	query_with_limit,
};

const RANGE_GRAMMAR: &str = r#"
axiom Range;
terminal STEP;
terminal TO;
Range = @start Expression (STEP @step Expression)? TO @end Expression;
Expression = "a" | "b" | "c";
"#;

const RANGE_GRAMMAR_RENAMED: &str = r#"
axiom Range;
terminal STEP;
terminal TO;
Range = @start Expression (STEP @step Expression)? TO @finish Expression;
Expression = "a" | "b" | "c";
"#;

fn range_parser() -> (ParserPlan, GlobalScannerPlan) {
	let parser = ParserPlan::build_with_roles(RANGE_GRAMMAR).expect("role grammar compiles");
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("step", "STEP");
	spec.emit_literal("to", "TO");
	for letter in ["a", "b", "c"] {
		spec.emit_literal(letter, letter);
	}
	spec.skip_regex(r"\s+");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).expect("scanner compiles");
	(parser, scanner)
}

fn one_role<'a>(
	mut roles: impl Iterator<Item = &'a AuthoredRoleDescriptor>,
	name: &str,
) -> &'a AuthoredRoleDescriptor {
	roles.find(|role| role.name() == name).expect("authored role exists")
}

#[test]
fn optional_same_kind_positions_project_roles_after_full_handle_acceptance() {
	let (parser, scanner) = range_parser();
	let structural = StructuralPlan::new(&parser);
	let roles = structural.schema().authored_roles("Range").collect::<Vec<_>>();
	assert_eq!(roles.iter().map(|role| role.name()).collect::<Vec<_>>(), ["start", "step", "end"]);
	assert_eq!(one_role(roles.iter().copied(), "start").cardinality().minimum(), 1);
	let step = one_role(roles.iter().copied(), "step").cardinality();
	assert_eq!((step.minimum(), step.maximum()), (0, Some(1)));
	assert_eq!(one_role(roles.iter().copied(), "end").cardinality().maximum(), Some(1));

	let with_step = StructuralDocument::parse(&structural, &scanner, "a step b to c").unwrap();
	let root = with_step.root_node();
	let FieldOutcome::Present(start) = root.field("start") else { panic!("start present") };
	let FieldOutcome::Present(step) = root.field("step") else { panic!("step present") };
	let FieldOutcome::Present(end) = root.field("end") else { panic!("end present") };
	assert_eq!(start.text(), Some("a"));
	assert_eq!(step.text(), Some("b"));
	assert_eq!(end.text(), Some("c"));

	let without_step = StructuralDocument::parse(&structural, &scanner, "a to b").unwrap();
	let root = without_step.root_node();
	let FieldOutcome::Present(end) = root.field("end") else { panic!("end remains present") };
	assert_eq!(end.text(), Some("b"));
	assert_eq!(root.field("step"), FieldOutcome::Absent);
}

#[test]
fn role_queries_bind_the_named_same_kind_child_and_validate_owner_schema() {
	let (parser, scanner) = range_parser();
	let structural = StructuralPlan::new(&parser);
	let end_query =
		structural.compile_query("(component:Range end:(component:Expression) @last)").unwrap();
	let doc = StructuralDocument::parse(&structural, &scanner, "a step b to c").unwrap();
	let matches = query(doc.tree(), &end_query).unwrap();
	assert_eq!(matches.len(), 1);
	let end_id = matches[0].captures.iter().find(|(name, _)| name == "last").unwrap().1;
	assert_eq!(doc.text(end_id), Some("c"));
	let FieldOutcome::Present(end) = doc.root_node().field("end") else { panic!() };
	assert_eq!(end.id(), end_id);

	// The same-kind unqualified child query is intentionally different: it
	// matches every Expression child, including the start and optional step.
	let generic = structural.compile_query("(component:Range (component:Expression) @expr)").unwrap();
	let generic_matches = query(doc.tree(), &generic).unwrap();
	assert_eq!(generic_matches.len(), 3);
	assert_eq!(doc.text(generic_matches[0].captures[0].1), Some("a"));

	assert!(
		structural
			.compile_query("(component:Range missing:(component:Expression))")
			.unwrap_err()
			.0
			.contains("unknown authored role")
	);
	assert!(
		structural
			.compile_query("(component:Range end:(terminal:TO))")
			.unwrap_err()
			.0
			.contains("cannot target query kind")
	);

	let without_step = StructuralDocument::parse(&structural, &scanner, "a to b").unwrap();
	let step_query =
		structural.compile_query("(component:Range step:(component:Expression))").unwrap();
	assert!(query(without_step.tree(), &step_query).unwrap().is_empty());

	// Authored roles are not serialized into the canonical recognition grammar.
	// The recognition bytes can match while schema-bound queries remain stale.
	let renamed = ParserPlan::build_with_roles(RANGE_GRAMMAR_RENAMED).unwrap();
	assert_eq!(parser.canonical_grammar_bytes(), renamed.canonical_grammar_bytes());
	let renamed_structural = StructuralPlan::new(&renamed);
	let renamed_doc = StructuralDocument::parse(&renamed_structural, &scanner, "a to c").unwrap();
	assert!(
		query(renamed_doc.tree(), &end_query).unwrap_err().0.contains("different structural schemas")
	);
}

#[test]
fn repeated_atomic_role_returns_ordered_borrowed_values_and_obeys_query_budget() {
	let parser =
		ParserPlan::build_with_roles("axiom List; List = @items Item*; Item = \"a\";").unwrap();
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let structural = StructuralPlan::new(&parser);
	let items = one_role(structural.schema().authored_roles("List"), "items").cardinality();
	assert_eq!((items.minimum(), items.maximum()), (0, None));

	let doc = StructuralDocument::parse(&structural, &scanner, "aaa").unwrap();
	let values = match doc.root_node().field("items") {
		FieldOutcome::Many(values) => values.collect::<Vec<_>>(),
		other => panic!("expected repeated values, got {other:?}"),
	};
	assert_eq!(values.len(), 3);
	assert_eq!(values.iter().map(|value| value.text()).collect::<Vec<_>>(), [Some("a"); 3]);
	assert_ne!(values[0].id(), values[1].id());

	let items_query =
		structural.compile_query("(component:List items:(component:Item) @each)").unwrap();
	let matches = query(&doc.tree(), &items_query).unwrap();
	assert_eq!(matches.len(), 3);
	assert!(
		query_with_budgets(doc.tree(), &items_query, 10, 1)
			.unwrap_err()
			.0
			.contains("search-work budget")
	);

	let empty = StructuralDocument::parse(&structural, &scanner, "").unwrap();
	assert_eq!(empty.root_node().field("items"), FieldOutcome::Absent);
}

/// A role constraint only answers whether a child position may host a pattern. The
/// embeddings a pattern produces stay the distinct, increasing child positions that an
/// unqualified pattern of the same shape enumerates, restricted to role-bound positions.
/// The rejected alternative, enumerating the role's bound children independently of the
/// subsequence, produced nine pairs including three self-pairs for the three-child owner
/// below and let the feasibility answer and the enumeration disagree.
#[test]
fn role_qualified_child_pairs_are_ordered_distinct_subsequences_never_self_pairs() {
	let parser =
		ParserPlan::build_with_roles("axiom Items; Items = @item Item+; Item = \"a\";").unwrap();
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, "aaa").unwrap();
	let root_id = doc.root_node().id();
	let children: Vec<usize> = doc.root_node().children().map(|child| child.id()).collect();
	assert_eq!(children.len(), 3);

	let child_position = |id: usize| {
		children.iter().position(|child| *child == id).expect("matched node is an owner child")
	};
	let index_pairs = |prepared: &pyglot::structural::StructuralQuery| -> Vec<(usize, usize)> {
		query(doc.tree(), prepared)
			.unwrap()
			.into_iter()
			.map(|matched| {
				// One embedding is one root plus one distinct node per child pattern, in
				// pattern order; captures carry the same two nodes as this match's group.
				assert_eq!(matched.root, root_id);
				assert_eq!(matched.matched_nodes.len(), 3);
				let group: Vec<(&str, usize)> =
					matched.captures.iter().map(|(name, id)| (name.as_str(), child_position(*id))).collect();
				assert_eq!(group[0].0, "first");
				assert_eq!(group[1].0, "second");
				(group[0].1, group[1].1)
			})
			.collect()
	};

	let qualified = structural
		.compile_query("(component:Items item:(component:Item) @first item:(component:Item) @second)")
		.unwrap();
	let qualified_pairs = index_pairs(&qualified);
	assert_eq!(qualified_pairs, [(0, 1), (0, 2), (1, 2)]);
	assert!(qualified_pairs.iter().all(|(first, second)| first < second));

	// The identical shape with no role constraint enumerates the same positions, because
	// every Item child is role-bound here: qualification filtered eligibility instead of
	// multiplying candidates outside the subsequence.
	let unqualified = structural
		.compile_query("(component:Items (component:Item) @first (component:Item) @second)")
		.unwrap();
	assert_eq!(index_pairs(&unqualified), qualified_pairs);

	// Captures are grouped per embedding, not flattened across embeddings.
	let qualified_matches = query(doc.tree(), &qualified).unwrap();
	assert_eq!(
		qualified_matches[0].captures.iter().map(|(name, id)| (name.as_str(), *id)).collect::<Vec<_>>(),
		vec![("first", children[0]), ("second", children[1])]
	);

	// A role that binds only the first child leaves the second pattern no later position to
	// occupy, so the correct answer is no embeddings at all. Reporting a (0, 0) pair, or
	// any pair that reuses the head child, would mean the role selected outside the
	// subsequence and paired a child with itself.
	let head_only =
		ParserPlan::build_with_roles("axiom Pair; Pair = @head Item Item; Item = \"a\";").unwrap();
	let head_structural = StructuralPlan::new(&head_only);
	let head_doc = StructuralDocument::parse(&head_structural, &scanner, "aa").unwrap();
	let head_pair = head_structural
		.compile_query("(component:Pair head:(component:Item) @first head:(component:Item) @second)")
		.unwrap();
	assert!(query(head_doc.tree(), &head_pair).unwrap().is_empty());
	let bare_pair = head_structural
		.compile_query("(component:Pair (component:Item) @first (component:Item) @second)")
		.unwrap();
	let bare_matches = query(head_doc.tree(), &bare_pair).unwrap();
	assert_eq!(bare_matches.len(), 1);
	assert_eq!(
		bare_matches[0].captures.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
		vec!["first", "second"]
	);
}

#[test]
fn same_kind_optional_prefix_keeps_the_existing_determinization_boundary() {
	let plain = ParserPlan::build("axiom S; S = A? A; A = \"a\";")
		.err()
		.expect("existing source-position determinization limitation remains");
	let annotated = ParserPlan::build_with_roles("axiom S; S = A? @target A; A = \"a\";")
		.err()
		.expect("role metadata must not change source-position determinization");
	assert_eq!(format!("{plain:?}"), format!("{annotated:?}"));
	assert!(format!("{plain:?}").contains("RequiresDeterminization"));
}

#[test]
fn nullable_callee_invocation_is_a_present_role_child_without_a_text_span() {
	let parser =
		ParserPlan::build_with_roles(r#"axiom Root; Root = @empty Empty @suffix "z"; Empty = "a"?;"#)
			.unwrap();
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	spec.emit_literal("z", "z");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, "z").unwrap();
	let FieldOutcome::Present(empty) = doc.root_node().field("empty") else {
		panic!("nullable callee is still one caller child")
	};
	assert_eq!(empty.kind(), "Empty");
	assert_eq!(empty.span(), None);
	assert_eq!(empty.children().count(), 0);
	let FieldOutcome::Present(suffix) = doc.root_node().field("suffix") else {
		panic!("suffix present")
	};
	assert_eq!(suffix.kind(), "z");
	assert_eq!(suffix.text(), Some("z"));
}

#[test]
fn authored_label_and_target_spans_are_utf8_byte_ranges() {
	let source = "# λ\naxiom S; S = @key \"λ\";";
	let parser = ParserPlan::build_with_roles(source).unwrap();
	let role = parser
		.authored_roles()
		.expect("build_with_roles embeds the projection")
		.role("S", "key")
		.unwrap();
	let label_start = source.find("@key").unwrap();
	let target_start = source.find("\"λ\"").unwrap();
	let declaration = role.declaration_span();
	assert_eq!((declaration.start, declaration.end), (label_start, label_start + "@key".len()));
	let target = role.target_span();
	assert_eq!((target.start, target.end), (target_start, target_start + "\"λ\"".len()));
}

#[test]
fn role_annotations_preserve_recognition_bytes_and_source_events() {
	const PLAIN: &str = "axiom Pair; Pair = Item Item; Item = \"x\";";
	const ANNOTATED: &str = "axiom Pair; Pair = @left Item @right Item; Item = \"x\";";
	let plain = ParserPlan::build(PLAIN).unwrap();
	let annotated = ParserPlan::build(ANNOTATED).unwrap();
	assert_eq!(plain.canonical_grammar_bytes(), annotated.canonical_grammar_bytes());

	let mut spec = LexicalSpec::builder();
	spec.emit_literal("x", "x");
	let scanner_plan = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	for source in ["xx", "x"] {
		let mut plain_scanner = GlobalScanner::new(source, &scanner_plan);
		let mut role_scanner = GlobalScanner::new(source, &scanner_plan);
		let mut plain_events = EventLog::default();
		let mut role_events = EventLog::default();
		let plain_result = plain.parse_observed(&mut plain_scanner, &mut plain_events);
		let role_result = annotated.parse_observed(&mut role_scanner, &mut role_events);
		assert_eq!(plain_result.is_ok(), role_result.is_ok());
		assert_eq!(plain_events, role_events);
	}
}

#[derive(Default, Debug, PartialEq, Eq)]
struct EventLog(Vec<String>);

impl SourceParseObserver for EventLog {
	fn on_event(&mut self, event: SourceParseEvent<'_>) {
		self.0.push(match event {
			SourceParseEvent::TerminalRead { terminal, span } => format!("terminal:{terminal}:{span:?}"),
			SourceParseEvent::ComponentReduced { component, arity } => {
				format!("component:{component}:{arity}")
			}
			SourceParseEvent::Accepted => "accepted".into(),
			SourceParseEvent::Failed { kind } => format!("failed:{kind:?}"),
		});
	}
}

/// A role constraint removes candidate positions; it never reorders or duplicates the
/// remaining ones. Mixing one qualified child with one unqualified child in the same
/// pattern is where the two mechanisms are observable together: the qualified slot may
/// only use positions its role binds, while the unqualified slot still ranges over every
/// later position, including a position another role binds.
#[test]
fn mixed_qualified_and_unqualified_children_compose_eligibility_with_position_order() {
	let parser = ParserPlan::build_with_roles(
		"axiom Roles; Roles = @first Item Item @last Item; Item = \"a\" | \"b\" | \"c\";",
	)
	.unwrap();
	let mut spec = LexicalSpec::builder();
	for letter in ["a", "b", "c"] {
		spec.emit_literal(letter, letter);
	}
	spec.skip_regex(r"\s+");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, "a b c").unwrap();

	let positions = |prepared| -> Vec<(usize, usize)> {
		query(doc.tree(), prepared)
			.unwrap()
			.into_iter()
			.map(|matched| {
				let captured = matched
					.captures
					.iter()
					.map(|(_, id)| {
						doc
							.root_node()
							.children()
							.position(|child| child.id() == *id)
							.expect("captured node is an owner child")
					})
					.collect::<Vec<_>>();
				(captured[0], captured[1])
			})
			.collect()
	};

	// @first binds only child zero, so the unqualified partner may still take child one
	// or child two: filtering narrowed the head, not the tail.
	let head_bound = structural
		.compile_query("(component:Roles first:(component:Item) @head (component:Item) @tail)")
		.unwrap();
	assert_eq!(positions(&head_bound), [(0, 1), (0, 2)]);

	// Mirror image: the unqualified head keeps every position that still leaves room,
	// and @last prunes the embeddings that cannot end at child two.
	let tail_bound = structural
		.compile_query("(component:Roles (component:Item) @head last:(component:Item) @tail)")
		.unwrap();
	assert_eq!(positions(&tail_bound), [(0, 2), (1, 2)]);

	// The same shape with no role constraint is the strict superset; the middle child is
	// unbound, so qualification removed embeddings by position, not by re-picking siblings.
	let unqualified = structural
		.compile_query("(component:Roles (component:Item) @head (component:Item) @tail)")
		.unwrap();
	assert_eq!(positions(&unqualified), [(0, 1), (0, 2), (1, 2)]);
}

/// The unsatisfiable-suffix case where the role binds a late position instead of the head
/// is a different failure than the head-only case: every eligible position for the leading
/// qualified pattern leaves the following pattern without a position.
///
/// The preflight that turns "no embedding exists" into an empty answer is internal to the
/// enumerator, so the public assertion is that the empty answer is a completed one: it is
/// returned under an explicit work budget that the unqualified sibling query also satisfies,
/// not as a budget failure.
#[test]
fn qualified_pattern_bound_to_a_late_position_leaves_no_room_for_its_suffix() {
	let parser =
		ParserPlan::build_with_roles("axiom Pair; Pair = Item @tail Item; Item = \"a\";").unwrap();
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, "aa").unwrap();

	let qualified = structural
		.compile_query("(component:Pair tail:(component:Item) @first (component:Item) @second)")
		.unwrap();
	let exhausted = query_with_budgets(doc.tree(), &qualified, 16, 1000);
	let embeddings = exhausted.expect("no embedding is a completed answer, not budget exhaustion");
	assert!(embeddings.is_empty());

	// The identical unqualified shape does embed, so the empty answer above came from role
	// eligibility at the only bound position, not from the child count of the owner.
	let bare = structural
		.compile_query("(component:Pair (component:Item) @first (component:Item) @second)")
		.unwrap();
	assert_eq!(query_with_budgets(doc.tree(), &bare, 16, 1000).unwrap().len(), 1);
}

/// Capture names, their order and their resolved text belong to one embedding. A capture
/// list flattened across embeddings would keep the names and the order intact while
/// pairing the text of one embedding with the node id of another.
#[test]
fn two_child_captures_in_one_embedding_carry_their_own_resolved_text() {
	let (parser, scanner) = range_parser();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, "a step b to c").unwrap();
	let root_id = doc.root_node().id();

	let prepared = structural
		.compile_query(
			"(component:Range start:(component:Expression) @from end:(component:Expression) @to)",
		)
		.unwrap();
	let matches = query(doc.tree(), &prepared).unwrap();
	assert_eq!(matches.len(), 1);
	let matched = &matches[0];
	assert_eq!(matched.root, root_id);
	assert_eq!(
		matched.captures.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
		vec!["from", "to"]
	);
	assert_eq!(
		matched.captures.iter().map(|(_, id)| doc.text(*id)).collect::<Vec<_>>(),
		vec![Some("a"), Some("c")]
	);
	// matched_nodes is root-first in pattern traversal order, so it identifies the same
	// embedding as the capture group even when a later query drops the captures.
	assert_eq!(matched.matched_nodes.first(), Some(&root_id));
	assert_eq!(
		matched.matched_nodes[1..],
		matched.captures.iter().map(|(_, id)| *id).collect::<Vec<_>>()[..]
	);

	// Across several embeddings each group stays internally consistent: the text quoted by
	// one embedding is the text of that embedding's own captured nodes.
	let list = ParserPlan::build_with_roles(
		"axiom Roles; Roles = @first Item Item @last Item; Item = \"a\" | \"b\" | \"c\";",
	)
	.unwrap();
	let mut spec = LexicalSpec::builder();
	for letter in ["a", "b", "c"] {
		spec.emit_literal(letter, letter);
	}
	spec.skip_regex(r"\s+");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let list_structural = StructuralPlan::new(&list);
	let list_doc = StructuralDocument::parse(&list_structural, &scanner, "a b c").unwrap();
	let mixed = list_structural
		.compile_query("(component:Roles first:(component:Item) @head (component:Item) @tail)")
		.unwrap();
	let root_id = list_doc.root_node().id();
	let groups = query(list_doc.tree(), &mixed)
		.unwrap()
		.into_iter()
		.map(|matched| {
			assert_eq!(matched.root, root_id);
			assert_eq!(
				matched.captures.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
				vec!["head", "tail"]
			);
			assert_eq!(
				matched.matched_nodes,
				std::iter::once(root_id)
					.chain(matched.captures.iter().map(|(_, id)| *id))
					.collect::<Vec<_>>()
			);
			matched.captures.iter().map(|(_, id)| list_doc.text(*id)).collect::<Vec<_>>()
		})
		.collect::<Vec<_>>();
	assert_eq!(groups, vec![vec![Some("a"), Some("b")], vec![Some("a"), Some("c")]]);
}

/// The completed-match cap must bind a role-qualified query exactly as it binds an
/// unqualified one, and exceeding it must be reported as a cap rather than answered with
/// the prefix it would have truncated.
#[test]
fn result_limit_on_a_role_qualified_query_is_reported_as_a_limit() {
	let parser =
		ParserPlan::build_with_roles("axiom Items; Items = @item Item+; Item = \"a\";").unwrap();
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, "aaa").unwrap();
	let qualified = structural
		.compile_query("(component:Items item:(component:Item) @first item:(component:Item) @second)")
		.unwrap();

	// Three role-bound children give exactly three ordered distinct pairs, so a limit of
	// three is a complete answer and a limit of two has nothing to legitimately truncate.
	assert_eq!(query_with_limit(doc.tree(), &qualified, 3).unwrap().len(), 3);
	let limited = query_with_limit(doc.tree(), &qualified, 2).unwrap_err();
	assert_eq!(
		limited.cause(),
		pyglot::structural::QueryFailureCause::CompletedMatchLimitExceeded,
		"{limited:?}"
	);
	assert!(
		!limited.0.contains("budget"),
		"a cap hit must not be reported as work exhaustion: {limited:?}"
	);
	let unqualified = structural
		.compile_query("(component:Items (component:Item) @first (component:Item) @second)")
		.unwrap();
	let unqualified_limited = query_with_limit(doc.tree(), &unqualified, 2).unwrap_err();
	assert_eq!(unqualified_limited, limited);
}

/// Role-edge inspections are charged search work, so a role-qualified query costs strictly
/// more work than the unqualified query producing the identical embeddings, and the
/// exhaustion must surface as an explicit budget failure.
#[test]
fn role_edge_inspections_add_charged_work_that_exhausts_an_explicit_budget() {
	let parser =
		ParserPlan::build_with_roles("axiom Items; Items = @item Item+; Item = \"a\";").unwrap();
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, "aaaaaaa").unwrap();
	let qualified = structural
		.compile_query("(component:Items item:(component:Item) @first item:(component:Item) @second)")
		.unwrap();
	let unqualified = structural
		.compile_query("(component:Items (component:Item) @first (component:Item) @second)")
		.unwrap();

	// Both shapes embed the same seven children into the same twenty-one pairs, so any
	// difference in charged work is attributable to the role-edge inspections alone.
	let complete = query(doc.tree(), &qualified).unwrap();
	assert_eq!(complete.len(), 21);
	assert_eq!(query(doc.tree(), &unqualified).unwrap(), complete);

	let affordable = (1..4096)
		.find(|work| query_with_budgets(doc.tree(), &unqualified, 64, *work).is_ok())
		.expect("the unqualified enumeration completes under some small budget");
	let charged = query_with_budgets(doc.tree(), &qualified, 64, affordable).unwrap_err();
	assert_eq!(
		charged.cause(),
		pyglot::structural::QueryFailureCause::SearchWorkBudgetExhausted,
		"{charged:?}"
	);
	assert_eq!(query_with_budgets(doc.tree(), &qualified, 64, 4096).unwrap(), complete);

	// Work is charged per query call: the feasibility memo is not carried across calls, so
	// repeating the scan reproduces the same exhaustion instead of getting cheaper.
	assert_eq!(query_with_budgets(doc.tree(), &qualified, 64, affordable).unwrap_err(), charged);

	// A larger owner repeats the feasibility scan over more candidate positions and needs a
	// strictly larger budget to complete, pinning that scanning is work, not free memo.
	let wide = StructuralDocument::parse(&structural, &scanner, "aaaaaaaaa").unwrap();
	let wide_affordable = (1..8192)
		.find(|work| query_with_budgets(wide.tree(), &qualified, 64, *work).is_ok())
		.expect("the larger owner completes under a larger budget");
	assert!(affordable < wide_affordable, "{affordable} >= {wide_affordable}");
}

/// Caller-supplied positional roles do not become authored role schema: field lookup may
/// use the checked position, but authored field queries require a source-bound projection.
#[test]
fn positional_role_metadata_does_not_resolve_an_authored_field_query() {
	let parser = ParserPlan::build("axiom Pair; Pair = Item Item; Item = \"a\";").unwrap();
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let positional = StructuralPlan::with_roles(
		&parser,
		[StructuralRole::new("Pair", "head", "Item", false, 0, false)],
	)
	.unwrap();
	let doc = StructuralDocument::parse(&positional, &scanner, "aa").unwrap();

	// Field lookup uses this positional contract, but query field syntax resolves authored
	// role names only; the two metadata sources are intentionally not interchangeable.
	assert!(matches!(doc.root_node().field("head"), FieldOutcome::Present(_)));
	let unresolved = positional.compile_query("(component:Pair head:(component:Item) @head)");
	assert!(unresolved.unwrap_err().0.contains("unknown authored role"));

	// Distinct role labels on competing same-kind alternatives require source-position
	// determinization, which this lowering rejects before role projection is prepared.
	let ambiguous = ParserPlan::build_with_roles("axiom S; S = @one Item | @two Item; Item = \"a\";")
		.err()
		.expect("role-labelled duplicate alternatives still need determinization");
	assert!(format!("{ambiguous:?}").contains("RequiresDeterminization"));
}

/// One plan can carry both role sources at once: an authored `@head` written in the
/// grammar and a caller-declared position registered for the same owner and name. The
/// authored field answers, because authored evidence is bound to the source snapshot and
/// a caller-supplied position does not override what the grammar says; the positional
/// declaration stays reachable under any name the authored projection does not declare.
/// The two children deliberately have *different* kinds, so the answer identifies which
/// contract served the lookup instead of leaving both readings compatible with it.
#[test]
fn an_authored_field_answers_a_name_both_role_sources_declare() {
	let parser =
		ParserPlan::build_with_roles("axiom Pair; Pair = @head Item Tail; Item = \"a\"; Tail = \"b\";")
			.expect("role grammar compiles");
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	spec.emit_literal("b", "b");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();

	// Same name on both sides: authored `@head` binds child zero (Item), the registered
	// position claims child one (Tail).
	let shadowed = StructuralPlan::with_roles(
		&parser,
		[StructuralRole::new("Pair", "head", "Tail", false, 1, false)],
	)
	.unwrap();
	let doc = StructuralDocument::parse(&shadowed, &scanner, "ab").unwrap();
	let FieldOutcome::Present(node) = doc.root_node().field("head") else {
		panic!("the authored head binds a child");
	};
	assert_eq!(node.kind(), "Item", "the authored binding answers, not the same-named position");

	// A name no authored role claims still consults the caller-declared contract, so the
	// presence of an authored projection does not switch positional roles off wholesale.
	let declared = StructuralPlan::with_roles(
		&parser,
		[StructuralRole::new("Pair", "second", "Tail", false, 1, false)],
	)
	.unwrap();
	let doc = StructuralDocument::parse(&declared, &scanner, "ab").unwrap();
	let FieldOutcome::Present(node) = doc.root_node().field("second") else {
		panic!("the declared position is consulted for an undeclared name");
	};
	assert_eq!(node.kind(), "Tail", "the positional contract answers what no role declares");
}

/// The two cases pinned elsewhere are extremes. A role bound to every child of a repeated
/// owner makes the qualified enumeration equal the unqualified one, so any filter that also
/// admits kind-matching siblings passes. A role bound to exactly one leading child makes the
/// qualified enumeration empty, so any filter that ends up with no usable pair passes.
/// Neither extreme separates the implemented rule from either of two wrong implementations:
/// a filter that unions the role-bound positions with the kind-matching sibling positions,
/// and an enumerator that takes the cartesian product of each pattern's bound positions and
/// then sorts and dedupes the tuples.
///
/// Five same-kind children with the authored role on the middle position, index two, and a
/// second authored role on the trailing position, index four, separate them. Positions zero,
/// one and three match the kind but belong to no authored role. A filter that unioned
/// role-bound positions with kind-matching siblings answers nine pairs for the mid-then-tail
/// pattern and six for the reverse; an enumerator over the cartesian product of the two bound
/// sets followed by sorting and deduplication answers (2, 4) for both pattern orders, because
/// sorting discards which pattern was written first. The implemented rule answers exactly one
/// ordered pair for the forward order and no embeddings for the reversed order.
///
/// The invariant these numbers protect: a role constraint filters which children of one
/// owner are eligible for the pattern that names it, while unqualified children of the same
/// owner keep ordered, distinct subsequence matching. The qualified enumeration is a strict
/// subset of the unqualified enumeration over the same positions, and no qualified pair may
/// depend on an unbound position qualifying.
#[test]
fn qualified_patterns_on_a_middle_and_a_trailing_position_admit_only_bound_positions() {
	let parser = ParserPlan::build_with_roles(
		"axiom Roles; Roles = Item Item @middle Item Item @tail Item; Item = \"a\";",
	)
	.unwrap();
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let structural = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&structural, &scanner, "aaaaa").unwrap();
	let root_id = doc.root_node().id();
	let child_count = doc.root_node().children().count();
	assert_eq!(child_count, 5);

	let roles: Vec<&str> = structural.schema().authored_roles("Roles").map(|r| r.name()).collect();
	assert_eq!(roles, ["middle", "tail"]);

	let bound_roles: Vec<(String, Vec<usize>)> = structural
		.schema()
		.authored_roles("Roles")
		.map(|role| {
			let bound = (0..child_count)
				.filter(|index| {
					query(
						doc.tree(),
						&structural
							.compile_query(&format!("(component:Roles {}:(component:Item))", role.name()))
							.unwrap(),
					)
					.unwrap()
					.iter()
					.any(|matched| {
						doc.root_node().children().nth(*index).expect("index is an owner child").id()
							== matched.matched_nodes[1]
					})
				})
				.collect();
			(role.name().to_string(), bound)
		})
		.collect();
	assert_eq!(bound_roles, vec![("middle".to_string(), vec![2]), ("tail".to_string(), vec![4])]);

	let positions = |pattern: &str| -> Vec<(usize, usize)> {
		query(doc.tree(), &structural.compile_query(pattern).unwrap())
			.unwrap()
			.into_iter()
			.map(|matched| {
				assert_eq!(matched.root, root_id);
				let captured = matched
					.captures
					.iter()
					.map(|(_, id)| {
						doc
							.root_node()
							.children()
							.position(|child| child.id() == *id)
							.expect("captured node is an owner child")
					})
					.collect::<Vec<_>>();
				assert_ne!(captured[0], captured[1], "one embedding never reuses a position");
				assert!(captured[0] < captured[1], "positions follow pattern order");
				(captured[0], captured[1])
			})
			.collect()
	};

	// Written order first, pattern order second: the middle pattern may use only position
	// two and the trailing pattern only position four, so exactly one ordered pair embeds.
	let forward = positions("(component:Roles middle:(component:Item) @f tail:(component:Item) @s)");
	assert_eq!(forward, [(2, 4)]);

	// The same two bound sets with the patterns written the other way round embed nothing.
	// Position four cannot be followed by position two, and the role on position two does not
	// license the leading pattern to stand in for it.
	let reversed = positions("(component:Roles tail:(component:Item) @f middle:(component:Item) @s)");
	assert_eq!(reversed, []);

	// The unqualified shape over the identical five positions is the strict superset: ten
	// ordered distinct pairs. Every unqualified pair that the qualified answer omits uses at
	// least one of positions zero, one or three, which match the kind but are bound to no
	// authored role, so the narrowing came from eligibility and not from re-picking siblings.
	let unqualified = positions("(component:Roles (component:Item) @f (component:Item) @s)");
	assert_eq!(
		unqualified,
		[(0, 1), (0, 2), (0, 3), (0, 4), (1, 2), (1, 3), (1, 4), (2, 3), (2, 4), (3, 4)]
	);
	assert!(forward.iter().all(|pair| unqualified.contains(pair)));
	assert_ne!(forward, unqualified);
	let unbound = [0usize, 1, 3];
	assert!(
		forward.iter().all(|(first, second)| !unbound.contains(first) && !unbound.contains(second)),
		"a qualified pair must not depend on an unbound position: {forward:?}"
	);
}

// Role-qualified children still occupy increasing, distinct positions in pattern order;
// naming the later role first therefore cannot form an embedding.
#[test]
fn a_pattern_naming_the_later_authored_role_first_matches_nothing() {
	let parser =
		ParserPlan::build_with_roles("axiom Roles; Roles = @lead Item Item @lag Item; Item = \"a\";")
			.expect("grammar with a leading and a trailing authored role compiles");
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a".to_owned());
	let scanner = GlobalScannerPlan::build_default(&spec.build()).expect("scanner compiles");
	let structural = StructuralPlan::new(&parser);
	let document = StructuralDocument::parse(&structural, &scanner, "aaa").expect("parses");
	let reversed = structural
		.compile_query(
			"(component:Roles lag:(component:Item) @lag_first lead:(component:Item) @lead_second)",
		)
		.expect("reversed role qualified pattern compiles");
	assert!(
		query(document.tree(), &reversed).expect("query succeeds").is_empty(),
		"the lag role binds only after the lead role, so the pair cannot be an increasing subsequence"
	);
	let forward = structural
		.compile_query(
			"(component:Roles lead:(component:Item) @lead_first lag:(component:Item) @lag_second)",
		)
		.expect("forward role qualified pattern compiles");
	let pairs = query(document.tree(), &forward)
		.expect("query succeeds")
		.iter()
		.map(|matched| {
			matched
				.captures
				.iter()
				.map(|(_, id)| {
					document.root_node().children().position(|child| child.id() == *id).expect("child")
				})
				.collect::<Vec<_>>()
		})
		.collect::<Vec<_>>();
	assert_eq!(
		pairs,
		[[0, 2]],
		"only the annotated child is eligible for the lead qualifier, so exactly one pair exists"
	);
	// Each annotation targets one atomic occurrence: the middle Item is not eligible
	// for `lead`, leaving exactly one increasing pairing with the trailing `lag` child.
}

// A larger owner makes omissions and duplicate/reordered triples observable against
// the complete set of increasing subsequences, rather than only checking a small fixture.
#[test]
fn role_qualified_triples_are_enumerated_as_increasing_subsequences_at_scale() {
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a".to_owned());
	spec.emit_literal("b", "b".to_owned());
	let scanner = GlobalScannerPlan::build_default(&spec.build()).expect("scanner compiles");
	let children = 24usize;
	// The leading child carries a different authored role so that a matcher which ignored the
	// `item` qualifier and answered over every child would return different triples. Without it
	// this pattern is extensionally identical to the unqualified one and proves nothing about
	// qualification, only about ordering.
	let parser =
		ParserPlan::build_with_roles("axiom Bag; Bag = @other Item @item Item+; Item = \"a\";")
			.expect("repeated role grammar with a distractor role compiles");
	let structural = StructuralPlan::new(&parser);
	let document =
		StructuralDocument::parse(&structural, &scanner, &"a".repeat(children + 1)).expect("parses");
	let prepared = structural
		.compile_query(
			"(component:Bag item:(component:Item) @first item:(component:Item) @second item:(component:Item) @third)",
		)
		.expect("triple query compiles");
	let triples = query(document.tree(), &prepared)
		.expect("query succeeds")
		.iter()
		.map(|matched| {
			// Captures arrive in root-first pattern traversal order. Asserting the names checks
			// that contract, and nothing more: every tuple this pattern admits is already
			// strictly increasing, so an engine sorting captures by node position would produce
			// the same names and the same tuples. Whether the two orders are told apart is pinned
			// by the test above this one, which pins that a pattern naming the later authored role
			// first matches nothing rather than matching backwards.
			let names = matched.captures.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>();
			assert_eq!(names, ["first", "second", "third"], "captures must follow pattern order");
			let positions = matched
				.captures
				.iter()
				.map(|(_, id)| {
					document
						.root_node()
						.children()
						.position(|child| child.id() == *id)
						.expect("captured child")
				})
				.collect::<Vec<_>>();
			(positions[0], positions[1], positions[2])
		})
		.collect::<Vec<_>>();
	let owned_positions: Vec<usize> = (1..children + 1).collect();
	let item_positions: &[usize] = &owned_positions;
	let expected = item_positions
		.iter()
		.flat_map(|&first| {
			item_positions.iter().filter(move |&&second| second > first).flat_map(move |&second| {
				item_positions
					.iter()
					.filter(move |&&third| third > second)
					.map(move |&third| (first, second, third))
			})
		})
		.collect::<Vec<_>>();
	// Negative control, kept inside the test rather than run once by hand: dropping the role
	// qualifier over the same document must change the answer, because the first child carries a
	// different authored role and only the unqualified pattern may bind it. If the two queries ever
	// agree again, this test has stopped proving anything about qualification.
	let unqualified = structural
		.compile_query(
			"(component:Bag (component:Item) @first (component:Item) @second (component:Item) @third)",
		)
		.expect("unqualified triple query compiles");
	let unqualified_triples = query(document.tree(), &unqualified)
		.expect("unqualified query succeeds")
		.iter()
		.map(|matched| {
			matched
				.captures
				.iter()
				.map(|(_, id)| {
					document.root_node().children().position(|child| child.id() == *id).expect("child")
				})
				.collect::<Vec<_>>()
		})
		.collect::<Vec<_>>();
	assert!(
		unqualified_triples.iter().any(|captured| captured.first() == Some(&0)),
		"the unqualified query never binds the child carrying the other role, so the qualified enumeration has no control"
	);
	assert!(
		triples.iter().all(|(first, second, third)| *first != 0 && *second != 0 && *third != 0),
		"a qualified triple must never reference the child bound to the other authored role"
	);
	assert_ne!(
		triples.len(),
		unqualified_triples.len(),
		"qualified and unqualified enumerations must not coincide on a document holding a same-kind child of another role"
	);
	assert_eq!(
		triples, expected,
		"a role qualified triple must enumerate every strictly increasing subsequence, once, in order"
	);
}

#[test]
fn the_node_size_quoted_by_the_architecture_document_holds() {
	// This layout value is cited by the architecture document; keep the cited
	// storage figure tied to the compiled representation.
	assert_eq!(std::mem::size_of::<pyglot::structural::StructuralNode>(), 72);
}

/// Diagnostic probe that prints the smallest successful work budget for several role
/// layouts. It asserts only that each case has an adjacent failure/success boundary;
/// those costs do not establish how candidate positions are constructed. Enumeration
/// semantics are asserted separately by the tests comparing complete position sets.
#[test]
fn probe_qualified_pair_work_costs() {
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	spec.skip_regex(r"\s+");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).unwrap();
	let cases: [(&str, &str, &str, &str); 11] = [
		(
			"A single 5c",
			"axiom Roles; Roles = Item Item @middle Item Item @tail Item; Item = \"a\";",
			"aaaaa",
			"(component:Roles middle:(component:Item) @f tail:(component:Item) @s)",
		),
		(
			"B lead3 lag2 5c",
			"axiom Roles; Roles = @lead Item Item Item @lag Item Item; Item = \"a\";",
			"aaaaa",
			"(component:Roles lead:(component:Item) @f lag:(component:Item) @s)",
		),
		(
			"B2 lag first 5c",
			"axiom Roles; Roles = @lead Item Item Item @lag Item Item; Item = \"a\";",
			"aaaaa",
			"(component:Roles lag:(component:Item) @f lead:(component:Item) @s)",
		),
		(
			"C lead5 lag4 9c",
			"axiom Roles; Roles = @lead Item Item Item Item Item @lag Item Item Item Item; Item = \"a\";",
			"aaaaaaaaa",
			"(component:Roles lead:(component:Item) @f lag:(component:Item) @s)",
		),
		(
			"C2 lag first 9c",
			"axiom Roles; Roles = @lead Item Item Item Item Item @lag Item Item Item Item; Item = \"a\";",
			"aaaaaaaaa",
			"(component:Roles lag:(component:Item) @f lead:(component:Item) @s)",
		),
		(
			"D lead2 lag2 5c",
			"axiom Roles; Roles = Item @lead Item Item @lag Item Item; Item = \"a\";",
			"aaaaa",
			"(component:Roles lead:(component:Item) @f lag:(component:Item) @s)",
		),
		(
			"E unqualified 9c",
			"axiom Roles; Roles = @lead Item Item Item Item Item @lag Item Item Item Item; Item = \"a\";",
			"aaaaaaaaa",
			"(component:Roles (component:Item) @f (component:Item) @s)",
		),
		(
			"G repeated role 3i",
			"axiom Bag; Bag = @item Item+; Item = \"a\";",
			"aaa",
			"(component:Bag item:(component:Item) @f item:(component:Item) @s)",
		),
		(
			"H repeated role 4i",
			"axiom Bag; Bag = @item Item+; Item = \"a\";",
			"aaaa",
			"(component:Bag item:(component:Item) @f item:(component:Item) @s)",
		),
		(
			"I repeated unqualified 4i",
			"axiom Bag; Bag = @item Item+; Item = \"a\";",
			"aaaa",
			"(component:Bag (component:Item) @f (component:Item) @s)",
		),
		(
			"F unqualified 5c",
			"axiom Roles; Roles = @lead Item Item Item @lag Item Item; Item = \"a\";",
			"aaaaa",
			"(component:Roles (component:Item) @f (component:Item) @s)",
		),
	];
	for (label, grammar, text, pattern) in cases {
		let built = ParserPlan::build_with_roles(grammar);
		if built.is_err() {
			println!("{label}: BUILD ERR {:?}", built.err());
			continue;
		}
		let parser = built.unwrap();
		let structural = StructuralPlan::new(&parser);
		let doc = StructuralDocument::parse(&structural, &scanner, text).unwrap();
		let prepared = match structural.compile_query(pattern) {
			Ok(prepared) => prepared,
			Err(err) => {
				println!("{label}: COMPILE ERR {:?}", err.0);
				continue;
			}
		};
		let matches = query(doc.tree(), &prepared).unwrap();
		let positions = matches
			.iter()
			.map(|matched| {
				let captured = matched
					.captures
					.iter()
					.map(|(_, id)| {
						doc.root_node().children().position(|child| child.id() == *id).expect("child")
					})
					.collect::<Vec<_>>();
				(captured[0], captured[1])
			})
			.collect::<Vec<_>>();
		let mut min_ok = None;
		let mut max_err = None;
		for work in 1usize..4096 {
			if query_with_budgets(doc.tree(), &prepared, 64, work).is_ok() {
				min_ok = Some(work);
				break;
			}
			max_err = Some(work);
		}
		let err_at_minus_one = min_ok
			.map(|m| query_with_budgets(doc.tree(), &prepared, 64, m - 1).map(|_| ()))
			.unwrap_or(Ok(()));
		// The probe prints numbers instead of asserting semantics, which is deliberate, but
		// without these it would keep passing if the shapes stopped producing a budget
		// boundary at all and merely printed two empty options.
		let (Some(ok), Some(err)) = (min_ok, max_err) else {
			panic!("{label}: no adjacent work-budget failure/success boundary was found");
		};
		assert_eq!(
			err + 1,
			ok,
			"{label}: the largest failing and smallest succeeding budgets are not adjacent"
		);
		println!(
			"{label}: children={} n={} min_ok={:?} max_err={:?} positions={positions:?} err_below={err_at_minus_one:?}",
			doc.root_node().children().count(),
			matches.len(),
			min_ok,
			max_err,
		);
	}
}

/// A role written on a repeated element is bound to every occurrence of that element, so two
/// pattern positions qualified by the same field must still enumerate the ordered distinct
/// pairs of those occurrences and never a pair that uses one occurrence twice.
///
/// These assertions pin successful and failing work-budget thresholds for these inputs. They
/// complement, but do not replace, the position-set assertions above: a work budget cannot
/// establish which candidate embeddings the matcher constructs.
#[test]
fn repeated_role_qualified_pair_enumerates_ordered_distinct_pairs() {
	let grammar = r#"
axiom Bag;
Bag = @item Item+;
Item = "a";
"#;
	let parser = ParserPlan::build_with_roles(grammar).expect("role grammar builds");
	let structural = StructuralPlan::new(&parser);
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	spec.skip_regex(r"\s+");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).expect("scanner");
	let pattern = "(component:Bag item:(component:Item) @first item:(component:Item) @second)";

	let three = StructuralDocument::parse(&structural, &scanner, "aaa").expect("three items");
	let positions = |document: &StructuralDocument| {
		let prepared = structural.compile_query(pattern).expect("qualified pair compiles");
		let matches = query_with_budgets(document.tree(), &prepared, 64, 4096).expect("query runs");
		matches
			.iter()
			.map(|matched| {
				let child = |name: &str| {
					let (_, id) =
						matched.captures.iter().find(|(capture, _)| capture == name).expect("capture present");
					document
						.root_node()
						.children()
						.position(|child| child.id() == *id)
						.expect("captured child belongs to the owner")
				};
				(child("first"), child("second"))
			})
			.collect::<Vec<_>>()
	};

	assert_eq!(positions(&three), vec![(0, 1), (0, 2), (1, 2)]);
	let four = StructuralDocument::parse(&structural, &scanner, "aaaa").expect("four items");
	assert_eq!(positions(&four), vec![(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)]);

	let prepared = structural.compile_query(pattern).expect("qualified pair compiles");
	assert!(
		query_with_budgets(three.tree(), &prepared, 64, 79).is_ok(),
		"three occurrences must fit the measured budget"
	);
	assert!(
		query_with_budgets(three.tree(), &prepared, 64, 78).is_err(),
		"one unit below the measured budget must fail rather than silently truncate"
	);
	assert!(
		query_with_budgets(four.tree(), &prepared, 64, 126).is_ok(),
		"four occurrences must fit the measured budget"
	);
	assert!(
		query_with_budgets(four.tree(), &prepared, 64, 125).is_err(),
		"the cost pin must move with the owner size"
	);
}

/// The authored projection is a value carried by the plan, not a second owner
/// threaded beside it: `build_with_roles` always embeds it and the recognition-only
/// `build` never does — for the same source text, with byte-identical canonical
/// recognition bytes. `StructuralPlan::new` and `RoleAwareSemanticFold::new` read
/// it back from the plan, so role-schema identity stays tied to the snapshot the
/// parser was built from while the absence of evidence stays a value a consumer
/// can observe (a refused role query), never a type it has to obtain from one
/// specific constructor.
#[test]
fn authored_projection_is_embedded_by_the_role_route_only() {
	let source = "axiom Pair; Pair = @left ITEM @right ITEM; ITEM = \"a\";";
	let with_roles = ParserPlan::build_with_roles(source).expect("role grammar compiles");
	let projection =
		with_roles.authored_roles().expect("the role route always embeds the projection");
	assert!(
		projection.role("Pair", "left").is_some() && projection.role("Pair", "right").is_some(),
		"the embedded projection describes the authored snapshot"
	);

	let recognition_only = ParserPlan::build(source).expect("same grammar, recognition only");
	assert!(
		recognition_only.authored_roles().is_none(),
		"the ordinary route fabricates no role evidence"
	);
	assert_eq!(
		with_roles.canonical_grammar_bytes(),
		recognition_only.canonical_grammar_bytes(),
		"the optional projection does not alter the recognition grammar"
	);

	// The discriminator between the two plans: missing evidence is refused, not
	// reported as an empty match, while the role-carrying plan resolves the same
	// query and binds the authored position.
	let pattern = "(Pair left: (ITEM) @first)";
	let refusal = StructuralPlan::new(&recognition_only).compile_query(pattern).unwrap_err();
	assert!(
		refusal.to_string().contains("unknown authored role"),
		"a plan without authored evidence refuses the role field: {refusal}"
	);
	let structural = StructuralPlan::new(&with_roles);
	let prepared = structural.compile_query(pattern).expect("role field resolves");
	let scanner = single_item_scanner();
	let document = StructuralDocument::parse(&structural, &scanner, "a a").expect("pair accepts");
	let root = document.root_node();
	let FieldOutcome::Present(left) = root.field("left") else {
		panic!("left binds the first child")
	};
	assert_eq!(left.text(), Some("a"));
	let matches = query(document.tree(), &prepared).expect("prepared query runs");
	assert!(!matches.is_empty(), "the role-qualified query binds the authored position");
}

/// Scanner for the `ITEM = "a"` pair grammar used by the route-invariant witness.
/// The bare literal in the grammar is the terminal identity `a`, so the scanner
/// emits `a` for the spelling `a`.
fn single_item_scanner() -> GlobalScannerPlan {
	let mut spec = LexicalSpec::builder();
	spec.emit_literal("a", "a");
	spec.skip_regex(r"\s+");
	GlobalScannerPlan::build_default(&spec.build()).expect("scanner compiles")
}
