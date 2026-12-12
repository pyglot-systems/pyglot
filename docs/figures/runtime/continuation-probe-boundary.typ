#import "../techdoc-components.typ": *
#show: body => studio-page("Replacement-token probes · compare at acquisition", body)
#provenance("conceptual", [Illustrative grammar and paths; replay probe exists at core c4c600bc and halts at the candidate's commit under a deterministic work budget. Check generated trace before labelling as captured evidence.])
#pane("GRAMMAR", [#raw(block:true,"axiom Start\nStart = Item \"B\"\nItem = \"A\"")])
#v(0.5em)
#align(center)[#pane("COMMON BOUNDARY", [Consumed prefix A; before next atom acquisition.])]
#align(center)[↓]
#grid(columns:(1fr,1fr), gutter:12pt,
  pane("CANDIDATE B", [#mono[acquire B → reduce Item → shift B]\ #text(fill:ok)[Consumable]]),
  pane("CANDIDATE C", [#mono[acquire C → reject]\ #text(fill:bad)[Not consumable, if ordinary rejection]]))
#v(0.6em)
#grid(columns:(1fr,1fr,1fr), gutter:8pt,
 pane("SHIPPED", [Replay consumed prefix with candidate and halt at the candidate's commit; no semantic observers.]),
 pane("NOT ESTABLISHED", [Fixed-suffix acceptance, arbitrary continuation existence or raw scanner realizability.]),
 pane("UNKNOWN", [Invalid prefix, nonordinary failure or budget exhaustion are typed unknowns, not ordinary rejection; budget exhaustion is a resource refusal, never a consumability answer.]))
#note[The failure state reached under C need not be the same state reached under B. FailureContext is not a resumable stack.]
