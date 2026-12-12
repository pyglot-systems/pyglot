#!/usr/bin/env sh
# Renders every figure registered in docs/figures/figures.tsv into the ignored
# target/ tree.
#
# The registry, not a list in this file, decides what is built.
# docs/figures/scripts/check-typst-figures.sh reads the same registry and
# additionally fails when a tracked .typ source is missing from it, which is
# what keeps build, check and the README inventory from drifting apart.
#
# The build is self-contained: package inputs stay in this checkout's ignored
# target/ tree and no step reads another repository. A cold package cache needs
# network access to fetch the exact pinned Typst Universe packages once; after
# they are cached, the same build runs without network access.
#
# Generated output is never tracked: everything lands under target/, and the
# repository's source-only policy is that only .typ sources, the shared component
# library, the registry and captured evidence are committed.
#
# Compiles run with --root at the repository root: category figures import the
# shared library one directory above themselves
# (docs/figures/<category>/*.typ -> docs/figures/techdoc-components.typ), and
# Typst's project sandbox would otherwise refuse the parent-directory import.
set -eu

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../../.." && pwd)"
cd "$ROOT"

REQUIRED_TYPST_VERSION="0.15.1"
if ! command -v typst >/dev/null 2>&1; then
  echo "Typst $REQUIRED_TYPST_VERSION is required; install it before building figures." >&2
  exit 1
fi
actual_version="$(typst --version)"
case "$actual_version" in
  "typst $REQUIRED_TYPST_VERSION ("*) ;;
  *)
    echo "Expected Typst $REQUIRED_TYPST_VERSION, found: $actual_version" >&2
    exit 1
    ;;
esac

# Keep package inputs local to this checkout and all build outputs under ignored target/.
export TYPST_PACKAGE_CACHE_PATH="${TYPST_PACKAGE_CACHE_PATH:-$ROOT/target/typst-package-cache}"
export TYPST_PACKAGE_PATH="$ROOT/target/typst-local-packages"
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}"

OUT="$ROOT/target/typst"
REGISTRY="$ROOT/docs/figures/figures.tsv"
if [ ! -f "$REGISTRY" ]; then
  echo "Missing figure registry: docs/figures/figures.tsv" >&2
  exit 1
fi
mkdir -p "$OUT" "$TYPST_PACKAGE_CACHE_PATH" "$TYPST_PACKAGE_PATH"

printf 'Using %s; output: %s\n' "$actual_version" "$OUT"

TAB="$(printf '\t')"
MANIFEST="$OUT/manifest.txt"
: > "$MANIFEST"
built=0

# Records are newline separated so the loop body runs in this shell: a failing typst
# invocation then aborts the whole build instead of escaping through a pipeline subshell.
rows="$(awk -F '\t' '!/^#/ && NF >= 3 { print $2 "\t" $3 }' "$REGISTRY")"
old_ifs=$IFS
IFS='
'
for row in $rows; do
  IFS=$old_ifs
  source_path="${row%%$TAB*}"
  formats="${row#*$TAB}"
  if [ "$formats" = "none" ]; then
    # Imported component source. Compiling it alone would render a blank page and hide
    # that it is a library, so it stays registered but unbuilt.
    IFS='
'
    continue
  fi
  if [ ! -f "$source_path" ]; then
    echo "Registered figure source is missing: $source_path" >&2
    exit 1
  fi
  out_dir="$OUT/$(dirname "$source_path")"
  base="$(basename "$source_path" .typ)"
  mkdir -p "$out_dir"
  for format in $(printf '%s' "$formats" | tr '-' ' '); do
    artifact="$out_dir/$base.$format"
    case "$format" in
      svg) typst compile --root "$ROOT" --format svg "$source_path" "$artifact" ;;
      pdf) typst compile --root "$ROOT" --format pdf "$source_path" "$artifact" ;;
      png)
        # PNG is a review-only rendering aid; it never lands beside tracked sources.
        typst compile --root "$ROOT" --format png --ppi 56 "$source_path" "$artifact"
        ;;
      *)
        echo "Unknown figure format '$format' registered for $source_path" >&2
        exit 1
        ;;
    esac
    printf '%s\n' "${artifact#"$OUT"/}" >> "$MANIFEST"
    built=$((built + 1))
  done
  IFS='
'
done
IFS=$old_ifs

if [ "$built" -eq 0 ]; then
  echo "Figure registry produced nothing to build: $REGISTRY" >&2
  exit 1
fi
printf 'Built %s figure artifacts; manifest: %s\n' "$built" "$MANIFEST"