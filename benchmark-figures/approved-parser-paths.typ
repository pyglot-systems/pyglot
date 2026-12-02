#set page(width: 720pt, height: 420pt, margin: 28pt)
#set text(font: "Libertinus Serif", size: 10pt)

#let summary = json("../benchmark-results/summary.json")
#let dense_color = rgb("#3B78A8")
#let elr_color = rgb("#D97745")
#let bar(value, scale, color) = box(
  width: 100% * value / scale,
  height: 8pt,
  radius: 2pt,
  fill: color,
)
#let ns(value) = str(calc.round(value, digits: 0)) + " ns"

#align(center)[
  #text(size: 16pt, weight: "bold")[Dense LR vs persistent-arena ELR]
  #linebreak()
  #text(size: 9pt)[Accepted, pre-tokenized JSON inputs; median of three Criterion slope estimates]
]
#v(14pt)

#for workload in summary.at("workloads") [
  #let measurements = workload.at("measurements")
  #let dense = measurements.at("dense-lr").at("median_of_three_run_estimates_ns_per_parse")
  #let elr = measurements.at("persistent-arena-elr").at("median_of_three_run_estimates_ns_per_parse")
  #let ratio = workload.at("median_paired_ratio_persistent_arena_over_dense_lr")
  #let scale = calc.max(dense, elr)
  #text(weight: "bold")[#workload.at("name")]
  #grid(
    columns: (100pt, 1fr, 75pt, 44pt),
    column-gutter: 5pt,
    row-gutter: 3pt,
    [Dense LR], bar(dense, scale, dense_color), [#ns(dense)], [],
    [Persistent-arena ELR], bar(elr, scale, elr_color), [#ns(elr)], [#(calc.round(ratio, digits: 1))×],
  )
  #v(8pt)
]

#line(length: 100%, stroke: 0.5pt + luma(180))
#v(5pt)
#text(size: 8pt)[Bars are independently scaled within each workload to its slower median; ratios and per-run 95% intervals are in `benchmark-results/summary.json`. This isolated tokenized runtime slice is not an end-to-end or cross-generator performance claim.]
