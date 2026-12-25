#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
while IFS=$'\t' read -r p sha; do
  test -n "$p" && test "$(git hash-object "source/$p")" = "$sha"
done < original-source-pins.tsv
NODE_ENV=production node test.mjs
python3 -B oracle.py
