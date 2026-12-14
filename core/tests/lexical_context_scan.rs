use pyglot::lexer::{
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

// The memoized request path (`request_with`/`peek_with` with a shared
// `ContextualSuffixMemo`) must be observationally identical to the plain path
// at the public API boundary: same token stream, same spans, same errors. The
// memo may only change how much work each restart performs, never what is
// proposed, committed or rejected.

fn token_stream(
	scanner: &mut ContextualScanner,
	context: &pyglot::lexer::ContextHandle,
	memo: Option<&mut pyglot::lexer::ContextualSuffixMemo>,
) -> Vec<(pyglot::lexer::LexicalRuleId, LexicalSpan)> {
	let mut memo = memo;
	let mut stream = Vec::new();
	loop {
		let request = match memo.as_mut() {
			Some(m) => scanner.peek_with(context, m).unwrap(),
			None => scanner.peek(context).unwrap(),
		};
		match request {
			ContextualRequest::Token(proposal) => {
				stream.push((proposal.rule(), proposal.span()));
				scanner.commit(proposal).unwrap();
			}
			ContextualRequest::Eof => break,
			ContextualRequest::Failure(failure) => {
				panic!("unexpected lexical failure at {:?}", failure.span);
			}
		}
	}
	stream
}

/// One observable step of a forward tokenization, for full-stream differentials
/// that must also compare the failure and EOF terminals (not just tokens).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestStep {
	Token(pyglot::lexer::LexicalRuleId, LexicalSpan),
	Failure(LexicalSpan),
	Eof,
}

/// Collects the whole request sequence (tokens, the terminal failure if any, or
/// EOF) under `context`, optionally through the memoized path. Unlike
/// [`token_stream`] this does not panic on a lexical failure: a failure is a
/// terminal outcome whose span is part of the observable stream.
fn full_request_stream(
	scanner: &mut ContextualScanner,
	context: &pyglot::lexer::ContextHandle,
	memo: Option<&mut pyglot::lexer::ContextualSuffixMemo>,
) -> Vec<RequestStep> {
	let mut memo = memo;
	let mut stream = Vec::new();
	loop {
		let request = match memo.as_mut() {
			Some(m) => scanner.peek_with(context, m).unwrap(),
			None => scanner.peek(context).unwrap(),
		};
		match request {
			ContextualRequest::Token(proposal) => {
				stream.push(RequestStep::Token(proposal.rule(), proposal.span()));
				scanner.commit(proposal).unwrap();
			}
			ContextualRequest::Failure(failure) => {
				stream.push(RequestStep::Failure(failure.span));
				break;
			}
			ContextualRequest::Eof => {
				stream.push(RequestStep::Eof);
				break;
			}
		}
	}
	stream
}

#[test]
fn unsupported_mask_memoized_stream_matches_plain_recognition() {
	// RULE_MASK_BITS is 128: a plan naming one rule more than that cannot
	// represent a participation mask, so its suffix memo is unsupported and the
	// memoized request path must delegate directly to ordinary recognition. This
	// pins observational identity at the public API boundary — same token
	// stream, same failure span, same EOF — and that the fallback performs no
	// fact bookkeeping at all (no checks, no hits, no stored entries), rather
	// than merely walking a zero-mask memoized loop that happens to store
	// nothing.
	const RULE_MASK_BITS: usize = 128;
	let mut builder = LexicalSpec::builder();
	let mut rules = Vec::new();
	for i in 0..=RULE_MASK_BITS {
		// 129 rules (k0..=k128): one past the fixed mask width.
		rules.push(builder.emit_literal(&format!("k{i}"), &format!("K{i}")));
	}
	let spec = builder.build();
	// Memo support depends on the plan's total rule count, not the context size,
	// so a small context still yields an unsupported memo for this 129-rule plan.
	let context_rules: Vec<_> = rules[..4].to_vec();
	let plan = ContextualScannerPlan::build_default(&spec, &[context_rules.clone()]).unwrap();
	let context = plan.context(&context_rules).unwrap();

	for source in ["k0k1k2k3", "k0", "k128k0k1", "kk0", ""] {
		let mut plain = ContextualScanner::new(source, &plan);
		let plain_stream = full_request_stream(&mut plain, &context, None);

		let mut memoized = ContextualScanner::new(source, &plan);
		let mut memo = memoized.suffix_memo();
		assert!(
			!memo.memoization_supported(),
			"a {source:?} plan with {} rules must exceed the fixed mask width",
			rules.len()
		);
		let memo_stream = full_request_stream(&mut memoized, &context, Some(&mut memo));

		assert_eq!(
			memo_stream, plain_stream,
			"the unsupported fallback must match ordinary recognition for {source:?}"
		);
		assert_eq!(memoized.offset(), plain.offset());
		assert_eq!(memo.memo_checks(), 0, "the unsupported fallback must not consult the memo");
		assert_eq!(memo.memo_hits(), 0, "the unsupported fallback must never hit");
		assert_eq!(
			memo.endpoints_inspected(),
			0,
			"the unsupported fallback inspects no memo endpoints"
		);
		assert_eq!(memo.fact_entries(), 0, "the unsupported fallback must store no facts");
		assert_eq!(memo.new_rule_bits(), 0, "the unsupported fallback must record no rule bits");
	}
}

