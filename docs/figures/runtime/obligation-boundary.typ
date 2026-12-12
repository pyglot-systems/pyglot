#import "../techdoc-components.typ": *

#show: body => studio-page("Obligation boundary · what the intersection rule does not prove", body)

#provenance("counterexample", [Historical counterexample over hand-built candidate groups. It shows a requirement inference was invalid; it is not a captured parse and does not prove reachability in a generated ELR.])
#v(0.6em)

#claim[Every surviving group admitting #mono[X] does not make #mono[X] necessary — one group can still act on #mono[Y].]

#v(0.5em)
#pane("THE FRAME · TWO SURVIVING GROUPS", [
  #table(columns: (auto, auto, 1fr), inset: 8pt, stroke: hair,
    [#text(size: 9pt, fill: ink-muted)[group]], [#text(size: 9pt, fill: ink-muted)[admits]], [#text(size: 9pt, fill: ink-muted)[reading]],
    [group 0], [#mono[\{ X \}]], [a singleton — it admits nothing else],
    [group 1], [#mono[\{ X , Y \}]], [can still act on #mono[Y]],
  )
  #v(0.5em)
  The intersection of the two groups is #mono[\{ X \}]: the one atom every surviving group admits. Alternatives already eliminated by rho are not in the input, so the intersection cannot resurrect one.
])

#v(0.6em)
#grid(
  columns: (1fr, 1fr),
  gutter: 10pt,
  pane("THE OLD INFERENCE · AND ITS GAP", [
    The rule that was removed phrased an atom as #mono[Mandatory] when it appeared in #text(fill: accent)[every] surviving group and #text(fill: accent)[some] group admitted nothing else.
    #v(0.4em)
    Both conditions hold here, so that rule would name #mono[X].
    #v(0.4em)
    #text(fill: bad, weight: "bold")[The gap:] group 1 can still act on #mono[Y]. #mono[Y] remains possible at the set level, so nothing here proves #mono[X] is necessary.
  ]),
  pane("WHERE THE RUNTIME STANDS NOW", [
    The runtime no longer derives obligations at all. There is no #mono[Mandatory], no #mono[OneOf], and no intersection rule that phrases a requirement from candidate groups.
    #v(0.4em)
    What the runtime answers is narrower: the failing action row admits atoms, authored evidence says where an expectation originated, and the replay probe says what the executor would consume. None of them says an atom #text(fill: accent)[must] be inserted.
  ]),
)

#v(0.5em)
#note[The groups are synthetic. They show the intersection-plus-singleton inference was invalid; they do not show that such a frame is reachable in a generated ELR, and they are not captured parses. Naming #mono[X] is licensed only as “no surviving group avoids #mono[X]”, never as a theorem that #mono[X] is required.]