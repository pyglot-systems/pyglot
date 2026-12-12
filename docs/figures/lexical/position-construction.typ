#import "../techdoc-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge
#show: body => studio-page("Position construction · occurrences and residual sets", body)
#provenance("conceptual", [Hand-built Glushkov position example; not a dump of the deployed scanner.])
#v(0.6em)
#claim[Four distinct source positions; one entry; no match before a digit.]
#grid(columns: (1fr, 1fr), gutter: 12pt,
  pane("RULES AND POSITIONS", [#raw(block: true, "INTEGER = [0-9]+\nDECIMAL = [0-9]+ \".\" [0-9]+")
    p1: INTEGER digit; p2: DECIMAL leading digit; p3: dot; p4: DECIMAL trailing digit.]),
  pane("SEPARATE SOURCE CORRESPONDENCE", [Each leaf above has its own source span. A + loop reuses its position. Counted repetition #mono[[0-9]\{2,4\}] may instead create four generated instances of one operand.]))
#v(0.6em)
#align(center)[#diagram(spacing: (12em, 5em), node-fill: panel, node-stroke: accent,
  node((0,0), name:"s", body: [#mono[\{0\}]\ none]),
  node((1,0), name:"i", body: [#mono[\{p1,p2\}]\ INTEGER]),
  node((2,0), name:"d", body: [#mono[\{p3\}]\ none]),
  node((3,0), name:"f", body: [#mono[\{p4\}]\ DECIMAL]),
  edge(vertices:("s","i"), marks:"-|>", stroke:ink-muted, label:[digit]),
  edge(vertices:("i","d"), marks:"-|>", stroke:ink-muted, label:[dot]),
  edge(vertices:("d","f"), marks:"-|>", stroke:ink-muted, label:[digit]),
  edge(vertices:("i","i"), marks:"-|>", stroke:ink-muted, label:[digit]),
  edge(vertices:("f","f"), marks:"-|>", stroke:ink-muted, label:[digit]),
)]
#align(center)[The digit loops on #mono[\{p1,p2\}] and #mono[\{p4\}] are drawn; every transition not shown goes dead.]
#v(0.6em)
#grid(columns:(1fr,1fr,1fr,1fr), gutter:8pt,
  pane("EMPTY", [No token]), pane("12", [INTEGER]), pane("1.2", [DECIMAL]), pane("1.", [INTEGER at byte 1; dot remains]))
#note[Output sets mark accepting endpoints under the end-of-input (EOI) distinction: a rule output names the accepting subset only when the input ends there, so `1.` completes INTEGER at the dot while the dot remains for the surrounding rule. They are endpoint recognition, not the scanner's final arbitration.]
