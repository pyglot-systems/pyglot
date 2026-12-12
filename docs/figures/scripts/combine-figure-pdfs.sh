#!/usr/bin/env sh
# Combine every registered figure PDF into one review deck, in registry order.
#
# The PDF list is derived from the manifest the renderer generates
# (target/typst/manifest.txt), so this helper never maintains a second
# registry: docs/figures/figures.tsv stays the single source of truth, and
# manifest order is figures.tsv order. The combined deck lands under
# target/figure-review/ (ignored), never beside the per-figure artifacts in
# target/typst/.
#
# Usage:
#   docs/figures/scripts/combine-figure-pdfs.sh            # combine rendered PDFs
#   docs/figures/scripts/combine-figure-pdfs.sh --render   # render first, then combine
#
# Poppler's pdfunite is required only for this optional helper; the regular
# figure checks never depend on it. Per-figure PDFs under target/typst/
# remain reviewable without it.
set -eu

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../../.." && pwd)"
cd "$ROOT"

OUT="$ROOT/target/typst"
MANIFEST="$OUT/manifest.txt"
REVIEW_DIR="$ROOT/target/figure-review"
COMBINED="$REVIEW_DIR/all-figures.pdf"

if [ "${1:-}" = "--render" ]; then
	sh "$ROOT/docs/figures/scripts/build-typst-figures.sh"
fi

if [ ! -s "$MANIFEST" ]; then
	echo "combine-figure-pdfs: missing or empty $MANIFEST." >&2
	echo "  Render first: docs/figures/scripts/combine-figure-pdfs.sh --render" >&2
	exit 1
fi

# Collect registered PDFs in manifest order; no globbing, no re-sorting.
# Each entry must exist and be non-empty, so a stale or partial manifest
# fails loudly instead of silently producing a short deck.
set --
while IFS= read -r line; do
	[ -n "$line" ] || continue
	case "$line" in
	*.pdf) ;;
	*) continue ;;
	esac
	if [ ! -s "$OUT/$line" ]; then
		echo "combine-figure-pdfs: registered PDF is missing or empty: target/typst/$line" >&2
		echo "  Re-render: docs/figures/scripts/combine-figure-pdfs.sh --render" >&2
		exit 1
	fi
	set -- "$@" "$OUT/$line"
done <"$MANIFEST"

if [ $# -eq 0 ]; then
	echo "combine-figure-pdfs: manifest lists no PDF artifacts." >&2
	exit 1
fi

if ! command -v pdfunite >/dev/null 2>&1; then
	echo "combine-figure-pdfs: pdfunite (Poppler) is required for the combined deck." >&2
	echo "  Install Poppler, or review the per-figure PDFs under target/typst/ directly." >&2
	exit 1
fi

mkdir -p "$REVIEW_DIR"
pdfunite "$@" "$COMBINED"
printf '%s\n' "$COMBINED"