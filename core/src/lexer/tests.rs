//! Correctness tests for the generated lexical subsystem.
//!
//! These exercise the correctness/evidence gates in the lexical-scanning
//! architecture: literal and regex rules, longest match, equal-endpoint
//! candidate preservation, explicit non-transitive dominance, conflict
//! rejection with shortest witness, skip/emit competition, nullable/empty/look/
//! non-greedy/UTF-8 validation, multibyte spans, EOF, transactional lookahead,
//! multi-rule-to-one-terminal mapping, backend PatternID correspondence, the
//! participation seam, resource-limit failures, and never-selected diagnostics.

use crate::lexer::GlobalScanner;
use crate::lexer::Limits;
use crate::lexer::error::LexError;
use crate::lexer::plan::GlobalScannerPlan;
use crate::lexer::recognizer::{ReadRegion, Recognition, RecognizerPlan};
use crate::lexer::regular::{RegularExpression as Re, UnicodeScalarRange};
use crate::lexer::scanner::{LexicalOutcome, ReadObservation};
use crate::lexer::spec::{LexicalRuleId, LexicalSpec};
use crate::pilot::token::TargetSpan;
use crate::pilot::types::{NoTokenCause, TokenSource};
use std::collections::HashMap;

fn token(name: &str) -> crate::pilot::token::TerminalSymbol {
	crate::pilot::token::TerminalSymbol::terminal(name)
}

/// Emits backend-reported automaton storage for representative scanner families.
/// These figures exclude peak construction memory and scanner/plan metadata.
#[test]
fn report_retained_automaton_memory_for_scanner_families() {
	let mut many_rules = LexicalSpec::builder();
	many_rules.skip_regex(r"\s+");
	let mut keyword_ids = Vec::new();
	for keyword in ["if", "else", "while", "for", "return", "fn", "let", "struct", "enum"] {
		keyword_ids.push(many_rules.emit_literal(keyword, "KW"));
	}
	let ident_id = many_rules.emit_regex(r"[a-zA-Z_][a-zA-Z0-9_]*", "IDENT");
	for keyword_id in keyword_ids {
		many_rules.dominates(keyword_id, ident_id);
	}
	let many_rules = many_rules.build();

	let mut unicode = LexicalSpec::builder();
	unicode.emit_regex(r"\p{L}[\p{L}\p{N}_]*", "WORD");
	let unicode = unicode.build();

	let mut backing_up = LexicalSpec::builder();
	backing_up.emit_literal("a", "A");
	backing_up.emit_regex("a+!", "B");
	let backing_up = backing_up.build();

	for (label, spec) in
		[("many-rules", many_rules), ("unicode", unicode), ("late-failure", backing_up)]
	{
		let recognizer = RecognizerPlan::compile_default(&spec).unwrap();
		let (nfa_bytes, dfa_bytes) = recognizer.automaton_memory_usage();
		let plan = GlobalScannerPlan::build_default(&spec).unwrap();
		let arbitration = plan.arbitration();
		let arbitration_bytes = arbitration.capacity()
			* std::mem::size_of::<(regex_automata::util::primitives::StateID, LexicalRuleId)>();
		assert!(nfa_bytes > 0 && dfa_bytes > 0, "{label}: sizes must be nonzero");
		eprintln!(
			"scanner-memory {label}: nfa_bytes_at_determinization={nfa_bytes} retained_dfa_bytes={dfa_bytes} arbitration_entries={} arbitration_bucket_payload_bytes~{arbitration_bytes}",
			arbitration.len()
		);
	}
}

/// `IF = "if"`, `IDENT = [a-z]+`; keyword dominates identifier.
fn keyword_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	let if_id = b.emit_literal("if", "IF");
	let ident_id = b.emit_regex("[a-z]+", "IDENT");
	b.dominates(if_id, ident_id);
	b.build()
}

/// Test-only tabulation prototype: memoize the best accepting suffix for each
/// `(DFA state, absolute input offset)` pair. The global runtime uses its
/// precomputed-winner path; this prototype compares against the candidate-set
/// `scan_at` reference and does not support changing participation sets across
/// token positions.
fn memoized_recognize_at(
	recognizer: &RecognizerPlan,
	source: &str,
	start: usize,
	memo: &mut HashMap<(usize, usize), Option<Recognition>>,
	operations: &mut (usize, usize),
) -> Option<Recognition> {
	use regex_automata::dfa::Automaton;

	let dfa = recognizer.dfa();
	let mut state = recognizer.start_state();
	let mut offset = start;
	let mut path: Vec<(usize, usize, Option<Recognition>)> = Vec::new();
	let mut suffix;
	loop {
		let key = (state.as_usize(), offset);
		if let Some(cached) = memo.get(&key) {
			suffix = cached.clone();
			break;
		}
		if offset == source.len() {
			operations.1 += 1;
			let eoi = dfa.next_eoi_state(state);
			suffix = if dfa.is_match_state(eoi) {
				Some(Recognition {
					end: source.len(),
					rule_ids: (0..dfa.match_len(eoi))
						.map(|i| recognizer.rule_of_pattern(dfa.match_pattern(eoi, i)))
						.collect(),
				})
			} else {
				None
			};
			memo.insert(key, suffix.clone());
			break;
		}

		let next = dfa.next_state(state, source.as_bytes()[offset]);
		operations.0 += 1;
		let local = if dfa.is_match_state(next) {
			Some(Recognition {
				end: offset,
				rule_ids: (0..dfa.match_len(next))
					.map(|i| recognizer.rule_of_pattern(dfa.match_pattern(next, i)))
					.collect(),
			})
		} else {
			None
		};
		path.push((key.0, key.1, local));
		if dfa.is_dead_state(next) {
			suffix = None;
			break;
		}
		state = next;
		offset += 1;
	}

	for (state_id, at, local) in path.into_iter().rev() {
		// A suffix acceptance is always farther than the current delayed match.
		suffix = suffix.or(local);
		memo.insert((state_id, at), suffix.clone());
	}
	suffix
}

/// Rough memo-table payload estimate; excludes HashMap control bytes and allocator overhead.
fn estimate_memo_bytes(memo: &HashMap<(usize, usize), Option<Recognition>>) -> usize {
	memo.capacity() * std::mem::size_of::<((usize, usize), Option<Recognition>)>()
		+ memo
			.values()
			.filter_map(Option::as_ref)
			.map(|r| r.rule_ids.capacity() * std::mem::size_of::<LexicalRuleId>())
			.sum::<usize>()
}

#[test]
fn tabulated_suffix_recognition_matches_scanning_with_linear_transition_counts() {
	use crate::lexer::plan::select_winner;
	use crate::lexer::spec::Disposition;

	let mut adversarial_builder = LexicalSpec::builder();
	adversarial_builder.emit_literal("a", "A");
	adversarial_builder.emit_regex("a+!", "B");
	let adversarial = adversarial_builder.build();
	GlobalScannerPlan::build_default(&adversarial).unwrap();

	for n in [32usize, 64, 128, 256, 512, 1024, 2048, 4096, 8192] {
		let source = "a".repeat(n);
		let recognizer = RecognizerPlan::compile_default(&adversarial).unwrap();
		let participants: Vec<LexicalRuleId> = adversarial.rules().iter().map(|r| r.id).collect();
		let mut reference = Vec::new();
		let mut at = 0;
		while at < source.len() {
			let found = recognizer.scan_at(&source, at, &participants).unwrap();
			let winner = select_winner(&found.rule_ids, &adversarial);
			reference.push((winner, at, found.end));
			at = found.end;
		}
		let repeated_transitions = recognizer.bytes_scanned();
		assert_eq!(repeated_transitions, n * (n + 1) / 2);

		let mut memo = HashMap::new();
		let mut operations = (0usize, 0usize);
		let mut tabulated = Vec::new();
		at = 0;
		while at < source.len() {
			let found = memoized_recognize_at(&recognizer, &source, at, &mut memo, &mut operations)
				.expect("every input byte has an A token");
			let winner = select_winner(&found.rule_ids, &adversarial);
			tabulated.push((winner, at, found.end));
			at = found.end;
		}
		assert_eq!(tabulated, reference, "n={n}");
		assert!(operations.0 <= 4 * n + 4, "n={n}, operations={:?}", operations);
		assert!(memo.len() <= 4 * n + 4, "n={n}, memo entries={}", memo.len());
		let memo_bytes = estimate_memo_bytes(&memo);
		eprintln!(
			"maximal-munch n={n}: restart_transitions={repeated_transitions} tabulated_transitions={} memo_entries={} memo_payload_bytes~{memo_bytes}",
			operations.0,
			memo.len()
		);
	}

	// Check the longer-rule acceptance and physical-EOF paths explicitly; the
	// geometric no-`!` witness exercises only fallback to the short rule.
	let recognizer = RecognizerPlan::compile_default(&adversarial).unwrap();
	let participants: Vec<LexicalRuleId> = adversarial.rules().iter().map(|r| r.id).collect();
	for source in ["a!", "aa!", "aaa", "a?a", ""] {
		let mut memo = HashMap::new();
		let mut operations = (0usize, 0usize);
		for at in 0..=source.len() {
			assert_eq!(
				memoized_recognize_at(&recognizer, source, at, &mut memo, &mut operations),
				recognizer.scan_at(source, at, &participants),
				"source={source:?}, offset={at}"
			);
		}
	}
	for len in 0..=6 {
		for bits in 0..(1usize << len) {
			let source: String =
				(0..len).map(|bit| if bits & (1 << bit) == 0 { 'a' } else { '!' }).collect();
			let mut memo = HashMap::new();
			let mut operations = (0usize, 0usize);
			for at in 0..=source.len() {
				assert_eq!(
					memoized_recognize_at(&recognizer, &source, at, &mut memo, &mut operations),
					recognizer.scan_at(&source, at, &participants),
					"source={source:?}, offset={at}"
				);
			}
		}
	}

	// The same tabulation must preserve ordinary keyword/identifier competition,
	// skip behavior, and exact emitted spans, not just the pathological witness.
	let mut ordinary_builder = LexicalSpec::builder();
	ordinary_builder.skip_regex(r"\s+");
	let if_id = ordinary_builder.emit_literal("if", "IF");
	let else_id = ordinary_builder.emit_literal("else", "ELSE");
	let ident_id = ordinary_builder.emit_regex(r"[a-z]+", "IDENT");
	ordinary_builder.dominates(if_id, ident_id);
	ordinary_builder.dominates(else_id, ident_id);
	let ordinary = ordinary_builder.build();
	GlobalScannerPlan::build_default(&ordinary).unwrap();
	let source = "if alpha else beta gamma if delta ".repeat(128);
	let recognizer = RecognizerPlan::compile_default(&ordinary).unwrap();
	let participants: Vec<LexicalRuleId> = ordinary.rules().iter().map(|r| r.id).collect();
	let mut reference = Vec::new();
	let mut at = 0;
	while at < source.len() {
		let found = recognizer.scan_at(&source, at, &participants).unwrap();
		let winner = select_winner(&found.rule_ids, &ordinary);
		match &ordinary.rule(winner).unwrap().disposition {
			Disposition::Skip => at = found.end,
			Disposition::Emit(_) => {
				reference.push((winner, at, found.end));
				at = found.end;
			}
		}
	}
	let restart_transitions = recognizer.bytes_scanned();
	let mut memo = HashMap::new();
	let mut operations = (0usize, 0usize);
	let mut tabulated = Vec::new();
	at = 0;
	while at < source.len() {
		let found =
			memoized_recognize_at(&recognizer, &source, at, &mut memo, &mut operations).unwrap();
		let winner = select_winner(&found.rule_ids, &ordinary);
		match &ordinary.rule(winner).unwrap().disposition {
			Disposition::Skip => at = found.end,
			Disposition::Emit(_) => {
				tabulated.push((winner, at, found.end));
				at = found.end;
			}
		}
	}
	assert_eq!(tabulated, reference);
	let memo_bytes = estimate_memo_bytes(&memo);
	eprintln!(
		"maximal-munch ordinary: restart_transitions={restart_transitions} tabulated_transitions={} memo_entries={} memo_payload_bytes~{memo_bytes}",
		operations.0,
		memo.len()
	);
}

#[test]
fn longest_match_prefers_longer_extent() {
	let mut b = LexicalSpec::builder();
	b.emit_literal("=", "=");
	b.emit_literal("==", "==");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();

	let eq = GlobalScanner::new("=", &plan);
	assert_eq!(eq.peek(), Some(token("=")));
	assert_eq!(eq.token_span(), Some(TargetSpan::new(0, 1)));

	let eqeq = GlobalScanner::new("==", &plan);
	assert_eq!(eqeq.peek(), Some(token("==")));
	assert_eq!(eqeq.token_span(), Some(TargetSpan::new(0, 2)));

	let mut chain = GlobalScanner::new("===", &plan);
	assert_eq!(chain.peek(), Some(token("==")));
	assert_eq!(chain.token_span(), Some(TargetSpan::new(0, 2)));
	chain.bump();
	assert_eq!(chain.peek(), Some(token("=")));
}

#[test]
fn equal_endpoint_keyword_identifier_competition_and_dominance() {
	let plan = GlobalScannerPlan::build_default(&keyword_spec()).unwrap();

	// "if" -> IF via explicit dominance (both accept at extent 2).
	let kw = GlobalScanner::new("if", &plan);
	assert_eq!(kw.peek(), Some(token("IF")));
	// "iffy" -> IDENT (longer extent).
	let longer = GlobalScanner::new("iffy", &plan);
	assert_eq!(longer.peek(), Some(token("IDENT")));
	// "ident" -> IDENT.
	let ident = GlobalScanner::new("ident", &plan);
	assert_eq!(ident.peek(), Some(token("IDENT")));
}

