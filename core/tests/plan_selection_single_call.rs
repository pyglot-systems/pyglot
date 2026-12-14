//! One execution binds one selected plan.
//!
//! `ExecutionPlan::execution_input` is the only plan selector the executor
//! consults, and it is publicly implementable over `&self`: an adapter holding
//! interior state can answer successive calls differently — two plans plus a
//! `Cell<usize>` counter is enough, no `unsafe`, no malice, just an ordinary
//! stateful adapter (a lazily reloaded table, a staged/canary pair) that drifts
//! mid-run. Selection is only a *choice*, so it binds nothing unless each
//! execution performs exactly one of them. With two calls an entry point can
//! stamp plan A's payload identity, recognize plan B's tables, and expand the
//! captured coordinates against A's names again; two plans of the same
//! coordinate shape pass every coordinate check the diagnostic pairing performs,
//! so the result is a confidently mis-attributed failure in safe Rust.
//!
//! These tests pin the identity boundary that removes that state: every
//! execution entry point calls the selector exactly once at its own boundary and
//! threads the captured [`ExecutionPlanInput`] through identity binding,
//! recognition and failure materialization, so the plan named by the stamp is
//! the plan that ran is the plan whose tables produced the evidence. The last
//! test pins the adjacent condition that makes the stamped identity *one*
//! identity: the plan codec normalizes nothing the loader accepts, so the digest
//! of the decoded bytes and the digest of the re-encoded plan cannot disagree.
//!
//! Fixtures are hand-built through `ValidatedPlan::new`, so this target runs in
//! the generator-free execution build as well as the full one.

use std::cell::Cell;

use pyglot::recognizer::CoordinateFrame;
use pyglot::recognizer::DiagnosticProjection;
use pyglot::recognizer::ExecutionPlan;
use pyglot::recognizer::ExecutionPlanInput;
use pyglot::recognizer::ExplainBlocked;
use pyglot::recognizer::FailureContext;
use pyglot::recognizer::LoadedArtifact;
use pyglot::recognizer::NoTokenCause;
use pyglot::recognizer::ObservedAtom;
use pyglot::recognizer::PROJECTION_FORMAT_VERSION;
use pyglot::recognizer::ParseError;
use pyglot::recognizer::ParseErrorKind;
use pyglot::recognizer::ProbeOutcome;
use pyglot::recognizer::ProjectionCapability;
use pyglot::recognizer::RuntimeCandidate;
use pyglot::recognizer::RuntimeCandidateFlow;
use pyglot::recognizer::RuntimeDispatch;
use pyglot::recognizer::RuntimeEdge;
use pyglot::recognizer::RuntimeGrammar;
use pyglot::recognizer::RuntimeInitialSet;
use pyglot::recognizer::RuntimeLookahead;
use pyglot::recognizer::RuntimeNode;
use pyglot::recognizer::RuntimePlan;
use pyglot::recognizer::RuntimeReduction;
use pyglot::recognizer::RuntimeRule;
use pyglot::recognizer::RuntimeState;
use pyglot::recognizer::RuntimeSymbol;
use pyglot::recognizer::RuntimeTokenSource;
use pyglot::recognizer::ValidatedPlan;
use pyglot::recognizer::content_digest;
use pyglot::recognizer::encode_artifact;
use pyglot::recognizer::parse_runtime_plan;
use pyglot::recognizer::parse_with_failure_context;
use pyglot::recognizer::plan_digest;
use pyglot::recognizer::probe_consumability;

