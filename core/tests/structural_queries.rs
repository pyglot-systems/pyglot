use pyglot::lex::{GlobalScannerPlan, LexicalSpec};
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::{TargetSpan, TerminalSymbol};
use pyglot::pilot::types::TokenSource;
use pyglot::structural::{
	FieldOutcome, StructuralDocument, StructuralPlan, StructuralRole, compile_query, query,
};

const GRAMMAR: &str = r#"
axiom Document;
terminal STRING;
terminal NUMBER;
terminal LBRACE;
terminal RBRACE;
terminal COLON;
terminal COMMA;
terminal TRUE;
terminal FALSE;
Document = Object;
Object = LBRACE Members? RBRACE;
Members = Member (COMMA Member)*;
Member = STRING COLON Value;
Value = STRING | NUMBER | TRUE | FALSE | Object;
"#;

fn plans() -> (ParserPlan, GlobalScannerPlan) {
	let parser = ParserPlan::build(GRAMMAR).expect("grammar compiles");
	let mut spec = LexicalSpec::builder();
	spec.emit_regex(r#""([^"\\]|\\.)*""#, "STRING");
	spec.emit_regex(r"[0-9]+", "NUMBER");
	spec.emit_literal("{", "LBRACE");
	spec.emit_literal("}", "RBRACE");
	spec.emit_literal(":", "COLON");
	spec.emit_literal(",", "COMMA");
	spec.emit_literal("true", "TRUE");
	spec.emit_literal("false", "FALSE");
	spec.skip_regex(r"\s+");
	let scanner = GlobalScannerPlan::build_default(&spec.build()).expect("scanner compiles");
	(parser, scanner)
}

#[test]
fn grouped_query_captures_duplicate_members_and_exact_text() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let source = r#"{"x": 1, "x": false, "x": 2}"#;
	let doc = StructuralDocument::parse(&structural, &scanner, source).expect("valid JSON subset");
	let pattern = structural
		.compile_query(
			"(component:Member (terminal:STRING) @key (component:Value (terminal:NUMBER)) @value)",
		)
		.expect("query compiles");
	let matches = query(doc.tree(), &pattern).unwrap();
	assert_eq!(matches.len(), 2);
	assert_eq!(matches[0].captures.len(), 2);
	assert_eq!(doc.text(matches[0].captures[0].1), Some("\"x\""));
	assert_eq!(doc.text(matches[0].captures[1].1), Some("1"));

	let all_members = structural
		.compile_query("(component:Member (terminal:STRING) @key (component:Value))")
		.unwrap();
	let results = query(doc.tree(), &all_members).unwrap();
	assert_eq!(results.len(), 3, "duplicate keys remain separate matches");
	assert_eq!(doc.text(results[1].captures[0].1), Some("\"x\""));

	let unknown = compile_query("(component:Absent)").unwrap();
	assert!(
		pyglot::structural::validate_query(doc.schema(), &unknown).unwrap_err().0.contains("Absent")
	);
	let pair_query = structural
		.compile_query("(component:Members (component:Member) @first (component:Member) @second)")
		.unwrap();
	let pair_matches = query(doc.tree(), &pair_query).unwrap();
	assert_eq!(pair_matches.len(), 3, "ordered subsequence yields each embedding");
	assert_ne!(pair_matches[0].matched_nodes, pair_matches[1].matched_nodes);
	assert_eq!(pair_matches[0].captures.len(), 2);
	assert!(pyglot::structural::query_with_limit(doc.tree(), &pair_query, 2).is_err());
}

#[test]
fn feasibility_prunes_exponential_partial_embeddings_before_the_result_cap() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let source = format!(
		"{{{}}}",
		(0..25).map(|index| format!("\"k{index}\": {index}")).collect::<Vec<_>>().join(", ")
	);
	let doc = StructuralDocument::parse(&structural, &scanner, source).unwrap();
	let children = format!(
		"{} (terminal:LBRACE)",
		std::iter::repeat("(component:Member)").take(12).collect::<Vec<_>>().join(" ")
	);
	let impossible = structural.compile_query(&format!("(component:Members {children})")).unwrap();
	assert!(query(&doc.tree(), &impossible).unwrap().is_empty());
	assert!(pyglot::structural::query_with_budgets(doc.tree(), &impossible, 1, 1).is_err());

	let pruned_nested = structural.compile_query("(component:Object (component:Members (component:Member) @a (component:Member) @b) (terminal:LBRACE))").unwrap();
	assert!(pyglot::structural::query_with_limit(doc.tree(), &pruned_nested, 1).unwrap().is_empty());
}

#[test]
fn failed_input_never_returns_a_complete_document() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	assert!(StructuralDocument::parse(&structural, &scanner, "{\"x\": }").is_err());
}