#[test]
fn bounded_budget_memo_matches_the_plain_stream_and_respects_the_ceiling() {
	// The public budgeted-memo API must recognize exactly like the plain stream
	// while keeping both the scratch trail and the retained fact store inside
	// their logical-entry ceilings. This is the fixed-point tail workload from
	// the unbounded memo test, so an unbounded memo amortizes to near-linear
	// inspections; the tight budgets here forfeit that amortization (fewer hits,
	// more re-derivation) but must never change the accepted stream and must
	// never let the fact store exceed the entry ceiling.
	let mut builder = LexicalSpec::builder();
	let a = builder.emit_literal("a", "A");
	let _long = builder.emit_regex("a+b", "LONG");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![a]]).unwrap();
	let context = plan.context(&[a]).unwrap();
	let source = "a".repeat(64);

	let mut plain = ContextualScanner::new(&source, &plan);
	let plain_stream = token_stream(&mut plain, &context, None);

	let trail_limit = 2;
	let entry_limit = 3;
	let mut bounded_scanner = ContextualScanner::new(&source, &plan);
	let mut memo = bounded_scanner.suffix_memo_with_budget(trail_limit, entry_limit);
	assert!(
		memo.memoization_supported(),
		"a 2-rule plan is within the fixed mask width, so the memo is supported"
	);
	let bounded_stream = token_stream(&mut bounded_scanner, &context, Some(&mut memo));

	assert_eq!(bounded_stream, plain_stream, "a budgeted memo must not change the accepted stream");
	assert_eq!(bounded_scanner.offset(), source.len());
	assert!(
		memo.fact_entries() <= entry_limit,
		"the budgeted memo exceeded its entry ceiling: {} > {entry_limit}",
		memo.fact_entries()
	);
}

#[test]
fn bounded_budget_memo_matches_plain_under_skip_speculation_and_dominance() {
	// The budgeted memo must stay observationally identical to the plain path
	// through the full scanner request machinery — speculative skip consumption,
	// declared KW>ID dominance arbitration and terminal EOF — not just direct
	// scan_at_memoized walks. Genuinely tight budgets forfeit amortization but
	// must never change the accepted stream or breach the entry ceiling.
	let mut builder = LexicalSpec::builder();
	let keyword = builder.emit_literal("if", "KW");
	let identifier = builder.emit_regex("[a-z]+", "ID");
	builder.skip_literal(" ");
	builder.dominates(keyword, identifier);
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![keyword, identifier]]).unwrap();
	let context = plan.context(&[keyword, identifier]).unwrap();
	let source = "if x if yy iffff";

	let mut plain = ContextualScanner::new(source, &plan);
	let plain_stream = full_request_stream(&mut plain, &context, None);

	let trail_limit = 1;
	let entry_limit = 2;
	let mut bounded = ContextualScanner::new(source, &plan);
	let mut memo = bounded.suffix_memo_with_budget(trail_limit, entry_limit);
	let bounded_stream = full_request_stream(&mut bounded, &context, Some(&mut memo));

	assert_eq!(
		bounded_stream, plain_stream,
		"a budgeted memo must not change the stream under skips and dominance"
	);
	assert_eq!(bounded.offset(), source.len());
	assert!(
		memo.fact_entries() <= entry_limit,
		"budgeted memo exceeded its entry ceiling: {} > {entry_limit}",
		memo.fact_entries()
	);
}

