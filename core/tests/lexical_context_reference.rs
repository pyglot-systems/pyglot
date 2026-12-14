//! Independent whole-prefix differential evidence for contextual selection.
//!
//! The reference selector checks whole UTF-8 prefixes and applies its own
//! direct-dominance loop; it does not call the production DFA walk, winner map,
//! or `ContextualScanner` to determine the expected outcome. Those production
//! paths are invoked only as the comparison subjects. Its fixtures and bounded
//! corpus are executable evidence, not a proof over every supported regex.
//!
//! Run with `cargo test -p pyglot --test lexical_context_reference`.

use std::collections::BTreeSet;

use pyglot::lexer::{
	ContextualPlanError, ContextualRequest, ContextualScanError, ContextualScanner,
	ContextualScannerPlan, GlobalScanner, GlobalScannerPlan, LexError, LexicalRuleId, LexicalSpan,
	LexicalSpec,
};

#[derive(Clone, Copy, Debug)]
enum ReferenceMatcher {
	Literal(&'static str),
	AsciiLowerPlus,
	AsciiDigitPlus,
}

impl ReferenceMatcher {
	fn accepts(self, prefix: &str) -> bool {
		!prefix.is_empty()
			&& match self {
				Self::Literal(literal) => prefix == literal,
				Self::AsciiLowerPlus => prefix.bytes().all(|byte| byte.is_ascii_lowercase()),
				Self::AsciiDigitPlus => prefix.bytes().all(|byte| byte.is_ascii_digit()),
			}
	}
}

#[derive(Clone, Copy, Debug)]
struct ReferenceRule {
	id: LexicalRuleId,
	matcher: ReferenceMatcher,
	/// `None` represents an always-participating skip rule.
	terminal: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
enum ReferenceOutcome {
	Token { rule: LexicalRuleId, terminal: String, span: LexicalSpan },
	Eof,
	Failure(LexicalSpan),
}

/// Deliberately simple selector oracle: test each active rule against every
/// whole UTF-8 prefix, keep the furthest accepting byte endpoint, and only then
/// apply direct pairwise dominance. It shares neither the production DFA walk
/// nor its winner mapping and performs no incremental regex-state simulation.
fn reference_request(
	source: &str,
	requested_at: usize,
	participants: &[LexicalRuleId],
	rules: &[ReferenceRule],
	dominance: &[(LexicalRuleId, LexicalRuleId)],
) -> ReferenceOutcome {
	assert!(source.is_char_boundary(requested_at));
	let mut cursor = requested_at;
	loop {
		if cursor == source.len() {
			return ReferenceOutcome::Eof;
		}

		let mut best: Option<(usize, Vec<LexicalRuleId>)> = None;
		for (relative_start, scalar) in source[cursor..].char_indices() {
			let end = cursor + relative_start + scalar.len_utf8();
			let prefix = &source[cursor..end];
			let candidates: Vec<_> = rules
				.iter()
				.filter(|rule| participants.contains(&rule.id) && rule.matcher.accepts(prefix))
				.map(|rule| rule.id)
				.collect();
			if !candidates.is_empty() {
				// Prefixes are visited in increasing byte length. Replacing the
				// previous set preserves precisely the candidates at the furthest
				// accepted endpoint, never a globally-longer inactive candidate.
				best = Some((end, candidates));
			}
		}

		let Some((end, candidates)) = best else {
			let first = source[cursor..].chars().next().expect("cursor is before EOF");
			return ReferenceOutcome::Failure(LexicalSpan {
				start: cursor,
				end: cursor + first.len_utf8(),
			});
		};

		// Compute the undominated set from direct edges only. In particular, do
		// not take a transitive closure: dominance is authored pairwise evidence.
		let winners: Vec<_> = candidates
			.iter()
			.copied()
			.filter(|candidate| {
				!candidates
					.iter()
					.any(|other| other != candidate && dominance.contains(&(*other, *candidate)))
			})
			.collect();
		assert_eq!(winners.len(), 1, "reference context must have a unique winner");
		let winner = rules.iter().find(|rule| rule.id == winners[0]).expect("rule exists");
		if let Some(terminal) = winner.terminal {
			return ReferenceOutcome::Token {
				rule: winner.id,
				terminal: terminal.to_owned(),
				span: LexicalSpan { start: cursor, end },
			};
		}
		// Skip arbitration is part of the same context and consumes only in this
		// local oracle cursor; failure/EOF after it still reports the request result.
		cursor = end;
	}
}

fn all_subsets(rules: &[LexicalRuleId]) -> Vec<Vec<LexicalRuleId>> {
	(0..(1usize << rules.len()))
		.map(|mask| {
			rules
				.iter()
				.enumerate()
				.filter_map(|(bit, rule)| ((mask & (1 << bit)) != 0).then_some(*rule))
				.collect()
		})
		.collect()
}

fn bounded_corpus(alphabet: &[&str], max_scalars: usize) -> Vec<String> {
	fn extend(prefix: &mut String, alphabet: &[&str], remaining: usize, corpus: &mut Vec<String>) {
		corpus.push(prefix.clone());
		if remaining == 0 {
			return;
		}
		for scalar in alphabet {
			let previous_len = prefix.len();
			prefix.push_str(scalar);
			extend(prefix, alphabet, remaining - 1, corpus);
			prefix.truncate(previous_len);
		}
	}

	let mut corpus = Vec::new();
	extend(&mut String::new(), alphabet, max_scalars, &mut corpus);
	corpus
}

fn compare_all_requests(
	plan: &ContextualScannerPlan,
	contexts: &[Vec<LexicalRuleId>],
	rules: &[ReferenceRule],
	dominance: &[(LexicalRuleId, LexicalRuleId)],
	sources: &[String],
) {
	let skip_rules: Vec<_> =
		rules.iter().filter_map(|rule| rule.terminal.is_none().then_some(rule.id)).collect();
	for source in sources {
		let scanner = ContextualScanner::new(source, plan);
		let mut cursors: Vec<_> = source.char_indices().map(|(index, _)| index).collect();
		cursors.push(source.len());
		for context in contexts {
			let handle = plan.context(context).expect("test context was admitted");
			let mut participants: BTreeSet<_> = context.iter().copied().collect();
			participants.extend(skip_rules.iter().copied());
			let participants: Vec<_> = participants.into_iter().collect();
			for &cursor in &cursors {
				let expected = reference_request(source, cursor, &participants, rules, dominance);
				let actual = match scanner.request(&handle, cursor).expect("valid plan and cursor") {
					ContextualRequest::Token(proposal) => ReferenceOutcome::Token {
						rule: proposal.rule(),
						terminal: proposal.terminal().name().to_owned(),
						span: proposal.span(),
					},
					ContextualRequest::Eof => ReferenceOutcome::Eof,
					ContextualRequest::Failure(failure) => ReferenceOutcome::Failure(failure.span),
				};
				assert_eq!(actual, expected, "source={source:?}, cursor={cursor}, context={context:?}");
				assert_eq!(scanner.offset(), 0, "request must not mutate committed state");
			}
		}
	}
}

#[test]
fn whole_prefix_reference_matches_all_subsets_and_unicode_safe_inputs() {
	let mut builder = LexicalSpec::builder();
	let skip = builder.skip_literal(" ");
	let a = builder.emit_literal("a", "A");
	let ab = builder.emit_literal("ab", "AB");
	let b = builder.emit_literal("b", "B");
	let digits = builder.emit_regex("[0-9]+", "NUMBER");
	let spec = builder.build();
	let emitted = [a, ab, b, digits];
	let contexts = all_subsets(&emitted);
	let plan = ContextualScannerPlan::build_default(&spec, &contexts).unwrap();
	let rules = [
		ReferenceRule { id: skip, matcher: ReferenceMatcher::Literal(" "), terminal: None },
		ReferenceRule { id: a, matcher: ReferenceMatcher::Literal("a"), terminal: Some("A") },
		ReferenceRule { id: ab, matcher: ReferenceMatcher::Literal("ab"), terminal: Some("AB") },
		ReferenceRule { id: b, matcher: ReferenceMatcher::Literal("b"), terminal: Some("B") },
		ReferenceRule {
			id: digits,
			matcher: ReferenceMatcher::AsciiDigitPlus,
			terminal: Some("NUMBER"),
		},
	];
	let corpus = bounded_corpus(&["a", "b", "1", " ", "é", "?"], 3);
	compare_all_requests(&plan, &contexts, &rules, &[], &corpus);

	// The global policy sees AB as the longest token; the contextual A mode
	// instead exposes A's shorter extent, after which B can consume the tail.
	let global = GlobalScannerPlan::build_default(&spec).unwrap();
	let global_scanner = GlobalScanner::new("ab", &global);
	assert_eq!(global_scanner.current_rule(), Some(ab));
	assert_eq!(global_scanner.current_lexeme(), Some("ab"));
	let a_context = plan.context(&[a]).unwrap();
	let b_context = plan.context(&[b]).unwrap();
	let mut contextual = ContextualScanner::new("ab", &plan);
	let ContextualRequest::Token(a_token) = contextual.peek(&a_context).unwrap() else {
		panic!("A context selects the shorter A lexeme");
	};
	assert_eq!(a_token.rule(), a);
	assert_eq!(a_token.span(), LexicalSpan { start: 0, end: 1 });
	contextual.commit(a_token).unwrap();
	let ContextualRequest::Token(b_token) = contextual.peek(&b_context).unwrap() else {
		panic!("B context selects the remaining B lexeme");
	};
	assert_eq!(b_token.rule(), b);
	assert_eq!(b_token.span(), LexicalSpan { start: 1, end: 2 });
}

#[test]
fn reference_selector_covers_keyword_identifier_anchors_and_dominance() {
	// Without dominance, the complete context is ambiguous at `if`, but each
	// individual mode is deterministic and is compared at every corpus boundary.
	let mut builder = LexicalSpec::builder();
	let keyword = builder.emit_literal("if", "KW");
	let identifier = builder.emit_regex("[a-z]+", "ID");
	let spec = builder.build();
	assert!(matches!(
		GlobalScannerPlan::build_default(&spec),
		Err(LexError::Conflict(conflict)) if conflict.witness == "if"
	));
	let contexts = [vec![], vec![keyword], vec![identifier]];
	let plan = ContextualScannerPlan::build_default(&spec, &contexts).unwrap();
	let rules = [
		ReferenceRule { id: keyword, matcher: ReferenceMatcher::Literal("if"), terminal: Some("KW") },
		ReferenceRule {
			id: identifier,
			matcher: ReferenceMatcher::AsciiLowerPlus,
			terminal: Some("ID"),
		},
	];
	let corpus = ["", "if", "ifx", "x", "é", "?"].map(str::to_owned);
	compare_all_requests(&plan, &contexts, &rules, &[], &corpus);
	let kw_handle = plan.context(&[keyword]).unwrap();
	let scanner = ContextualScanner::new("ifx", &plan);
	let ContextualRequest::Token(kw_prefix) = scanner.peek(&kw_handle).unwrap() else {
		panic!("keyword-only mode can stop at its participating prefix");
	};
	assert_eq!(kw_prefix.span(), LexicalSpan { start: 0, end: 2 });
	let id_handle = plan.context(&[identifier]).unwrap();
	let id_scanner = ContextualScanner::new("if", &plan);
	let ContextualRequest::Token(id_token) = id_scanner.peek(&id_handle).unwrap() else {
		panic!("identifier-only mode accepts the same source lexeme");
	};
	assert_eq!(id_token.rule(), identifier);
	assert_eq!(id_token.span(), LexicalSpan { start: 0, end: 2 });
	let ambiguity =
		ContextualScannerPlan::build_default(&spec, &[vec![keyword, identifier]]).unwrap_err();
	assert!(matches!(
		&ambiguity,
		ContextualPlanError::Conflict(conflict) if conflict.witness == "if"
	));
	assert!(ambiguity.to_string().contains("\"if\""), "conflict display must retain its witness");

	// With KW>ID, the exact `if` competition is deterministic; a longer ID still
	// wins on `ifx`, while the KW-only context retains the shorter prefix.
	let mut builder = LexicalSpec::builder();
	let keyword = builder.emit_literal("if", "KW");
	let identifier = builder.emit_regex("[a-z]+", "ID");
	builder.dominates(keyword, identifier);
	let spec = builder.build();
	let contexts = all_subsets(&[keyword, identifier]);
	let plan = ContextualScannerPlan::build_default(&spec, &contexts).unwrap();
	let rules = [
		ReferenceRule { id: keyword, matcher: ReferenceMatcher::Literal("if"), terminal: Some("KW") },
		ReferenceRule {
			id: identifier,
			matcher: ReferenceMatcher::AsciiLowerPlus,
			terminal: Some("ID"),
		},
	];
	compare_all_requests(&plan, &contexts, &rules, &[(keyword, identifier)], &corpus);

	let global = GlobalScannerPlan::build_default(&spec).unwrap();
	let global_scanner = GlobalScanner::new("ifx", &global);
	assert_eq!(global_scanner.current_rule(), Some(identifier));
	assert_eq!(global_scanner.current_lexeme(), Some("ifx"));
	let kw_handle = plan.context(&[keyword]).unwrap();
	let both_handle = plan.context(&[keyword, identifier]).unwrap();
	let scanner = ContextualScanner::new("ifx", &plan);
	let ContextualRequest::Token(kw_prefix) = scanner.peek(&kw_handle).unwrap() else {
		panic!("KW-only context selects KW prefix");
	};
	let ContextualRequest::Token(id_longest) = scanner.peek(&both_handle).unwrap() else {
		panic!("the combined context selects the longer ID");
	};
	assert_eq!(kw_prefix.rule(), keyword);
	assert_eq!(kw_prefix.span(), LexicalSpan { start: 0, end: 2 });
	assert_eq!(id_longest.rule(), identifier);
	assert_eq!(id_longest.span(), LexicalSpan { start: 0, end: 3 });
}

#[test]
fn request_error_matrix_keeps_foreign_invalid_and_empty_contexts_distinct() {
	let mut builder = LexicalSpec::builder();
	let x = builder.emit_literal("x", "X");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![]]).unwrap();
	let empty = plan.context(&[]).unwrap();
	let scanner = ContextualScanner::new("x", &plan);
	assert!(matches!(scanner.peek(&empty).unwrap(), ContextualRequest::Failure(_)));
	assert_eq!(plan.context_rules(&empty).unwrap(), &[]);

