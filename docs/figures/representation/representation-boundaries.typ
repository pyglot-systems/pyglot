#import "../techdoc-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge

#show: body => studio-page("Representation boundaries · visual workbench", body)

#text(size: 9pt, fill: ink-muted)[Architecture view of actual API layers; not a claim that every projection is rendered or public.]
#v(1em)
#pane("AUTHORED INPUTS ARE INDEPENDENT", [#diagram(
  spacing: 2em,
  node-stroke: accent,
  node-fill: panel,
  node((0,0), `grammar source`), edge("-|>"),
  node((1,0), `ParserPlan`),
  node((0,-1), `LexicalSpec`), edge("-|>"),
  node((1,-1), `GlobalScannerPlan`),
)])
#v(1em)
#pane("PER INPUT", [#diagram(
  spacing: 2.2em,
  node-stroke: accent,
  node-fill: panel,
  node((0,0), `input bytes`), edge("-|>"),
  node((1,0), `scanner tokens + exact spans`), edge("-|>"),
  node((2,0), `ParserPlan::parse_observed`), edge("-|>"),
  node((3,0), `terminal / component / outcome events`),
)])
#v(1em)
#pane("SEPARATE INSPECTION / TRACE BOUNDARY", [`ParserPlan::inspect` supplies canonical pilot states, transitions, base/final candidates and candidate-indexed static pi. The generic parse observer does not include them. Runtime rho/origin/restoration · per-action backend trace · full source-occurrence tree remain outside these views.])
#v(0.7em)
#text(size: 9pt, fill: ink-muted)[Source spans and event identities are exact only where the actual API supplies them. A component reduction carries child arity, not every authored occurrence.]
