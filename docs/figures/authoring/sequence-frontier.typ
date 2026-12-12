#import "../techdoc-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge
#show: body => studio-page("Sequence FOLLOW · carry the viable LAST frontier", width: 820pt, body)
#provenance("conceptual", [Relation construction for a sequence with two consuming positions and a run of empty nullable operands. Not timing evidence.])
#claim[The empty carriers add no positions; only the real boundary edge is needed.]
#align(center)[#diagram(spacing:(7.5em,4em), node-fill:panel, node-stroke:hair,
 node((0,0), name:"a", body:[#mono[a]\ LAST={p}]),
 node((1,0), name:"e1", body:[#mono[ε]\ nullable]),
 node((2,0), name:"en", body:[#mono[ε ... ε]\ nullable]),
 node((3,0), name:"b", body:[#mono[b]\ FIRST={q}]),
 edge(vertices:("a","e1"), marks:"-|>", stroke:accent, label:[{p}]),
 edge(vertices:("e1","en"), marks:"-|>", stroke:accent, label:[{p}]),
 edge(vertices:("en","b"), marks:"-|>", stroke:accent, label:[{p}]),
 node((0,1), name:"p", body:[p]),
 node((3,1), name:"q", body:[q]),
 edge(vertices:("p","q"), marks:"-|>", stroke:ok, label:[FOLLOW]),
)]
#v(8pt)
#grid(columns:(1fr,1fr), gutter:12pt,
 pane("OLD CHILD-PAIR WALK", [Walk forward from each child until a nonnullable child. Long runs of empty nullable operands produce repeated work without additional relations.]),
 pane("ROLLING FRONTIER", [Emit frontier × FIRST. Clear frontier at nonnullable child. Add LAST. Keep exact source relation causes.]))
#note[The 4,096-empty-operand reference case has one edge; the old nested loop visits 8,394,753 child pairs, the rolling algorithm visits 4,098 children. The units differ; this is analytical control-work evidence, not Rust timing. True dense FOLLOW output still costs work.]
