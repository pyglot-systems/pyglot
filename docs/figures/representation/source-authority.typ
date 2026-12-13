#import "../techdoc-components.typ": *

// Editable concept figure over the canonical figure toolkit; adapted from a
// supplied research draft. Ownership boundaries: the description language owns
// its logical newline model, each target language owns its own lexical layout,
// and the editor coordinate map owns its protocol line policy — none of the
// three is a configuration of another.
#show: body => studio-page("Source authority · language ownership is not coordinate policy", body)
#provenance("conceptual", [Target-state organization of boundaries that exist in the implementation today: the shared logical-line model, the combined-source environment, the standalone recognition runtime, and the protocol text source map. The Rust front ends implement these boundaries; no self-hosted meta-parser is claimed.])
#claim[Logical newline interpretation is per-language ownership; editor coordinate projection is a third, independent policy.]
#grid(rows: (auto, auto), gutter: 6pt,
  pane("DESCRIPTION SOURCE", [Original description bytes, never normalized; every span refers to these bytes.]),
  pane("META-LANGUAGE SCANNER AND PARSER", [
    Logical newline tokens (the shared logical-line model: the Unicode newline set with CRLF coalesced) · lexical ownership · declaration identities.
  ]),
)
#v(0.5em)
#pane("SHARED ELABORATION AND GENERATION", [One resolved source snapshot: linkage solved once, plans generated from it.])
#v(0.5em)
#grid(columns: (1fr, 1fr), gutter: 10pt,
  pane("TARGET SCANNER", [The target language's own newline semantics: a target newline token is whatever the target's lexical description says it is.]),
  pane("TARGET PARSER", [The target language's own syntactic layout, expressed over terminal positions — not the meta-language's line model.]),
)
#v(0.5em)
#pane("EDITOR COORDINATE PROJECTION", [
  Original UTF-8 byte spans → protocol line/column coordinates. The protocol counts its own line separators — CR, LF, and CRLF — independent of both languages' newline token policy; LS, NEL and friends change columns, not protocol lines. Coordinates stay original-byte based so spans remain exact.
])
#note[A target newline token is not an editor line separator and an editor line is not a logical line of either description language; replacing one policy with another conflates distinct owners.]
