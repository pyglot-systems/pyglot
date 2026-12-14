// What one compiled language description is usable for, and which of those uses the core package
// actually owns. Capability status belongs to FEATURES.md; this figure only arranges the surface.
#import "../techdoc-components.typ": *

#show: body => studio-page("One language description, many uses", width: 1040pt, body)
#provenance("source", [Core-side boxes name public items of this build (#mono[TextLanguage],
  #mono[GlobalScannerPlan], #mono[ParserPlan], #mono[inspect], #mono[parse_observed],
  #mono[StructuralDocument] and prepared queries, #mono[PYGRUN] / #mono[PYGSAN] artifacts).
  The box marked DOWNSTREAM names #strong[consuming] repositories, not core items: those uses are what
  the core boundary deliberately leaves downstream. Status wording is this revision's, and FEATURES.md
  remains the status owner.])
#claim[One compilation yields independently reusable products, so a consumer takes the recognition,
  evidence and structure it needs without adopting an application framework it does not.]
#v(6pt)

#let stage(label, body, tint: hair) = block(width: 100%, fill: panel, stroke: tint, radius: 5pt,
  inset: 10pt)[
    #text(size: 9pt, weight: "bold", fill: accent)[#label]
    #v(0.5em)
    #body
  ]

#stage("ONE AUTHORED LANGUAGE · THE SHARED PRODUCT", [
  #mono[TextLanguage::build] yields a validated scanner plan and a linked parser plan over one
  resolved source environment: the lexical rules, dominance and skip dispositions, the recursive
  per-rule machine networks, the authored roles and the source correspondence all come from the same
  description. Reusing it is the normal case, not an optimization: plans are reusable across inputs,
  and each product is also usable on its own.
], tint: accent)
#v(8pt)
#grid(columns: (1fr, 1fr, 1fr), gutter: 12pt,
  stage("RECOGNIZE", [
    #mono[recognize(text)] on the product, or the deployed #mono[RuntimeLanguage]; a host-supplied
    #mono[RuntimeTokenSource] replaces tokenization entirely.
    #v(0.3em)
    #text(fill: ok)[Shipped in both feature modes.] One canonical ELR(1) executor behind them.
  ]),
  stage("DIAGNOSE", [
    #mono[ParseFailure] keeps kinds apart, with #mono[expected] as the name-only admission view and
    #mono[expected_atoms] as the complete typed set; #mono[probe_consumability] answers whether an
    atom is actually consumable at the boundary.
    #v(0.3em)
    #text(fill: ok)[Shipped.] Admission and consumption stay distinct by construction.
  ]),
  stage("QUERY THE STRUCTURE", [
    #mono[parse_observed] with coarse structural views, a #mono[StructuralDocument] over authored
    roles, and prepared queries resolved against the grammar-derived role schema.
    #v(0.3em)
    #text(fill: warn)[Shipped, opt-in.] Observation cost is charged to the consumer who asks for it;
    this is not a general AST or an editor document.
  ]),
  stage("DEPLOY WITHOUT THE GENERATOR", [
    #mono[PYGRUN] and #mono[PYGSAN] documents: a target tokenizes and recognizes text while the
    grammar, expressions and automaton stay on the host.
    #v(0.3em)
    #text(fill: ok)[Shipped.] Generator-free is a build of the same package, not a second package.
  ]),
  stage("INSPECT AND CONSTRUCT", [
    #mono[ParserPlan::inspect] for pilot states, transitions and lookahead; programmatic grammar-graph
    and lexical construction with no authored frontend in the path.
    #v(0.3em)
    #text(fill: warn)[Shipped, snapshot-scoped.] Inspection indices are not persistent identities.
  ]),
  stage("DOWNSTREAM · NOT CORE CLAIMS", [
    Editor and visualizer architecture, incremental edit sessions, refactoring and application-owned
    semantic values live in consuming repositories; reusable language descriptions live in
    #mono[pyglot-languages].
    #v(0.3em)
    #text(fill: ink-muted)[Consumer-owned.] Core supplies spans, roles, queries, probes and artifacts
    and stops there.
  ], tint: ink-muted))
#v(8pt)
#note[#strong[Substitutable, not mandatory:] the authored text frontend, the artifact codec, the
  observation pipeline and the structural layer are each replaceable — a caller can supply its own
  graph, its own token source and its own persistence without going through the default workflow.
  #strong[Not implied by this figure:] parser-integrated context acquisition for contextual scanning
  (planned, not implemented), an editor-classification or semantic-predicate API, descendant query
  operators, or semantic values in core. The current lowering still rejects grammars needing
  provenance-preserving determinization and structurally nullable repeated operands.]
