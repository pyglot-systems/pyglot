//// Shared technical-documentation figure system: palette, page frame, panels and
//// the provenance badge.
////
//// This library is the canonical figure toolkit of the pyglot repository and is
//// owned by this repository alone. It serves every editable technical illustration
//// that explains Pyglot's public architecture, algorithms, implementation
//// contracts, representation boundaries and API surface; consuming repositories
//// that illustrate application-specific subjects import a pinned vendored copy
//// (see pyglot-examples design/README.md) rather than maintaining a parallel
//// source.
////
//// The provenance tint is load-bearing, not decoration. A figure that shows captured
//// machine output and a figure that explains a construction the implementation does
//// not emit must not look alike, because a reader cannot otherwise tell generated
//// evidence from a conceptual model. Every figure therefore starts with `provenance`.

#let ink = rgb("17263b")
#let ink-muted = rgb("89a0b7")
#let accent = rgb("57d6c3")
#let paper = rgb("0c1421")
#let panel = rgb("152235")
/// Panel hairline. Named so a figure cannot invent a fifth border colour.
#let hair = rgb("30465f")
/// Outcome tints. These three are deliberately distinct: acceptance, rejection and
/// "not known because the bound was reached" are separate answers in the material these
/// figures describe, so they must never share a colour.
#let ok = rgb("4ec98b")
#let warn = rgb("f1b85a")
#let bad = rgb("ef6a6a")

/// Page frame for a figure.
///
/// Height is automatic because a fixed-height page does not clip an overlong figure, it
/// spills it onto a further page: the PDF then stays one artifact of the registered name
/// and the inventory check, which asserts that each artifact exists and is non-empty, sees
/// nothing wrong, while the SVG export refuses a second page without a page-number
/// template. A fixed canvas therefore fails loudly for only half of the outputs, so a
/// figure is shaped by its content unless it deliberately asks for a fixed height and
/// keeps itself inside one page.
#let studio-page(title, width: 1200pt, height: auto, ..contents) = {
  set page(width: width, height: height, margin: 34pt, fill: paper)
  set text(font: "DejaVu Sans", size: 11pt, fill: rgb("e7eef7"))
  align(left)[
    #text(size: 22pt, weight: "bold", fill: accent)[#title]
    #v(0.35em)
    #for content in contents.pos() { content }
  ]
}

#let pane(label, ..contents) = {
  block(fill: panel, stroke: hair, radius: 5pt, inset: 12pt)[
    #text(size: 9pt, weight: "bold", fill: accent)[#label]
    #v(0.6em)
    #for content in contents.pos() { content }
  ]
}

/// How a reader should weigh what follows.
///
/// `evidence` is reserved for figures whose content is captured or replayed machine
/// output. `source` means every box names a real public artifact or API. `conceptual`
/// means the construction is hand-authored to explain semantics or a boundary, and the
/// implementation may build something else entirely. `counterexample` marks a figure
/// whose whole purpose is to show that a plausible inference is invalid.
#let provenance(kind, detail) = {
  let stamp = if kind == "evidence" {
    ("generated evidence", ok)
  } else if kind == "source" {
    ("public source backed", accent)
  } else if kind == "conceptual" {
    ("conceptual figure", warn)
  } else if kind == "counterexample" {
    ("counterexample", bad)
  } else {
    panic("provenance kind must be evidence, source, conceptual or counterexample")
  }
  block(width: 100%, fill: panel, radius: 4pt, stroke: (left: 3pt + stamp.at(1), rest: hair), inset: (x: 10pt, y: 5pt))[
    #text(size: 8.5pt, weight: "bold", fill: stamp.at(1), tracking: 0.6pt)[#upper(stamp.at(0))]
    #h(1.2em)
    #text(size: 9pt, fill: ink-muted)[#detail]
  ]
}

/// The single sentence the figure argues.
#let claim(body) = block(width: 100%, inset: (bottom: 0.2em))[
  #text(size: 12.5pt, weight: "bold")[#body]
]

/// Small muted qualifier: what the figure does not claim, or how to read a coordinate.
#let note(..contents) = text(size: 8.5pt, fill: ink-muted)[
  #for content in contents.pos() { content }
]

/// Inline key for the outcome and coverage tints used by the semantic figures.
#let legend(items) = block(width: 100%, inset: (top: 0.3em, bottom: 0.3em))[
  #for item in items {
    box(inset: (right: 16pt, y: 1pt))[
      #rect(width: 8pt, height: 8pt, radius: 2pt, fill: item.at(0), stroke: none)
      #h(0.4em)
      #text(size: 8.5pt, fill: ink-muted)[#item.at(1)]
    ]
  }
]

/// Coordinates, identifiers and artifact names are monospaced so a reader reads them
/// as source vocabulary rather than prose.
#let mono(body) = text(font: "DejaVu Sans Mono", size: 9.5pt, hyphenate: false)[#body]