/// Hand-builds the plan of `axiom S` / `S = "<atom>"`.
///
/// The two fixtures this file needs (`"a"` and `"b"`) differ *only* in the
/// terminal spelling, so their state, node, rule and dispatch coordinates are
/// identical. That is the discriminating property: a context produced by running
/// one is accepted by any coordinate-only or vocabulary-only comparison against
/// the other, which is exactly why the diagnostic identity has to come from the
/// executed plan's payload rather than from coordinate agreement.
fn one_terminal_plan(atom: &str) -> RuntimePlan {
	let terminal = RuntimeSymbol::Terminal(atom.into());
	RuntimePlan {
		grammar: RuntimeGrammar {
			rules: vec![RuntimeRule { name: "S".into(), entry_node: 0 }],
			nodes: vec![
				RuntimeNode { rule: 0, reducible: false },
				RuntimeNode { rule: 0, reducible: true },
			],
			edges: vec![RuntimeEdge { from: 0, symbol: terminal.clone(), to: 1 }],
			axiom_rule: 0,
		},
		start_state: 0,
		states: vec![
			RuntimeState {
				id: 0,
				candidates: vec![RuntimeCandidate {
					node: 0,
					lookahead: vec![RuntimeLookahead::Terminal(atom.into())],
				}],
				base_nodes: vec![],
			},
			RuntimeState {
				id: 1,
				candidates: vec![RuntimeCandidate {
					node: 1,
					lookahead: vec![RuntimeLookahead::EndOfInput],
				}],
				base_nodes: vec![],
			},
		],
		transitions: vec![],
		dispatch: RuntimeDispatch {
			terminals: vec![atom.into()],
			// No nonterminal goto column: the only reduction is the axiom one, and
			// an axiom reduction facing end-of-input at origin 0 accepts without
			// consulting a goto target.
			nonterminals: vec![],
			// Two columns per state: the terminal column, then the synthesized
			// end-of-input column. Codes `1..=states.len()` are shift targets
			// (`code = target + 1`); anything above selects
			// `reductions[code - states.len() - 1]`.
			action_codes: vec![2, 0, 0, 3],
			terminal_targets: vec![1, 0],
			nonterminal_targets: vec![],
			reductions: vec![RuntimeReduction {
				node: 1,
				initial: false,
				lhs_rule: 0,
				dispatch_id: None,
				flow_id: None,
			}],
		},
		initial_terminals: vec![RuntimeInitialSet {
			node: 1,
			terminals: vec![atom.into()],
			nullable: false,
		}],
		candidate_flows: vec![RuntimeCandidateFlow {
			state: 0,
			symbol: terminal,
			source_node: 0,
			target_node: 1,
		}],
		// Empty recipes are canonical here: the fixture's lookahead sets are
		// already closed, so closure canonicalization is all the executor needs.
		closure_recipes: vec![],
	}
}

/// A plan carrying the representation features the terminal fixture omits: a
/// nonterminal goto column, a nullable initial set, a reduction with both optional
/// ids populated, a two-candidate state and a nonterminal flow. Optional fields
/// and symbol tags are where a codec that wrote one form and read another — an
/// absent `None` stored as a sentinel `0`, a tag accepted but rewritten — would
/// show up as bytes that load yet re-encode differently.
fn branching_plan() -> RuntimePlan {
	RuntimePlan {
		grammar: RuntimeGrammar {
			rules: vec![
				RuntimeRule { name: "Start".into(), entry_node: 0 },
				RuntimeRule { name: "A".into(), entry_node: 2 },
			],
			nodes: vec![
				RuntimeNode { rule: 0, reducible: false },
				RuntimeNode { rule: 0, reducible: false },
				RuntimeNode { rule: 1, reducible: false },
				RuntimeNode { rule: 1, reducible: true },
			],
			edges: vec![
				RuntimeEdge { from: 0, symbol: RuntimeSymbol::Terminal("t".into()), to: 1 },
				RuntimeEdge { from: 0, symbol: RuntimeSymbol::Terminal("t".into()), to: 3 },
				RuntimeEdge { from: 0, symbol: RuntimeSymbol::Nonterminal(1), to: 3 },
			],
			axiom_rule: 0,
		},
		start_state: 0,
		states: vec![
			RuntimeState {
				id: 0,
				candidates: vec![RuntimeCandidate {
					node: 0,
					lookahead: vec![RuntimeLookahead::EndOfInput],
				}],
				base_nodes: vec![],
			},
			RuntimeState {
				id: 1,
				candidates: vec![
					RuntimeCandidate { node: 1, lookahead: vec![RuntimeLookahead::EndOfInput] },
					RuntimeCandidate { node: 3, lookahead: vec![RuntimeLookahead::EndOfInput] },
				],
				base_nodes: vec![],
			},
		],
		transitions: vec![],
		dispatch: RuntimeDispatch {
			terminals: vec!["t".into()],
			nonterminals: vec![1],
			action_codes: vec![2, 3, 0, 3],
			terminal_targets: vec![0, 0],
			nonterminal_targets: vec![1, 1],
			reductions: vec![RuntimeReduction {
				node: 3,
				initial: false,
				lhs_rule: 1,
				dispatch_id: Some(0),
				flow_id: Some(1),
			}],
		},
		initial_terminals: vec![RuntimeInitialSet { node: 3, terminals: vec![], nullable: true }],
		candidate_flows: vec![
			RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Terminal("t".into()),
				source_node: 0,
				target_node: 1,
			},
			RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Terminal("t".into()),
				source_node: 0,
				target_node: 3,
			},
			RuntimeCandidateFlow {
				state: 0,
				symbol: RuntimeSymbol::Nonterminal(1),
				source_node: 0,
				target_node: 3,
			},
		],
		closure_recipes: vec![],
	}
}

