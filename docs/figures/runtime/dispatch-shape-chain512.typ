// Shape and byte mass of the deployed dispatch tables on the right-chain extreme, read from the
// measurement host's own output. Prose owner for these numbers stays BENCHMARKS.md.
#import "../techdoc-components.typ": *

#show: body => studio-page("Dispatch shape · chain-512 dense tables", width: 1040pt, body)
#provenance("evidence", [Captured from the measurement hosts, not hand-authored:
  #mono[plan_metrics --write-artifact target/measurement/chain512.plan --chain 512] writes the
  artifact with the generator feature, then #mono[dispatch_shape_metrics --label chain-512
  target/measurement/chain512.plan] reports the deployed shape read back from those bytes.
  Re-executed 2026-12-15 on the tree that dropped the carried terminal-goto column: every count
  identical to the record kept in
  #mono[BENCHMARKS.md], which stays the prose owner of these numbers and records that this input
  reports identically on both measurement hosts. Shape and byte mass only — nothing here measures
  recognition speed.])
#claim[The deployed artifact is almost entirely dense goto addressing: #mono[92.53%] of its bytes
  carry the two dispatch arrays it deploys, and #mono[0.3891%] of the cells those arrays address are
  occupied.]
#v(6pt)

#let metric(value, label, detail, tint: accent) = block(width: 100%, fill: panel, stroke: tint,
  radius: 5pt, inset: 10pt)[
    #text(size: 17pt, weight: "bold", fill: tint)[#value]
    #v(0.35em)
    #text(size: 9pt, weight: "bold", fill: ink-muted, tracking: 0.5pt)[#upper(label)]
    #v(0.3em)
    #text(size: 9.5pt, fill: ink-muted)[#detail]
  ]

#grid(columns: (1fr, 1fr, 1fr), gutter: 12pt,
  metric("1,137,624 B", "recognition artifact",
    [chain-512: 513 states, 1 terminal, 511 nonterminals, 512 rules. No diagnostic sidecar in this
    capture (#mono[projection=absent)].]),
  metric("1,024 / 263,169", "occupied dense cells",
    [0.3891% occupied across the two separate arrays the artifact actually carries; 262,145
    empty cells.]),
  metric("1,052,676 B", "dense u32 payload",
    [92.53% of the artifact. Exactly #mono[263,169] cells × 4 B, count prefixes excluded — the
    arithmetic is checkable from the host's own per-table cell counts.]))
#v(10pt)

#text(size: 9pt, weight: "bold", fill: accent, tracking: 0.5pt)[WHERE THE BYTES ARE]
#v(0.5em)
#grid(columns: (92.53%, 7.47%), gutter: 0pt,
  box(width: 100%, fill: accent, inset: (x: 8pt, y: 6pt))[
    #text(size: 10pt, weight: "bold", fill: paper)[dense dispatch payload · 1,052,676 B]
  ],
  box(width: 100%, fill: panel, stroke: hair, inset: (x: 6pt, y: 6pt))[
    #text(size: 8.5pt, fill: ink-muted)[7.47%]
  ])
#v(0.5em)
#grid(columns: (1fr, 1fr), gutter: 12pt,
  pane("ACTION TABLE · 1,026 cells", [
    513 occupied (50.0000%) — 1 shift, 512 reduce, 0 error. #mono[4,104] B.
    #v(0.3em)
    #text(fill: ok)[Consulted] at every decision; a shift cell also carries its own destination, so no
    terminal goto array is deployed.
  ]),
  pane("NONTERMINAL GOTO · 262,143 cells", [
    511 occupied (0.1949%): one row holds all 511 targets and the other 512 rows hold none.
    #mono[1,048,572] B — 92.17% of the artifact on its own.
    #v(0.3em)
    #text(fill: ok)[Consulted] after each reduction, from an essentially empty row.
  ]))
#v(8pt)
#legend((
  (accent, "dense payload bytes (92.53% of the artifact)"),
  (ok, "table the recognition driver reads"),
))
#note[Chain-512 is the right-chain extreme of the synthetic family, deliberately included because
  the authored grammars hide the effect: their dense shares are 19.34%–32.30% with 15.99%–25.25% of
  cells occupied, so for them a merged or adaptive framing is a layout change rather than an evident
  saving. #strong[Occupied] means a cell carries an action or a target rather than an empty slot or
  the conflict sentinel; #strong[dense payload] counts every addressed cell at 4 B, not just the
  occupied ones. The two readings must not be added together or traded against each other: the
  payload fraction is about storage, the occupancy fraction is about the shape of the rows, and a
  layout change (adaptive rows, merging the two arrays) is a decision to be measured against this
  baseline, not decided by it. This figure states no such proposal as adopted.]
