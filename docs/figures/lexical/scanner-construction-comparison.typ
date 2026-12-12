#import "../techdoc-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge
#show: body => studio-page("Lexical construction · Thompson and position automata", body)
#provenance("conceptual", [Hand-built automata for (a | b)c; not measured backend output.])
#claim[Thompson uses non-consuming transitions; position construction connects consuming occurrences directly.]
#align(center)[#diagram(spacing: (4em, 2.8em), node-fill: panel, node-stroke: accent,
  node((0,1), name:"s", body:[0]), node((1,0), name:"u", body:[1]), node((1,2), name:"v", body:[2]),
  node((2,0), name:"a", body:[3]), node((2,2), name:"b", body:[4]), node((3,1), name:"j", body:[5]), node((4,1), name:"f", body:[6 ✓]),
  edge(vertices:("s","u"), marks:"-|>", label:[ε]), edge(vertices:("s","v"), marks:"-|>", label:[ε]),
  edge(vertices:("u","a"), marks:"-|>", label:[a]), edge(vertices:("v","b"), marks:"-|>", label:[b]),
  edge(vertices:("a","j"), marks:"-|>", label:[ε]), edge(vertices:("b","j"), marks:"-|>", label:[ε]),
  edge(vertices:("j","f"), marks:"-|>", label:[c]),
)]
#align(center)[Thompson-style epsilon NFA. Entry 0, final 6.]
#v(.7em)
#align(center)[#diagram(spacing: (6em, 3em), node-fill: panel, node-stroke: accent,
  node((0,1), name:"s", body:[0]), node((1,0), name:"a", body:[1]), node((1,2), name:"b", body:[2]), node((2,1), name:"f", body:[3 ✓]),
  edge(vertices:("s","a"), marks:"-|>", label:[a]), edge(vertices:("s","b"), marks:"-|>", label:[b]),
  edge(vertices:("a","f"), marks:"-|>", label:[c]), edge(vertices:("b","f"), marks:"-|>", label:[c]),
)]
#align(center)[Position NFA. Entry 0, final 3. Both recognize ac and bc.]
#pane("THREE CONSTRUCTION ROUTES · STATUS", [
  #table(columns: (auto, 1fr, auto), inset: 7pt, stroke: hair,
    [#text(size: 9pt, fill: ink-muted)[route]], [#text(size: 9pt, fill: ink-muted)[pipeline]], [#text(size: 9pt, fill: ink-muted)[status]],
    [(a)], [#mono[authored patterns → resolved HIR → combined Thompson NFA → bounded anchored dense DFA]], [#text(fill: ok)[shipped production]],
    [(b)], [#mono[resolved HIR → normalized scalar ε-NFA → UTF-8 byte routing → the same Thompson backend and DFA]], [#text(fill: warn)[experimental test-only bridge, integrated at core c4c600bc]],
    [(c)], [#mono[shared source-position constructor → destination-factored UTF-8 routing → the same backend]], [#text(fill: bad)[candidate — not implemented]],
  )
  #v(0.3em)
  #note[Neither (b) nor (c) is production. Route (b) is a scalar epsilon-NFA routed into a Thompson builder — not a position/Glushkov automaton — and it is recognition-only: it preserves exact accepting rule sets rather than match preference, carries no state-count API contract, and is never constructed on an ordinary build. Route (c) does not exist yet and must not be presented as available.]
])
#v(0.45em)
#note[Route (b) supplies a differential comparison on the #mono[R_n = (a|b)\* a (a|b)^(n-1)] discriminator family, n = 1..12: byte-identical NFA sizes at every depth, bridge DFAs +32 B over production at every depth, and exact accepting rule-set parity at every endpoint. Build-time measurements are debug-profile and noise-dominated: the bridge compiled faster at every depth n ≥ 2, while n = 1 and the absolute magnitudes sit within run-to-run noise and are not a stable performance claim. Unicode encoding equivalence over the full scalar domain remains outside this comparison.]
