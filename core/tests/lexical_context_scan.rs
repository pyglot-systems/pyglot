use pyglot::lex::{
	ContextualRequest, ContextualScanError, ContextualScanner, ContextualScannerPlan, LexicalSpan,
	LexicalSpec,
};

#[test]
fn context_changes_maximal_extent_and_commit_uses_the_selected_proposal() {
	let mut builder = LexicalSpec::builder();
	let a = builder.emit_literal("a", "A");
	let ab = builder.emit_literal("ab", "AB");
	let b = builder.emit_literal("b", "B");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![a], vec![ab], vec![b]]).unwrap();
	let a_context = plan.context(&[a]).unwrap();
	let b_context = plan.context(&[b]).unwrap();
	let mut scanner = ContextualScanner::new("ab", &plan);

	let ContextualRequest::Token(a_proposal) = scanner.peek(&a_context).unwrap() else {
		panic!("A context should propose A at the shorter extent");
	};
	assert_eq!(a_proposal.rule(), a);
	assert_eq!(a_proposal.span(), LexicalSpan { start: 0, end: 1 });
	assert_eq!(a_proposal.terminal().name(), "A");
	assert_eq!(scanner.offset(), 0, "lookahead is speculative");
	scanner.commit(a_proposal).unwrap();
	assert_eq!(scanner.offset(), 1);

	let ContextualRequest::Token(b_proposal) = scanner.peek(&b_context).unwrap() else {
		panic!("B context should match the next byte");
	};
	assert_eq!(b_proposal.rule(), b);
	assert_eq!(b_proposal.span(), LexicalSpan { start: 1, end: 2 });
	scanner.commit(b_proposal).unwrap();
	assert_eq!(scanner.offset(), 2);
	assert!(matches!(scanner.peek(&b_context).unwrap(), ContextualRequest::Eof));
	assert_eq!(scanner.offset(), 2, "EOF is not a commit");
}

#[test]
fn same_offset_context_requests_are_fresh_and_commit_does_not_rearbitrate() {
	let mut builder = LexicalSpec::builder();
	let keyword = builder.emit_literal("if", "KW");
	let identifier = builder.emit_regex("[a-z]+", "ID");
	let spec = builder.build();
	let plan =
		ContextualScannerPlan::build_default(&spec, &[vec![keyword], vec![identifier]]).unwrap();
	let kw_context = plan.context(&[keyword]).unwrap();
	let id_context = plan.context(&[identifier]).unwrap();
	let mut scanner = ContextualScanner::new("if", &plan);

	let ContextualRequest::Token(kw_proposal) = scanner.peek(&kw_context).unwrap() else {
		panic!("keyword context should select KW");
	};
	let ContextualRequest::Token(id_proposal) = scanner.peek(&id_context).unwrap() else {
		panic!("identifier context must be rescanned at the same offset");
	};
	assert_eq!(kw_proposal.span(), LexicalSpan { start: 0, end: 2 });
	assert_eq!(id_proposal.span(), LexicalSpan { start: 0, end: 2 });
	assert_eq!(kw_proposal.rule(), keyword);
	assert_eq!(kw_proposal.terminal().name(), "KW");
	assert_eq!(id_proposal.rule(), identifier);
	assert_eq!(id_proposal.terminal().name(), "ID");
	assert_eq!(scanner.offset(), 0, "neither context request commits");

	let ContextualRequest::Token(future_proposal) = scanner.request(&id_context, 1).unwrap() else {
		panic!("explicit request at a valid future cursor should return a proposal");
	};
	assert!(matches!(
		scanner.commit(future_proposal),
		Err(ContextualScanError::StaleProposal { scanner_cursor: 0, proposal_cursor: 1 })
	));
	assert_eq!(scanner.offset(), 0, "rejecting a future-cursor proposal is non-mutating");

	// The older KW proposal remains authoritative even though ID was requested
	// last at the same offset. Commit advances from its saved endpoint, not by
	// recomputing under whichever context happened to be requested most recently.
	scanner.commit(kw_proposal).unwrap();
	assert_eq!(scanner.offset(), 2);
	assert!(matches!(
		scanner.commit(id_proposal),
		Err(ContextualScanError::StaleProposal { scanner_cursor: 2, proposal_cursor: 0 })
	));
	assert_eq!(scanner.offset(), 2, "rejecting an older proposal cannot rewind the cursor");
}

