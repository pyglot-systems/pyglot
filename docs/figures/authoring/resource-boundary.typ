// The grammar publication route's resource boundary: what repeat validation
// materialised before the budgeted gate, and what it materialises now.
#import "../techdoc-components.typ": *
#show: body => studio-page("Resource gate · refuse before the relation exists", width: 900pt, body)
#provenance("source", [Every box names a real stage of the grammar publication route
  (`reject_nullable_repetition`, the bounded component gate, the public refusal class).
  Counts are deterministic operation counts — native test-pinned algebra counters with a
  mutation-pinned before-side — cross-checked against an executed independent Python
  nullability reference (6,000 random trees). Not timings; the budgeted gate itself is
  unchanged by this change.])
#claim[A structural question needs a structural answer: the pre-gate walk must not
  build what only the gate is allowed to bound.]
#v(4pt)

#let stage(label, body, tint: hair, fill: panel) = block(width: 100%, fill: fill,
  stroke: tint, radius: 5pt, inset: 10pt)[
    #text(size: 9pt, weight: "bold", fill: accent)[#label]
    #v(0.5em)
    #body
  ]
#let down() = align(center)[#text(fill: ink-muted, size: 12pt)[↓]]
#let wide(rungs, note) = block(width: 100%, fill: panel, radius: 4pt,
  stroke: (left: 3pt + warn, rest: hair), inset: (x: 10pt, y: 5pt))[
    #text(size: 9pt, fill: ink-muted)[#strong("Discriminator.")#h(0.6em)
    #note An authored rule repeats one mandatory position over a run of
    #mono[rungs] distinct optional positions: structurally non-nullable, so the repeat is
    #admitted, while its positional relation charges
    #mono[rungs·(rungs+1)/2] boundary memberships. For #mono[448]:
    #mono[100,576] memberships against a budget of #mono[100,000].]]

#grid(columns: (1fr, 1fr), gutter: 14pt,
  pane("BEFORE · validation derived the relation",
    stage("reject_nullable_repetition", [
      Per repeated operand: a full positional derivation at an #strong[uncapped] budget,
      read down to one nullability bit.
    ]),
    down(),
    stage("", [
      #mono[449] eager frontier child visits on the discriminator; a depth-8 valid nest
      pays #mono[458] preflight node visits instead of #mono[138]. The widest walk runs
      #strong[before] the budget is ever consulted.
    ], tint: bad),
    down(),
    stage("component gate · derive_bounded", [
      Budget: #mono[100,000] FOLLOW cause memberships.
    ]),
    down(),
    stage("refusal", [
      #mono[ResourceLimit]-class refusal whose message is honest about a relation the
      route #strong[already built] once during validation.
    ], tint: bad)),
  pane("NOW · validation decides structurally",
    stage("reject_nullable_repetition", [
      One postorder boolean fold: structural nullability plus the first invalid repeat,
      in the old walk's exact preorder. No relation, no allocation.
    ]),
    down(),
    stage("", [
      #mono[899] node visits on the discriminator (one per authored operand-tree node);
      #mono[0] eager frontier visits; the fold agrees with the bounded algebra on every
      shape the frontend authors.
    ], tint: ok),
    down(),
    stage("component gate · derive_bounded", [
      Budget: #mono[100,000] FOLLOW cause memberships — the #strong[first] point where any
      relation is derived.
    ]),
    down(),
    stage("refusal", [
      #mono[ParserBuildError::ResourceLimit { rule }] — the machine-classifiable resource
      kind, refused #strong[before] the first position pair exists.
    ], tint: ok)))
#v(8pt)
wide(448, [a run of optional positions behind a mandatory one.])
#v(6pt)
#legend((
  (bad, "pre-guard allocation: work the budget cannot price or refund"),
  (ok, "bounded or allocation-free: the gate is the first relation walk"),
))
#note[The gate refuses the same rules before and after: admission is identical, only the
work ahead of the gate changes. The public payload today carries the rule; the saturated
count and budget stay structured on the internal cause, with a richer public payload as
the recorded follow-up. The lexical shared-position route keeps its own budget arm
unchanged.]
