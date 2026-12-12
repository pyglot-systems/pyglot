#import "../techdoc-components.typ": *
#show: body => studio-page("Exact scalar comparison · local alphabet partitions", width: 820pt, body)
#provenance("conceptual", [Two interval predicates on an illustrative alphabet a–j. The executable model checks output-set equivalence, not a captured production scanner.])
#claim[One representative per elementary interval preserves both successor configurations.]
#let cell(c, tint: panel) = box(width: 100%, height: 28pt, fill: tint, stroke: hair, align(center + horizon, c))
#let row-label(body) = text(weight:"bold", fill:ink-muted, body)
#grid(columns:(88pt, ..range(10).map(_ => 1fr)), gutter:2pt,
  row-label([Scalar]), ..("a","b","c","d","e","f","g","h","i","j").map(x=>cell(x)),
  row-label([A: b–g]), ..range(10).map(i=>cell(if i>=1 and i<=6 {[✓]} else {[]}, tint:if i>=1 and i<=6 {rgb("264866")} else {panel})),
  row-label([B: e–j]), ..range(10).map(i=>cell(if i>=4 {[✓]} else {[]}, tint:if i>=4 {rgb("67502f")} else {panel})),
  row-label([Partition]), ..range(10).map(i=>cell(if i in (0,1,4,7) {text(weight:"bold", fill:accent, ("a","b","c","d","e","f","g","h","i","j").at(i))} else {[·]}, tint:if i==0 {panel} else if i < 4 {rgb("264866")} else if i < 7 {rgb("225349")} else {rgb("67502f")})),
)
#v(8pt)
#table(columns:(1fr,1fr,1fr,1fr), stroke:hair, inset:8pt,
 [Representative], [Interval], [A matches], [B matches],
 [a], [a], [no], [no], [b], [b–d], [yes], [no], [e], [e–g], [yes], [yes], [h], [h–j], [no], [yes])
#note[For real Unicode include all scalar-domain intervals, exclude surrogates, and split at each active edge's endpoints. Compare complete accepting rule sets at every reached subset pair. BFS gives a shortest scalar witness; a budget exit is unknown.]