#[test]
fn skips_are_speculative_across_failure_eof_and_context_changes() {
	let mut builder = LexicalSpec::builder();
	let space = builder.skip_literal(" ");
	let x = builder.emit_literal("x", "X");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![x], vec![]]).unwrap();
	let x_context = plan.context(&[x]).unwrap();
	let empty_context = plan.context(&[]).unwrap();
	let mut scanner = ContextualScanner::new("  x", &plan);

	let ContextualRequest::Token(proposal) = scanner.peek(&x_context).unwrap() else {
		panic!("X should be proposed after two speculative skip rules");
	};
	assert_eq!(proposal.requested_at(), 0);
	assert_eq!(proposal.context(), x_context.id());
	assert_eq!(proposal.rule(), x);
	assert_eq!(proposal.span(), LexicalSpan { start: 2, end: 3 });
	assert!(!proposal.span().is_empty(), "emitted proposals always make positive progress");

	let ContextualRequest::Token(repeated) = scanner.peek(&x_context).unwrap() else {
		panic!("repeated lookahead must be idempotent");
	};
	assert_eq!(repeated.rule(), proposal.rule());
	assert_eq!(repeated.span(), proposal.span());

	let ContextualRequest::Failure(failure) = scanner.peek(&empty_context).unwrap() else {
		panic!("without X, the unmatched scalar after skips is a failure, not EOF");
	};
	assert_eq!(failure.span, LexicalSpan { start: 2, end: 3 });
	assert_eq!(plan.context_rules(&empty_context).unwrap(), &[space]);
	assert_eq!(scanner.offset(), 0, "failure does not commit the skipped prefix");

	scanner.commit(proposal).unwrap();
	assert_eq!(scanner.offset(), 3, "the selected proposal commits skips and its token together");
	assert!(matches!(scanner.peek(&empty_context).unwrap(), ContextualRequest::Eof));

	let trailing_skips = ContextualScanner::new("  ", &plan);
	assert!(matches!(trailing_skips.peek(&empty_context).unwrap(), ContextualRequest::Eof));
	assert_eq!(trailing_skips.offset(), 0, "trailing skips before EOF remain speculative");
}

#[test]
fn utf8_boundaries_and_failure_spans_are_byte_exact() {
	let mut builder = LexicalSpec::builder();
	let letters = builder.emit_regex(r"\p{L}+", "LETTER");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![letters]]).unwrap();
	let context = plan.context(&[letters]).unwrap();
	let source = "é🙂";
	let mut scanner = ContextualScanner::new(source, &plan);

	assert!(matches!(
		scanner.request(&context, 1),
		Err(ContextualScanError::InvalidCursor { cursor: 1, source_len: 6 })
	));
	assert_eq!(scanner.offset(), 0);

	let ContextualRequest::Token(proposal) = scanner.peek(&context).unwrap() else {
		panic!("the first Unicode scalar is a letter token");
	};
	let token_span = proposal.span();
	assert_eq!(token_span, LexicalSpan { start: 0, end: 2 });
	assert_eq!(&source[token_span.start..token_span.end], "é");
	assert!(source.is_char_boundary(token_span.start));
	assert!(source.is_char_boundary(token_span.end));
	scanner.commit(proposal).unwrap();
	assert_eq!(scanner.offset(), 2);

	let ContextualRequest::Failure(failure) = scanner.peek(&context).unwrap() else {
		panic!("emoji is not accepted by the letter rule");
	};
	assert_eq!(failure.span, LexicalSpan { start: 2, end: 6 });
	assert_eq!(&source[failure.span.start..failure.span.end], "🙂");
	assert_eq!(scanner.offset(), 2);
}

#[test]
fn proposal_preserves_rule_identity_when_terminal_identity_is_shared() {
	let mut builder = LexicalSpec::builder();
	let short = builder.emit_literal("a", "WORD");
	let long = builder.emit_literal("ab", "WORD");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![short], vec![long]]).unwrap();
	let short_context = plan.context(&[short]).unwrap();
	let long_context = plan.context(&[long]).unwrap();
	let scanner = ContextualScanner::new("ab", &plan);

	let ContextualRequest::Token(short_proposal) = scanner.peek(&short_context).unwrap() else {
		panic!("short context should propose its rule");
	};
	let ContextualRequest::Token(long_proposal) = scanner.peek(&long_context).unwrap() else {
		panic!("long context should propose its rule");
	};
	assert_eq!(short_proposal.terminal(), long_proposal.terminal());
	assert_eq!(short_proposal.terminal().name(), "WORD");
	assert_eq!(short_proposal.rule(), short);
	assert_eq!(short_proposal.span(), LexicalSpan { start: 0, end: 1 });
	assert_eq!(long_proposal.rule(), long);
	assert_eq!(long_proposal.span(), LexicalSpan { start: 0, end: 2 });
}

#[test]
fn proposal_is_bound_to_its_scanner_instance() {
	let mut builder = LexicalSpec::builder();
	let x = builder.emit_literal("x", "X");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![x]]).unwrap();
	let context = plan.context(&[x]).unwrap();
	let first = ContextualScanner::new("x", &plan);
	let mut second = ContextualScanner::new("x", &plan);
	let ContextualRequest::Token(proposal) = first.peek(&context).unwrap() else {
		panic!("X should be proposed");
	};
	assert!(matches!(second.commit(proposal), Err(ContextualScanError::ForeignScannerProposal)));
	assert_eq!(second.offset(), 0);
}
