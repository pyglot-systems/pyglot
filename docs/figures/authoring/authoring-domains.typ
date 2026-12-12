#import "../techdoc-components.typ": *

#show: body => studio-page("Unified authored descriptions · distinct domains", body)
#provenance("conceptual", [Selected target architecture: optional sections/modifiers and separate units converge on common source AST/environment; not every piece is fully implemented.])
#v(0.5em)
#pane("AUTHORED DECLARATIONS", [Optional #mono[lexer] and #mono[parser] sections/modifiers, or separate units. Explicit domain hints constrain conservative dependency-based inference.])
#align(center)[↓]
#pane("COMMON SOURCE AST + RESOLVED ENVIRONMENT", [Resolve emitted terminals separately from lexical-rule identity; automatically link emitted terminals. Generic lexical groups/defaults; preserve occurrences, roles and source spans.])
#v(0.45em)
#grid(columns: (1fr, 1fr), gutter: 10pt,
  pane("LEXICAL DOMAIN", [#mono[fragment Digit = digit-class]\ #linebreak() #mono[VALUE = Digit+]\ #linebreak() Scalar-language rules compete in scanning; a rule emits a terminal or skips. Fragments are not emitted tokens.]),
  pane("PARSER DOMAIN", [#mono[Measurement = \@value VALUE ":" UNIT]\ #linebreak() Grammar symbols are emitted/external terminals or recursive component calls; roles bind grammar occurrences.]),
)
#v(0.45em)
#note[Regularity does not choose the domain: lexical declarations recognize Unicode-scalar sequences, while grammar expressions operate over terminal positions and calls. Inline lexical declarations, capture groups and elaborate escaping remain deferred.]
