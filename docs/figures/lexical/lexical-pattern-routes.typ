#import "../techdoc-components.typ": *
#show: body => studio-page("Lexical patterns · shared recognition, separate policy", body)
#provenance("source", [Published core c4c600bc; revisit against the native component migration.])
#grid(columns:(1fr,1fr,1fr), gutter:10pt,
 pane("LITERAL", [#mono["if"]\ exact spelling]),
 pane("NATIVE REGULAR", [#mono[[a-z]+]\ structured expression]),
 pane("RAW REGEX", [#mono[/[a-z]+/]\ compatibility input]))
#align(center)[↓]
#pane("ONE COMBINED RECOGNIZER", [HIR per rule → combined Thompson NFA → anchored dense DFA (MatchKind::All). Literal rules participate in this construction too.])
#align(center)[↓]
#grid(columns:(1fr,1fr,1fr,1fr), gutter:8pt,
 pane("ENDPOINTS", [Accepting rule IDs]), pane("CONTEXT", [Participating rules]), pane("ARBITRATION", [Longest extent, then direct dominance]), pane("DISPOSITION", [Emit or skip]))
#note[Rule identity is not emitted-terminal identity. Source representations and execution representations need not be identical.]
