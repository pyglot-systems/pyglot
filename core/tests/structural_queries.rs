use pyglot::lexer::{GlobalScannerPlan, LexicalSpec};
use pyglot::parser::ParserPlan;
use pyglot::pilot::token::{TargetSpan, TerminalSymbol};
use pyglot::pilot::types::TokenSource;
use pyglot::structural::{
	FieldOutcome, QueryFailureCause, StructuralDocument, StructuralPlan, StructuralRole,
	compile_query, query, query_with_budgets, query_with_limit,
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

/// A JSON object of `members` members gives one `Members` owner whose direct
/// children interleave `Member` and `COMMA`, so an ordered `(Member, Member)` pair
/// admits exactly one embedding per ordered distinct pair of member positions:
/// `members * (members - 1) / 2` embeddings under a single root. That is the shape
/// the completed-result cap has to survive — a tiny document whose one root admits
/// a combinatorial completed set.
fn members_source(members: usize) -> String {
	format!(
		"{{{}}}",
		(0..members).map(|index| format!("\"k{index}\": {index}")).collect::<Vec<_>>().join(", ")
	)
}

/// The captured texts of one embedding, in capture order, as the answer identity the
/// documented enumeration order is read against.
fn captured_texts(
	doc: &StructuralDocument,
	matches: &[pyglot::structural::QueryMatch],
) -> Vec<Vec<String>> {
	matches
		.iter()
		.map(|matched| {
			matched
				.captures
				.iter()
				.map(|(_, id)| doc.text(*id).expect("capture resolves to source text").to_string())
				.collect()
		})
		.collect()
}

/// The completed-result cap must bind while collecting, not only after one root's
/// whole embedding set has been built. Twenty members admit 190 pair embeddings
/// under their single `Members` root, and the embeddings, not the search that finds
/// them, dominate that document's cost — which is what makes the shape discriminating.
///
/// Both budgets are measured rather than hard-coded, so the pin moves with the
/// matcher instead of rotting:
///
/// - `full_budget` is the smallest work budget under which the complete 190-embedding
///   answer is produced.
/// - `cap_budget` is the smallest work budget under which a cap of two is reported as
///   a cap.
///
/// A collection that materialises a root's whole embedding set before consulting the
/// cap has to pay for all 190 embeddings before it can report two, so its `cap_budget`
/// sits just below `full_budget` (measured 1641 against 1647 before the cap was
/// enforced during collection). Bounding the collection instead reports the same cap
/// after a bounded prefix (measured 289), so the assertion that reporting a cap costs
/// less than half of the full search is the executable statement of "the work budget
/// does not pay for embeddings the caller's cap has already made irrelevant". The two
/// supporting assertions keep the measurement honest and the causes non-interchangeable:
/// one unit below `cap_budget` is still a work-budget refusal, and a search the cap can
/// never settle — a pattern that embeds nowhere — is one too.
#[test]
fn the_result_cap_binds_before_the_whole_root_embedding_set_is_built() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let source = members_source(20);
	let doc = StructuralDocument::parse(&structural, &scanner, &source).unwrap();
	let pair = structural
		.compile_query("(component:Members (component:Member) @first (component:Member) @second)")
		.unwrap();
	assert_eq!(query(doc.tree(), &pair).unwrap().len(), 190, "20 members admit 190 ordered pairs");

	let full_budget = (1..8192)
		.find(|work| query_with_budgets(doc.tree(), &pair, 190, *work).is_ok())
		.expect("the complete pair enumeration completes under a small budget");
	let cap_budget = (1..8192)
		.find(|work| {
			matches!(
				query_with_budgets(doc.tree(), &pair, 2, *work),
				Err(error) if error.cause() == QueryFailureCause::CompletedMatchLimitExceeded
			)
		})
		.expect("a cap of two is reported as a cap under a small budget");
	assert!(
		cap_budget * 2 < full_budget,
		"reporting a cap of two took {cap_budget} work units while the complete answer \
		 needs {full_budget}: a cap reached through a bounded collection cannot cost the \
		 work of the embeddings it excludes, so a figure near the full search means the \
		 whole per-root set is materialised again"
	);
	assert_eq!(
		query_with_budgets(doc.tree(), &pair, 2, cap_budget - 1).unwrap_err().cause(),
		QueryFailureCause::SearchWorkBudgetExhausted,
		"the measured cap boundary must be adjacent, not a wide gap in the accounting"
	);

	let impossible =
		structural.compile_query("(component:Members (component:Member) (terminal:LBRACE))").unwrap();
	assert_eq!(
		query_with_budgets(doc.tree(), &impossible, 2, 8).unwrap_err().cause(),
		QueryFailureCause::SearchWorkBudgetExhausted,
		"a search the cap can never settle still reports work exhaustion"
	);
}