#[test]
fn equal_endpoint_without_dominance_is_a_conflict_with_shortest_witness() {
	let mut b = LexicalSpec::builder();
	b.emit_literal("if", "IF");
	b.emit_regex("[a-z]+", "IDENT");
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	match error {
		LexError::Conflict(conflict) => {
			assert_eq!(conflict.witness, "if", "shortest witness should be 'if'");
			assert_eq!(conflict.rules.len(), 2);
			assert_eq!(conflict.undominated.len(), 2, "no dominance edge resolves it");
		}
		other => panic!("expected Conflict, got {other:?}"),
	}
}

#[test]
fn non_transitive_dominance_does_not_imply_a_global_order() {
	// A > B and B > C with all three accepting "x". C is dominated by B, B by
	// A, so A survives: the plan is valid and selects A. A > C is not implied
	// (and not needed) — the relation is not a total order.
	let mut b = LexicalSpec::builder();
	let a = b.emit_literal("x", "A");
	let bb = b.emit_literal("x", "B");
	let c = b.emit_literal("x", "C");
	b.dominates(a, bb).dominates(bb, c);
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let s = GlobalScanner::new("x", &plan);
	assert_eq!(s.peek(), Some(token("A")));
}

#[test]
fn observable_dominance_cycle_is_rejected() {
	// A > B, B > C, C > A: a cycle among co-accepting rules yields no survivor.
	let mut b = LexicalSpec::builder();
	let a = b.emit_literal("x", "A");
	let bb = b.emit_literal("x", "B");
	let c = b.emit_literal("x", "C");
	b.dominates(a, bb).dominates(bb, c).dominates(c, a);
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	assert!(matches!(error, LexError::Conflict(_)), "cycle among co-acceptors must conflict");
}

#[test]
fn multibyte_witness_is_reported_as_valid_utf8() {
	// A Unicode-heavy conflict: two rules both accepting the two-byte "é".
	let mut b = LexicalSpec::builder();
	b.emit_literal("é", "E");
	b.emit_regex(r"\p{L}", "L");
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	match error {
		LexError::Conflict(conflict) => {
			assert_eq!(conflict.witness, "é");
			assert_eq!(conflict.rules.len(), 2);
		}
		other => panic!("expected Conflict, got {other:?}"),
	}
}

#[test]
fn skip_participates_in_competition_and_repeated_skip_advances() {
	let mut b = LexicalSpec::builder();
	b.skip_regex(r"[ \t\n\r]+");
	b.skip_regex(r"//[^\n]*");
	b.emit_regex("[0-9]+", "NUMBER");
	b.emit_literal("+", "+");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();

	let mut s = GlobalScanner::new(" 12 // comment\n + 3 ", &plan);
	assert_eq!(s.peek(), Some(token("NUMBER")));
	assert_eq!(s.token_span(), Some(TargetSpan::new(1, 3)));
	s.bump();
	assert_eq!(s.peek(), Some(token("+")));
	assert_eq!(s.token_span(), Some(TargetSpan::new(16, 17)));
	s.bump();
	assert_eq!(s.peek(), Some(token("NUMBER")));
	assert_eq!(s.token_span(), Some(TargetSpan::new(18, 19)));
	s.bump();
	assert_eq!(s.peek(), None);
	assert_eq!(s.no_token_cause(), NoTokenCause::EndOfInput);
	assert_eq!(s.eof_location(), Some(TargetSpan::point(20)));
}

#[test]
fn skip_is_selected_by_length_then_dominance() {
	// A comment rule is longer than an identifier on comment-looking text.
	let mut b = LexicalSpec::builder();
	b.emit_regex("[a-z]+", "IDENT");
	b.skip_regex(r"//[^\n]*");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let s = GlobalScanner::new("//x", &plan);
	assert_eq!(s.peek(), None, "comment consumes everything to EOF");
	assert_eq!(s.no_token_cause(), NoTokenCause::EndOfInput);
}

#[test]
fn nullable_rule_is_rejected() {
	let mut b = LexicalSpec::builder();
	b.emit_regex("a*", "A");
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	assert!(matches!(error, LexError::Unsupported(_)), "nullable rule must be rejected: {error:?}");
}

#[test]
fn empty_language_rule_is_a_structured_diagnostic() {
	let mut b = LexicalSpec::builder();
	b.emit_regex(r"[^\s\S]", "NOTHING");
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	assert!(matches!(error, LexError::EmptyLanguage(_)), "empty language: {error:?}");
}

#[test]
fn look_assertions_are_rejected() {
	for pattern in [r"\bword", r"a(?=b)", r"(?<=a)b"] {
		let mut b = LexicalSpec::builder();
		b.emit_regex(pattern, "T");
		let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
		// The backend's parser rejects look-around as a parse error with a clear
		// message; either a structured Unsupported or the frontend RegexParse
		// rejection satisfies the "look-around unsupported" requirement.
		assert!(
			matches!(error, LexError::Unsupported(_) | LexError::RegexParse { .. }),
			"pattern {pattern:?} must be rejected: {error:?}"
		);
	}
}

#[test]
fn non_greedy_repetition_is_rejected() {
	for pattern in [r"a+?", r"a*?", r"a{2,4}?"] {
		let mut b = LexicalSpec::builder();
		b.emit_regex(pattern, "T");
		let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
		assert!(
			matches!(error, LexError::Unsupported(_)),
			"non-greedy {pattern:?} must be rejected: {error:?}"
		);
	}
}

#[test]
fn non_utf8_pattern_is_rejected() {
	let mut b = LexicalSpec::builder();
	b.emit_regex(r"(?-u:[\xFF])", "T");
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	assert!(
		matches!(error, LexError::Unsupported(_) | LexError::RegexParse { .. }),
		"non-UTF-8 must be rejected: {error:?}"
	);
}

#[test]
fn multibyte_valid_token_uses_byte_spans() {
	let mut b = LexicalSpec::builder();
	b.emit_regex(r"\p{L}+", "WORD");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	// "héllo" is 6 UTF-8 bytes; 'é' is two bytes.
	let s = GlobalScanner::new("héllo", &plan);
	assert_eq!(s.peek(), Some(token("WORD")));
	assert_eq!(s.token_span(), Some(TargetSpan::new(0, 6)));
	assert_eq!(s.current_lexeme(), Some("héllo"));
}

#[test]
fn multibyte_no_match_failure_span_covers_full_scalar() {
	let mut b = LexicalSpec::builder();
	b.emit_regex("[0-9]+", "NUMBER");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	// "😀" is 4 UTF-8 bytes; the failure span must cover all of them.
	let mut s = GlobalScanner::new("12😀", &plan);
	assert_eq!(s.peek(), Some(token("NUMBER")));
	s.bump();
	assert_eq!(s.peek(), None);
	assert_eq!(
		s.no_token_cause(),
		NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(2, 6)) }
	);
}

#[test]
fn empty_input_is_eof() {
	let plan = GlobalScannerPlan::build_default(&keyword_spec()).unwrap();
	let s = GlobalScanner::new("", &plan);
	assert_eq!(s.peek(), None);
	assert_eq!(s.no_token_cause(), NoTokenCause::EndOfInput);
	assert_eq!(s.eof_location(), Some(TargetSpan::point(0)));
	assert!(s.eof_location().unwrap().is_empty());
}

#[test]
fn eof_after_trailing_skip() {
	let mut b = LexicalSpec::builder();
	b.skip_regex(r"\s+");
	b.emit_regex("[0-9]+", "NUMBER");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let mut s = GlobalScanner::new("42   ", &plan);
	assert_eq!(s.peek(), Some(token("NUMBER")));
	s.bump();
	assert_eq!(s.offset(), 2, "commit advances to the token boundary");
	// Lookahead speculatively skips the trailing whitespace and observes EOF.
	assert_eq!(s.peek(), None);
	assert_eq!(s.no_token_cause(), NoTokenCause::EndOfInput);
	// The committed offset is a *token* boundary, advanced only by bump(); a
	// token-bounding commit point would be a committable transaction; trailing
	// skip has no following token, so `offset` stays at the last token end even
	// though EOF is observed. EOF location is separate and reports the true
	// source end.
	assert_eq!(
		s.offset(),
		2,
		"committed offset does not advance past trailing skip (no token to commit)"
	);
	assert_eq!(s.eof_location(), Some(TargetSpan::point(5)));
}

#[test]
fn repeated_peek_is_stable_and_commit_only_on_bump() {
	let mut b = LexicalSpec::builder();
	b.skip_regex(r"\s+");
	b.emit_regex("[0-9]+", "NUMBER");
	b.emit_literal("+", "+");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let mut s = GlobalScanner::new(" 12 + 3", &plan);
	assert_eq!(s.offset(), 0);
	assert_eq!(s.peek(), Some(token("NUMBER")));
	assert_eq!(s.peek(), Some(token("NUMBER")));
	assert_eq!(s.token_span(), Some(TargetSpan::new(1, 3)));
	assert_eq!(s.offset(), 0, "peek must not commit");
	s.bump();
	assert_eq!(s.offset(), 3, "bump commits past the NUMBER token");
	assert_eq!(s.peek(), Some(token("+")));
	s.bump();
	assert_eq!(s.peek(), Some(token("NUMBER")));
	assert_eq!(s.token_span(), Some(TargetSpan::new(6, 7)));
}

#[test]
fn multiple_lexical_rules_emit_one_terminal() {
	let mut b = LexicalSpec::builder();
	let dec = b.emit_regex("[0-9]+", "NUMBER");
	let hex = b.emit_regex("0x[0-9a-fA-F]+", "NUMBER");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();

	let decimal = GlobalScanner::new("123", &plan);
	assert_eq!(decimal.peek(), Some(token("NUMBER")));
	assert_eq!(decimal.current_rule(), Some(dec));
	assert_eq!(decimal.token_span(), Some(TargetSpan::new(0, 3)));

	let hexadecimal = GlobalScanner::new("0x1f", &plan);
	assert_eq!(hexadecimal.peek(), Some(token("NUMBER")));
	assert_eq!(hexadecimal.current_rule(), Some(hex));
	assert_eq!(hexadecimal.token_span(), Some(TargetSpan::new(0, 4)));
}

#[test]
fn backend_pattern_id_maps_explicitly_to_builder_returned_rule_ids() {
	let mut b = LexicalSpec::builder();
	let num = b.emit_regex("[0-9]+", "NUMBER");
	let if_id = b.emit_literal("if", "IF");
	let ws = b.skip_regex(r"\s+");
	let spec = b.build();
	let recognizer = RecognizerPlan::compile_default(&spec).unwrap();
	// Correspondence is to the authenticated IDs the builder returned (not to
	// any raw numeric representation): rule order in the spec becomes backend
	// PatternID order, and the mapping is retained explicitly so that backend
	// coordinates remain derived, never canonical identity.
	assert_eq!(recognizer.pattern_to_rule(), [num, if_id, ws]);
	assert_eq!(recognizer.rule_count(), 3);
}

#[test]
fn participation_seam_changes_the_furthest_endpoint() {
	// ACTIVE = "a", INACTIVE = "ab". Globally "ab" wins (longer), but with only
	// ACTIVE participating the furthest participating endpoint is 1 ("a"). This
	// proves participation must affect endpoint selection, not act as a post-filter.
	let mut b = LexicalSpec::builder();
	let active = b.emit_literal("a", "ACTIVE");
	b.emit_literal("ab", "INACTIVE");
	let spec = b.build();
	let recognizer = RecognizerPlan::compile_default(&spec).unwrap();
	let all: Vec<_> = spec.rules().iter().map(|r| r.id).collect();

	let global = recognizer.scan_at("ab", 0, &all).unwrap();
	assert_eq!(global.end, 2, "global scan reaches the longer INACTIVE");

	let contextual = recognizer.scan_at("ab", 0, &[active]).unwrap();
	assert_eq!(contextual.end, 1, "contextual participation must shorten the extent");
	assert_eq!(contextual.rule_ids, vec![active]);
}

#[test]
fn inactive_prefix_workload_reports_scanned_bytes_and_recognizer_restarts() {
	use crate::lexer::{ContextualRequest, ContextualScanner, ContextualScannerPlan};

	let n = 1024usize;
	let mut builder = LexicalSpec::builder();
	let active = builder.emit_regex("a", "A");
	builder.emit_regex("a+b", "LONG");
	let spec = builder.build();
	let global = GlobalScannerPlan::build_default(&spec).unwrap();
	let contexts = [vec![active]];
	let contextual = ContextualScannerPlan::build_default(&spec, &contexts).unwrap();
	let context = contextual.context(&[active]).unwrap();
	let source = "a".repeat(n);

	let mut global_scanner = GlobalScanner::new(&source, &global);
	let mut global_tokens = 0;
	while global_scanner.peek().is_some() {
		global_scanner.bump();
		global_tokens += 1;
	}
	assert!(matches!(global_scanner.no_token_cause(), NoTokenCause::EndOfInput));

	let mut contextual_scanner = ContextualScanner::new(&source, &contextual);
	let mut contextual_tokens = 0;
	loop {
		match contextual_scanner.peek(&context).unwrap() {
			ContextualRequest::Token(proposal) => {
				contextual_scanner.commit(proposal).unwrap();
				contextual_tokens += 1;
			}
			ContextualRequest::Eof => break,
			ContextualRequest::Failure(failure) => {
				panic!("contextual reference failed at {:?}", failure.span);
			}
		}
	}
	assert_eq!(contextual_scanner.offset(), n);
	assert_eq!(global_tokens, n);
	assert_eq!(contextual_tokens, n);

	let global_calls = global.recognizer().scan_global_at_calls();
	let global_bytes = global.recognizer().global_bytes_scanned();
	let contextual_calls = contextual.recognizer().scan_at_calls();
	let contextual_bytes = contextual.recognizer().bytes_scanned();
	assert_eq!(global_calls, n);
	assert_eq!(contextual_calls, n);
	assert_eq!(global_calls, contextual_calls);
	assert_eq!(global_bytes, contextual_bytes);
	assert!(global_bytes >= n && contextual_bytes >= n);
	eprintln!(
		"inactive-long-prefix n={n}: global_recognizer_calls={global_calls} global_scanned_bytes={global_bytes}; contextual_recognizer_calls={contextual_calls} contextual_scanned_bytes={contextual_bytes}"
	);
}

