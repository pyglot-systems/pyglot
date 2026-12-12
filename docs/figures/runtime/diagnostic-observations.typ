#import "../techdoc-components.typ": *

#show: body => studio-page("Diagnostic observations · distinct questions", body)
#provenance("conceptual", [The ladder separates five distinct runtime observations. The consumability replay is shipped and early-stops at the candidate's commit under a deterministic work budget; a reusable post-shift checkpoint remains a separate design. FailureContext is not resumable.])
#v(0.5em)

#claim[Five distinct questions — and the shipped replay answers exactly one of them.]

#v(0.5em)
#pane("OBSERVATION LADDER · FIVE DISTINCT QUERIES", [
  #table(columns: (auto, 1fr), inset: 8pt, stroke: hair,
    [#text(size: 9pt, fill: ink-muted)[observation]], [#text(size: 9pt, fill: ink-muted)[question it answers]],
    [#text(fill: accent)[1 · ACTION row]], [the static action row admits atom #mono[a] in state #mono[s] — #mono[expected_atoms] / #mono[static_row]],
    [#text(fill: accent)[2 · immediate action]], [the actual configuration permits the next control action on #mono[a]],
    [#text(fill: accent)[3 · consumability] #text(size: 8pt, fill: ink-muted)[(shipped replay)]], [the executor consumes #mono[a] after finitely many reductions, or accepts at genuine end-of-input],
    [#text(fill: accent)[4 · complete continuation]], [some fully accepted continuation starting with #mono[a] exists — strictly stronger than 3 for a terminal],
    [#text(fill: accent)[5 · scanner realizability]], [the active scanner can supply #mono[a] from raw input — a scanner-side fact name replay cannot reach],
  )
])

#v(0.6em)
#grid(
  columns: (1fr, 1fr),
  gutter: 10pt,
  pane("SHIPPED · TOKEN REPLAY (EARLY-STOP)", [
    #mono[probe_consumability] answers observation 3: it replays the consumed prefix plus the candidate — a #mono[Terminal] spelling or the typed #mono[EndOfInput] — through the deployed executor, and halts at the candidate's commit.
    #v(0.4em)
    Outcomes: #mono[Consumable], #mono[NotConsumable], #mono[Unknown] (#mono[PrefixRejected] / #mono[ProgressRefused] / #mono[BudgetExhausted] / #mono[NonOrdinaryFailure]).
    #v(0.4em)
    #note[Name-based: it never reaches observation 5. The replay borrows a replay-only source that supplies the prefix and then the candidate at most once, so no end-of-input is fabricated after it. Work is charged against one deterministic budget — one unit per recognition step plus one per closure activation — and exhausting it is a typed #mono[BudgetExhausted] refusal that outranks the prefix and failure-class checks: a resource fact about the replay, never a consumability answer. No semantic observers, no spans.]
  ]),
  pane("SEPARATE DESIGN · REUSABLE CHECKPOINT", [
    A reusable post-shift checkpoint — forking a resumable configuration and feeding candidates from it — is a separate design from the shipped replay.
    #v(0.4em)
    #text(fill: warn)[Not shipped.] #mono[FailureContext] is not a resumable stack or checkpoint, so the runtime cannot fork one today.
    #v(0.4em)
    The shipped replay decides consumability exactly for the replayed prefix and is the reference such a checkpoint is checked against; it does not implement it.
  ]),
)

#v(0.45em)
#note[The ladder is not a strict implication chain in every coordinate. Consumability (3) does not establish a complete continuation (4) — the replay halts at the candidate's commit — although #mono[NotConsumable] refutes (4), and for end-of-input #mono[Consumable] is exactly acceptance. Compare observations at the same acquisition configuration and source policy: a replay is valid only when the original parse consumed exactly that prefix under the same plan and the token source supplied the same spellings.]