	let foreign_plan = ContextualScannerPlan::build_default(&spec, &[vec![]]).unwrap();
	let foreign = foreign_plan.context(&[]).unwrap();
	assert!(matches!(
		scanner.peek(&foreign),
		Err(ContextualScanError::Plan(ContextualPlanError::ForeignPlan))
	));
	assert!(matches!(plan.context(&[x]), Err(ContextualPlanError::ContextNotAdmitted { .. })));

	let mut other_builder = LexicalSpec::builder();
	other_builder.emit_literal("x", "X");
	let invalid = other_builder.emit_literal("y", "Y");
	assert!(matches!(
		plan.context(&[invalid]),
		Err(ContextualPlanError::InvalidRuleRef(rule)) if rule == invalid
	));

	let mut nullable_builder = LexicalSpec::builder();
	let nullable = nullable_builder.emit_regex("a*", "EMPTY");
	let nullable_spec = nullable_builder.build();
	assert!(matches!(
		ContextualScannerPlan::build_default(&nullable_spec, &[vec![nullable]]),
		Err(ContextualPlanError::Recognizer(LexError::Unsupported(diagnostic)))
			if diagnostic.message.contains("nullable")
	));
}

#[test]
fn explicit_contexts_reproduce_dennys_template_closer_and_shift_choice() {
	// Scanner-side transcription of Denny, PSLR(1), Clemson Ph.D. dissertation
	// (2010), Chapter 2, Figure 2.3a-c, pp. 9-10:
	// https://open.clemson.edu/all_dissertations/519
	// Figure 2.3c's parser uses `>` when closing nested template arguments and
	// `>>` for the right-shift expression. This test exercises only explicit
	// lexical contexts; it does not implement that parser or its pseudo-scanner.
	let mut builder = LexicalSpec::builder();
	let greater = builder.emit_literal(">", "GT");
	let right_shift = builder.emit_literal(">>", "RSHIFT");
	let spec = builder.build();
	let contexts = [vec![], vec![greater], vec![right_shift]];
	let plan = ContextualScannerPlan::build_default(&spec, &contexts).unwrap();
	let rules = [
		ReferenceRule { id: greater, matcher: ReferenceMatcher::Literal(">"), terminal: Some("GT") },
		ReferenceRule {
			id: right_shift,
			matcher: ReferenceMatcher::Literal(">>"),
			terminal: Some("RSHIFT"),
		},
	];
	let corpus = ["", ">", ">>", ">>>", "x", "é"].map(str::to_owned);
	compare_all_requests(&plan, &contexts, &rules, &[], &corpus);

	let global = GlobalScannerPlan::build_default(&spec).unwrap();
	let global_scanner = GlobalScanner::new(">>", &global);
	assert_eq!(global_scanner.current_rule(), Some(right_shift));
	assert_eq!(global_scanner.current_lexeme(), Some(">>"));

	let gt_context = plan.context(&[greater]).unwrap();
	let shift_context = plan.context(&[right_shift]).unwrap();
	let mut nested = ContextualScanner::new(">>", &plan);
	let ContextualRequest::Token(first_closer) = nested.peek(&gt_context).unwrap() else {
		panic!("the nested-template context selects one closing angle");
	};
	assert_eq!(first_closer.rule(), greater);
	assert_eq!(first_closer.span(), LexicalSpan { start: 0, end: 1 });
	nested.commit(first_closer).unwrap();
	let ContextualRequest::Token(second_closer) = nested.peek(&gt_context).unwrap() else {
		panic!("the nested-template context selects the second closing angle");
	};
	assert_eq!(second_closer.rule(), greater);
	assert_eq!(second_closer.span(), LexicalSpan { start: 1, end: 2 });

	let shift = ContextualScanner::new(">>", &plan);
	let ContextualRequest::Token(shift_token) = shift.peek(&shift_context).unwrap() else {
		panic!("the expression context selects the right-shift token");
	};
	assert_eq!(shift_token.rule(), right_shift);
	assert_eq!(shift_token.span(), LexicalSpan { start: 0, end: 2 });
}