#[test]
fn global_fast_path_matches_participation_reference_corpus() {
	use crate::lexer::plan::{GlobalScannerPlan, undominated};
	use crate::lexer::recognizer::GlobalRecognition;
	use crate::lexer::spec::Disposition;
	use crate::pilot::token::TerminalSymbol;

	#[derive(Debug)]
	enum ReferenceNext {
		Token { span: TargetSpan, rule: LexicalRuleId, terminal: TerminalSymbol },
		Eof,
		Failure(TargetSpan),
	}

	fn check(spec: &LexicalSpec, sources: &[&str]) {
		let plan = GlobalScannerPlan::build_default(spec).unwrap();
		let recognizer = plan.recognizer();
		let participating: Vec<_> = spec.rules().iter().map(|rule| rule.id).collect();

		for source in sources {
			// The winner-map fast path and the participation-aware kernel must
			// agree at every legal token boundary, including the EOI boundary.
			let mut offsets: Vec<_> = source.char_indices().map(|(offset, _)| offset).collect();
			offsets.push(source.len());
			offsets.sort_unstable();
			offsets.dedup();
			for offset in offsets {
				let reference = recognizer.scan_at(source, offset, &participating).map(|found| {
					let winners = undominated(&found.rule_ids, spec);
					assert_eq!(winners.len(), 1, "validated global plan at {source:?}@{offset}");
					GlobalRecognition { end: found.end, rule_id: winners[0] }
				});
				let fast = recognizer.scan_global_at(source, offset, plan.arbitration());
				assert_eq!(fast, reference, "global kernel mismatch at {source:?}@{offset}");
			}

			// Independently model scanner transactions from the participation
			// kernel, including speculative skip rules and failure versus EOF.
			let mut scanner = GlobalScanner::new(source, &plan);
			let mut committed = 0;
			loop {
				let expected = {
					let mut cursor = committed;
					loop {
						if cursor == source.len() {
							break ReferenceNext::Eof;
						}
						let Some(found) = recognizer.scan_at(source, cursor, &participating) else {
							let first = source[cursor..].chars().next().expect("cursor is before EOI");
							break ReferenceNext::Failure(TargetSpan::new(cursor, cursor + first.len_utf8()));
						};
						let winners = undominated(&found.rule_ids, spec);
						assert_eq!(winners.len(), 1, "validated global plan at {source:?}@{cursor}");
						let winner = winners[0];
						let rule = spec.rule(winner).expect("recognizer rule belongs to spec");
						match &rule.disposition {
							Disposition::Skip => cursor = found.end,
							Disposition::Emit(terminal) => {
								break ReferenceNext::Token {
									span: TargetSpan::new(cursor, found.end),
									rule: winner,
									terminal: terminal.clone(),
								};
							}
						}
					}
				};

				match expected {
					ReferenceNext::Token { span, rule, terminal } => {
						assert_eq!(scanner.offset(), committed, "lookahead changed the cursor");
						assert_eq!(scanner.peek(), Some(terminal.clone()), "source {source:?}");
						assert_eq!(scanner.peek(), Some(terminal), "repeated peek changed the token");
						assert_eq!(scanner.current_rule(), Some(rule), "source {source:?}");
						assert_eq!(scanner.token_span(), Some(span), "source {source:?}");
						assert_eq!(
							scanner.current_lexeme(),
							Some(&source[span.start..span.end]),
							"source {source:?}"
						);
						scanner.bump();
						committed = span.end;
						assert_eq!(scanner.offset(), committed, "bump did not commit selected extent");
					}
					ReferenceNext::Eof => {
						assert_eq!(scanner.peek(), None, "source {source:?}");
						assert_eq!(scanner.no_token_cause(), NoTokenCause::EndOfInput);
						assert_eq!(scanner.offset(), committed, "EOF lookahead changed the cursor");
						break;
					}
					ReferenceNext::Failure(span) => {
						assert_eq!(scanner.peek(), None, "source {source:?}");
						assert_eq!(scanner.current_rule(), None);
						assert_eq!(
							scanner.no_token_cause(),
							NoTokenCause::LexicalFailure { span: Some(span) },
							"source {source:?}"
						);
						assert_eq!(scanner.offset(), committed, "failure lookahead changed the cursor");
						break;
					}
				}
			}
		}
	}

	let sources = [
		"",
		"if",
		"iff",
		"ifx",
		"else alpha",
		"if?else",
		"<",
		"<=",
		"<==",
		"a",
		"ab",
		"b",
		"aab",
		"x y",
		"λβ ٣",
		"λ 2",
		"🙂x",
	];

	let mut keywords = LexicalSpec::builder();
	keywords.skip_regex(r"[ \t\r\n]+");
	let if_rule = keywords.emit_literal("if", "KW");
	let else_rule = keywords.emit_literal("else", "KW");
	let identifier = keywords.emit_regex("[a-z]+", "IDENT");
	keywords.dominates(if_rule, identifier).dominates(else_rule, identifier);
	keywords.emit_literal("<", "LT");
	keywords.emit_literal("<=", "LE");
	check(&keywords.build(), &sources);

	let mut extent_changes = LexicalSpec::builder();
	extent_changes.emit_literal("a", "A");
	extent_changes.emit_literal("ab", "AB");
	extent_changes.emit_literal("b", "B");
	check(&extent_changes.build(), &sources);

	let mut unicode = LexicalSpec::builder();
	unicode.skip_regex(r"[ \t]+");
	unicode.emit_regex(r"\p{L}+", "LETTER");
	unicode.emit_regex(r"\p{N}+", "NUMBER");
	check(&unicode.build(), &sources);

	let mut dominance_chain = LexicalSpec::builder();
	let a = dominance_chain.emit_literal("x", "SHARED");
	let b = dominance_chain.emit_literal("x", "SHARED");
	let c = dominance_chain.emit_literal("x", "SHARED");
	dominance_chain.dominates(a, b).dominates(b, c);
	check(&dominance_chain.build(), &sources);
}

#[test]
fn empty_specification_failure_is_plan_scoped() {
	let spec = LexicalSpec::builder().build();
	let error = RecognizerPlan::compile_default(&spec).unwrap_err();
	assert!(matches!(error, LexError::EmptySpecification));
}

#[test]
fn resource_limit_failure_is_structured() {
	// A vanishingly small NFA limit must surface as a structured ResourceLimit
	// error rather than an internal panic.
	let mut b = LexicalSpec::builder();
	b.emit_regex("[a-z]+", "IDENT");
	let limits = Limits { nfa_size: 1, ..Limits::default() };
	let error = RecognizerPlan::compile(&b.build(), &limits).unwrap_err();
	assert!(
		matches!(error, LexError::ResourceLimit { .. }),
		"tiny NFA limit must be a ResourceLimit error: {error:?}"
	);
}

#[test]
fn never_selected_rule_is_diagnosed() {
	let mut b = LexicalSpec::builder();
	let ident = b.emit_regex("[a-z]+", "IDENT");
	let single = b.emit_literal("a", "A");
	// ident always wins on "a" too, so `single` is accepted but never selected.
	b.dominates(ident, single);
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	assert!(
		plan.validation().never_selected.iter().any(|ns| ns.rule == single),
		"expected `single` to be reported never-selected: {:?}",
		plan.validation().never_selected
	);
	assert!(
		!plan.validation().never_selected.iter().any(|ns| ns.rule == ident),
		"IDENT must not be reported never-selected"
	);
}

#[test]
fn literal_patterns_are_not_interpreted_as_regex() {
	let mut b = LexicalSpec::builder();
	b.emit_literal("a+b", "AB");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let s = GlobalScanner::new("a+b", &plan);
	assert_eq!(s.peek(), Some(token("AB")));
	assert_eq!(s.token_span(), Some(TargetSpan::new(0, 3)));
	let bad = GlobalScanner::new("aaaab", &plan);
	assert_eq!(bad.peek(), None, "a+b must not behave like a regex");
}

/// A generated scanner for the fully-parenthesized calculator, used as a
/// differential oracle against the handwritten [`CalculatorLexer`].
fn calculator_plan() -> GlobalScannerPlan {
	let mut b = LexicalSpec::builder();
	b.skip_regex(r"[ \t\r\n]+");
	b.emit_regex("[0-9]+", "NUMBER");
	for op in ["+", "-", "*", "/", "(", ")"] {
		b.emit_literal(op, op);
	}
	GlobalScannerPlan::build_default(&b.build()).unwrap()
}

/// Runs the generated scanner over `source`, returning `(terminal, span)` pairs.
fn generated_tokens(plan: &GlobalScannerPlan, source: &str) -> Vec<(String, TargetSpan)> {
	let mut s = GlobalScanner::new(source, plan);
	let mut out = Vec::new();
	while let Some(symbol) = s.peek() {
		let span = s.token_span().unwrap();
		out.push((symbol.name().to_string(), span));
		s.bump();
	}
	out
}

#[test]
fn differential_vs_handwritten_calculator_lexer() {
	use crate::lexer::reference::calculator::CalculatorLexer;
	let plan = calculator_plan();
	for source in [
		"42",
		"(2 + 3)",
		"((2 + 3) * 4)",
		"(10 - (2 * 3))",
		"  (  1 + 2  ) / 3  ",
		"(2 + (2 + (2 + 3)))",
	] {
		// Handwritten reference token stream.
		let mut manual = CalculatorLexer::new(source);
		let mut manual_tokens = Vec::new();
		while let Some(symbol) = manual.peek() {
			manual_tokens.push((symbol.name().to_string(), manual.token_span().unwrap()));
			manual.bump();
		}
		let generated = generated_tokens(&plan, source);
		assert_eq!(generated, manual_tokens, "source {source:?}");
	}
}

#[test]
fn generated_scanner_drives_the_elr0_calculator_parser() {
	use crate::graph::symbol::Symbol;
	use crate::lexer::reference::calculator::CalculatorLexer;
	use crate::pilot::driver::recognize_elr0;
	use crate::pilot::elr0::builder::build_elr_0;
	use crate::pilot::token::TargetSpan;
	use crate::pilot::types::ParseError;
	use crate::pilot::value::SemanticFold;
	use crate::syntax::grammar::{lower, parse_and_resolve};

	const GRAMMAR: &str = "axiom E; terminal NUMBER; E = NUMBER | \"(\" E Op E \")\"; Op = \"+\" | \"-\" | \"*\" | \"/\";";
	let source_grammar = parse_and_resolve(GRAMMAR).unwrap();
	let lowered = lower(&source_grammar).unwrap();
	let pilot = build_elr_0(&lowered.grammar);
	let plan = calculator_plan();

	#[derive(Clone, Debug, PartialEq)]
	enum V {
		Nul,
		Num(i64),
		Op(i64),
	}
	fn apply(op: i64, a: i64, b: i64) -> i64 {
		match op {
			0 => a + b,
			1 => a - b,
			2 => a * b,
			_ => a / b,
		}
	}

	let evaluate = |input: &str| -> Result<i64, ParseError> {
		let src = input.to_string();
		let slice = src.clone();
		let mut fold = SemanticFold::new(
			move |s: &crate::graph::symbol::SimpleSymbol, span: Option<TargetSpan>| -> V {
				match s.name() {
					"NUMBER" => {
						let sp = span.unwrap();
						slice[sp.start..sp.end].parse().map(V::Num).unwrap_or(V::Nul)
					}
					"+" => V::Op(0),
					"-" => V::Op(1),
					"*" => V::Op(2),
					"/" => V::Op(3),
					_ => V::Nul,
				}
			},
			|node, children: Vec<V>| -> V {
				let name = pilot.rule_symbols.get(&node.rule).map(|s| s.name()).unwrap_or("");
				if name == "E" {
					let mut nums =
						children.iter().filter_map(|c| if let V::Num(n) = c { Some(*n) } else { None });
					let op = children.iter().find_map(|c| if let V::Op(o) = c { Some(*o) } else { None });
					let a = nums.next();
					let b = nums.next();
					match (a, b, op) {
						(Some(a), Some(b), Some(o)) => V::Num(apply(o, a, b)),
						(Some(a), None, None) => V::Num(a),
						_ => V::Nul,
					}
				} else if name == "Op" {
					children
						.iter()
						.find_map(|c| if let V::Op(_) = c { Some(c.clone()) } else { None })
						.unwrap_or(V::Nul)
				} else {
					V::Nul
				}
			},
		);
		let mut scanner = GlobalScanner::new(&src, &plan);
		recognize_elr0(&pilot, &mut scanner, Some(&mut fold))?;
		match fold.into_value() {
			Some(V::Num(n)) => Ok(n),
			_ => Ok(0),
		}
	};

	for (input, expected) in
		[("42", 42), ("(2 + 3)", 5), ("((2 + 3) * 4)", 20), ("(10 - (2 * 3))", 4)]
	{
		assert_eq!(evaluate(input).unwrap(), expected, "input {input:?}");
	}

	// An invalid character must surface as a lexical failure, never EOF.
	let err = evaluate("42x").unwrap_err();
	assert_eq!(err.kind, crate::pilot::types::ParseErrorKind::LexicalFailure);
	assert_eq!(err.span, Some(TargetSpan::new(2, 3)));

	// The generated scanner and the handwritten lexer agree even on malformed
	// trailing input classification (identical error spans).
	let mut manual = CalculatorLexer::new("42x");
	let mut generated = GlobalScanner::new("42x", &plan);
	while manual.peek().is_some() {
		manual.bump();
		generated.bump();
	}
	assert_eq!(manual.no_token_cause(), generated.no_token_cause());
}