#[test]
fn unicode_captures_keep_utf8_byte_spans_and_raw_spelling() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let source = r#"{"clé":"𝄞"}"#;
	let doc = StructuralDocument::parse(&structural, &scanner, source).unwrap();
	let query = structural
		.compile_query(
			"(component:Member (terminal:STRING) @key (component:Value (terminal:STRING)) @value)",
		)
		.unwrap();
	let matches = pyglot::structural::query(doc.tree(), &query).unwrap();
	assert_eq!(matches.len(), 1);
	assert_eq!(doc.text(matches[0].captures[0].1), Some("\"clé\""));
	assert_eq!(doc.text(matches[0].captures[1].1), Some("\"𝄞\""));
	let span = doc.tree().node(matches[0].captures[1].1).unwrap().span().unwrap();
	assert_eq!(span.end - span.start, "\"𝄞\"".len());
}

#[test]
fn malformed_query_is_rejected() {
	assert!(compile_query("(Member @key").is_err());
	assert!(compile_query("(Member) trailing").is_err());
}

struct ReversedSpan(TerminalSymbol, bool);
impl TokenSource for ReversedSpan {
	fn peek(&self) -> Option<TerminalSymbol> { (!self.1).then(|| self.0.clone()) }
	fn bump(&mut self) { self.1 = true; }
	fn token_span(&self) -> Option<TargetSpan> { Some(TargetSpan { start: 2, end: 1 }) }
}

#[test]
fn invalid_spans_report_the_specific_malformed_event() {
	let parser = ParserPlan::build("axiom Item\nterminal WORD\nItem = WORD").unwrap();
	let structural = StructuralPlan::new(&parser);
	let mut input = ReversedSpan(TerminalSymbol::terminal("WORD"), false);
	let error = pyglot::structural::StructuralTree::parse(&structural, &mut input, 5).unwrap_err();
	assert!(error.to_string().contains("reversed"));
}

struct NoSpans(Vec<TerminalSymbol>, usize);
impl TokenSource for NoSpans {
	fn peek(&self) -> Option<TerminalSymbol> { self.0.get(self.1).cloned() }
	fn bump(&mut self) { self.1 += usize::from(self.1 < self.0.len()); }
}

#[test]
fn matching_does_not_require_spans_or_fabricate_text() {
	let parser = ParserPlan::build("axiom Item\nterminal WORD\nItem = WORD").unwrap();
	let structural = StructuralPlan::new(&parser);
	let mut input = NoSpans(vec![TerminalSymbol::terminal("WORD")], 0);
	let tree = pyglot::structural::StructuralTree::parse(&structural, &mut input, 5).unwrap();
	let query = structural.compile_query("(component:Item (terminal:WORD) @word)").unwrap();
	let matched = pyglot::structural::query(&tree, &query).unwrap();
	assert_eq!(matched.len(), 1);
	assert_eq!(tree.node(matched[0].captures[0].1).unwrap().span(), None);
}

#[test]
fn prepared_query_rejects_foreign_schema_identity() {
	let (parser, scanner) = plans();
	let plan_a = StructuralPlan::new(&parser);
	let plan_b = StructuralPlan::new(&parser);
	let doc = StructuralDocument::parse(&plan_a, &scanner, "{}").unwrap();
	let foreign = plan_b.compile_query("(component:Object)").unwrap();
	let error = query(doc.tree(), &foreign).unwrap_err();
	assert!(error.0.contains("different structural schemas"));
	let native = plan_a.compile_query("(component:Object)").unwrap();
	assert_eq!(query(doc.tree(), &native).unwrap().len(), 1);
}

#[test]
fn low_work_budget_fails_explicitly_but_default_budget_completes() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let source = format!(
		"{{{}}}",
		(0..8).map(|index| format!("\"k{index}\": {index}")).collect::<Vec<_>>().join(", ")
	);
	let doc = StructuralDocument::parse(&structural, &scanner, source).unwrap();
	let pattern = structural.compile_query("(component:Member (terminal:STRING) @key)").unwrap();
	assert_eq!(query(doc.tree(), &pattern).unwrap().len(), 8);
	let exhausted = pyglot::structural::query_with_budgets(doc.tree(), &pattern, 100, 1).unwrap_err();
	assert_eq!(
		exhausted.cause(),
		pyglot::structural::QueryFailureCause::SearchWorkBudgetExhausted,
		"{exhausted:?}"
	);
}

#[test]
fn repeated_feasibility_scans_consume_the_work_budget() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let source = format!(
		"{{{}}}",
		(0..128).map(|index| format!("\"k{index}\": {index}")).collect::<Vec<_>>().join(", ")
	);
	let doc = StructuralDocument::parse(&structural, &scanner, source).unwrap();
	// LBRACE is a real kind in this grammar but never a direct child of
	// Members. The feasibility memo answers each node/pattern pair once, so
	// root-iteration and memo-state charging alone stay well below 5,000
	// units; the failing trailing pattern still rescans the remaining suffix
	// once per Member candidate. The per-candidate scan charge is what makes
	// this quadratic inspection visible to the advertised budget instead of
	// returning an empty result after unbounded work.
	let impossible =
		structural.compile_query("(component:Members (component:Member) (terminal:LBRACE))").unwrap();
	let exhausted =
		pyglot::structural::query_with_budgets(doc.tree(), &impossible, 100, 5_000).unwrap_err();
	assert_eq!(
		exhausted.cause(),
		pyglot::structural::QueryFailureCause::SearchWorkBudgetExhausted,
		"{exhausted:?}"
	);
	// The same query completes under the default budget and legitimately
	// reports no matches.
	assert!(query(doc.tree(), &impossible).unwrap().is_empty());
}

