// The shipped generator-free text route: two independently versioned documents authored on the
// host, decoded and paired on a target that links no generator code.
#import "../techdoc-components.typ": *

#show: body => studio-page("Deployed text language · two documents, one pairing", width: 1040pt, body)
#provenance("source", [Every box names an item that exists in this build:
  #mono[TextLanguage::runtime_artifact_pair], #mono[GlobalScannerPlan::runtime_artifact_bytes], the
  #mono[PYGRUN] and #mono[PYGSAN] envelopes, #mono[ScannerArtifact::from_bytes],
  #mono[DeployedScanner], #mono[RuntimeLanguage::load] and #mono[recognize]. Executed by
  #mono[core/tests/scanner_artifact_deployment.rs] (generator-side differential) and
  #mono[core/tests/scanner_artifact_execution.rs] (no required feature — it runs in the
  generator-free build against hand-authored bytes).])
#claim[Scanner deployment is a shipped half: the host encodes what a scan consults, the target decodes
  it, pairs it with the plan by terminal name once, and recognizes text with the same executor.]
#v(6pt)

#let stage(label, body, tint: hair) = block(width: 100%, fill: panel, stroke: tint, radius: 5pt,
  inset: 10pt)[
    #text(size: 9pt, weight: "bold", fill: accent)[#label]
    #v(0.5em)
    #body
  ]
#let down(label) = align(center)[#text(fill: ink-muted, size: 10pt)[↓ #h(0.6em)
  #text(fill: ink-muted, size: 9pt)[#label]]]

#grid(columns: (1fr, 1fr), gutter: 14pt,
  pane("HOST · the generator feature is compiled in",
    stage("AUTHORED LANGUAGE", [
      #mono[TextLanguage::build] / #mono[build_with] validates the scanner once and links the parser
      plan. Nothing here ships: the grammar, the regular expressions and the automaton library state
      are what a #strong[builder] consults, not what a scan reads.
    ]),
    align(center)[#text(fill: ink-muted, size: 12pt)[↓]],
    stage("ENCODING · the pair of one compilation", [
      #mono[TextLanguage::runtime_artifact_pair] returns both documents from one compilation:
      #v(0.4em)
      #text(fill: accent)[#mono[PYGRUN]] recognition envelope — decoded as #mono[LoadedArtifact],
      with the diagnostic projection as its optional second section.
      #v(0.3em)
      #text(fill: accent)[#mono[PYGSAN]] scanner table — byte-class partition, per-state dead/accept
      flags, one dense row per state whose last column is end-of-input, the candidate rules of each
      accepting state, explicit dominance pairs, the emitted-terminal vocabulary and each rule's
      disposition. Canonical, so #mono[encode(decode(bytes)) == bytes].
    ], tint: accent),
    v(0.5em),
    note[Encoding is a generator capability. Decoding, validation and the walk are not: the table
      builder is feature-gated inside the runtime module, so that split is a fact of compilation.]
  ),
  pane("TARGET · GENERATOR-FREE BUILD",
    stage("DECODE AND ADMIT", [
      #mono[ScannerArtifact::from_bytes] re-checks canonicality and every domain, derives arbitration
      from candidates plus dominance, and refuses by name rather than reinterpreting: a tie is
      #mono[UnresolvedCompetition], a cyclic dominance relation #mono[ArbitrationCycle], a flag with
      no candidate group behind it #mono[EmptyAcceptanceGroup], an accepting start state
      #mono[EmptyLexemeAcceptance], any policy tag but the global one #mono[UnsupportedPolicy].
    ], tint: warn),
    down([the same #mono[ScannerArtifact] type the host builds]),
    stage("ONE TEXT LANGUAGE, PAIRED AT LOAD", [
      #mono[RuntimeLanguage::load(plan_bytes, scanner_bytes)] validates each document, then
      #mono[matches_parser_vocabulary] checks the only correspondence the two documents claim — emitted
      terminal #strong[names]. A terminal the plan can ask for and the table cannot emit is
      #mono[UnmatchedTerminals], never a silently skipped token.
    ], tint: ok),
    down("token source"),
    stage("RECOGNIZE TEXT", [
      #mono[recognize(text)] drives #mono[DeployedScanner], which implements the runtime's own
      #mono[RuntimeTokenSource] and commits its cursor only on #mono[bump], so the executor holds no
      view that distinguishes a deployed table from any other token source — and no text route
      requires a host-written tokenizer.
    ], tint: ok)))
#v(9pt)
#grid(columns: (1fr, 1fr), gutter: 14pt,
  pane("STAYS ON THE HOST, DELIBERATELY", [
    Regular-language construction and the global determinism proof; finite-context arbitration
    (#mono[ContextualScannerPlan], whose participating set is a per-request argument, so it has no
    table-only form) and any consumer-supplied scan predicate; and every diagnostic explanation that
    needs the authored source rather than the deployed tables.
  ]),
  pane("WHAT THIS IS NOT", [
    Two documents, not one bundle or container: the halves are produced by different semantic
    operations, are versioned and replaced independently, and share no identifier space — state ids,
    rule ids and terminal indexes are positions inside their own document. Not a third engine, and not
    a cached name-to-id map: the executor still resolves token names at each boundary, so the pairing
    guarantees coverage rather than speed.
  ]))
#v(6pt)
#note[A contextual deployment would arrive as a new section identity, the way the diagnostic
  projection's second version did, so a reader of this format refuses by name instead of misreading a
  weaker table as a familiar one. Shape and byte cost of a deployed table are reported by
  #mono[dispatch_shape_metrics --scanner-artifact], which runs in the generator-free build.]