#[test]
fn memoized_full_tokenization_matches_the_plain_stream() {
	// Part A: a fixed-point tail workload. Every walk converges onto the same
	// DFA state, so the shared memo engages and each restart inspects only a
	// constant number of endpoints instead of rescanning the tail.
	let mut builder = LexicalSpec::builder();
	let a = builder.emit_literal("a", "A");
	// LONG is deliberately absent from the context but present in the spec: it
	// keeps the post-match DFA state alive as a fixed point on 'a', which is
	// what makes repeated anchored walks converge onto shared (state, offset)
	// keys and engage the memo.
	let _long = builder.emit_regex("a+b", "LONG");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![a]]).unwrap();
	let context = plan.context(&[a]).unwrap();
	let source = "a".repeat(64);

	let mut plain = ContextualScanner::new(&source, &plan);
	let plain_stream = token_stream(&mut plain, &context, None);
	assert_eq!(plain_stream.len(), 64, "each 'a' is its own token under the A-only context");
	assert_eq!(plain.offset(), source.len());

	let mut memoized_scanner = ContextualScanner::new(&source, &plan);
	let mut memo = memoized_scanner.suffix_memo();
	let memo_stream = token_stream(&mut memoized_scanner, &context, Some(&mut memo));
	assert_eq!(memo_stream, plain_stream, "memoization must not change the accepted stream");
	assert_eq!(memoized_scanner.offset(), source.len());
	assert!(memo.memoization_supported());
	assert!(memo.memo_hits() >= 50, "restarts over the fixed-point tail should hit shared facts");
	assert!(memo.endpoints_inspected() <= 8 * 64, "restart inspections must stay near-linear");
	assert_eq!(memo.memo_checks(), memo.endpoints_inspected() + memo.memo_hits());

	// Part B: a skip-and-compete workload. The declared KW > ID dominance keeps
	// the shared context unambiguous at "if", so the stream exercises dominance
	// arbitration at an endpoint, maximal munch past a dominance candidate
	// ("iffff" selects the longer ID extent), and skip speculation together.
	// Different anchored walks reach different DFA states, so hits are
	// workload-dependent; the contract under test here is stream identity plus
	// memo engagement, not a hit count.
	let mut builder = LexicalSpec::builder();
	let keyword = builder.emit_literal("if", "KW");
	let identifier = builder.emit_regex("[a-z]+", "ID");
	builder.skip_literal(" ");
	builder.dominates(keyword, identifier);
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![keyword, identifier]]).unwrap();
	let context = plan.context(&[keyword, identifier]).unwrap();
	let source = "if x if yy iffff x  y";

	let mut plain = ContextualScanner::new(source, &plan);
	let plain_stream = token_stream(&mut plain, &context, None);
	assert_eq!(plain_stream.len(), 7, "identifier tokens separated by skipped spaces");
	assert!(
		plain_stream.iter().any(|(rule, _)| *rule == keyword),
		"the competing context must actually arbitrate KW over ID somewhere"
	);

	let mut memoized_scanner = ContextualScanner::new(source, &plan);
	let mut memo = memoized_scanner.suffix_memo();
	let memo_stream = token_stream(&mut memoized_scanner, &context, Some(&mut memo));
	assert_eq!(memo_stream, plain_stream);
	assert_eq!(memoized_scanner.offset(), source.len());
	assert!(memo.memoization_supported());
	assert!(memo.memo_checks() > 0, "memoized requests must consult the fact store");
	assert_eq!(memo.memo_checks(), memo.endpoints_inspected() + memo.memo_hits());
}

