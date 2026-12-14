#import "../techdoc-components.typ": *

// Editable legacy-syntax counterexample over the documented combined-source
// contract; not a new syntax proposal. The `parser` line shown inside the raw
// regex is opaque pattern content at the lexer-source lexer, and the
// line-shaped section splitter really does header-split there.
#show: body => studio-page("Header ownership · a line-shaped header may belong to a lexeme", body)
#provenance("counterexample", [Hand-authored source shape over the documented legacy raw regex. Both columns are pinned natively: the lexer-source frontend tests pin the delimiter-owned extent that swallows every logical terminator; the syntax_environment tests pin the header-split consequence — including the width-scaled `DuplicateSection` span — for all eight terminators.])
#claim[A bare section-header spelling on a raw regex's continuation line is honored by the line-shaped splitter, and the actual header below it then fails as a duplicate.]
#grid(columns: (1.1fr, 1fr, 1fr), gutter: 10pt,
  pane("COMBINED SOURCE", [
    #table(columns: (1fr,), inset: (x: 0pt, y: 3pt), stroke: none)[
      #mono("lexer") \
      #mono("A = /a") \
      #text(fill: bad)[#mono("parser")] \
      #mono("b/") \
      #mono("parser") \
      #mono("axiom S") \
      #mono("S = A") \
    ]
  ]),
  pane("LINE SPLIT SEES", [
    #table(columns: (1fr,), inset: (x: 0pt, y: 3pt), stroke: none)[
      Section header \
      Rule line \
      #text(fill: bad)[Header honored] \
      Parser content \
      #text(fill: warn)[Duplicate → refused] \
      Parser declaration \
      Parser declaration \
    ]
  ]),
  pane("LEXEME OWNERSHIP SEES", [
    #table(columns: (1fr,), inset: (x: 0pt, y: 3pt), stroke: none)[
      Section header \
      #text(fill: accent)[Raw regex begins] \
      #text(fill: accent)[Inside the regex] \
      #text(fill: accent)[Raw regex ends] \
      #text(fill: ok)[Actual parser header] \
      Parser declaration \
      Parser declaration \
    ]
  ]),
)
#v(0.6em)
#pane("WHY THE COLUMNS DIVERGE", [
  The legacy raw regex is opaque: it reads from `/` to an unescaped `/`, and every logical line terminator inside it is pattern content, never a declaration boundary. The combined-source section splitter is deliberately line-shaped and inspects no lexeme ownership, so the inner `parser` line ends the lexer section and acts as the parser header; the real header below it fails `DuplicateSection` at its own word span, offset scaling with the terminator's encoded width. A multi-line raw regex is therefore not a supported combined-source form — native spellings cannot cross a line — and the migration off raw regex retires this shape; the splitter gains no lexer of its own.
])
#note[The reference model supplied with the design package (not a tracked artifact) isolates the same mechanism by consuming known opaque intervals; it is an independent boundary discriminator, not an oracle the implementation is wired against.]
