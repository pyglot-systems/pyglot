// How the documentation site is assembled and gated. The script is the owner of its own modes;
// this figure shows the pipeline it runs and the properties a failing build reports.
#import "../techdoc-components.typ": *

#show: body => studio-page("Documentation pipeline · assemble, verify, never publish", width: 1040pt, body)
#provenance("source", [Every box names a stage of #mono[scripts/docs/build-docs-site.sh] as it exists
  in this checkout, together with the owner it reads: the maintained Markdown, the rustdoc comments,
  #mono[docs/figures/figures.tsv] and #mono[docs/figures/scripts/build-typst-figures.sh]. Assembled
  locally and verified by the link check; nothing in this pipeline publishes or deploys, and publishing
  is a maintainer operation outside it.])
#claim[The site is assembled from owners that already hold the content, so a documentation build fails
  on drift — an unwarned rustdoc warning, a dangling anchor, a missing rendered figure — instead of
  quietly publishing a second copy of the prose.]
#v(6pt)

#let stage(label, body, tint: hair) = block(width: 100%, fill: panel, stroke: tint, radius: 5pt,
  inset: 10pt)[
    #text(size: 9pt, weight: "bold", fill: accent)[#label]
    #v(0.5em)
    #body
  ]
#let down() = align(center)[#text(fill: ink-muted, size: 12pt)[↓]]

#grid(columns: (1fr, 1fr, 1fr), gutter: 12pt,
  stage("AUTHORED OWNERS · nothing authored here", [
    #mono[README.md], #mono[ARCHITECTURE.md], #mono[FEATURES.md], #mono[BENCHMARKS.md] — the guides and
    the measurement record; the Markdown under #mono[docs/] for the index and tutorials; the
    deployment examples' own
    READMEs; rustdoc in #mono[core/src]; Typst sources plus the figure registry.
  ], tint: accent),
  stage("STAGE AT REPOSITORY DEPTH", [
    Each maintained Markdown is copied into #mono[guide/] at the same relative depth it has in the
    repository, so relative links resolve without rewriting and no parallel documentation structure
    exists. A linked repository file the staged view does not maintain — a cited implementation source,
    a license, the toolchain pin, the figure registry — is mirrored under #mono[\_referenced/], which is
    unmistakably not canonical prose.
  ]),
  stage("API REFERENCE · BOTH DOCUMENTED MODES", [
    #mono[cargo doc -p pyglot --no-deps] with #mono[RUSTDOCFLAGS='-D warnings'], then the same under
    #mono[--no-default-features]: the documented API and the generator-free projection land as
    #mono[api/] and #mono[runtime-api/]. A rustdoc warning fails the build rather than shipping a
    broken intra-doc link.
  ]))
#down()
#grid(columns: (1fr, 1fr), gutter: 12pt,
  stage("FIGURES · the registry decides", [
    The site calls #mono[docs/figures/scripts/build-typst-figures.sh], so it shows exactly what the
    figure gate renders: outputs stay in the ignored #mono[target/typst] tree, the manifest's artifacts
    are copied to #mono[assets/figures], every source to #mono[assets/figure-sources], and prose links
    to a registered #mono[.typ] are rewritten to its rendered asset — derived from
    #mono[figures.tsv], never from per-document knowledge.
    #v(0.4em)
    #text(fill: warn)[#mono[--skip-figures]] links the #mono[.typ] sources instead, which is what CI
    uses: the pinned #mono[typst 0.15.1] and the Fletcher package cache are not provisioned there, and
    the figure gate stays #mono[docs/figures/scripts/check-typst-figures.sh].
  ], tint: warn),
  stage("PRESENTATION · optional", [
    mdbook, when installed, changes the presentation layer and nothing else: its spine is generated
    from the pages already staged and neither #mono[book.toml] nor #mono[SUMMARY.md] is tracked. The
    raw staged guide stays navigable when the book build is skipped, and #mono[--skip-mdbook] forces
    that route. A generated landing page indexes the owners rather than a hand-maintained copy.
  ]))
#down()
#stage("LINK CHECK · the gate", [
  Every staged link must resolve to something the site actually carries, a heading anchor must exist
  in the file it names, and a figure reference whose rendered asset was expected must be present — each
  failure is reported as #mono[staged file -> target] and fails the build. External and same-page
  references are collected, not fetched. A broken generated link is evidence the tracked sources
  disagree, so the fix goes to the owner, never to the staged copy.
], tint: ok)
#v(8pt)
#note[Output is a local build product under the ignored #mono[target/docs-site] (or a directory given
  explicitly); the script refuses to stage into the tracked source tree and never publishes. Tracked
  prose keeps referencing editable #mono[.typ] sources — rendered assets exist only in the staged site,
  per the source-only figure policy — and the hosted-figure retention question stays open until the
  publication model is settled.]