#[test]
fn dead_state_break_preserves_eoi_single_token_and_terminates() {
	use crate::lexer::recognizer::RecognizerPlan;
	use regex_automata::dfa::Automaton;
	let mut b = LexicalSpec::builder();
	b.emit_literal("a", "A");
	let spec = b.build();
	let rec = RecognizerPlan::compile_default(&spec).unwrap();
	let dfa = rec.dfa();
	// Single char at EOF: state after 'a' is NOT dead (EOI confirms the match),
	// so the EOI block still fires and reports the token.
	let mut st = rec.start_state();
	st = dfa.next_state(st, b'a');
	assert!(!dfa.is_dead_state(st), "state after a complete single-char match must not be dead");
	let eoi = dfa.next_eoi_state(st);
	assert!(dfa.is_match_state(eoi), "EOI must confirm the single-char match");
	// A genuinely dead state (no match possible) must stay non-matching through EOI.
	let mut b2 = LexicalSpec::builder();
	b2.emit_literal("ab", "AB");
	let spec2 = b2.build();
	let rec2 = RecognizerPlan::compile_default(&spec2).unwrap();
	let dfa2 = rec2.dfa();
	let mut s2 = rec2.start_state();
	for ch in b"ab".iter().copied() {
		s2 = dfa2.next_state(s2, ch);
	}
	// The delayed match is reported at the state one byte past the match end.
	let s2c = dfa2.next_state(s2, b'c');
	assert!(dfa2.is_match_state(s2c), "delayed 'ab' match is reported one byte late");
	let s2d = dfa2.next_state(s2c, b'd');
	assert!(dfa2.is_dead_state(s2d), "no further match is reachable after 'abcd'");
	assert!(!dfa2.is_match_state(dfa2.next_eoi_state(s2d)), "dead state EOI is not a match");
}

#[test]
fn scan_at_stops_at_a_dead_state_not_at_source_end() {
	// A long tail of bytes that cannot extend the token. If the dead-state early
	// exit were removed, scan_at would walk the entire tail for a single token;
	// the test-only byte counter would then be ~100k rather than a handful.
	let mut b = LexicalSpec::builder();
	b.emit_regex("[a-z]+", "WORD");
	let spec = b.build();
	let recognizer = RecognizerPlan::compile_default(&spec).unwrap();
	let source = format!("abc{}", " ".repeat(100_000));
	let all: Vec<_> = spec.rules().iter().map(|r| r.id).collect();
	let rec = recognizer.scan_at(&source, 0, &all).unwrap();
	assert_eq!(rec.end, 3, "WORD matches 'abc', then the first space kills it");
	// The walk stops shortly after the token dies, not after the 100k tail.
	assert!(
		recognizer.bytes_scanned() < 10,
		"walk consumed {} bytes; dead-state early exit must bound the scan",
		recognizer.bytes_scanned()
	);
}

/// The fixture set the dead-state closure pin below sweeps.
///
/// Every entry is a plan this module already builds for its own behavioural tests —
/// real authored `LexicalSpec`s compiled through the production route
/// (`LexicalSpec` → `RecognizerPlan` → `GlobalScannerPlan`), no purpose-built
/// automaton and no second construction harness. The shapes are deliberately
/// different about *where* the dead component sits: dominance arbitration over a
/// shared endpoint, multi-byte scalars and a wide byte-class alphabet, fragment
/// references with an optional sequence, literal operators beside a skip rule, and a
/// delayed match whose route stays open one byte past the selected extent.
fn dead_closure_fixture_plans() -> Vec<(&'static str, GlobalScannerPlan)> {
	let unicode = {
		let mut builder = LexicalSpec::builder();
		builder.skip_regex(r"[ \t]+");
		builder.emit_regex(r"\p{L}+", "LETTER");
		builder.emit_regex(r"\p{N}+", "NUMBER");
		builder.build()
	};
	vec![
		("keyword-dominance", GlobalScannerPlan::build_default(&keyword_spec()).unwrap()),
		(
			"structured-fragments",
			GlobalScannerPlan::build_default(&structured_language_spec()).unwrap(),
		),
		(
			"raw-regex-equivalent",
			GlobalScannerPlan::build_default(&equivalent_raw_regex_spec()).unwrap(),
		),
		("calculator", calculator_plan()),
		("suffix-delayed-match", GlobalScannerPlan::build_default(&suffix_spec()).unwrap()),
		("unicode-classes", GlobalScannerPlan::build_default(&unicode).unwrap()),
	]
}

/// **Dead-state closure.** For every dead state `d` of a built plan's automaton and
/// every byte `b`, `next_state(d, b)` is dead again, `next_eoi_state(d)` is dead, `d`
/// is not a match state, its end-of-input successor is not a match state, and the plan
/// attaches no arbitration winner to `d`. The reachable dead set is exactly one
/// component and it is entered by the sweep, so the statement is never vacuous.
///
/// # Why this invariant is load-bearing
///
/// Four shipped arguments read "the walk is in a dead state" as "no later byte and no
/// end-of-input can change what was already selected":
///
/// * the read region stops one past the byte that killed the walk and publishes
///   `observed_eof: false` (`RecognizerPlan::scan_global_at_read` states the closure
///   claim outright; the widening that keeps the recorded region containing the
///   published failure span is in `lexer::scanner`);
/// * the walk's early exit, which is what bounds a scan over a long inactive tail;
/// * the suffix memo's **dead state** sound-stop — the certificate behind the proven-dead
///   set `N[(q, i)]`, "no later byte or EOI transition can produce any match"
///   (`core/src/lexer/suffix_memo.rs:65`), which is what lets a memo hit stop a walk whose
///   whole participation mask is covered by `N[(q, i)]` (same owner, :35-43);
/// * dead-successor pruning in the global and contextual determinism BFS, which is exact
///   only if nothing accepting is reachable past a dead state.
///
/// If closure failed for some state the scanner treats as dead, every one of those
/// arguments weakens silently: a region could deny an end of input it actually needed, a
/// memo certificate could exclude a rule that still accepts, and a pruned BFS branch
/// could hide a conflict witness.
///
/// # What is established by construction, and what only this test pins
///
/// *Established by construction (backend).* `regex-automata`'s dense DFA reports
/// deadness as `id == DEAD`: one single absorbing component, id 0, documented as "a
/// non-matching state where all outgoing transitions lead back to itself"
/// (`regex-automata-0.4.11/src/dfa/special.rs:19-22`, `:425-429`). `is_match_state`
/// excludes it by construction — backed at the deployment boundary by the extractor's
/// refusal of a dead-and-accepting state and the decoder's matching refusal — which is
/// the "carries no output" half.
/// *Established by construction (deployment).* The deployed table's dead row is written
/// as a uniform self-loop without consulting the backend, and only after the extractor
/// has verified that loop for this plan — `GlobalScannerPlan::extract_deployment` refuses
/// a dead state that reports an acceptance, a byte successor that is not dead, or a
/// non-dead end-of-input successor; the decoder separately refuses any state flagged both
/// dead and accepting.
///
/// *Pinned by this regression test:* that the reachable dead set of real built plans is
/// exactly that one closed, output-free component — entered by an actual byte, present as
/// exactly one dead row in the extracted deployment, and agreeing with the deployment's
/// state domain — and that no state a walk reaches is the backend's quit sentinel.
///
/// # The quit state is deliberately not dead
///
/// The backend's quit sentinel is reachable only when the caller configures quit bytes,
/// and past it the automaton defines no observation at all: modelling it as dead could
/// invent an acceptance-free future that was never computed. That is why the equivalence
/// extraction refuses a reachable quit state instead of collapsing it. Pyglot's dense-DFA
/// configuration sets no quit bytes, so no fixture reaches a quit state — which is what
/// the sweep asserts; the configuration itself is a source fact, because a compiled DFA
/// exposes no quit-byte accessor, and exceeding a size limit surfaces through
/// `classify_dfa_error` as a `LexError` (`recognizer.rs:418-425`, applied at `:517`) —
/// pyglot's own classification — rather than as a state a walk can reach.
///
/// Cost: one transition lookup per reachable state per byte class plus one full 256-byte
/// sweep per dead state, over already-built plans — tens of thousands of table reads for
/// this corpus (printed below; the 526-state Unicode fixture is ~96 % of it), about 0.13 s
/// of the lib test binary. The figures are printed for regression visibility; the
/// assertions are invariants, not frozen state counts, because exact DFA state counts are
/// backend build detail and are already pinned where they are the subject
/// (`core/tests/scanner_artifact_deployment.rs`, `core/tests/scanner_artifact_execution.rs`).
#[test]
fn dead_state_set_is_closed_under_byte_transitions_and_carries_no_output() {
	use regex_automata::dfa::Automaton;
	use regex_automata::util::primitives::StateID;
	use std::collections::{HashSet, VecDeque};

	let mut plans = 0usize;
	let mut swept_states = 0usize;
	let mut swept_transitions = 0usize;
	let mut dead_states = 0usize;

	for (label, plan) in dead_closure_fixture_plans() {
		let recognizer = plan.recognizer();
		let dfa = recognizer.dfa();
		let start = recognizer.start_state();
		assert!(!dfa.is_dead_state(start), "{label}: the anchored start state is the dead component");

		// Production configures no quit bytes: the `dense::Config` in
		// `RecognizerPlan::compile` sets match kind, anchored start, byte classes and the
		// two size limits, and never calls `Config::quit`, and the backend's own
		// documentation makes the default quit state unreachable in that case. The size
		// limits cannot manufacture one either — exceeding a limit surfaces through
		// `classify_dfa_error` as a `LexError`, pyglot's own classification, not as a
		// state a walk can reach. So the dead component is the only give-up state a
		// walk can meet. The observable consequence
		// is what the sweep asserts below (no reached state is a quit state); the
		// configuration itself is a source fact, not something a compiled DFA exposes.

		// Reachable domain, followed over exactly the alphabet the plan itself follows:
		// one representative byte per backend equivalence class — two bytes in one class
		// share every transition, which is the same argument the validation and
		// deployment walks use — plus the end-of-input transition. Dead targets stay in
		// the domain rather than being pruned, because the dead state is precisely the
		// state that has to be inspected below.
		let mut seen: HashSet<StateID> = HashSet::new();
		let mut queue: VecDeque<StateID> = VecDeque::new();
		let mut dead_entry_byte: Option<u8> = None;
		seen.insert(start);
		queue.push_back(start);
		while let Some(state) = queue.pop_front() {
			for unit in dfa.byte_classes().representatives(..) {
				let Some(byte) = unit.as_u8() else { continue };
				let next = dfa.next_state(state, byte);
				swept_transitions += 1;
				assert!(!dfa.is_quit_state(next), "{label}: byte {byte:#04x} reaches a quit state");
				if dfa.is_dead_state(next) && !dfa.is_dead_state(state) && dead_entry_byte.is_none() {
					dead_entry_byte = Some(byte);
				}
				if seen.insert(next) {
					queue.push_back(next);
				}
			}
			let eoi = dfa.next_eoi_state(state);
			swept_transitions += 1;
			assert!(!dfa.is_quit_state(eoi), "{label}: end of input reaches a quit state");
			if seen.insert(eoi) {
				queue.push_back(eoi);
			}
		}

		// Exactly one dead component, and it is reached: the sweep above only ever adds
		// a state it actually stepped into, so a count of one is also the non-vacuity of
		// everything asserted for it below.
		let dead: Vec<StateID> =
			seen.iter().copied().filter(|state| dfa.is_dead_state(*state)).collect();
		assert_eq!(
			dead.len(),
			1,
			"{label}: the reachable dead set is {dead:?}; the scanner's dead-stop reasoning assumes one absorbing component"
		);
		assert!(
			dead_entry_byte.is_some(),
			"{label}: no live byte step enters the dead component, so the byte-closure sweep below is unexercised by this fixture"
		);
		for &state in &dead {
			assert!(
				!dfa.is_match_state(state),
				"{label}: the dead state carries an acceptance, so a dead stop is not an absence of output"
			);
			let eoi = dfa.next_eoi_state(state);
			assert!(
				dfa.is_dead_state(eoi),
				"{label}: end of input leaves the dead state, so `observed_eof: false` after a dead stop could hide a needed end of input"
			);
			assert!(
				!dfa.is_match_state(eoi),
				"{label}: the dead state accepts through its end-of-input successor"
			);
			// Exhaustive over bytes, not just class representatives: one dead state per
			// plan makes the full sweep cheap, and the walk is fed arbitrary bytes.
			for byte in 0u8..=255 {
				let next = dfa.next_state(state, byte);
				swept_transitions += 1;
				assert!(
					dfa.is_dead_state(next),
					"{label}: the dead state is not closed on byte {byte:#04x}: it reaches {next:?}, which a dead-state stop would silently skip"
				);
			}
			// Cross-check against a future change to arbitration or quit configuration,
			// not the primary guarantee: validate_global keys arbitration only at match
			// states and match end-of-input successors (plan.rs:459, :496) and prunes
			// dead successors (:504), so a dead id can never be a key today. The
			// output-free guarantee itself is the backend's is_match_state excluding
			// dead (special.rs:439-441), the extractor's refusal of a dead-and-accepting
			// state (plan.rs:266-270) and the decoder's (recognizer/scanner.rs:903-905).
			assert!(
				!plan.arbitration().contains_key(&state),
				"{label}: the dead state has an arbitration entry, so a dead stop could publish a winner"
			);
		}

		// The same invariant where it is consumed as data. `extract_deployment` writes
		// the dead row as a self-loop only after verifying this plan's closure, so a plan
		// whose dead state had a live successor fails as a refused artifact
		// (plan.rs:271-282) and as the byte sweep above, and the extracted table must
		// carry exactly one dead row. The domain equality below pins the other half: the
		// extractor numbers exactly the states this sweep reached, over the same
		// alphabet, so no row is silently dropped or added on the way to the table.
		let artifact =
			plan.runtime_artifact().expect("a validated plan extracts a deployable scanner table");
		let shape = artifact.shape();
		assert_eq!(shape.dead_state_count, 1, "{label}: the deployed table has no single dead row");
		assert_eq!(
			shape.state_count,
			seen.len(),
			"{label}: the deployed row domain and the swept reachable domain disagree"
		);
		eprintln!(
			"dead-closure {label}: reachable_states={} byte_classes={} alphabet_width={} dead_states={} deployed_states={}",
			seen.len(),
			shape.byte_class_count,
			shape.alphabet_width,
			dead.len(),
			shape.state_count,
		);
		plans += 1;
		swept_states += seen.len();
		dead_states += dead.len();
	}

	eprintln!(
		"dead-closure total: plans={plans} swept_states={swept_states} dead_states={dead_states} transition_checks={swept_transitions}"
	);
}

