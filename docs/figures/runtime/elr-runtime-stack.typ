#import "../techdoc-components.typ": *

#show: body => studio-page("Nullable-cycle guard · execution-stack snapshots", body)
#provenance("source", [Describes the shipped guard of the standalone recognition runtime: configuration snapshots, chained-digest bucketing confirmed by exact frame equality, and the production snapshot policy. Public API names only; no timing claims.])
#v(0.6em)
#claim[A repeat of a recorded configuration is a nullable-reduction cycle, not progress: the digest buckets, exact frame equality decides.]
#grid(columns: (1fr, 1fr), gutter: 12pt,
  pane("FRAME AND CANDIDATE", [
    #mono[Frame: state + Arc<[Candidate]> + cached hash]
    #mono[Candidate: (node, rho, origin)]
    #v(0.4em)
    #text(fill: warn)[Static state is only the envelope: rho controls reduction eligibility, and origin names the caller stack frame a reduction must restore.]
    Exact dynamic identity is the physical node, rho and origin together. Candidate payloads are immutable and shared; the stack mutates only by push and truncate, never in place.
  ]),
  pane("CONFIGURATION AND DIGEST", [
    #mono[configuration = (lookahead atom, frame stack)]
    #mono[stack → chain digest → bucket → exact equality]
    #v(0.4em)
    The chained digest makes bucketing O(1) instead of O(stack depth) per comparison. A bucket hit is confirmed with exact frame equality: a digest can accelerate the cycle check and can never decide semantic equality by itself, so two stacks that share length and digest are not conflated.
  ]),
)
#v(0.6em)
#pane("PRODUCTION SNAPSHOT POLICY", [
  A snapshot is recorded only before a step that cannot consume input. A successful real shift clears the guard table, and the fresh-lookahead branch clears it again, so a snapshot taken on a shift step is discarded within that same step; reductions, accept attempts and failures keep snapshots unconditionally. Only a real shift may skip a snapshot: an EOF or unknown-terminal column can carry a shift-range code the executor does not take as a shift, and skipping there would drop evidence the cycle check needs. A cycle entered after a consuming shift is still detected, because the window is fresh at that point and the following non-consuming steps re-populate it.
  #v(0.4em)
  #mono[repeat of a recorded configuration → ParseErrorKind::NullableReductionCycle]
])
#v(0.5em)
#note[Snapshot-representation variants (persistent arena, hash-consed IDs) were evaluated, measured neutral-to-slower at equivalent boundaries, and retired with their benchmark harnesses; the production guard keeps exact vector frame snapshots. Diagnostic counters are physical-operation counts, never timings.]