#!/usr/bin/env sh
# Verifies the core figure inventory and every registered render. The cheap
# inventory checks run first so an unregistered source fails in milliseconds
# instead of after a full render.
#
# Three agreement properties are enforced:
#   - every .typ file under docs/figures/ is registered, so a figure cannot be
#     invisible to the check while the build still renders its neighbours;
#   - every registered source exists, and every format registered for it renders
#     non-empty;
#   - every registered source is named by the docs/figures/README.md inventory.
#
# The build is self-contained and reads no other repository; a cold package
# cache fetches the pinned Typst Universe packages once (see the build script).
set -eu

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../../.." && pwd)"
cd "$ROOT"

REGISTRY="$ROOT/docs/figures/figures.tsv"
README="$ROOT/docs/figures/README.md"
if [ ! -f "$REGISTRY" ]; then
  echo "Figure inventory failure: missing docs/figures/figures.tsv" >&2
  exit 1
fi
if [ ! -f "$README" ]; then
  echo "Figure inventory failure: missing docs/figures/README.md" >&2
  exit 1
fi

TAB="$(printf '\t')"
NL='
'
fail() {
  echo "Figure inventory failure: $1" >&2
  exit 1
}

registered="$(awk -F '\t' '!/^#/ && NF >= 3 { print $2 }' "$REGISTRY")"
[ -n "$registered" ] || fail "registry lists no sources: docs/figures/figures.tsv"

# 1. An unregistered .typ under docs/figures/ is skipped by the build forever, which
#    is exactly how a figure goes unrendered in review without any signal.
for source in $(find docs/figures -name '*.typ' | LC_ALL=C sort); do
  found=0
  for entry in $registered; do
    if [ "$entry" = "$source" ]; then
      found=1
    fi
  done
  if [ "$found" -eq 0 ]; then
    fail "$source is not registered in docs/figures/figures.tsv"
  fi
done

# 2. Registered sources and the human-readable inventory must name each other.
old_ifs=$IFS
IFS="$NL"
for row in $(awk -F '\t' '!/^#/ && NF >= 4 { print $2 "\t" $3 "\t" $4 }' "$REGISTRY"); do
  IFS=$old_ifs
  source_path="${row%%$TAB*}"
  rest="${row#*$TAB}"
  formats="${rest%%$TAB*}"
  readme_entry="${rest#*$TAB}"
  case "$source_path" in
    *" "* | *"$TAB"*) fail "registry path contains whitespace: $source_path" ;;
  esac
  if [ ! -f "$source_path" ]; then
    fail "registered source is missing: $source_path"
  fi
  case "$formats" in
    "" | *[!a-z-]*) fail "bad format list '$formats' for $source_path" ;;
  esac
  if [ "$readme_entry" != "-" ]; then
    if ! grep -q -- "$readme_entry" "$README"; then
      fail "$source_path is not named in docs/figures/README.md (expected the string '$readme_entry')"
    fi
  fi
  IFS="$NL"
done
IFS=$old_ifs

# 3. Render, then require each manifest entry to exist and be non-empty, and require the
#    manifest to be exactly the registered set. A source that fails to render, or that
#    splits onto a second page so the single-page artifact is never written, fails here.
sh "$ROOT/docs/figures/scripts/build-typst-figures.sh"

OUT="$ROOT/target/typst"
MANIFEST="$OUT/manifest.txt"
if [ ! -s "$MANIFEST" ]; then
  fail "build wrote no manifest: target/typst/manifest.txt"
fi

expected="$(awk -F '\t' '!/^#/ && NF >= 3 && $3 != "none" {
  n = split($3, formats, "-")
  for (i = 1; i <= n; i++) {
    source = $2
    sub(/\.typ$/, "", source)
    print source "." formats[i]
  }
}' "$REGISTRY" | LC_ALL=C sort)"
actual="$(LC_ALL=C sort "$MANIFEST")"
if [ "$expected" != "$actual" ]; then
  echo "Figure artifact set does not match the registry." >&2
  printf 'expected (registry):\n%s\nproduced (manifest):\n%s\n' "$expected" "$actual" >&2
  exit 1
fi

for artifact in $actual; do
  if [ ! -s "$OUT/$artifact" ]; then
    fail "artifact is missing or empty: target/typst/$artifact"
  fi
done

printf 'Typst figure inventory and renders passed. Artifacts are under target/typst/.\n'