#import "../techdoc-components.typ": *

#show: body => studio-page("Shared BFS · exact logical budget", body)
#provenance("conceptual", [Algorithm/formula integrated in Rust and differential checked against the prior product BFS; finite Python graph comparisons are not DFA or UTF-8 proof.])
#v(0.5em)
#claim[One mask-independent physical DFA traversal can preserve context-major logical budget refusal.]
#pane("EXAMPLE", [#mono[C=3 contexts; s=4 discovered states; m=2 new states; L=15 logical-pair budget]])
#v(0.4em)
$ k = L - s C = 15 - 4 dot 3 = 3 $
$ "refuse context" = floor(k / m) = floor(3 / 2) = 1 $
#grid(columns: (1fr, 1fr, 1fr), gutter: 8pt,
  pane("CONTEXT 0", [2 pairs allowed]), pane("CONTEXT 1", [1 pair, then refuse],), pane("CONTEXT 2", [not reached]),
)
#v(0.4em)
#pane("RULE", [Refuse context #mono[floor(k/m)] iff #mono[m positive and k below m*C]. Check each complete current layer for conflicts before expanding. Here #mono[k=3], so context 0 discovers two pairs and context 1 discovers one before refusal.])
#v(0.4em)
#note[Assumes the existing context-major FIFO expansion contract and contiguous ordered IDs. Rust implementation was differential checked against old product BFS; 59,938 Python comparisons are finite-graph evidence, not proof for every DFA or UTF-8 case.]