fn validated(atom: &str) -> ValidatedPlan {
	ValidatedPlan::new(one_terminal_plan(atom))
		.expect("one-terminal fixture plan validates and encodes")
}

/// The failure the *plain* handle for `atom` produces on an exhausted source,
/// used as the exact expected value for adapter-routed runs.
fn direct_failure(atom: &str) -> (ParseError, Option<FailureContext>) {
	let plan = validated(atom);
	let outcome = parse_with_failure_context(&plan, &mut Source { tokens: &[], index: 0 }, None);
	(outcome.result.expect_err("the axiom needs its terminal"), outcome.failure)
}

/// A hand-authored diagnostic sidecar so the identity stamped into a captured
/// failure becomes externally checkable: [`LoadedArtifact::explain`] refuses a
/// context whose stamp differs from the artifact's plan payload digest, which is
/// the one public consumer of that stamp. The entry table is intentionally
/// empty — authored evidence is not under test, only identity.
fn artifact_for(atom: &str) -> LoadedArtifact {
	let bytes = diagnostic_deployment(atom);
	LoadedArtifact::from_bytes(&bytes).expect("fixture artifact loads with an available capability")
}

/// The bytes of a diagnostic deployment of the terminal fixture: the PLAN section
/// followed by a verified projection section, so payload-slice boundary bytes and
/// section bytes are both present.
fn diagnostic_deployment(atom: &str) -> Vec<u8> {
	let plan = one_terminal_plan(atom);
	let projection = DiagnosticProjection {
		format_version: PROJECTION_FORMAT_VERSION,
		plan_digest: plan_digest(&plan).expect("fixture plan payload encodes"),
		source_digest: content_digest(b"axiom S\n"),
		coordinates: CoordinateFrame::of_plan(&plan),
		entries: vec![],
	};
	encode_artifact(&plan, Some(&projection)).expect("fixture artifact encodes")
}

struct Source<'a> {
	tokens: &'a [&'a str],
	index: usize,
}

impl RuntimeTokenSource for Source<'_> {
	fn peek(&mut self) -> Option<&str> { self.tokens.get(self.index).copied() }
	fn bump(&mut self) { self.index += 1; }
	fn no_token_cause(&self) -> NoTokenCause { NoTokenCause::EndOfInput }
}

/// An adapter that answers the selector differently on each call.
///
/// Legal, `&self`-only, and indistinguishable from an ordinary stateful adapter
/// except that it drifts: the executor's one-call-per-execution discipline is
/// what makes that drift harmless, and this is the shape it has to survive.
struct AlternatingPlans<'a> {
	first: &'a ValidatedPlan,
	second: &'a ValidatedPlan,
	selections: Cell<usize>,
}

impl<'a> AlternatingPlans<'a> {
	fn new(first: &'a ValidatedPlan, second: &'a ValidatedPlan) -> Self {
		Self { first, second, selections: Cell::new(0) }
	}
}

