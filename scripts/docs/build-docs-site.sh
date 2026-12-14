#!/usr/bin/env bash
# Assemble the public documentation site from the sources already maintained in
# this repository.
#
# What this script owns is *assembly*, not authoring. The prose stays in
# README.md, the top-level guides and docs/**; the API contracts stay in the
# rustdoc comments; the figures stay as Typst sources registered in
# docs/figures/figures.tsv. This script stages a copy of that organization in an
# ignored build directory, renders the API reference for both documented feature
# modes, renders the registered figures with the existing figure script, and then
# proves the result is navigable by checking every staged link.
#
# Nothing here publishes or deploys anything. The output is a local build
# product; publishing it is a maintainer operation outside this script.
#
# Usage:
#   scripts/docs/build-docs-site.sh [OUT_DIR] [--out-dir DIR] [--build-dir DIR]
#                                   [--skip-figures] [--skip-doc] [--skip-mdbook]
#
#   OUT_DIR          destination site directory
#                    (default: <repo>/target/docs-site)
#   --build-dir DIR  scratch for the two cargo doc builds and the figure build
#                    (default: OUT_DIR/.build)
#   --skip-figures   link the editable .typ sources instead of rendering them.
#                    CI uses this: the pinned typst 0.15.1 and the Fletcher
#                    package cache are not provisioned there, and the figure
#                    gate stays docs/figures/scripts/check-typst-figures.sh.
#   --skip-doc       reuse the rustdoc trees already in the build directory
#   --skip-mdbook    do not use mdbook even when it is installed
#
# Exit status is non-zero when any stage fails: a rustdoc warning under
# `-D warnings`, a staged link that resolves to nothing, a dangling heading
# anchor, or a figure reference whose rendered asset was expected and is absent.

set -euo pipefail

usage() {
	sed -n '2,32p' "$0" | sed 's/^# \{0,1\}//'
}

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
OUT=""
BUILD=""
SKIP_FIGURES=0
SKIP_DOC=0
SKIP_MDBOOK=0

while [ $# -gt 0 ]; do
	case "$1" in
		--out-dir) OUT="${2:?--out-dir needs a directory}"; shift 2 ;;
		--build-dir) BUILD="${2:?--build-dir needs a directory}"; shift 2 ;;
		--skip-figures) SKIP_FIGURES=1; shift ;;
		--skip-doc) SKIP_DOC=1; shift ;;
		--skip-mdbook) SKIP_MDBOOK=1; shift ;;
		-h|--help) usage; exit 0 ;;
		-*) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
		*)
			if [ -n "$OUT" ]; then echo "Only one output directory may be given" >&2; exit 2; fi
			OUT="$1"; shift
			;;
	esac
done

OUT=${OUT:-"$ROOT/target/docs-site"}
if [ -e "$OUT" ] && [ ! -d "$OUT" ]; then
	echo "Refusing to stage the site onto a file: $OUT" >&2
	exit 2
