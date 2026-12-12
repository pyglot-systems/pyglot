#import "../techdoc-components.typ": *
#show: body => studio-page("Evidence coverage · agreement is not completeness", body)
#provenance("counterexample", [Synthetic support relation; independent of exact API field names.])
#claim[Two agreeing pointers do not establish attribution for the third supporting edge.]
#grid(columns:(1.3fr,1fr), gutter:12pt,
 pane("SUPPORT FOR ONE CANDIDATE AND ATOM", [
   #table(columns:(1fr,1fr,1fr), inset:8pt, stroke:hair,
     [Edge], [Live support], [Authored pointer], [2], [yes], [P], [5], [yes], [P], [7], [yes], [#text(fill:warn)[missing]])]),
 pane("TWO INDEPENDENT QUESTIONS", [#text(size:20pt, weight:"bold", fill:warn)[2 / 3] covered.
   #v(0.3em)
   Present pointers agree on P. Neither agreement nor coverage alone establishes exact unique authored attribution.]))
#v(0.5em)
#pane("WHAT A CONSUMER MAY SAY", [The atom is admitted by the failing row. Available authored evidence points to P, with incomplete coverage. No evidence must not remove the atom.])
#note[Physical EOF has no authored terminal edge. A terminal spelled EOF is a different atom.]