impl ExecutionPlan for AlternatingPlans<'_> {
	fn execution_input(&self) -> ExecutionPlanInput<'_> {
		let call = self.selections.get();
		self.selections.set(call + 1);
		if call.is_multiple_of(2) {
			ExecutionPlanInput::Validated(self.first)
		} else {
			ExecutionPlanInput::Validated(self.second)
		}
	}
}

/// The stable control: an adapter that always answers the same plan, so its
/// counter adds nothing but the call count of the entry point under test.
struct StablePlan<'a> {
	plan: &'a ValidatedPlan,
	selections: Cell<usize>,
}

impl ExecutionPlan for StablePlan<'_> {
	fn execution_input(&self) -> ExecutionPlanInput<'_> {
		self.selections.set(self.selections.get() + 1);
		ExecutionPlanInput::Validated(self.plan)
	}
}

/// The P0 regression, on the capture entry point — the only one with three
/// consumers of the selection (identity stamp, recognition, materialization) and
/// therefore the only one where a second call was observable.
///
/// Before the fix this entry selected three times: the stamp read plan A,
/// recognition ran plan B, and name expansion went back to A. The reported
/// expectation was `["b"]` while the bound identity was A's, so A's artifact
/// certified a failure B's tables produced. After the fix one selection decides
/// all three, and the adapter's run is indistinguishable from running A directly.
#[test]
fn the_capture_entry_reports_the_one_plan_it_selected() {
	let plan_a = validated("a");
	let plan_b = validated("b");
	let adapter = AlternatingPlans::new(&plan_a, &plan_b);

	let outcome = parse_with_failure_context(&adapter, &mut Source { tokens: &[], index: 0 }, None);

	let error = outcome.result.expect_err("the axiom needs its terminal, so EOF rejects");
	assert_eq!(error.kind, ParseErrorKind::EarlyEof);
	assert_eq!(error.state_id, 0);
	// The plan that ran is the one the *first* selection chose, so the expectation
	// names plan A's terminal. A second selection inside the entry point makes
	// this `["b"]` — recognition on B under A's stamp — which is the
	// mis-attribution this fix removes.
	assert_eq!(error.expected, vec!["a".to_owned()]);
	assert_eq!(error.expected_atoms, vec![RuntimeLookahead::Terminal("a".into())]);

	let failure = outcome.failure.expect("an executed rejection materializes its evidence once");
	assert_eq!(failure.state_id(), 0);
	assert_eq!(failure.observed(), &ObservedAtom::EndOfInput);
	assert_eq!(failure.boundary_states(), &[0]);
	assert_eq!(failure.candidates().len(), 1);

	// Coherence of stamp and content, stated exactly. `FailureContext` compares
	// including its private payload digest, so this equality says the adapter's
	// run produced *both* A's identity and A's evidence; a torn run (A's stamp,
	// B's evidence) equals neither plan's own context.
	let (direct_error, direct_context) = direct_failure("a");
	assert_eq!(error, direct_error);
	assert_eq!(failure, direct_context.expect("the plain handle materializes the same evidence"));
	// The fixture discriminates: B's own context differs, so the equality above
	// is not comparing two interchangeable values.
	assert_ne!(failure, direct_failure("b").1.expect("B also materializes"));

	// The consumer-visible form of the same property: A's artifact certifies this
	// context (its stamp is A's payload identity and its coordinates resolve in A),
	// while B's artifact — whose tables did *not* run — refuses it as foreign.
	let artifact_a = artifact_for("a");
	let artifact_b = artifact_for("b");
	assert_ne!(artifact_a.plan_digest(), artifact_b.plan_digest(), "the two identities are distinct");
	artifact_a.explain(&failure).expect("the captured context belongs to the artifact that ran");
	assert!(
		matches!(artifact_b.explain(&failure), Err(ExplainBlocked::ForeignContext)),
		"a plan that was not executed must not be able to claim the failure"
	);

	// The mechanism that makes all of the above hold, last because it is the least
	// interesting assertion: the entry point consulted the selector once.
	assert_eq!(
		adapter.selections.get(),
		1,
		"one logical execution performs exactly one selection, shared by digest binding, recognition and failure materialization"
	);
}

