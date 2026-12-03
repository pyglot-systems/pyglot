use pyglot::lex::{GlobalScanner, GlobalScannerPlan, LexicalSpec};
use pyglot::parser::{ParserPlan, ParserPlanWithRoles, SourceParseEvent, SourceParseObserver};
use pyglot::roles::AuthoredRoleDescriptor;
use pyglot::structural::{
	FieldOutcome, StructuralDocument, StructuralPlan, query, query_with_budgets,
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

fn range_parser() -> (ParserPlanWithRoles, GlobalScannerPlan) {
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
	let structural = StructuralPlan::with_authored_roles(&parser);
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
	let structural = StructuralPlan::with_authored_roles(&parser);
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
	assert_eq!(parser.parser().canonical_grammar_bytes(), renamed.parser().canonical_grammar_bytes());
	let renamed_structural = StructuralPlan::with_authored_roles(&renamed);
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
	let structural = StructuralPlan::with_authored_roles(&parser);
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
	let structural = StructuralPlan::with_authored_roles(&parser);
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
	let head_structural = StructuralPlan::with_authored_roles(&head_only);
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
	let structural = StructuralPlan::with_authored_roles(&parser);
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
	let role = parser.role_projection().role("S", "key").unwrap();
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