#[test]
fn non_transitive_dominance_is_not_resolved_by_transitive_closure() {
	// B > I > A via an intermediate I that does NOT co-accept the witness, so a
	// transitive B > A edge is the only way B could dominate A. Under
	// non-transitive dominance both A and B survive and the observable
	// competition is unresolved. A wrongly transitive implementation would
	// silently resolve this and select B.
	let mut b = LexicalSpec::builder();
	let a = b.emit_literal("x", "A");
	let bb = b.emit_literal("x", "B");
	let intermediate = b.emit_literal("xy", "I");
	b.dominates(bb, intermediate).dominates(intermediate, a);
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	match error {
		LexError::Conflict(conflict) => {
			assert_eq!(conflict.witness, "x");
			assert_eq!(conflict.undominated.len(), 2, "B must not dominate A transitively");
		}
		other => panic!("expected Conflict, got {other:?}"),
	}
}

#[test]
fn dominance_cycle_among_non_co_accepting_rules_is_accepted() {
	// A dominance cycle is only observable as a conflict when the involved rules
	// can actually co-accept the same maximal lexeme. These languages are
	// disjoint, so every reachable candidate set is a singleton and the plan is
	// deterministic despite the syntactic cycle.
	let mut b = LexicalSpec::builder();
	let a = b.emit_literal("a", "A");
	let bb = b.emit_literal("bb", "B");
	let c = b.emit_literal("ccc", "C");
	b.dominates(a, bb).dominates(bb, c).dominates(c, a);
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let s = GlobalScanner::new("ccc", &plan);
	assert_eq!(s.peek(), Some(token("C")));
}

#[test]
fn skip_and_emit_same_lexeme_are_arbitrated_by_dominance_before_disposition() {
	// Both rules accept "//" at the same maximal extent; explicit dominance must
	// decide the winner BEFORE disposition is applied.
	let mut b = LexicalSpec::builder();
	let skip = b.skip_literal("//");
	let emit = b.emit_literal("//", "COMMENT");
	b.dominates(skip, emit);
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let s = GlobalScanner::new("//", &plan);
	assert_eq!(s.peek(), None, "skip must win and consume, not emit");
	assert_eq!(s.no_token_cause(), NoTokenCause::EndOfInput);

	let mut b2 = LexicalSpec::builder();
	let skip2 = b2.skip_literal("//");
	let emit2 = b2.emit_literal("//", "COMMENT");
	b2.dominates(emit2, skip2);
	let plan2 = GlobalScannerPlan::build_default(&b2.build()).unwrap();
	let s2 = GlobalScanner::new("//", &plan2);
	assert_eq!(s2.peek(), Some(token("COMMENT")));
	assert_eq!(s2.token_span(), Some(TargetSpan::new(0, 2)));
}

#[test]
fn empty_literal_is_rejected_by_the_same_progress_boundary() {
	// An empty literal is nullable and must be rejected exactly like a nullable
	// regex: selection must make progress.
	let mut b = LexicalSpec::builder();
	b.emit_literal("", "EMPTY");
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	assert!(matches!(error, LexError::Unsupported(_)), "empty literal: {error:?}");
}

#[test]
fn speculative_skip_then_lexical_failure_leaves_committed_state_unchanged() {
	// After a committed token, lookahead speculatively skips whitespace and then
	// hits a 2-byte scalar no rule matches. The speculative skip must not move
	// the committed offset, and the failure span must cover the full scalar.
	let mut b = LexicalSpec::builder();
	b.skip_regex(r"\s+");
	b.emit_regex("[0-9]+", "NUMBER");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let mut s = GlobalScanner::new("12  é", &plan);
	assert_eq!(s.peek(), Some(token("NUMBER")));
	s.bump();
	assert_eq!(s.offset(), 2);
	assert_eq!(s.peek(), None);
	assert_eq!(
		s.no_token_cause(),
		NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(4, 6)) }
	);
	assert_eq!(s.offset(), 2, "committed offset must not advance past speculative skip");
}

#[test]
fn distinct_rules_same_lexeme_and_terminal_still_compete() {
	// Two authored rules accepting the same lexeme and emitting the same parser
	// terminal remain distinct lexical rules and conflict absent dominance:
	// parser terminal identity does not merge lexical-rule identity.
	let mut b = LexicalSpec::builder();
	b.emit_literal("x", "T");
	b.emit_regex("x", "T");
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	assert!(matches!(error, LexError::Conflict(_)), "same terminal must not merge rules: {error:?}");
}

#[test]
fn equal_length_resolution_is_not_declaration_order() {
	// Two rules accept "if" at the same extent. Absent explicit dominance the
	// plan is ambiguous regardless of declaration order: declaration/file order
	// is never a hidden equal-length tie-break.
	let mut b = LexicalSpec::builder();
	b.emit_literal("if", "A_FIRST");
	b.emit_literal("if", "B_SECOND");
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	assert!(
		matches!(error, LexError::Conflict(_)),
		"declaration order must not break ties: {error:?}"
	);
}

#[test]
fn conflict_carries_authored_provenance_attached_to_the_expected_rule() {
	use crate::lexer::spec::{Disposition, Pattern};
	let mut b = LexicalSpec::builder();
	let if_id = b.rule_with_provenance(
		Pattern::Literal("if".into()),
		Disposition::Emit(token("IF")),
		"tests/lex.rs:if-rule",
	);
	let ident_id = b.rule_with_provenance(
		Pattern::Regex("[a-z]+".into()),
		Disposition::Emit(token("IDENT")),
		"tests/lex.rs:ident-rule",
	);
	let error = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	match error {
		LexError::Conflict(conflict) => {
			assert_eq!(conflict.witness, "if");
			assert_eq!(conflict.rules.len(), 2);
			// Each conflicting rule must carry the provenance authored for that
			// exact rule, not merely 'some provenance': proves provenance stays
			// attached to the correct authored identity.
			let pairs: Vec<_> =
				conflict.rules.iter().map(|r| (r.rule, r.provenance.as_deref())).collect();
			assert!(pairs.contains(&(if_id, Some("tests/lex.rs:if-rule"))));
			assert!(pairs.contains(&(ident_id, Some("tests/lex.rs:ident-rule"))));
		}
		other => panic!("expected Conflict, got {other:?}"),
	}
}

#[test]
fn recognizer_plan_stays_usable_for_a_participating_subset_when_global_is_ambiguous() {
	// The all-rules global plan is ambiguous (A and B co-accept "x"), which is
	// exactly the kind of ambiguity that only a scanner *policy* rejects.
	// RecognizerPlan, being policy-independent, must still recognize a
	// participating subset correctly. This protects the recognition/policy
	// separation.
	let mut b = LexicalSpec::builder();
	let a = b.emit_literal("x", "A");
	let bb = b.emit_literal("x", "B");
	let spec = b.build();
	assert!(GlobalScannerPlan::build_default(&spec).is_err(), "global plan is ambiguous");
	let recognizer = RecognizerPlan::compile_default(&spec).unwrap();
	let rec_a = recognizer.scan_at("x", 0, &[a]).unwrap();
	assert_eq!(rec_a.end, 1);
	assert_eq!(rec_a.rule_ids, vec![a]);
	let rec_b = recognizer.scan_at("x", 0, &[bb]).unwrap();
	assert_eq!(rec_b.rule_ids, vec![bb]);
}

#[test]
fn dfa_size_limit_failure_is_structured() {
	let mut b = LexicalSpec::builder();
	b.emit_regex("[a-z]+", "IDENT");
	let limits = Limits { dfa_size: 1, ..Limits::default() };
	let error = RecognizerPlan::compile(&b.build(), &limits).unwrap_err();
	assert!(
		matches!(error, LexError::ResourceLimit { .. }),
		"tiny DFA storage limit must be a ResourceLimit, not Backend: {error:?}"
	);
}

#[test]
fn determinize_size_limit_failure_is_structured() {
	let mut b = LexicalSpec::builder();
	b.emit_regex("[a-z]+", "IDENT");
	let limits = Limits { determinize_size: 1, ..Limits::default() };
	let error = RecognizerPlan::compile(&b.build(), &limits).unwrap_err();
	assert!(
		matches!(error, LexError::ResourceLimit { .. }),
		"tiny determinization-heap limit must be a ResourceLimit, not Backend: {error:?}"
	);
}

fn structured_language_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	// Forward and nested references are intentional: ALNUM is declared before
	// either dependency, and IDENT reaches both through ALNUM.
	b.define(
		"ALNUM",
		Re::alternation([Re::reference("LETTER"), Re::reference("DIGIT"), Re::literal("_")]),
	);
	b.define(
		"LETTER",
		Re::character_class([UnicodeScalarRange::new('a', 'z'), UnicodeScalarRange::new('α', 'ω')]),
	);
	b.define("DIGIT", Re::range('0', '9'));
	b.skip(Re::character_class([' ', '\t', '\r', '\n']).one_or_more());
	b.emit(
		Re::sequence([Re::literal("-").optional(), Re::reference("DIGIT").one_or_more()]),
		"NUMBER",
	);
	b.emit(Re::sequence([Re::reference("LETTER"), Re::reference("ALNUM").zero_or_more()]), "IDENT");
	b.emit(Re::alternation([Re::literal("+"), Re::literal("-")]), "OP");
	b.build()
}

fn equivalent_raw_regex_spec() -> LexicalSpec {
	let mut b = LexicalSpec::builder();
	b.skip_regex(r"[ \t\r\n]+");
	b.emit_regex(r"-?[0-9]+", "NUMBER");
	b.emit_regex(r"[a-zα-ω](?:[a-zα-ω0-9_])*", "IDENT");
	b.emit_regex(r"[+-]", "OP");
	b.build()
}

#[test]
fn native_regular_language_matches_equivalent_raw_regex_behavior() {
	let structured = GlobalScannerPlan::build_default(&structured_language_spec()).unwrap();
	let raw = GlobalScannerPlan::build_default(&equivalent_raw_regex_spec()).unwrap();
	for source in ["-12 abc_9 αω +", "0 z -", "  42\nalpha0"] {
		assert_eq!(generated_tokens(&structured, source), generated_tokens(&raw, source));
	}
}

#[test]
fn native_negated_class_matches_equivalent_raw_regex() {
	// Programmatic builder API: a negated class (any scalar except line feed)
	// must behave exactly like the equivalent raw regex, over Unicode inputs.
	fn negated() -> LexicalSpec {
		let mut b = LexicalSpec::builder();
		let line = b.emit(Re::negated_character_class(['\n']).one_or_more(), "LINE");
		let x = b.emit_literal("x", "X");
		b.dominates(x, line);
		b.build()
	}
	fn raw() -> LexicalSpec {
		let mut b = LexicalSpec::builder();
		let line = b.emit_regex(r"[^\n]+", "LINE");
		let x = b.emit_literal("x", "X");
		b.dominates(x, line);
		b.build()
	}
	let negated = GlobalScannerPlan::build_default(&negated()).unwrap();
	let raw = GlobalScannerPlan::build_default(&raw()).unwrap();
	for source in ["hello", "a b", "αβ", "line", "ab\ncd", "x"] {
		assert_eq!(generated_tokens(&negated, source), generated_tokens(&raw, source));
	}
}