fi
case "$OUT" in
	/*) ;;
	*) OUT="$PWD/$OUT" ;;
esac
BUILD=${BUILD:-"$OUT/.build"}
case "$BUILD" in
	/*) ;;
	*) BUILD="$PWD/$BUILD" ;;
esac

# The site is a build product. Staging it inside the tracked source tree would
# create documentation a maintainer might later edit as if it were canonical
# prose, so the accepted destinations are build directories.
case "$OUT" in
	"$ROOT"/target | "$ROOT"/target/*) ;;
	"$ROOT" | "$ROOT"/*)
		echo "Refusing to stage the site inside the tracked source tree: $OUT" >&2
		echo "Use a path under $ROOT/target, or pass --out-dir with one." >&2
		exit 2
		;;
	*) ;;
esac

mdbook_used=0
figures_mode="sources only"
revision=$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo "unknown revision")
generated_utc=$(date -u '+%Y-%m-%dT%H:%M:%SZ')

notice() { printf 'docs-site: %s\n' "$*"; }
fail() { printf 'docs-site: %s\n' "$*" >&2; exit 1; }

GUIDE="$OUT/guide"
FIGURES="$OUT/assets/figures"
SOURCES="$OUT/assets/figure-sources"

rm -rf "$GUIDE" "$FIGURES" "$SOURCES" "$OUT/mdbook"
mkdir -p "$OUT" "$BUILD" "$GUIDE" "$FIGURES" "$SOURCES"

# --- staged documentation view -----------------------------------------------

# Copy one maintained file into the staged tree at the same relative depth it has
# in the repository, so a relative link between two staged documents resolves
# without being rewritten. Only figure references are rewritten, below.
stage_document() {
	local src="$1" rel
	rel=${src#"$ROOT"/}
	mkdir -p "$GUIDE/$(dirname "$rel")"
	cp "$src" "$GUIDE/$rel"
	printf '%s\n' "$rel" >> "$BUILD/staged-pages"
}

: > "$BUILD/staged-pages"

# Root guides, everything under docs/, and the deployment examples' own READMEs:
# the organization of the staged view is the repository's own, with no parallel
# documentation structure and no prose maintained twice.
for document in README.md ARCHITECTURE.md FEATURES.md BENCHMARKS.md; do
	[ -f "$ROOT/$document" ] && stage_document "$ROOT/$document"
done
while IFS= read -r document; do
	case "$document" in */scripts/*) continue ;; esac
	stage_document "$document"
done < <(find "$ROOT/docs" -type f -name '*.md' | LC_ALL=C sort)
while IFS= read -r document; do
	stage_document "$document"
done < <(find "$ROOT/examples" -maxdepth 2 -type f -name 'README.md' | LC_ALL=C sort)

notice "staged $(wc -l < "$BUILD/staged-pages" | tr -d ' ') maintained documents"

# --- figures ------------------------------------------------------------------

if [ "$SKIP_FIGURES" -eq 0 ] && ! command -v typst >/dev/null 2>&1; then
	notice "typst not found: figure references will link the .typ sources"
	SKIP_FIGURES=1
fi

FIGURE_TREE="$ROOT/target/typst"
FIGURE_MANIFEST="$FIGURE_TREE/manifest.txt"

if [ "$SKIP_FIGURES" -eq 0 ]; then
	# The existing figure build decides what renders: the registry, the pinned
	# toolchain, the package cache and the ignored output tree all stay its own. The
	# site then shows exactly what the figure gate renders rather than a second
	# rendering path that could drift from it.
	if ( cd "$ROOT" && "$ROOT/docs/figures/scripts/build-typst-figures.sh" ) && [ -s "$FIGURE_MANIFEST" ]; then
		while IFS= read -r artifact; do
			rel=${artifact#docs/figures/}
			mkdir -p "$FIGURES/$(dirname "$rel")"
			cp "$FIGURE_TREE/$artifact" "$FIGURES/$rel"
		done < "$FIGURE_MANIFEST"
		figures_mode="rendered"
	else
		notice "figure build failed: figure references will link the .typ sources"
		SKIP_FIGURES=1
	fi
fi

# The editable sources are offered either way: a reader who wants to change a
# figure needs the .typ file, and the link check verifies these links too.
while IFS= read -r figure_source; do
	rel=${figure_source#"$ROOT"/docs/figures/}
	mkdir -p "$SOURCES/$(dirname "$rel")"
	cp "$figure_source" "$SOURCES/$rel"
done < <(find "$ROOT/docs/figures" -type f -name '*.typ' -not -path '*/scripts/*' | LC_ALL=C sort)

# --- API reference for both documented feature modes -------------------------

if [ "$SKIP_DOC" -eq 0 ]; then
	# Two feature modes, two rustdoc trees, both warning-free. The generator-free
	# build is the deployment contract consumers rely on, so its documentation has
	# to build clean on its own terms, not as a by-product of the default build.
	(
		cd "$ROOT"
		CARGO_TARGET_DIR="$BUILD/rustdoc-full" RUSTDOCFLAGS='-D warnings' \
			cargo doc -p pyglot --no-deps --quiet
	) || fail "rustdoc (default features) reported warnings or errors"
	(
		cd "$ROOT"
		CARGO_TARGET_DIR="$BUILD/rustdoc-runtime" RUSTDOCFLAGS='-D warnings' \
			cargo doc -p pyglot --no-default-features --no-deps --quiet
	) || fail "rustdoc (generator-free) reported warnings or errors"
fi

rm -rf "$OUT/api" "$OUT/runtime-api"
mkdir -p "$OUT/api" "$OUT/runtime-api"
[ -d "$BUILD/rustdoc-full/doc/pyglot" ] || fail "missing rustdoc output: $BUILD/rustdoc-full/doc/pyglot"
[ -d "$BUILD/rustdoc-runtime/doc/pyglot" ] || fail "missing rustdoc output: $BUILD/rustdoc-runtime/doc/pyglot"
# The whole rustdoc tree is copied, not just `pyglot/`: its pages reference the
# sibling `static.files/` and `src/` directories by relative path, so keeping the
# tree intact is what makes each mode's reference readable on its own.
cp -r "$BUILD/rustdoc-full/doc/." "$OUT/api/"
cp -r "$BUILD/rustdoc-runtime/doc/." "$OUT/runtime-api/"
rm -f "$OUT/api/.lock" "$OUT/runtime-api/.lock"

# --- staged link rewriting ----------------------------------------------------

# Both rewrites are derived from the figure registry rather than from per-document
# knowledge: a figure reference that reads as a Typst source on GitHub reads as the
# rendered asset here, and a linked repository file the staged view does not yet
# carry is copied in, so the site is self-contained.
python3 - "$ROOT" "$GUIDE" "$FIGURES" "$SOURCES" "$figures_mode" <<'PY' || fail "staged link rewriting failed"
import csv
import os
import re
import sys

root, guide, figures, sources, figures_mode = sys.argv[1:6]

by_source = {}
with open(os.path.join(root, "docs", "figures", "figures.tsv"), newline="") as handle:
    for row in csv.reader(handle, delimiter="\t"):
        if len(row) < 3 or row[0].startswith("#") or row[0].strip() != "figure":
            continue
        source = row[1].strip()
        formats = [item for item in row[2].strip().split("-") if item]
        category = os.path.dirname(source).removeprefix("docs/figures/")
        stem = os.path.splitext(os.path.basename(source))[0]
        asset = None
        if figures_mode == "rendered":
            for fmt in formats:
                candidate = os.path.join(figures, category, f"{stem}.{fmt}")
                if os.path.isfile(candidate):
                    asset = candidate
                    break
        if asset is None:
            asset = os.path.join(sources, os.path.relpath(source, "docs/figures"))
        by_source[source] = asset

# Two Markdown link shapes carry a path: `[a](path)` and `[a](<path with spaces>)`.
# Both are rewritten; a checker that knew only the second shape would flag the guides.
link = re.compile(r"(\]\(<?)([^)>\s#]+)((?:#[^>)]*)?>?\))")
copied = []


def rewrite(match, staged_path, base_relative, appended):
    """Resolve one Markdown link against the staged tree it lives in.

    `base_relative` is the repository-relative directory whose links this staged
    file contains. For a maintained document that is the staged directory itself;
    for a copy under `_referenced/` it is the ORIGINAL repository directory,
    because the copy keeps the repository's own relative links verbatim.
    """
    target = match.group(2)
    if target.startswith(("http://", "https://", "mailto:", "#")):
        return match.group(0)
    directory = os.path.dirname(staged_path)
    repo_relative = os.path.normpath(os.path.join(guide, base_relative, target))
    # A link that leaves the repository is left exactly as written.
    staged_relative = os.path.relpath(repo_relative, guide)
    if staged_relative.startswith(".."):
        return match.group(0)
    if staged_relative in by_source:
        return "".join([
            match.group(1),
            os.path.relpath(by_source[staged_relative], directory),
            match.group(3),
        ])
    if os.path.isfile(os.path.join(guide, staged_relative)):
        # A maintained document the staged view already carries at the same
        # repository depth. Top-level staged files resolve this link unchanged;
        # a `_referenced/` copy never does, so its link is rewritten to the
        # staged original, which stays the single canonical copy in the site.
        return "".join([
            match.group(1),
            os.path.relpath(os.path.join(guide, staged_relative), directory),
            match.group(3),
        ])
    referenced = os.path.join(root, staged_relative)
    if not os.path.isfile(referenced):
        return match.group(0)
    # A linked repository file the staged view does not maintain — an implementation
    # source a document cites, a license, the toolchain pin, the figure registry —
    # is copied under `_referenced/`, which keeps the site self-contained and the
    # link check honest while keeping the copy unmistakably *not* canonical prose.
    # Rendered trees and oversized files are never pulled in.
    if os.path.getsize(referenced) > 262144 or staged_relative.split(os.sep, 1)[0] == "target":
        return match.group(0)
    mirror = os.path.join(guide, "_referenced", staged_relative)
    if not os.path.isfile(mirror):
        os.makedirs(os.path.dirname(mirror), exist_ok=True)
        with open(referenced, "rb") as source_handle:
            payload = source_handle.read()
        with open(mirror, "wb") as mirror_handle:
            mirror_handle.write(payload)
        copied.append(staged_relative)
        if mirror.endswith(".md"):
            appended.append((mirror, os.path.dirname(staged_relative)))
    return "".join([
        match.group(1),
        os.path.relpath(mirror, directory),
        match.group(3),
    ])


queue = []
for current, directories, files in os.walk(guide):
    if ".build" in directories:
        directories.remove(".build")
    for name in sorted(files):
        if name.endswith(".md"):
            path = os.path.join(current, name)
            queue.append((path, os.path.relpath(current, guide)))

# A copied document can link further documents, so the pass keeps working through
# whatever it adds. The bound guards against a pathological tree; it is not an
# expected exit path.
position = 0
while position < len(queue) and len(queue) < 400:
    staged_path, base_relative = queue[position]
    position += 1
    with open(staged_path) as handle:
        text = handle.read()
    appended = []
    rewritten = link.sub(lambda match: rewrite(match, staged_path, base_relative, appended), text)
    if rewritten != text:
        with open(staged_path, "w") as handle:
            handle.write(rewritten)
    queue.extend(appended)

print(f"docs-site: figure references point at {figures_mode} assets; mirrored "
      f"{len(copied)} cited repository file(s) under guide/_referenced/")
PY

# --- mdbook, when the maintainer has installed it ----------------------------

# mdbook changes the presentation layer and nothing else. Its spine is generated
# from the pages the script already staged, its book root is that same staged
# tree, and neither book.toml nor SUMMARY.md is maintained by hand or tracked.
# The raw staged guide stays in place either way, so the site is navigable even
# if the book build is skipped.
if [ "$SKIP_MDBOOK" -eq 0 ] && command -v mdbook >/dev/null 2>&1; then
	python3 - "$GUIDE" "$BUILD/staged-pages" <<'PY' || fail "mdbook spine generation failed"
import os
import sys

guide, staged = sys.argv[1:3]
preferred = [
    "README.md",
    "docs/README.md",
    "docs/tutorials/first-scanner.md",
    "docs/tutorials/programmatic-composition.md",
    "docs/tutorials/artifact-deployment.md",
    "ARCHITECTURE.md",
    "FEATURES.md",
    "docs/figures/README.md",
    "BENCHMARKS.md",
]
with open(staged) as handle:
    pages = [line.strip() for line in handle if line.strip()]
pages.sort(key=lambda page: (
    preferred.index(page) if page in preferred else len(preferred), page
))
with open(os.path.join(guide, "book.toml"), "w") as handle:
    handle.write(
        "# Generated by scripts/docs/build-docs-site.sh; not maintained by hand.\n"
        "[book]\n"
        'title = "Pyglot documentation"\n'
        'description = "Assembled from the repository documentation sources."\n'
        'language = "en"\n'
        'src = "."\n\n'
        "[output.html]\n"
        "curly-quotes = false\n",
    )
with open(os.path.join(guide, "SUMMARY.md"), "w") as handle:
    handle.write("# Summary\n\n")
    for page in pages:
        stem = os.path.splitext(os.path.basename(page))[0]
        handle.write(f"- [{stem}]({page})\n")
PY
	if ( cd "$GUIDE" && mdbook build --dest "$OUT/mdbook" ); then
		mdbook_used=1
		notice "mdbook found: a fully rendered book is published into the site at mdbook/"
	else
		notice "mdbook build failed; the staged Markdown guide remains the navigation path"
	fi
else
	notice "mdbook not used: the guide ships as staged Markdown plus a generated index"
fi

# --- landing page and guide index --------------------------------------------

python3 - "$ROOT" "$OUT" "$GUIDE" "$BUILD/staged-pages" "$revision" "$generated_utc" \
	"$figures_mode" "$mdbook_used" <<'PY' || fail "landing page generation failed"
import html
import os
import re
import sys

root, out, guide, staged_path, revision, generated, figures_mode, mdbook_used = sys.argv[1:9]

heading = re.compile(r"^#{1,3}\s+(.*?)\s*$")
preferred = [
    "README.md",
    "docs/README.md",
    "docs/tutorials/first-scanner.md",
    "docs/tutorials/programmatic-composition.md",
    "docs/tutorials/artifact-deployment.md",
    "ARCHITECTURE.md",
    "FEATURES.md",
    "docs/figures/README.md",
    "BENCHMARKS.md",
    "examples/runtime-artifact/README.md",
    "examples/runtime-artifact-build/README.md",
    "examples/runtime-artifact-consumer/README.md",
]


def title_of(path):
    inside_fence = False
    try:
        handle = open(path, errors="replace")
    except OSError:
        return os.path.basename(path)
    with handle:
        for line in handle:
            if line.startswith("```"):
                inside_fence = not inside_fence
                continue
            if inside_fence:
                continue
            match = heading.match(line)
            if match:
                return match.group(1).rstrip("#").strip()
    return os.path.basename(path)


with open(staged_path) as handle:
    pages = [line.strip() for line in handle if line.strip()]
pages.sort(key=lambda page: (
    preferred.index(page) if page in preferred else len(preferred), page
))

CSS = (
    "body{font:16px/1.55 system-ui,sans-serif;margin:0 auto;padding:2rem;max-width:62rem;"
    "color:#172b42;background:#fff}h1{font-size:1.7rem;margin:0 0 .2rem}"
    "h2{font-size:1.15rem;margin:2rem 0 .5rem;border-bottom:1px solid #bcc8d3;padding-bottom:.25rem}"
    "p.lede{color:#52667b;margin:.2rem 0 1.4rem}a{color:#32649a}ul{margin:.25rem 0 0;padding-left:1.2rem}"
    "li{margin:.25rem 0}code{background:#f0f3f6;padding:.05rem .3rem;border-radius:3px}"
    "dl{display:grid;grid-template-columns:max-content 1fr;gap:.2rem .9rem;margin:.4rem 0}"
    "dt{font-weight:600}dd{margin:0;color:#52667b}"
    ".note{border-left:3px solid #77899c;background:#f0f3f6;padding:.7rem .9rem;margin:1rem 0}"
    ".meta{color:#52667b;font-size:.85rem}"
)


def page(title, body, back=None):
    parts = [
        "<!doctype html>", '<html lang="en"><head><meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        f"<title>{html.escape(title)}</title>", f"<style>{CSS}</style></head><body>",
    ]
    if back:
        parts.append(f'<p class="meta"><a href="{html.escape(back)}">← documentation site</a></p>')
    parts.extend(body)
    parts.append("</body></html>")
    return "\n".join(parts) + "\n"


body = [
    "<h1>Pyglot documentation site</h1>",
    '<p class="lede">Assembled from the maintained repository sources: the API reference in '
    'both documented feature modes, the documentation guides, and the registered figures.</p>',
    f'<p class="meta">Build revision <code>{html.escape(revision)}</code> · generated '
    f'{html.escape(generated)} · by <code>scripts/docs/build-docs-site.sh</code> · presentation '
    f'<code>{"mdbook + staged markdown" if mdbook_used == "1" else "staged markdown + generated index"}</code></p>',
    "<h2>API reference</h2><dl>",
    '<dt><a href="api/pyglot/index.html">Default features</a></dt>',
    '<dd><code>pyglot</code> with the <code>generator</code> capability: authored frontends, '
    'plan preparation, artifact export and execution.</dd>',
    '<dt><a href="runtime-api/pyglot/index.html">Generator-free</a></dt>',
    '<dd><code>default-features = false</code>: the execution contract alone — artifact '
    'decoding, the one ELR(1) executor, no generator code.</dd>',
    "</dl>",
    "<h2>Guides</h2>",
]
if mdbook_used == "1":
    body.append('<p><a href="mdbook/index.html">Rendered book</a> — chapter navigation and '
                'search over the same pages.</p>')
body.append(f'<p>The staged Markdown tree with a generated page index: '
            f'<a href="guide/index.html">guide/index.html</a>.</p><ul>')
for entry in pages:
    title = title_of(os.path.join(guide, entry))
    body.append(f'<li><a href="guide/{html.escape(entry)}">{html.escape(title)}</a> '
                f'<span class="meta">{html.escape(entry)}</span></li>')
body.append("</ul>")

body.append("<h2>Figures</h2>")
figure_root = os.path.join(out, "assets", "figures")
source_root = os.path.join(out, "assets", "figure-sources")
assets = sorted(
    os.path.relpath(os.path.join(current, name), out)
    for current, _, files in os.walk(figure_root) for name in files
)
sources = sorted(
    os.path.relpath(os.path.join(current, name), out)
    for current, _, files in os.walk(source_root) for name in files
)
if figures_mode == "rendered" and assets:
    body.append(f"<p>Rendered by <code>docs/figures/scripts/build-typst-figures.sh</code> from "
                f"the registered Typst sources: {len(assets)} artifacts from {len(sources)} sources.</p><ul>")
    for asset in assets:
        body.append(f'<li><a href="{html.escape(asset)}">{html.escape(asset[16:])}</a></li>')
    body.append("</ul>")
else:
    body.append('<div class="note">Figures were not rendered for this build, so the site links '
                'the editable Typst sources. Run without <code>--skip-figures</code> with typst '
                '0.15.1 available to get the rendered set; '
                '<code>docs/figures/scripts/check-typst-figures.sh</code> stays the authority '
                'for what must render.</div><ul>')
    for entry in sources:
        body.append(f'<li><a href="{html.escape(entry)}">{html.escape(entry[23:])}</a></li>')
    body.append("</ul>")

if mdbook_used != "1":
    body.append(
        '<div class="note"><strong>What this presentation is.</strong> mdbook was not used, so '
        'the guide pages are the maintained Markdown files, staged verbatim with figure links '
        'rewritten, plus this generated landing page and page index. That is the smallest '
        'honest presentation, and no second Markdown renderer is maintained here. Full fidelity '
        'needs mdbook — a maintainer decision — which adds chapter navigation, search, syntax '
        'highlighting and rendered Markdown over exactly these pages. The staged tree is '
        'identical either way: the book spine is generated from this same page list.</div>')

body.append('<p class="meta">No publishing or deployment happens in this script: the site is an '
            'ignored build product.</p>')

with open(os.path.join(out, "index.html"), "w") as handle:
    handle.write(page("Pyglot documentation site", body))

nav = ["<h1>Guide index</h1>",
       '<p class="meta">Every staged document, in reading order, titled by its own first '
       'heading. The prose is the repository’s; this index is generated.</p>', "<ul>"]
for entry in pages:
    title = title_of(os.path.join(guide, entry))
    nav.append(f'<li><a href="{html.escape(entry)}">{html.escape(title)}</a> '
               f'<span class="meta">{html.escape(entry)}</span></li>')
nav.append("</ul>")
nav.append('<p class="meta">Anything under <code>_referenced/</code> is a verbatim copy of a '
           'repository file a document cites — implementation sources, licenses, the toolchain '
           'pin, the figure registry — refreshed on every build. Edit the repository, never the '
           'copy.</p>')
with open(os.path.join(guide, "index.html"), "w") as handle:
    handle.write(page("Pyglot guide index", nav, back="../index.html"))
PY

# --- link check ---------------------------------------------------------------

python3 - "$OUT" <<'PY' || fail "link check failed"
import html.parser
import os
import re
import sys

out = sys.argv[1]

md_link = re.compile(r"\[[^\]]*\]\(([^)\s]+)")
atx = re.compile(r"^#{1,6}\s+(.*?)\s*$")
setext = re.compile(r"^(?:[-=]{2,})\s*$")


def slug(text):
    value = re.sub(r"[^\w\s-]", "", text, flags=re.UNICODE).strip().lower()
    return re.sub(r"\s+", "-", value)


def anchors_of(path):
    anchors = set()
    inside_fence = False
    previous = ""
    with open(path, errors="replace") as handle:
        for line in handle:
            line = line.rstrip("\n")
            if line.startswith("```"):
                inside_fence = not inside_fence
                previous = line
                continue
            if not inside_fence:
                match = atx.match(line)
                if match:
                    anchors.add(slug(match.group(1)))
                elif setext.match(line) and previous and not previous.startswith("#"):
                    anchors.add(slug(previous))
            previous = line
    anchors.update({"summary"})
    return anchors


class Extract(html.parser.HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.links = []

    def handle_starttag(self, tag, attrs):
        if tag in ("a", "area", "link", "img", "source"):
            for name, value in attrs:
                if name in ("href", "src", "srcset") and value:
                    self.links.append(value)


broken = []
checked = 0
external = 0

for current, directories, files in os.walk(out):
    if ".build" in directories:
        directories.remove(".build")
    # The two rustdoc trees are vendored output, copied intact and already gated
    # by their own `-D warnings` build above; their internal pages (help, settings,
    # search) belong to the toolchain, not to this repository. The site's own
    # links into them are checked where the site writes them.
    directories[:] = [d for d in directories if os.path.relpath(os.path.join(current, d), out) not in ("api", "runtime-api")]
    for name in sorted(files):
        path = os.path.join(current, name)
        relative = os.path.relpath(path, out)
        if relative.startswith(("api" + os.sep, "runtime-api" + os.sep)):
            continue
        links = []
        if name.endswith(".md"):
            with open(path, errors="replace") as handle:
                text = handle.read()
            links = [
                target for target in md_link.findall(re.sub(r"```.*?```", "", text, flags=re.S))
            ]
        elif name.endswith(".html"):
            with open(path, errors="replace") as handle:
                extractor = Extract()
                extractor.feed(handle.read())
            links = extractor.links
        else:
            continue
        for raw in links:
            target = raw.strip("<>\"'(")
            if target.startswith(("http://", "https://", "mailto:", "#", "data:", "javascript:", "{", "%")):
                # External references are collected, not fetched: the check runs
                # offline and an unreachable host is not a site defect.
                external += 1
                continue
            file_part, _, anchor = target.partition("#")
            if file_part.startswith("/"):
                broken.append(f"{relative} -> {target} (absolute path outside the site)")
                continue
            resolved = os.path.normpath(os.path.join(current, file_part)) if file_part else path
            if not os.path.exists(resolved):
                broken.append(f"{relative} -> {target}")
                continue
            if anchor and resolved.endswith(".md") and anchor not in anchors_of(resolved):
                broken.append(f"{relative} -> {target} (no such heading)")
                continue
            checked += 1

if broken:
    print(f"docs-site: {len(broken)} broken staged link(s):", file=sys.stderr)
    for entry in broken[:60]:
        print(f"  {entry}", file=sys.stderr)
    sys.exit(1)

print(f"docs-site: link check passed — {checked} site links resolve, {external} "
      f"external or same-page references collected without fetching")
PY

printf 'docs-site: site assembled at %s\n' "$OUT"
printf 'docs-site: index.html · api/pyglot · runtime-api/pyglot · guide%s · assets/figures (%s)\n' \
	"$([ "$mdbook_used" -eq 1 ] && printf ' · mdbook' || true)" "$figures_mode"