/// Positive and negative controls through the ordinary recognition entry point:
/// the first selection governs recognition and is never re-consulted. `"a"` is
/// accepted because plan A ran; `"b"` is rejected because plan A ran — even
/// though the adapter's next answer would have been a plan that accepts it.
#[test]
fn recognition_entries_run_the_first_selected_plan_and_select_once() {
	let plan_a = validated("a");
	let plan_b = validated("b");

	let adapter = AlternatingPlans::new(&plan_a, &plan_b);
	parse_runtime_plan(&adapter, &mut Source { tokens: &["a"], index: 0 }, None)
		.expect("the first selected plan accepts its own terminal");
	assert_eq!(adapter.selections.get(), 1, "an accepting parse selects once");

	let adapter = AlternatingPlans::new(&plan_a, &plan_b);
	let error = parse_runtime_plan(&adapter, &mut Source { tokens: &["b"], index: 0 }, None)
		.expect_err("the first selected plan does not know the other plan's terminal");
	assert_eq!(adapter.selections.get(), 1, "a rejected parse selects once too");
	assert_eq!(error.kind, ParseErrorKind::UnexpectedToken);
	assert_eq!(error.expected, vec!["a".to_owned()]);
	// Control that the rejection is about plan identity, not about the token:
	// plan B accepts the same input.
	parse_runtime_plan(&plan_b, &mut Source { tokens: &["b"], index: 0 }, None)
		.expect("plan B accepts its own terminal");
}

/// Stable-adapter control: an adapter that always answers the same plan behaves
/// exactly like the plain plan handle, and its counter documents the
/// one-call-per-execution contract on every entry point exercised here —
/// including the accepting one, where no failure evidence exists to inspect.
#[test]
fn a_stable_adapter_matches_the_plain_handle_and_selects_once_per_execution() {
	let plan = validated("a");

	let plain = parse_with_failure_context(&plan, &mut Source { tokens: &[], index: 0 }, None);
	let stable = StablePlan { plan: &plan, selections: Cell::new(0) };
	let through_adapter =
		parse_with_failure_context(&stable, &mut Source { tokens: &[], index: 0 }, None);
	assert_eq!(through_adapter, plain, "the adapter seam changes no observable outcome");
	assert_eq!(stable.selections.get(), 1, "the capture entry point selects once per execution");

	// Accepting path: same result as the plain handle, one selection, and no owned
	// failure evidence constructed at all. `FailureOutcome::failure` is the only
	// public carrier of materialization, so `None` is the externally observable
	// form of the existing zero-materialization-on-success contract.
	let stable = StablePlan { plan: &plan, selections: Cell::new(0) };
	let accepted =
		parse_with_failure_context(&stable, &mut Source { tokens: &["a"], index: 0 }, None);
	assert_eq!(accepted.result, Ok(()));
	assert!(accepted.failure.is_none(), "a successful capture-enabled parse materializes nothing");
	assert_eq!(stable.selections.get(), 1, "the accepting execution selects once as well");
}

/// The replay-based probe entries already selected once per call. This pins that
/// so the audit conclusion ("probe entries are correct") has executable evidence
/// rather than a reading of the code.
#[test]
fn the_probe_entry_selects_once_and_answers_for_the_plan_it_selected() {
	let plan_a = validated("a");
	let plan_b = validated("b");
	let adapter = AlternatingPlans::new(&plan_a, &plan_b);

	let outcome = probe_consumability(&adapter, &[], RuntimeLookahead::Terminal("a".into()))
		.expect("fixture plan validates");
	assert_eq!(adapter.selections.get(), 1, "one probe performs one selection");
	assert_eq!(
		outcome,
		ProbeOutcome::Consumable,
		"the probe answers about the plan it selected, whose terminal is `a`"
	);
	// The same question against the other plan's tables answers differently, so the
	// assertion above discriminates which plan the replay executed.
	assert_eq!(
		probe_consumability(&plan_b, &[], RuntimeLookahead::Terminal("a".into()))
			.expect("fixture plan validates"),
		ProbeOutcome::NotConsumable
	);
}