#[test]
fn negated_unicode_ranges_match_reference_across_surrogate_gap() {
	// A direct scalar-membership oracle is independent of both native lowering
	// and range-complement code; include ranges on both sides of the gap.
	let cases = [
		vec![('\u{D7FE}', '\u{D7FF}')],
		vec![('\u{E000}', '\u{E001}')],
		vec![('\u{D7FF}', '\u{E000}')],
		vec![('a', 'c'), ('f', 'h')],
	];
	let samples =
		['\u{D7FE}', '\u{D7FF}', '\u{E000}', '\u{E001}', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i'];
	for ranges in cases {
		let mut native = LexicalSpec::builder();
		native.emit(Re::negated_character_class(ranges.clone()), "T");
		let native_plan = GlobalScannerPlan::build_default(&native.build()).unwrap();
		for sample in samples {
			let excluded = ranges.iter().any(|&(start, end)| start <= sample && sample <= end);
			assert_eq!(
				GlobalScanner::new(&sample.to_string(), &native_plan).peek().is_some(),
				!excluded,
				"class {ranges:?} at {sample:?}"
			);
		}
	}

	// End-to-end scanning crosses U+D7FF to U+E000 as adjacent Rust scalars,
	// keeps full maximal-munch extent, and still resolves equal endpoints by
	// explicit dominance rather than changing scanner arbitration.
	let mut b = LexicalSpec::builder();
	let negated = b.emit(Re::negated_character_class(['x']).one_or_more(), "OTHER");
	let edge = b.emit_literal("\u{D7FF}\u{E000}", "EDGE");
	b.dominates(edge, negated);
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let source = "\u{D7FF}\u{E000}";
	let mut scanner = GlobalScanner::new(source, &plan);
	assert_eq!(scanner.peek(), Some(token("EDGE")));
	assert_eq!(scanner.token_span(), Some(TargetSpan::new(0, 6)));
	scanner.bump();
	assert_eq!(scanner.peek(), None);
	assert_eq!(scanner.no_token_cause(), NoTokenCause::EndOfInput);
}

#[test]
fn negated_class_covering_all_scalars_is_the_empty_language() {
	// A negated class whose authored ranges cover the whole scalar space matches
	// nothing, so a scanner rule built from it is rejected as EmptyLanguage.
	let mut b = LexicalSpec::builder();
	b.emit(Re::negated_character_class([('\0', '\u{10FFFF}')]), "NOTHING");
	let spec = b.build();
	assert!(matches!(GlobalScannerPlan::build_default(&spec), Err(LexError::EmptyLanguage(_))));
	// A negated empty class is the complement of nothing: it matches any scalar
	// (and is non-empty).
	let mut b = LexicalSpec::builder();
	let any = b.emit(Re::negated_character_class(std::iter::empty::<char>()).one_or_more(), "ANY");
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	assert_eq!(GlobalScanner::new("z", &plan).current_rule(), Some(any));
}

#[test]
fn bounded_repetition_is_a_real_regular_language_capability() {
	// Bounded repetition is a real regular-language capability and workload
	// requirement (JSON `\u[0-9A-Fa-f]{4}`). `Repeat{2,4}` scans 2..=4 a's.
	let plan = GlobalScannerPlan::build_default(&{
		let mut b = LexicalSpec::builder();
		b.emit(Re::literal("a").repeat(2, Some(4)), "REP");
		b.build()
	})
	.unwrap();
	assert_eq!(generated_tokens(&plan, "a"), Vec::<(String, TargetSpan)>::new());
	assert_eq!(generated_tokens(&plan, "aa"), vec![("REP".to_string(), TargetSpan::new(0, 2))]);
	assert_eq!(generated_tokens(&plan, "aaaa"), vec![("REP".to_string(), TargetSpan::new(0, 4))]);
	assert_eq!(generated_tokens(&plan, "aaaaa"), vec![("REP".to_string(), TargetSpan::new(0, 4))]);
}

#[test]
fn unbounded_repeat_and_common_postfix_agree() {
	// `Repeat` generalizes the common postfix forms on the same language:
	// `Repeat{1,None}` equals `OneOrMore` as a (non-nullable) scanner rule, and
	// the nullable forms (`Repeat{0,None}` vs `ZeroOrMore`,
	// `Repeat{0,Some(1)}` vs `Optional`) are both rejected as nullable.
	fn plan_ok(expr: Re) -> Result<GlobalScannerPlan, LexError> {
		let mut b = LexicalSpec::builder();
		b.emit(expr, "G");
		GlobalScannerPlan::build_default(&b.build())
	}
	let one_more = plan_ok(Re::literal("a").repeat(1, None)).unwrap();
	let one_more_common = plan_ok(Re::literal("a").one_or_more()).unwrap();
	for source in ["", "a", "aa", "aaa", "b"] {
		assert_eq!(
			generated_tokens(&one_more, source),
			generated_tokens(&one_more_common, source),
			"{source:?}"
		);
	}
	// The nullable generalizations are rejected exactly like their common forms.
	assert!(matches!(plan_ok(Re::literal("a").repeat(0, None)), Err(LexError::Unsupported(_))));
	assert!(matches!(plan_ok(Re::literal("a").zero_or_more()), Err(LexError::Unsupported(_))));
	assert!(matches!(plan_ok(Re::literal("a").repeat(0, Some(1))), Err(LexError::Unsupported(_))));
	assert!(matches!(plan_ok(Re::literal("a").optional()), Err(LexError::Unsupported(_))));
}

#[test]
fn reversed_repetition_bounds_are_rejected_not_empty() {
	// A reversed repetition interval (min > max) is malformed — there is no
	// repetition count in [min, max] — and is rejected as a structured error,
	// analogous to a reversed character-class range. It must not silently
	// compile to an accidental language nor be treated as the empty language.
	let mut b = LexicalSpec::builder();
	b.emit(Re::literal("a").repeat(5, Some(2)), "R");
	let err = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	assert!(matches!(err, LexError::InvalidRepetitionBounds { min: 5, max: 2, .. }));
}

#[test]
fn very_large_bounded_repetition_is_bounded_by_the_nfa_limit() {
	// A huge bounded repetition must not create an unbounded downstream
	// construction path. The NFA size limit bounds it: construction is capped
	// and fails as a ResourceLimit rather than hanging or exploding.
	let mut b = LexicalSpec::builder();
	b.emit(Re::literal("a").repeat(1_000_000, Some(1_000_000)), "R");
	let err = GlobalScannerPlan::build_default(&b.build()).unwrap_err();
	assert!(
		matches!(err, LexError::ResourceLimit { .. }),
		"huge bound must be resource-bounded: {err:?}"
	);
}

#[test]
fn named_definitions_are_not_rules_terminals_or_backend_patterns() {
	let mut b = LexicalSpec::builder();
	let digit_definition = b.define("Digit", Re::range('0', '9'));
	let decimal = b.emit(Re::reference("Digit").one_or_more(), "NUMBER");
	let hexadecimal =
		b.emit(Re::sequence([Re::literal("0x"), Re::range('0', '9').one_or_more()]), "NUMBER");
	let spec = b.build();
	assert_eq!(spec.definitions().len(), 1);
	assert_eq!(spec.definition(digit_definition).unwrap().name, "Digit");
	assert_eq!(spec.rules().len(), 2);

	let recognizer = RecognizerPlan::compile_default(&spec).unwrap();
	assert_eq!(recognizer.rule_count(), 2, "definitions must not become backend patterns");
	assert_eq!(recognizer.pattern_to_rule(), [decimal, hexadecimal]);
	let plan = GlobalScannerPlan::build_default(&spec).unwrap();
	assert_eq!(GlobalScanner::new("12", &plan).current_rule(), Some(decimal));
	assert_eq!(GlobalScanner::new("0x12", &plan).current_rule(), Some(hexadecimal));
}

#[test]
fn definition_names_are_exact_case_sensitive_and_duplicates_are_structured() {
	let mut valid = LexicalSpec::builder();
	valid.define("Word", Re::literal("upper"));
	valid.define("word", Re::literal("lower"));
	valid.emit(Re::reference("Word"), "WORD");
	GlobalScannerPlan::build_default(&valid.build()).unwrap();

	let mut duplicate = LexicalSpec::builder();
	let first = duplicate.define("Word", Re::literal("a"));
	let second = duplicate.define("Word", Re::literal("b"));
	duplicate.emit_literal("x", "X");
	match GlobalScannerPlan::build_default(&duplicate.build()).unwrap_err() {
		LexError::DuplicateDefinition { name, first: got_first, duplicate: got_second } => {
			assert_eq!(name, "Word");
			assert_eq!((got_first, got_second), (first, second));
		}
		other => panic!("expected duplicate definition, got {other:?}"),
	}
}

#[test]
fn unknown_nested_reference_reports_deterministic_chain_even_when_unused() {
	let mut b = LexicalSpec::builder();
	b.define("A", Re::reference("B"));
	b.define("B", Re::reference("Missing"));
	b.emit_literal("x", "X");
	match GlobalScannerPlan::build_default(&b.build()).unwrap_err() {
		LexError::UnknownDefinition { name, chain, .. } => {
			assert_eq!(name, "Missing");
			assert_eq!(chain, ["A", "B", "Missing"]);
		}
		other => panic!("expected unknown definition, got {other:?}"),
	}
}

#[test]
fn direct_and_indirect_definition_cycles_have_deterministic_closed_chains() {
	let mut direct = LexicalSpec::builder();
	direct.define("A", Re::reference("A"));
	direct.emit_literal("x", "X");
	match GlobalScannerPlan::build_default(&direct.build()).unwrap_err() {
		LexError::DefinitionCycle { chain } => assert_eq!(chain, ["A", "A"]),
		other => panic!("expected direct cycle, got {other:?}"),
	}

	let mut indirect = LexicalSpec::builder();
	indirect.define("A", Re::reference("B"));
	indirect.define("B", Re::reference("C"));
	indirect.define("C", Re::reference("A"));
	indirect.emit_literal("x", "X");
	match GlobalScannerPlan::build_default(&indirect.build()).unwrap_err() {
		LexError::DefinitionCycle { chain } => assert_eq!(chain, ["A", "B", "C", "A"]),
		other => panic!("expected indirect cycle, got {other:?}"),
	}
}

#[test]
fn malformed_unused_definition_is_rejected() {
	let mut b = LexicalSpec::builder();
	b.define("BadRange", Re::CharacterClass(vec![UnicodeScalarRange::new('z', 'a')]));
	b.emit_literal("x", "X");
	assert!(matches!(
		GlobalScannerPlan::build_default(&b.build()).unwrap_err(),
		LexError::InvalidCharacterRange { start: 'z', end: 'a', .. }
	));
}

#[test]
fn native_expression_error_names_the_definition_via_the_owner() {
	let mut b = LexicalSpec::builder();
	b.define("DIGIT", Re::CharacterClass(vec![UnicodeScalarRange::new('z', 'a')]));
	b.emit_literal("x", "X");
	match GlobalScannerPlan::build_default(&b.build()).unwrap_err() {
		LexError::InvalidCharacterRange {
			owner: crate::lexer::error::ExpressionOwner::Definition(_, name),
			start: 'z',
			end: 'a',
			..
		} => assert_eq!(name, "DIGIT"),
		other => panic!("expected invalid range naming the definition, got {other:?}"),
	}
}

#[test]
fn native_expression_error_names_the_rule_via_provenance() {
	let mut b = LexicalSpec::builder();
	b.rule_with_provenance(
		crate::lexer::spec::Pattern::Regular(Re::reference("MISSING")),
		crate::lexer::spec::Disposition::Skip,
		"WS",
	);
	match GlobalScannerPlan::build_default(&b.build()).unwrap_err() {
		LexError::UnknownDefinition {
			name,
			owner: crate::lexer::error::ExpressionOwner::Rule(_, Some(prov)),
			..
		} => {
			assert_eq!(name, "MISSING");
			assert_eq!(prov, "WS");
		}
		other => panic!("expected unknown definition naming the rule, got {other:?}"),
	}
}

#[test]
fn structured_empty_and_nullable_algebra_is_exact() {
	let error_for = |expression| {
		let mut b = LexicalSpec::builder();
		b.emit(expression, "T");
		GlobalScannerPlan::build_default(&b.build()).unwrap_err()
	};

	assert!(matches!(error_for(Re::Never), LexError::EmptyLanguage(_)));
	assert!(matches!(error_for(Re::alternation([])), LexError::EmptyLanguage(_)));
	assert!(matches!(
		error_for(Re::sequence([Re::literal("a"), Re::Never])),
		LexError::EmptyLanguage(_)
	));
	assert!(matches!(error_for(Re::Epsilon), LexError::Unsupported(_)));
	assert!(matches!(error_for(Re::sequence([])), LexError::Unsupported(_)));
	assert!(matches!(error_for(Re::Never.optional()), LexError::Unsupported(_)));
	assert!(matches!(error_for(Re::Never.zero_or_more()), LexError::Unsupported(_)));
	assert!(matches!(error_for(Re::Never.one_or_more()), LexError::EmptyLanguage(_)));

	let mut valid = LexicalSpec::builder();
	valid.emit(Re::alternation([Re::Never, Re::literal("x")]), "X");
	let plan = GlobalScannerPlan::build_default(&valid.build()).unwrap();
	assert_eq!(GlobalScanner::new("x", &plan).peek(), Some(token("X")));
}

#[test]
fn structured_unicode_classes_preserve_utf8_byte_spans() {
	let mut b = LexicalSpec::builder();
	b.emit(
		Re::character_class([UnicodeScalarRange::new('é', 'ê'), UnicodeScalarRange::new('😀', '🙏')])
			.one_or_more(),
		"SCALARS",
	);
	let plan = GlobalScannerPlan::build_default(&b.build()).unwrap();
	let scanner = GlobalScanner::new("é😀", &plan);
	assert_eq!(scanner.peek(), Some(token("SCALARS")));
	assert_eq!(scanner.token_span(), Some(TargetSpan::new(0, 6)));
}

#[test]
fn structured_depth_and_expansion_limits_are_structured() {
	let mut deep = LexicalSpec::builder();
	deep.emit(Re::sequence([Re::sequence([Re::literal("x")])]), "X");
	let limits = Limits { regular_expression_depth: 2, ..Limits::default() };
	assert!(matches!(
		RecognizerPlan::compile(&deep.build(), &limits).unwrap_err(),
		LexError::ExpressionDepthLimit { limit: 2, .. }
	));

	let mut expanded = LexicalSpec::builder();
	expanded.define("A", Re::literal("a"));
	expanded.emit(Re::sequence([Re::reference("A"), Re::reference("A"), Re::reference("A")]), "A");
	let limits = Limits { regular_expression_expansion: 6, ..Limits::default() };
	assert!(matches!(
		RecognizerPlan::compile(&expanded.build(), &limits).unwrap_err(),
		LexError::ExpressionExpansionLimit { limit: 6, .. }
	));
}

#[test]
fn raw_regex_swap_greediness_flag_is_rejected() {
	for regex in [r"(?U)a+", r"(?U:a+)"] {
		let mut b = LexicalSpec::builder();
		b.emit_regex(regex, "A");
		let error = RecognizerPlan::compile_default(&b.build()).unwrap_err();
		assert!(matches!(error, LexError::Unsupported(_)), "{regex:?}: {error:?}");
	}

	let mut disabled = LexicalSpec::builder();
	disabled.emit_regex(r"(?-U:a+)", "A");
	RecognizerPlan::compile_default(&disabled.build()).unwrap();
}

use crate::pilot::token::TerminalSymbol;

/// Builds a plan from native expressions only, so these cases do not depend on the
/// raw-regex interoperability path.
fn native_plan(rules: &[(Re, &str)]) -> GlobalScannerPlan {
	let mut builder = LexicalSpec::builder();
	for (expression, terminal) in rules {
		builder.emit(expression.clone(), *terminal);
	}
	GlobalScannerPlan::build_default(&builder.build()).expect("plan")
}

/// Collects the selected terminal and exact lexeme of every token until the scanner
/// cannot continue, so a counting change shows up as a different lexeme split rather
/// than only as a different token count.
fn lexemes(plan: &GlobalScannerPlan, source: &str) -> Vec<(TerminalSymbol, String)> {
	let mut scanner = GlobalScanner::new(source, plan);
	let mut observed = Vec::new();
	while let Some(terminal) = scanner.peek() {
		let lexeme = scanner.current_lexeme().unwrap_or_default().to_string();
		observed.push((terminal, lexeme));
		scanner.bump();
	}
	observed
}

fn digits() -> Re { Re::character_class([UnicodeScalarRange::new('0', '9')]) }

#[test]
fn bounded_repetition_of_a_nullable_subexpression_is_nullable() {
	// `("a"?){2,4}` accepts the empty string: two iterations may each consume
	// nothing. Treating it as consuming hides a zero-length rule from the
	// non-nullability rejection, so this rule must be refused outright.
	let mut builder = LexicalSpec::builder();
	builder.emit(Re::literal("a").optional().repeat(2, Some(4)), "A");
	let error = GlobalScannerPlan::build_default(&builder.build()).unwrap_err();
	assert!(
		matches!(error, LexError::Unsupported(_)),
		"a nullable repetition must be reported as a zero-length rule: {error:?}"
	);

	// The same nullable subexpression stays legal, and legal *as the same language*,
	// inside a rule that consumes: `b("a"?){2,4}` matches exactly `b`, `ba`, `baa`,
	// `baaa`. A nullable repeated fragment and a zero-length scanner rule are
	// separate invariants, and both hold here.
	let plan = native_plan(&[(
		Re::sequence([Re::literal("b"), Re::literal("a").optional().repeat(2, Some(4))]),
		"B",
	)]);
	for source in ["b", "ba", "baa", "baaa"] {
		assert_eq!(
			lexemes(&plan, source),
			vec![(token("B"), source.to_string())],
			"{source}: bounded repetition of a nullable fragment must not force consumption"
		);
	}
	// Five `a`s exceed four iterations of a one-scalar fragment, so the extent stops
	// after four and the remaining scalar is not part of the token.
	let mut over = GlobalScanner::new("baaaaa", &plan);
	assert_eq!(over.peek(), Some(token("B")));
	over.bump();
	assert_eq!(
		(over.offset(), over.peek()),
		(5, None),
		"the maximum count bounds the extent and the surplus scalar is not consumed"
	);
}

#[test]
fn bounded_repetition_counts_and_does_not_widen_the_language() {
	// `[0-9]{1,3}` is the discriminating witness the language collection measured:
	// substituting `[0-9]*` would accept a four-digit run as a single token.
	let digits_bounded = native_plan(&[(digits().repeat(1, Some(3)), "NUMBER")]);
	assert_eq!(
		lexemes(&digits_bounded, "1234"),
		vec![(token("NUMBER"), "123".to_string()), (token("NUMBER"), "4".to_string())],
		"a bounded run must end at its maximum"
	);

	// `hex{2}` rejects a single admissible hex digit and rejects `AG` outright:
	// widening to `*` would accept the two-character word, which is not in the
	// language at all.
	let hex = Re::alternation([digits(), Re::character_class([UnicodeScalarRange::new('A', 'F')])])
		.repeat(2, Some(2));
	let hex_plan = native_plan(&[(hex, "HEX")]);
	assert_eq!(lexemes(&hex_plan, "AB"), vec![(token("HEX"), "AB".to_string())]);
	for source in ["A", "AG"] {
		let scanner = GlobalScanner::new(source, &hex_plan);
		assert_eq!(scanner.peek(), None, "{source}: two admissible scalars are required");
		assert!(
			matches!(scanner.no_token_cause(), NoTokenCause::LexicalFailure { .. }),
			"a counting miss is a lexical failure at the real offset: {:?}",
			scanner.no_token_cause()
		);
	}

	// `a{2,4}` rejects `a`, accepts `aaaa` and stops there; `a{2,}` continues.
	let bounded = native_plan(&[(Re::literal("a").repeat(2, Some(4)), "A")]);
	let one = GlobalScanner::new("a", &bounded);
	assert_eq!(one.peek(), None, "below the minimum there is no token");
	assert_eq!(lexemes(&bounded, "aaaa"), vec![(token("A"), "aaaa".to_string())]);
	let mut over = GlobalScanner::new("aaaaa", &bounded);
	assert_eq!(over.peek(), Some(token("A")));
	over.bump();
	assert_eq!(
		(over.offset(), over.peek()),
		(4, None),
		"a fifth scalar is not a token: one iteration already lies below the minimum"
	);
	let unbounded = native_plan(&[(Re::literal("a").repeat(2, None), "A")]);
	assert_eq!(lexemes(&unbounded, "aaaaaa"), vec![(token("A"), "aaaaaa".to_string())]);
	let below = GlobalScanner::new("a", &unbounded);
	assert_eq!(below.peek(), None, "the minimum still applies when unbounded above");
}

#[test]
fn zero_count_repetition_is_epsilon_and_therefore_a_zero_length_rule() {
	// `X{0}` takes the subexpression zero times, so it matches the empty string: it
	// is epsilon, *not* the empty language. That distinction is what makes the
	// rejection the right one — the rule really does match something, and the reason
	// it cannot be a scanner rule is that it makes no progress. Reporting
	// `EmptyLanguage` instead would claim no string matches at all, which is false,
	// and would hide the nullable-subexpression reasoning behind a different defect.
	// An interval whose *subexpression* matches nothing (`[0-9]{0,}` over a reversed
	// class, or `[0-9]{2,1}`) is the separate empty-language and malformed-interval
	// case, covered above and in `empty_language_rule_is_a_structured_diagnostic`.
	let mut builder = LexicalSpec::builder();
	builder.emit(digits().repeat(0, Some(0)), "N");
	let error = GlobalScannerPlan::build_default(&builder.build()).unwrap_err();
	assert!(
		matches!(&error, LexError::Unsupported(diagnostic)
			if diagnostic.message.contains("nullable")),
		"X{{0}} must be reported as a zero-length rule, not as a rule that can never match: {error:?}"
	);
}

#[test]
fn fragment_occurrences_are_instantiated_per_call_site() {
	// With `F = "a"`, `R1 = "x" F "b"` and `R2 = "y" F "c"`, only `xab` and `yac` are
	// in the two languages. Reusing one compiled fragment exit across callers would
	// additionally admit `xac` and `yab`, changing the recognised language while
	// leaving every state count, size figure and terminal identity plausible — which
	// is exactly why the shared-exit reuse looks like a harmless optimisation.
	let mut builder = LexicalSpec::builder();
	builder.define("F", Re::literal("a"));
	builder.emit(Re::sequence([Re::literal("x"), Re::reference("F"), Re::literal("b")]), "R1");
	builder.emit(Re::sequence([Re::literal("y"), Re::reference("F"), Re::literal("c")]), "R2");
	let plan = GlobalScannerPlan::build_default(&builder.build()).expect("plan");
	assert_eq!(lexemes(&plan, "xab"), vec![(token("R1"), "xab".to_string())]);
	assert_eq!(lexemes(&plan, "yac"), vec![(token("R2"), "yac".to_string())]);
	// A crossed continuation has no accepting endpoint at all, so the scanner
	// proposes nothing and reports a lexical failure at the real offset rather than a
	// partial token. Under a shared fragment exit these inputs would be accepted as
	// complete tokens, which is the crosstalk this test exists to catch.
	for crossed in ["xac", "yab"] {
		let scanner = GlobalScanner::new(crossed, &plan);
		assert_eq!(
			scanner.peek(),
			None,
			"{crossed} must not complete: the fragment exit belongs to its call site"
		);
		assert_eq!(scanner.offset(), 0, "a rejected proposal consumes nothing");
		assert!(
			matches!(scanner.no_token_cause(), NoTokenCause::LexicalFailure { .. }),
			"{crossed} is a lexical failure, not end of input: {:?}",
			scanner.no_token_cause()
		);
	}
}

#[test]
fn empty_subexpression_repetition_separates_zero_power_from_positive_counts() {
	// Zero occurrences of a subexpression that matches nothing is still the empty
	// string, so `empty{0,n}` is epsilon — a zero-length rule, not an unmatchable
	// one — while `empty{1,}` admits no count at all and is the empty language.
	// Emptiness and nullability are tracked separately precisely so these two fall
	// out of the same rule instead of being special-cased.
	let mut epsilon = LexicalSpec::builder();
	epsilon.emit(Re::Never.repeat(0, Some(3)), "E");
	let error = GlobalScannerPlan::build_default(&epsilon.build()).unwrap_err();
	assert!(
		matches!(&error, LexError::Unsupported(diagnostic)
			if diagnostic.message.contains("nullable")),
		"the zero power of the empty language is epsilon: {error:?}"
	);

	let mut unreachable = LexicalSpec::builder();
	unreachable.emit(Re::Never.repeat(1, None), "E");
	let error = GlobalScannerPlan::build_default(&unreachable.build()).unwrap_err();
	assert!(
		matches!(error, LexError::EmptyLanguage(_)),
		"a positive count of the empty language admits no string: {error:?}"
	);
}

#[test]
fn counted_repetition_of_a_sequence_repeats_the_whole_sequence() {
	// `(a b){2}` is `abab` exactly: neither `aabb` (which would repeat each component
	// separately) nor `ab` (one iteration, below the minimum) is in the language, and
	// a longer run is cut at the maximum because one token cannot exceed it.
	let plan =
		native_plan(&[(Re::sequence([Re::literal("a"), Re::literal("b")]).repeat(2, Some(2)), "AB")]);
	assert_eq!(lexemes(&plan, "abab"), vec![(token("AB"), "abab".to_string())]);
	for rejected in ["aabb", "ab"] {
		let scanner = GlobalScanner::new(rejected, &plan);
		assert_eq!(scanner.peek(), None, "{rejected} is not `(a b){{2}}`");
	}
	let mut longer = GlobalScanner::new("ababab", &plan);
	assert_eq!(longer.peek(), Some(token("AB")));
	longer.bump();
	assert_eq!((longer.offset(), longer.peek()), (4, None), "the extent is bounded by the count");
}

#[test]
fn a_large_count_is_refused_by_the_size_limit_instead_of_being_allocated() {
	// An exact-count machine needs a state per count, so a huge bound is a resource
	// question, not a language question. It must be answered by the compiled-size
	// limits with a diagnosable error, and must not turn into an allocation storm
	// outside them. The minimum is nonzero here so the rule is not rejected as
	// zero-length first, which is what keeps `a{0,n}` cheap.
	let mut builder = LexicalSpec::builder();
	builder.emit(Re::literal("a").repeat(1, Some(1_000_000_000)), "A");
	let error = GlobalScannerPlan::build_default(&builder.build()).unwrap_err();
	assert!(
		matches!(error, LexError::ResourceLimit { .. }),
		"a huge count must surface as a limit or diagnostic error: {error:?}"
	);
}

// Read-dependency recording on the global scanner route. These tests are the
// executable form of the contract in `scanner`: a selection's dependency is the bytes
// its deciding walk *read*, lookahead included, not the bytes it committed.

/// `A = "a"`, `B = "b"`, `C = "c"`, `LONG = "ab*c"`. The suffix rule is what makes the
/// committed span an unsound dependency key: after `A` has already been selected, a
/// live `LONG` route is still open.
fn suffix_spec() -> LexicalSpec {
	let mut builder = LexicalSpec::builder();
	builder.emit_regex("a", "A");
	builder.emit_regex("b", "B");
	builder.emit_regex("c", "C");
	builder.emit_regex("ab*c", "LONG");
	builder.build()
}

/// Over `abbb` the scanner commits the `A` token `[0,1)`, while the walk that decided it
/// read through byte 4 and reached end of input. A reuse rule keyed on the committed
/// span would keep that `A` after an edit at offset 3 — where the right answer for
/// `abbbc` is a single `LONG` — so the recorded region, not the span, is what a caller
/// must test an edit point against.
#[test]
fn a_read_region_extends_past_the_committed_span_to_the_open_lookahead() {
	let plan = GlobalScannerPlan::build_default(&suffix_spec()).unwrap();

	let scanner = GlobalScanner::with_read_dependencies("abbb", &plan);
	assert_eq!(scanner.peek(), Some(token("A")));
	assert_eq!(scanner.token_span(), Some(TargetSpan::new(0, 1)));
	let observation = scanner.read_observation();
	assert_eq!(observation.records().len(), 1, "one selection attempted for this lookahead");
	let record = &observation.records()[0];
	assert_eq!(record.span, Some(TargetSpan::new(0, 1)), "what a commit would publish");
	assert_eq!(
		record.read,
		ReadRegion { start: 0, end: 4, observed_eof: true },
		"what the walk read"
	);
	assert!(
		matches!(record.outcome, LexicalOutcome::Emit { .. }),
		"the selection itself: {record:?}"
	);
	assert_eq!(observation.read_region(), Some(record.read), "one selection unions to itself");

	// The counterexample resolved over the same spec: one `LONG` over the whole
	// buffer, so the `A` above genuinely depended on bytes its own span excludes.
	let resolved = GlobalScanner::with_read_dependencies("abbbc", &plan);
	assert_eq!(resolved.peek(), Some(token("LONG")));
	assert_eq!(resolved.token_span(), Some(TargetSpan::new(0, 5)));
	let resolved = resolved.read_observation();
	assert_eq!(resolved.records().len(), 1);
	assert_eq!(resolved.records()[0].read, ReadRegion { start: 0, end: 5, observed_eof: true });

	// A walk that dies inside the buffer observed no end of input: the dead-state
	// closure means nothing beyond the death could change the selection, so the region
	// stops one past the consulted byte instead of claiming the buffer.
	let dead = GlobalScanner::with_read_dependencies("abbb!", &plan);
	assert_eq!(dead.peek(), Some(token("A")));
	assert_eq!(
		dead.read_observation().records()[0].read,
		ReadRegion { start: 0, end: 5, observed_eof: false },
		"the byte that killed every route was consulted, so it is part of the dependency"
	);

	// The observation is a fact of the cached scan, so repeated `peek`s report it
	// identically instead of accumulating a second copy of the same selection.
	let repeated = GlobalScanner::with_read_dependencies("abbb", &plan);
	assert_eq!(repeated.peek(), Some(token("A")));
	let first = repeated.read_observation();
	assert_eq!(repeated.peek(), Some(token("A")));
	assert_eq!(first.records(), repeated.read_observation().records());
}

/// The consumption rule executed on an edit pair — the claim the whole region format
/// exists to make checkable. Over `abbb` the first lookahead commits `A [0,1)` while its
/// decision read `[0,4)` and observed end of input, so a consumer keying reuse on the
/// committed span would keep `A` across an edit at offset 3, where the correct stream is
/// one `LONG [0,5)`. Both arms of the rule are evaluated against the recorded region, and
/// the reuse they refuse is shown to be the wrong one by scanning the edited text from
/// scratch. This pins the edit-pair behaviour the rule claims; soundness under *arbitrary*
/// edits stays a hypothesis, as `ReadObservation::read_region` states.
#[test]
fn an_edit_inside_the_recorded_region_invalidates_the_reused_prefix() {
	let plan = GlobalScannerPlan::build_default(&suffix_spec()).unwrap();

	let mut stale = GlobalScanner::with_read_dependencies("abbb", &plan);
	let stale_stream = drive(&mut stale);
	assert_eq!(
		stale_stream,
		vec![
			(token("A"), Some(TargetSpan::new(0, 1))),
			(token("B"), Some(TargetSpan::new(1, 2))),
			(token("B"), Some(TargetSpan::new(2, 3))),
			(token("B"), Some(TargetSpan::new(3, 4))),
		],
		"the committed prefix a consumer would want to reuse"
	);

	let recorded = GlobalScanner::with_read_dependencies("abbb", &plan);
	assert_eq!(recorded.peek(), Some(token("A")));
	let region =
		recorded.read_observation().read_region().expect("a recorded lookahead has a read region");
	assert_eq!(region, ReadRegion { start: 0, end: 4, observed_eof: true });

	// The rule's two arms, evaluated inline because invalidation is the consumer's policy
	// and the record stays a fact about one buffer.
	let edit_inside = 3;
	assert!(region.end > edit_inside, "an edit before the region's end invalidates this record");
	assert!(
		!(region.observed_eof && region.end == edit_inside),
		"the read arm is what fires here, not the end-of-input arm"
	);
	let edit_at_end = 4;
	assert!(!(region.end > edit_at_end), "an edit at the region's end is not past it");
	assert!(
		region.observed_eof && region.end == edit_at_end,
		"so the end-of-input arm catches it: the decision needed the buffer to end"
	);

	// The edited text scanned from scratch: one `LONG`. The streams differ, so the reuse
	// the recorded region refuses is exactly the one that would have published a wrong
	// terminal at a wrong span.
	let mut edited = GlobalScanner::with_read_dependencies("abbbc", &plan);
	let fresh_stream = drive(&mut edited);
	assert_eq!(fresh_stream, vec![(token("LONG"), Some(TargetSpan::new(0, 5)))]);
	assert_ne!(
		stale_stream, fresh_stream,
		"the edit lies inside the dependency, so the verdict must differ"
	);

	// The arms are not redundant, and the distinction buys real reuse: a walk that died
	// inside the buffer reached offset 5 without observing end of input, so an edit at
	// that offset is outside its dependency and the record still licenses reuse.
	let dead = GlobalScanner::with_read_dependencies("abbb!", &plan);
	assert_eq!(dead.peek(), Some(token("A")));
	let dead = dead.read_observation().read_region().expect("a recorded lookahead has a read region");
	assert_eq!(dead, ReadRegion { start: 0, end: 5, observed_eof: false });
	assert!(!(dead.end > 5), "offset 5 is not past a region that ends at 5");
	assert!(
		!(dead.observed_eof && dead.end == 5),
		"a death inside the buffer observed no end of input, so no arm fires at offset 5"
	);
	let beyond = GlobalScanner::with_read_dependencies("abbb!x", &plan);
	assert_eq!(beyond.peek(), Some(token("A")));
	assert_eq!(
		beyond.token_span(),
		Some(TargetSpan::new(0, 1)),
		"and the selection is genuinely unchanged by that edit, so refusing it would be over-conservative"
	);
}

/// Recording is opt-in and observation-only: the ordinary constructor reports no
/// records — nothing, not an empty ledger of facts — and both routes select the same
/// tokens over the same source, because arming a recording must not change recognition.
#[test]
fn recording_off_reports_no_observation_and_changes_no_selection() {
	let mut builder = LexicalSpec::builder();
	builder.emit_regex("a", "A");
	builder.skip_regex("[ ]+");
	let plan = GlobalScannerPlan::build_default(&builder.build()).unwrap();
	let source = "  a aa  a";

	let mut plain = GlobalScanner::new(source, &plan);
	let plain_stream = drive(&mut plain);
	assert_eq!(
		plain.read_observation(),
		ReadObservation::default(),
		"an unarmed scanner reports that it observed nothing"
	);

	let mut tracked = GlobalScanner::with_read_dependencies(source, &plan);
	let mut tracked_stream = Vec::new();
	let mut saw_skip = false;
	while let Some(terminal) = tracked.peek() {
		tracked_stream.push((terminal, tracked.token_span()));
		saw_skip |= tracked
			.read_observation()
			.records()
			.iter()
			.any(|record| matches!(record.outcome, LexicalOutcome::Skip { .. }));
		tracked.bump();
	}
	assert_eq!(plain_stream, tracked_stream, "recording selects nothing differently");
	assert!(saw_skip, "a skipped selection is a recorded fact and never a published token");
	assert_eq!(plain.no_token_cause(), NoTokenCause::EndOfInput);

	// The ledger describes the most recent lookahead's attempts, not the whole source:
	// here the scan after the last commit had nothing left to read, which is one
	// attempt and an observed end of input.
	let tracked_observation = tracked.read_observation();
	assert_eq!(
		tracked_observation.records().last().map(|record| &record.outcome),
		Some(&LexicalOutcome::Eof),
		"a tracked scan records that it observed end of input"
	);
	assert_eq!(tracked_observation.records().len(), 1);
}

/// A skipped run and a failed selection are part of the dependency too: the bytes a
/// discarded whitespace run read still bounded what the following token could have
/// been, and the union region spans both.
#[test]
fn skipped_and_failed_selections_are_recorded_and_unioned() {
	let mut builder = LexicalSpec::builder();
	builder.emit_regex("a", "A");
	builder.skip_regex(" ");
	let plan = GlobalScannerPlan::build_default(&builder.build()).unwrap();

	let scanner = GlobalScanner::with_read_dependencies("  a", &plan);
	assert_eq!(scanner.peek(), Some(token("A")));
	let observation = scanner.read_observation();
	// One record per selection, and this skip rule is a single space, so two spaces are
	// two selections — each with its own read region, none of them merged away.
	assert_eq!(observation.records().len(), 3, "two skips, then one emit");
	assert_eq!(
		observation.records().iter().map(|r| r.span).collect::<Vec<_>>(),
		vec![Some(TargetSpan::new(0, 1)), Some(TargetSpan::new(1, 2)), Some(TargetSpan::new(2, 3))]
	);
	assert!(matches!(observation.records()[0].outcome, LexicalOutcome::Skip { .. }));
	assert!(matches!(observation.records()[1].outcome, LexicalOutcome::Skip { .. }));
	assert!(matches!(observation.records()[2].outcome, LexicalOutcome::Emit { .. }));
	assert_eq!(observation.read_region(), Some(ReadRegion { start: 0, end: 3, observed_eof: true }));

	// A selection matching nothing records the failure span *and* the walk's region:
	// the failure says what could not be selected here, not that no continuation
	// could. Two bytes of one scalar, so the scalar's full range is the span.
	let failing = GlobalScanner::with_read_dependencies(" \u{e9}", &plan);
	assert_eq!(failing.peek(), None);
	let records = failing.read_observation();
	let last = records.records().last().expect("the failure is recorded");
	assert!(matches!(last.outcome, LexicalOutcome::Failure { .. }), "recorded failure: {last:?}");
	assert_eq!(last.span, Some(TargetSpan::new(1, 3)), "the unmatched scalar's byte range");
	assert_eq!(last.read.start, 1);
	assert_eq!(
		last.read,
		ReadRegion { start: 1, end: 3, observed_eof: false },
		"the walk died on the scalar's first byte; the region reaches the end of the span it names"
	);
	assert!(!last.read.observed_eof, "the walk died inside the buffer");
	assert_eq!(
		failing.no_token_cause(),
		NoTokenCause::LexicalFailure { span: Some(TargetSpan::new(1, 3)) }
	);
}

/// Recording is an observation of the walk, not extra walking: the same workload with
/// recording armed performs the identical number of global scans and scans the
/// identical number of bytes. The gate is a physical operation count, never wall clock.
#[test]
fn recording_observations_leave_the_recognition_work_unchanged() {
	let n = 1024usize;
	let mut builder = LexicalSpec::builder();
	builder.emit_regex("a", "A");
	builder.emit_regex("a+b", "LONG");
	let plan = GlobalScannerPlan::build_default(&builder.build()).unwrap();
	let source = "a".repeat(n);

	let calls_before = plan.recognizer().scan_global_at_calls();
	let bytes_before = plan.recognizer().global_bytes_scanned();
	let mut untracked = GlobalScanner::new(&source, &plan);
	let untracked_tokens = drive(&mut untracked).len();
	let off_calls = plan.recognizer().scan_global_at_calls() - calls_before;
	let off_bytes = plan.recognizer().global_bytes_scanned() - bytes_before;

	let calls_before = plan.recognizer().scan_global_at_calls();
	let bytes_before = plan.recognizer().global_bytes_scanned();
	let mut tracked = GlobalScanner::with_read_dependencies(&source, &plan);
	let mut first_region = None;
	let mut tracked_tokens = 0;
	while tracked.peek().is_some() {
		let observation = tracked.read_observation();
		assert_eq!(observation.records().len(), 1, "one selection per lookahead");
		if first_region.is_none() {
			first_region = observation.read_region();
		}
		tracked.bump();
		tracked_tokens += 1;
	}
	let on_calls = plan.recognizer().scan_global_at_calls() - calls_before;
	let on_bytes = plan.recognizer().global_bytes_scanned() - bytes_before;

	assert_eq!(tracked_tokens, untracked_tokens);
	assert_eq!(tracked_tokens, n);
	assert_eq!(on_calls, off_calls, "no additional scan per token");
	assert_eq!(on_bytes, off_bytes, "no additional byte consulted for recording");
	// The workload the read-region contract exists for: the very first `A` token
	// depends on the whole inactive `a` run, because `LONG`'s route stayed alive to the
	// end of the buffer. Its committed span is one byte.
	assert_eq!(first_region, Some(ReadRegion { start: 0, end: n, observed_eof: true }));
}

/// Drives a scanner to end of input, recording the token stream it publishes. Where a
/// test needs to know *why* the stream ended, it asks `no_token_cause` directly.
fn drive(
	scanner: &mut GlobalScanner<'_>,
) -> Vec<(crate::pilot::token::TerminalSymbol, Option<TargetSpan>)> {
	let mut stream = Vec::new();
	while let Some(terminal) = scanner.peek() {
		stream.push((terminal, scanner.token_span()));
		scanner.bump();
	}
	stream
}
