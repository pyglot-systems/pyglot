#import "../techdoc-components.typ": *

#show: body => studio-page("Diagnostic semantic authorities", body)

#provenance("source", [Each box names a public API in the shipped runtime executor: the failure context, the diagnostic projection and the replay probe. Not a trace of one parse.])
#v(0.7em)

#claim[Three questions, three owners — and nothing in the runtime that decides necessity on its own.]

#v(0.5em)
#grid(
  columns: (1fr, 1fr, 1fr),
  gutter: 10pt,
  pane("1 · DISPATCH ROW — WHAT THE STATE ADMITS", [
    #mono[FailureContext] carries the failing #mono[state_id], the observed atom, and the #mono[candidates] that survived rho.
    #v(0.4em)
    #mono[static_row] — and #mono[Diagnostic.expected] — is the failing state's action row: a typed #text(fill: accent)[admission], not consumption.
    #v(0.4em)
    #note[Row admission is not consumption. A consumable atom is always row-admitted, but a row-admitted atom need not be consumable: a row-admitted reduce can still be rejected when no candidate is eligible.]
  ]),
  pane("2 · AUTHORED EVIDENCE — WHERE IT ORIGINATED", [
    #mono[LoadedArtifact] binds the plan and an optional sidecar: #mono[Absent], #mono[Available] or #mono[Invalid].
    #v(0.4em)
    #mono[Diagnostic.evidence] records, per candidate group and expected atom, an #mono[EvidenceSupport]: #mono[Grounded], #mono[PartiallyCovered], #mono[Contested] or #mono[Unavailable] — counting supporting and covered edges separately.
    #v(0.4em)
    #mono[ProjectionEntry] carries #mono[edge], #mono[relation], #mono[grade] and #mono[grammar_span]; owner and symbol are resolved from the bound plan, never smuggled by the sidecar.
  ]),
  pane("3 · TOKEN REPLAY — WHAT THE EXECUTOR WOULD CONSUME", [
    #mono[probe_consumability] replays a consumed prefix plus one candidate — a #mono[Terminal] spelling or the typed #mono[EndOfInput] — through the deployed executor.
    #v(0.4em)
    It answers #mono[Consumable], #mono[NotConsumable], or #mono[Unknown]: #mono[PrefixRejected], #mono[ProgressRefused], #mono[BudgetExhausted] or #mono[NonOrdinaryFailure].
    #v(0.4em)
    #note[No reusable checkpoint, no semantic observers, no spans. The replay halts at the candidate's commit under a deterministic work budget; exhausting it is a typed #mono[BudgetExhausted] unknown — a resource refusal, never a consumability answer.]
  ]),
)

#v(0.7em)
#pane("NECESSITY IS NOT A RUNTIME VERDICT", [
  The runtime exposes no obligation type: there is no #mono[Mandatory], no #mono[OneOf], and no component that turns an expected atom into a “you must insert this” claim.
  #v(0.4em)
  Row admission, authored evidence and replay consumability are three answers to three questions. A consumer that promotes any of them to necessity is phrasing its own inference, not reading a runtime verdict.
])

#v(0.5em)
#note[The figure does not claim a diagnostic proves the input invalid, that every expectation has authored evidence, or that the projection can be paired with any build of the plan: a stale sidecar is a typed mismatch, not a fallback.]