/// Two payload identities coexist on a loaded artifact: the identity of the exact
/// bytes it was decoded from ([`LoadedArtifact::plan_digest`], the consumer of
/// diagnostic identity in [`LoadedArtifact::explain`]) and the identity the
/// validated handle caches and the executor stamps at capture
/// ([`ValidatedPlan::payload_digest`], re-derived by re-serializing the decoded
/// plan). Recognition through a loaded artifact stamps the second while
/// [`LoadedArtifact::explain`] compares against the first, so a divergence would
/// make a plan refuse its own failures.
///
/// This test pins the agreement for the fixtures this file uses, including that
/// the identity stamped into a captured failure is the one the artifact
/// authenticates. [`the_plan_codec_normalizes_nothing_the_loader_accepts`]
/// establishes the general form — the codec re-encodes every admissible artifact
/// to itself — and [`LoadedArtifact::plan_digest`] records the audit's scope and
/// its negative space. Together they are the guard for the open maintenance
/// question of retiring the decoded-bytes digest, whose only distinct value would
/// be a decoder that normalizes.
#[test]
fn a_loaded_artifact_carries_one_payload_identity() {
	let bytes = one_terminal_plan("a").to_bytes().expect("fixture plan encodes");
	let artifact = LoadedArtifact::from_bytes(&bytes).expect("fixture artifact loads");
	assert_eq!(
		artifact.plan_digest(),
		artifact.plan().payload_digest(),
		"the decoded-bytes identity and the re-encoded identity agree for a canonical artifact"
	);
	// The same identity is what the executor stamps: recognizing through the
	// diagnostic deployment of this plan yields a context this plan's artifact
	// authenticates. A recognition-only deployment could not answer at all, which
	// is a capability answer, not an identity one.
	let artifact = artifact_for("a");
	let outcome =
		parse_with_failure_context(artifact.plan(), &mut Source { tokens: &[], index: 0 }, None);
	let failure = outcome.failure.expect("the fixture rejects at end-of-input");
	artifact.explain(&failure).expect("a plan recognizes its own failure");
	assert_eq!(artifact.plan_digest(), artifact.plan().payload_digest());
}

/// The plan codec reads back exactly the bytes it wrote, for every artifact the
/// loader accepts.
///
/// This is the condition that makes the two coexisting payload identities one:
/// [`LoadedArtifact::plan_digest`] hashes the payload slice as decoded, while
/// [`ValidatedPlan::payload_digest`] — the value the executor stamps into a
/// captured failure — is re-derived by re-serializing the decoded plan. If any
/// admissible byte sequence re-encoded differently, a plan would refuse its own
/// captured failure as foreign.
///
/// The domain is enumerated rather than sampled: every single-bit mutation of
/// three fixtures — a minimal plan, a plan exercising optional ids, a nonterminal
/// goto column and a nullable initial set, and a diagnostic deployment with a
/// verified projection section — is fed to the loader, and each artifact that
/// still loads must (a) re-encode to exactly the bytes it was decoded from and
/// (b) carry two equal digests. Negative space, asserted explicitly because it is
/// what the claim does *not* cover: a truncation inside the PLAN section never
/// loads, while bytes appended after it load as a typed capability defect
/// (`UnrecognizedSection`, `TrailingBytes`) and a cut projection section loads as
/// `Malformed(Truncated)` — section bytes lie outside both digests, which cover
/// the payload slice only, so they cannot separate the two identities. A codec
/// that later gains a deliberate normalization path breaks this test on purpose,
/// and that is the moment the retirement question must be reopened with it.
#[test]
fn the_plan_codec_normalizes_nothing_the_loader_accepts() {
	fn audit(label: &str, bytes: &[u8]) {
		let mut admissible = 0usize;
		for index in 0..bytes.len() {
			for bit in 0..8u32 {
				let mut mutated = bytes.to_vec();
				mutated[index] ^= 1 << bit;
				let Ok(artifact) = LoadedArtifact::from_bytes(&mutated) else { continue };
				admissible += 1;
				// Byte-exact round-trip is only meaningful where the whole artifact is
				// reconstructible: a plain deployment, or one whose projection section
				// decoded cleanly. A defective capability is a typed answer about the
				// section, not a plan fact, and its bytes are not reconstructible.
				let reencoded = match artifact.projection() {
					ProjectionCapability::Absent => {
						Some(artifact.plan().as_plan().to_bytes().expect("decoded plan encodes"))
					}
					ProjectionCapability::Available(projection) => {
						encode_artifact(artifact.plan().as_plan(), Some(projection)).ok()
					}
					ProjectionCapability::Invalid(_) => None,
				};
				if let Some(reencoded) = reencoded {
					assert_eq!(
						reencoded.as_slice(),
						mutated.as_slice(),
						"{label}: byte {index} bit {bit} loaded but re-encoded to different bytes"
					);
				}
				assert_eq!(
					artifact.plan_digest(),
					artifact.plan().payload_digest(),
					"{label}: byte {index} bit {bit} loaded with divergent payload identities"
				);
			}
		}
		assert!(admissible > 0, "{label}: the audit must actually admit mutations");
	}
	audit("terminal-plan", &one_terminal_plan("a").to_bytes().expect("fixture encodes"));
	audit("branching-plan", &branching_plan().to_bytes().expect("fixture encodes"));
	audit("diagnostic-deployment", &diagnostic_deployment("a"));
}

