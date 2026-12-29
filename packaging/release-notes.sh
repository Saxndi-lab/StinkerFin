#!/usr/bin/env bash
# Prints what CHANGELOG.md says about a version, for its release page.
# Usage: packaging/release-notes.sh 0.5.0
set -euo pipefail
cd "$(dirname "$0")/.."

notes=$(awk -v version="$1" '
  /^## / { inside = $2 == version; next }
  inside
' CHANGELOG.md)
if [ -z "${notes//[[:space:]]/}" ]; then
  echo "CHANGELOG.md has no section for $1. Add one that starts with \"## $1\"." >&2
  exit 1
fi
printf '%s\n\n---\n\n%s\n' "$notes" \
  "To install, download the \`.exe\` below, or the \`.zip\` with the same file if your browser blocks it. Installing over an older version keeps your settings."