/// Honouring the cap during collection may not change what a complete answer is.
/// The pair embeddings of one `Members` owner are exactly the ordered distinct pairs
/// of member keys in lexicographic order, a cap of exactly that many returns all of
/// them unchanged, and every smaller cap is a typed cap rather than the prefix the
/// bounded collection happened to reach.
#[test]
fn a_capped_collection_returns_the_complete_ordered_answer_or_a_typed_cap() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let source = members_source(8);
	let doc = StructuralDocument::parse(&structural, &scanner, &source).unwrap();
	let pair = structural
		.compile_query("(component:Members (component:Member) @first (component:Member) @second)")
		.unwrap();

	let complete = query(doc.tree(), &pair).unwrap();
	let expected: Vec<Vec<String>> = (0..8)
		.flat_map(|first| {
			(first + 1..8).map(move |second| {
				vec![format!("\"k{first}\": {first}"), format!("\"k{second}\": {second}")]
			})
		})
		.collect();
	assert_eq!(
		captured_texts(&doc, &complete),
		expected,
		"ordered distinct pairs, in the enumeration's lexicographic order"
	);

	let exact = query_with_limit(doc.tree(), &pair, expected.len()).unwrap();
	assert_eq!(exact, complete, "a cap of exactly the answer size is a complete answer");
	let short = query_with_limit(doc.tree(), &pair, expected.len() - 1).unwrap_err();
	assert_eq!(
		short.cause(),
		QueryFailureCause::CompletedMatchLimitExceeded,
		"a bounded collection never truncates into a shorter answer: {short:?}"
	);
}

/// A per-root cap has to stay correct when an embedding is built from several
/// nested enumerations: the cap bounds the embeddings this level still needs, and
/// the nested ones are capped at the same count. That is only sound because the
/// embedding order is lexicographic, so a discarded nested embedding can never
/// contribute to the prefix the level returns. Triplets of ten members — 120
/// embeddings, each assembled from a nested child enumeration and a tail
/// enumeration — are the discriminating shape: a cap applied at the wrong level, or
/// a nested cap that cut a needed embedding, shows up as a wrong or short answer
/// set rather than as an error.
#[test]
fn a_nested_cap_keeps_the_lexicographic_embedding_prefix() {
	let (parser, scanner) = plans();
	let structural = StructuralPlan::new(&parser);
	let source = members_source(10);
	let doc = StructuralDocument::parse(&structural, &scanner, &source).unwrap();
	let triplets = structural
		.compile_query(
			"(component:Members (component:Member) @first (component:Member) @second \
			 (component:Member) @third)",
		)
		.unwrap();

	let complete = query(doc.tree(), &triplets).unwrap();
	let expected: Vec<Vec<String>> = (0..10)
		.flat_map(|first| {
			(first + 1..10).flat_map(move |second| {
				(second + 1..10).map(move |third| {
					vec![
						format!("\"k{first}\": {first}"),
						format!("\"k{second}\": {second}"),
						format!("\"k{third}\": {third}"),
					]
				})
			})
		})
		.collect();
	assert_eq!(expected.len(), 120, "10 members admit 120 ordered distinct triplets");
	assert_eq!(captured_texts(&doc, &complete), expected, "triplets in lexicographic order");

	// The same answer under an explicit budget and cap, and a cap one short of the
	// answer size is still reported as a cap rather than as 119 triplets: the nested
	// caps bound materialisation without dropping an embedding the answer needs.
	let budgeted = query_with_budgets(doc.tree(), &triplets, 120, 65_536).unwrap();
	assert_eq!(budgeted, complete);
	let short = query_with_budgets(doc.tree(), &triplets, 119, 65_536).unwrap_err();
	assert_eq!(
		short.cause(),
		QueryFailureCause::CompletedMatchLimitExceeded,
		"a nested cap never truncates into a shorter answer: {short:?}"
	);
}
