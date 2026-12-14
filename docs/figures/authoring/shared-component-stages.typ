// Where compilation is genuinely shared and where the two components keep their own
// semantics. Companion to common-component-pipeline.typ (source-AST and environment view)
// and to text-language-deployment.typ (the deployed half of the same route).
#import "../techdoc-components.typ": *

#show: body => studio-page("Shared compiler stages · one elaboration, two linkings", width: 1040pt, body)
#provenance("conceptual", [Hand-authored route view of the shared compilation stages. The regular
  linking drawn here is the shipped production route — resolved regular expressions through the
  combined Thompson NFA into the bounded anchored dense DFA. The scalar-predicate → UTF-8-byte
  scanner bridge is the test-only candidate route with the limits this registry records, not a
  stage of these products, so it is deliberately not drawn. The two lower boxes stay separate
  because no build merges them — the full component position-compiler bridge is not shipped, so
  this split is the current
  shape, not a target one.])
#claim[Compilation shares the stages whose algebra is common, and keeps the two linkings apart
  because they answer to different position domains.]
#v(6pt)

#let stage(label, body, tint: hair) = block(width: 100%, fill: panel, stroke: tint,
  radius: 5pt, inset: 10pt)[
    #text(size: 9pt, weight: "bold", fill: accent)[#label]
    #v(0.5em)
    #body
  ]
#let down() = align(center)[#text(fill: ink-muted, size: 12pt)[↓]]
#let branch() = grid(columns: (1fr, 1fr), gutter: 12pt,
  align(center)[#text(fill: ink-muted, size: 12pt)[↓]],
  align(center)[#text(fill: ink-muted, size: 12pt)[↓]])

#stage("AUTHORED TEXT UNITS OR PROGRAMMATIC DEFINITIONS", [
  One combined source or separate #mono[lexer] and #mono[parser] units through
  #mono[TextLanguage::build] / #mono[build_with], or a grammar graph built in code with the lexical
  rules supplied beside it. Either way the frontend retains authored occurrences, half-open source
  spans, authored roles and declared dominance — the evidence a rejection later names.
])
#down()
#stage("ELABORATION INTO THE RESOLVED SOURCE ENVIRONMENT", [
  References resolved against one environment; declarations cross-checked for duplicate sections and
  duplicate lexical declarations before anything is compiled. Lexical-rule identity stays distinct
  from emitted-terminal identity here, so two rules emitting one terminal remain two rules.
])
#down()
#stage("FINITE COMPONENT CONSTRUCTION", [
  Regular-language algebra over Unicode scalar positions, shared by both linkings: alternation,
  sequence, repetition, counted runs charged at their own copy cost, and the component evidence that
  ties a generated position back to the authored relation that produced it.
])
#branch()
#grid(columns: (1fr, 1fr), gutter: 12pt,
  stage("REGULAR LINKING → SCANNER PRODUCT", [
    Scalar alphabet; resolved expressions compile through the combined Thompson NFA into the
    bounded anchored dense DFA; determinization, explicit dominance arbitration, skip and extent semantics.
    #v(0.4em)
    #text(fill: ok)[Shipped product:] #mono[GlobalScannerPlan], then a #mono[PYGSAN] document a
    generator-free host can walk.
  ], tint: ok),
  stage("RECURSIVE LINKING → PARSER PRODUCT", [
    Terminal positions, recursive per-rule machine networks with the authored repetition kept as a
    loop, then the canonical ELR(1) pilot and its conflict classification.
    #v(0.4em)
    #text(fill: ok)[Shipped product:] #mono[ParserPlan], then a #mono[PYGRUN] document with the
    optional diagnostic sidecar.
  ], tint: ok))
#v(8pt)
#note[Sharing stages does not mean one representation or one execution loop: the lexical component
  answers to scalar positions and byte routing, the grammar component to terminal positions and
  reductions, and neither is expressible in the other's coordinates. Both linkings refuse before
  producing a product — a scanner whose candidates tie, or a grammar needing provenance-preserving
  determinization — rather than shipping a weakened table. This figure is the pipeline view;
  #mono[common-component-pipeline.typ] owns the common-source-AST and environment view of the same
  route, including what the two units may and may not share.]