#[test]
fn named_roles_distinguish_present_absent_and_unavailable() {
	let (parser, scanner) = plans();
	// Member = STRING COLON Value, so positions 0 and 2 are the stable field
	// slots; position 1 is the separator. Document = Object has exactly one
	// child, so a required role at position 5 can never be observed.
	let structural = StructuralPlan::with_roles(
		&parser,
		[
			StructuralRole::new("Member", "key", "STRING", true, 0, false),
			StructuralRole::new("Member", "value", "Value", false, 2, false),
			StructuralRole::new("Document", "trailing", "Object", false, 5, false),
		],
	)
	.expect("roles resolve against the grammar schema");
	let doc = StructuralDocument::parse(&structural, &scanner, r#"{"a": 1}"#).unwrap();
	let member_query = structural.compile_query("(component:Member)").unwrap();
	let member = query(doc.tree(), &member_query).unwrap().remove(0).root;
	let view = doc.node_view(member).unwrap();
	let FieldOutcome::Present(key) = view.field("key") else { panic!("key present") };
	assert_eq!(key.kind(), "STRING");
	assert_eq!(key.text(), Some("\"a\""));
	let FieldOutcome::Present(value) = view.field("value") else { panic!("value present") };
	assert_eq!(value.kind(), "Value");
	assert_eq!(value.children().count(), 1);
	assert_eq!(view.field("unknown_role"), FieldOutcome::Unavailable);

	let root = doc.root_node();
	assert_eq!(root.kind(), "Document");
	// A required role with no observed child is Unavailable, not Absent: the
	// observation cannot confirm a slot that the grammar never produces.
	assert_eq!(root.field("trailing"), FieldOutcome::Unavailable);
	// Kinds without registered roles always answer Unavailable.
	let object_query = structural.compile_query("(component:Object)").unwrap();
	let object = query(doc.tree(), &object_query).unwrap().remove(0).root;
	assert_eq!(doc.node_view(object).unwrap().field("key"), FieldOutcome::Unavailable);
}

#[test]
fn optional_role_absence_requires_an_observed_short_child_list() {
	let (parser, scanner) = plans();
	// Object children are LBRACE Members? RBRACE; position 1 holds Members
	// only when the object is non-empty.
	let structural = StructuralPlan::with_roles(
		&parser,
		[
			StructuralRole::new("Object", "members", "Members", false, 1, true),
			StructuralRole::new("Object", "after_close", "Members", false, 3, true),
		],
	)
	.expect("role resolves");
	let filled = StructuralDocument::parse(&structural, &scanner, r#"{"a": 1}"#).unwrap();
	let object_query = structural.compile_query("(component:Object)").unwrap();
	let filled_object = query(filled.tree(), &object_query).unwrap().remove(0).root;
	let FieldOutcome::Present(members) = filled.node_view(filled_object).unwrap().field("members")
	else {
		panic!("non-empty object has a Members child")
	};
	assert_eq!(members.kind(), "Members");

	let empty = StructuralDocument::parse(&structural, &scanner, "{}").unwrap();
	let empty_object = query(empty.tree(), &object_query).unwrap().remove(0).root;
	// Observed child at position 1 is RBRACE, which contradicts the declared
	// target kind: fail closed instead of reporting Absent for a wrong slot.
	assert_eq!(empty.node_view(empty_object).unwrap().field("members"), FieldOutcome::Unavailable);
	// A genuinely missing position past the observed child list, declared
	// optional, is true Absence rather than a failure to confirm.
	assert_eq!(empty.node_view(empty_object).unwrap().field("after_close"), FieldOutcome::Absent);
}

#[test]
fn role_contracts_are_validated_when_the_plan_is_prepared() {
	let (parser, _) = plans();
	let unknown_owner = StructuralPlan::with_roles(
		&parser,
		[StructuralRole::new("Nope", "x", "STRING", true, 0, false)],
	);
	assert!(unknown_owner.map(drop).unwrap_err().0.contains("Nope"));
	let unknown_target = StructuralPlan::with_roles(
		&parser,
		[StructuralRole::new("Member", "x", "Nope", true, 0, false)],
	);
	assert!(unknown_target.map(drop).unwrap_err().0.contains("Nope"));
	let duplicate = StructuralPlan::with_roles(
		&parser,
		[
			StructuralRole::new("Member", "key", "STRING", true, 0, false),
			StructuralRole::new("Member", "key", "STRING", true, 0, false),
		],
	);
	assert!(duplicate.map(drop).unwrap_err().0.contains("duplicate"));
}