#[test]
fn peek_with_is_idempotent_and_engages_the_shared_memo() {
	let mut builder = LexicalSpec::builder();
	let a = builder.emit_literal("a", "A");
	// See the fixed-point note in memoized_full_tokenization_matches_the_plain_stream.
	let _long = builder.emit_regex("a+b", "LONG");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![a]]).unwrap();
	let context = plan.context(&[a]).unwrap();
	let mut scanner = ContextualScanner::new("aaaa", &plan);
	let mut memo = scanner.suffix_memo();

	let ContextualRequest::Token(first) = scanner.peek_with(&context, &mut memo).unwrap() else {
		panic!("A should be proposed at the cursor");
	};
	assert_eq!(first.span(), LexicalSpan { start: 0, end: 1 });

	// Repeated lookahead at the same offset is pure: same proposal, no cursor
	// movement. The second walk reaches facts recorded by the first and stops
	// at the first sound certificate instead of rescanning.
	let ContextualRequest::Token(second) = scanner.peek_with(&context, &mut memo).unwrap() else {
		panic!("repeated lookahead must still propose");
	};
	assert_eq!(second.rule(), first.rule());
	assert_eq!(second.span(), first.span());
	assert_eq!(scanner.offset(), 0, "lookahead is speculative");
	assert!(memo.memo_hits() >= 1, "the repeated walk should reuse recorded facts");

	scanner.commit(first).unwrap();
	assert_eq!(scanner.offset(), 1);
	let ContextualRequest::Token(third) = scanner.peek_with(&context, &mut memo).unwrap() else {
		panic!("the next token should be proposed");
	};
	assert_eq!(third.span(), LexicalSpan { start: 1, end: 2 });
	assert!(memo.memo_hits() >= 2, "the next walk should also reuse shared facts");
}

#[test]
fn memo_from_another_scanner_is_rejected() {
	let mut builder = LexicalSpec::builder();
	let a = builder.emit_literal("a", "A");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![a]]).unwrap();
	let context = plan.context(&[a]).unwrap();
	let first = ContextualScanner::new("aaa", &plan);
	let second = ContextualScanner::new("aaa", &plan);

	// Suffix facts are certificates relative to one fixed scanner source, so a
	// memo created by one instance is rejected by another even when the plan,
	// source and context are identical.
	let mut memo = first.suffix_memo();
	assert!(matches!(
		second.request_with(&context, 0, &mut memo),
		Err(ContextualScanError::ForeignSuffixMemo)
	));
	assert!(matches!(
		second.peek_with(&context, &mut memo),
		Err(ContextualScanError::ForeignSuffixMemo)
	));
	assert_eq!(second.offset(), 0, "a rejected request mutates nothing");

	// The owning scanner keeps working with the same memo.
	assert!(matches!(first.request_with(&context, 0, &mut memo), Ok(ContextualRequest::Token(_))));
}

#[test]
fn memoized_requests_preserve_stale_proposal_rejection() {
	let mut builder = LexicalSpec::builder();
	let a = builder.emit_literal("a", "A");
	let spec = builder.build();
	let plan = ContextualScannerPlan::build_default(&spec, &[vec![a]]).unwrap();
	let context = plan.context(&[a]).unwrap();
	let mut scanner = ContextualScanner::new("aaa", &plan);
	let mut memo = scanner.suffix_memo();

	// A future-cursor proposal through the memoized path is rejected by commit
	// exactly as a plain-path proposal is; the memo does not weaken the
	// cursor-binding protocol.
	let ContextualRequest::Token(future_proposal) =
		scanner.request_with(&context, 1, &mut memo).unwrap()
	else {
		panic!("a future cursor should yield a proposal");
	};
	assert_eq!(future_proposal.requested_at(), 1);
	assert!(matches!(
		scanner.commit(future_proposal),
		Err(ContextualScanError::StaleProposal { scanner_cursor: 0, proposal_cursor: 1 })
	));
	assert_eq!(scanner.offset(), 0, "rejecting a future-cursor proposal is non-mutating");

	let ContextualRequest::Token(current) = scanner.peek_with(&context, &mut memo).unwrap() else {
		panic!("the current-cursor proposal should still be available");
	};
	assert_eq!(current.span(), LexicalSpan { start: 0, end: 1 });
}
