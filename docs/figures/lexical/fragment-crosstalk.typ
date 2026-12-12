#import "../techdoc-components.typ": *

// Editable, bounded native Typst graph. No extra package or raster dependency.
// Coordinates are in points inside an explicitly reserved canvas.
// Keep graph data beside the figure; reference.py checks its exact path outputs.
#let models = json("data/fragment-sharing.json").graphs
#let node-radius = 13
#let seg(p, q, color, weight: 1.4pt) = {
  let x = calc.min(p.at(0), q.at(0))
  let y = calc.min(p.at(1), q.at(1))
  place(top + left, dx: x * 1pt, dy: y * 1pt,
    line(start: ((p.at(0) - x)*1pt, (p.at(1) - y)*1pt),
         end: ((q.at(0) - x)*1pt, (q.at(1) - y)*1pt),
         stroke: weight + color))
}
#let tag(x, y, label, color: rgb("e7eef7"), w: 70, size: 12pt) = {
  place(top + left, dx: (x - w/2)*1pt, dy: (y - 9)*1pt,
    box(width: w*1pt, height: 18pt,
      align(center + horizon, text(size: size, fill: color)[#label])))
}
#let arrow(p, q, color, trim-start: node-radius, trim-end: node-radius) = {
  let dx = q.at(0)-p.at(0)
  let dy = q.at(1)-p.at(1)
  let len = calc.sqrt(dx*dx+dy*dy)
  let ux = dx/len
  let uy = dy/len
  let start = (p.at(0) + trim-start*ux, p.at(1) + trim-start*uy)
  let end = (q.at(0) - trim-end*ux, q.at(1) - trim-end*uy)
  seg(start,end,color)
  for side in (-1,1) {
    seg(end,(end.at(0) - 8*ux + side*4*uy, end.at(1) - 8*uy - side*4*ux),color)
  }
}
#let graph(g, color) = block(width: 640pt, height: g.height*1pt)[
  // Coalesce parallel x/y labels into a single drawn edge only. The data retains
  // the two different transitions. No claim about authored identity is made.
  #let pairs = ()
  #for e in g.edges {
    let pair = (e.at(0),e.at(1))
    if not pairs.contains(pair) {
      pairs.push(pair)
      let p = g.states.at(pair.at(0))
      let q = g.states.at(pair.at(1))
      arrow(p,q,color)
      let labels = g.edges.filter(f => (f.at(0),f.at(1)) == pair).map(f => f.at(2)).join(", ")
      tag((p.at(0)+q.at(0))/2,(p.at(1)+q.at(1))/2-14,labels)
    }
  }
  #let start = g.states.at(g.start)
  #arrow((5,start.at(1)),start,color,trim-start:0)
  #for (i,p) in g.states.enumerate() {
    let x = p.at(0)
    let y = p.at(1)
    place(top + left, dx: (x - node-radius)*1pt, dy: (y - node-radius)*1pt,
      circle(radius:node-radius*1pt,fill:panel,stroke:1.5pt+color))
    let outputs = g.outputs.at(str(i),default:())
    if outputs.len() > 0 {
      place(top + left, dx:(x - node-radius + 4)*1pt, dy:(y - node-radius + 4)*1pt,
        circle(radius:(node-radius - 4)*1pt, stroke:1.1pt+color))
      tag(x+48,y,outputs.join(", "),color:color,w:60,size:10pt)
    }
  }
]

#show: body => studio-page("Fragment sharing · continuation matters", width: 820pt, body)
#provenance("counterexample", [Three conceptual finite automata. Graph data specifies complete-word rule outputs; no scanner trace or new research claim.])
#claim[Share executable states only when the continuation and required observations remain equivalent.]
#pane("CORRECT · ISOLATED CONTINUATIONS", [
  #mono[fragment F = "a"; R1 = "x" F "b"; R2 = "y" F "c"]
  #align(center,graph(models.at(0),rgb("93a7bd")))
  Accept #mono[xab] as R1 and #mono[yac] as R2. Reject the crossed combinations.
])
#v(6pt)
#pane("INCORRECT · UNCONDITIONAL SHARING", [
  #align(center,graph(models.at(1),bad))
  Both prefixes reach both exits: #text(fill:bad)[#mono[xac] and #mono[yab] are incorrectly admitted].
])
#v(6pt)
#pane("CORRECT · EQUIVALENT CONTINUATION AND OUTPUT", [
  #mono[R = "x" F "b" | "y" F "b"]
  #align(center,graph(models.at(2),ok))
  Accept #mono[xab] and #mono[yab] as R. The common suffix is safe to share here.
])
#v(5pt)
#note[Arrow from outside marks the unique entry. Double circles are accepting states with rule outputs. The joined edge label x, y means either symbol. The safe example is a different authored rule, not a claim that the unsafe example can be minimized into it. These are complete-word matches, not tokenization traces. Same terminal spelling alone does not establish same rule output. A widened language may remain deterministic, so ordinary conflict validation cannot repair or check every invalid sharing.]