/// The capture entry's construction refusal is derived from the *same* captured
/// selection as everything else, and the raw/validated split keeps its existing
/// contract: a structurally valid plan whose payload exceeds the artifact
/// deployment limits has no identity, so the capture route refuses it — typed,
/// once-selected, nothing executed, nothing materialized — while a recognition
/// route, which promises no identity, still runs it.
#[test]
fn an_unencodable_raw_selection_is_refused_from_the_captured_input() {
	struct Raw {
		plan: RuntimePlan,
		selections: Cell<usize>,
	}

	impl ExecutionPlan for Raw {
		fn execution_input(&self) -> ExecutionPlanInput<'_> {
			self.selections.set(self.selections.get() + 1);
			ExecutionPlanInput::Unvalidated(&self.plan)
		}
	}

	// The byte bound, not the item bound: shape and every counted list stay legal,
	// and only the serialized payload crosses the published limit. `validate()`
	// bounds ids and shape, never length, so this plan is valid and executable.
	let base = one_terminal_plan("a");
	let mut terminals = vec!["a".to_owned()];
	terminals.extend((0..70u32).map(|index| {
		let mut name = format!("t{index:0>3}");
		name.push_str(&"x".repeat(1_000_000 - name.len()));
		name
	}));
	let width = terminals.len();
	let state_count = base.states.len();
	let mut dispatch = base.dispatch.clone();
	dispatch.terminals = terminals;
	dispatch.action_codes = vec![0; state_count * (width + 1)];
	// Restore the two actions the fixture needs inside the wider row: shift on `a`
	// in state 0, accept-reduce on end-of-input in state 1.
	dispatch.action_codes[0] = 2;
	dispatch.action_codes[state_count * (width + 1) - 1] = 3;
	dispatch.terminal_targets = vec![0; state_count * width];
	dispatch.terminal_targets[0] = 1;
	let plan = RuntimePlan { dispatch, ..base };
	plan.validate().expect("shape stays valid; only the serialized size is wrong");
	let adapter = Raw { plan, selections: Cell::new(0) };

	let outcome = parse_with_failure_context(&adapter, &mut Source { tokens: &[], index: 0 }, None);
	assert_eq!(adapter.selections.get(), 1, "the refusal path selects exactly once too");
	assert!(outcome.failure.is_none(), "nothing executed, so no evidence exists to materialize");
	let error = outcome.result.expect_err("an identity-less plan is refused, never run unstamped");
	assert!(
		matches!(error.kind, ParseErrorKind::Internal(_)),
		"the refusal keeps its existing typed shape: {:?}",
		error.kind
	);

	// The preserved asymmetry: recognition needs no identity, so the very same
	// adapter and plan parse.
	assert_eq!(parse_runtime_plan(&adapter, &mut Source { tokens: &["a"], index: 0 }, None), Ok(()));
	assert_eq!(
		adapter.selections.get(),
		2,
		"the recognition execution is a second, also single, selection"
	);
}
