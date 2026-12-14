#import "../techdoc-components.typ": *

#show: body => studio-page("Common component compiler · target architecture", body)
#provenance("conceptual", [Target proposal, not a fully shipped component position-compiler bridge or unified compiler pipeline.])
#v(0.5em)
#grid(columns: (1fr,), gutter: 6pt,
  pane("AUTHORED UNITS OR PROGRAMMATIC DEFINITIONS", [Optional #mono[lexer] and #mono[parser] sections; separate units remain valid. Preserve occurrences, source spans, roles and explicit domain hints.]),
  align(center)[↓],
  pane("COMMON SOURCE AST + RESOLVED ENVIRONMENT", [Automatic emitted-terminal linkage; lexical-rule identity remains distinct from emitted terminal identity. Conservative dependency-based inference; generic lexical groups and defaults.]),
  align(center)[↓],
  pane("RESOLVED REGULAR EXPRESSION ALGEBRA", [Terminal-position and Unicode-scalar-position domains stay distinct.]),
  align(center)[↓],
  grid(columns: (1fr, 1fr), gutter: 10pt,
    pane("LEXICAL FRAGMENTS", [Acyclic expansion over Unicode scalars; scanner arbitration, extent, dominance and skip.]),
    pane("GRAMMAR COMPONENTS", [Recursive grammar calls over terminal positions; parser execution and reductions.]),
  ),
)
#v(0.45em)
#note[Common source modeling does not imply identical physical storage or one execution loop. A full position-compiler bridge is not shipped. Inline lexical declarations, capture groups and elaborate escaping remain deferred. The companion stage view — where the two linkings each land, and what product each carries — is #mono[shared-component-stages.typ].]
