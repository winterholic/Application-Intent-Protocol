#!/bin/bash
# Explicit fixture-only rerun: AIP_BINARY=/verified/path/aip bash run-reference.sh
set -eu
cd "$(dirname "$0")"
: "${AIP_BINARY:?explicit verified native aip executable required}"
test -x "$AIP_BINARY"
mkdir -p actual
for f in fixtures/*.aip; do
 for w in decimal safe; do
  stem="$(basename "$f" .aip).$w"
  "$AIP_BINARY" service catalog "$f" --wire "$w" > "actual/$stem.catalog.json"
  "$AIP_BINARY" service gen "$f" --wire "$w" --out "actual/$stem.ts" > "actual/$stem.ts.log"
  "$AIP_BINARY" service gen "$f" --wire "$w" --lang python --out "actual/$stem.py" > "actual/$stem.py.log"
 done
done
node --test reference.test.mjs > node-tests.log 2>&1
PYTHONDONTWRITEBYTECODE=1 python check-generated-python.py > python-tests.log 2>&1
