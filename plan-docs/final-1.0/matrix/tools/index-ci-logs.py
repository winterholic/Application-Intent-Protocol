#!/usr/bin/env python3
"""Index the per-test results of GitHub Actions run logs.

Input: logs fetched with `gh run view <id> --log` (one file per run).
Output: JSON {run_id: [[step, binary, name, result], ...]}; binary is the cargo test target (`tests/x.rs`,
`unittests src/lib.rs`, ...) or `node` for node:test lines. Only lines that state a result are kept.
Usage: index-ci-logs.py <out.json> <run_id>=<log> ...
"""
import json, re, sys

PREFIX = re.compile(r'^([^\t]*)\t([^\t]*)\t(\d{4}-\d\d-\d\dT[\d:.]+Z) ?(.*)$')
RUNNING = re.compile(r'^\s*Running (?:unittests )?(\S+)')
RUST = re.compile(r'^test (\S+) \.\.\. (ok|FAILED|ignored)')
NODE = re.compile(r'^\s*([✔✖﹣]) (.+?) \([\d.]+ms\)$')
NODE_SKIP = re.compile(r'^\s*﹣ (.+?)(?: # SKIP.*)? \([\d.]+ms\)')
EXPR = re.compile(r'^(PASS|FAIL) (\S+)\s+(\S+)')


def main():
    out, pairs = sys.argv[1], sys.argv[2:]
    result = {}
    for pair in pairs:
        run_id, path = pair.split('=', 1)
        rows = []
        binary = {}
        with open(path, errors='replace') as handle:
            for raw in handle:
                match = PREFIX.match(raw.rstrip('\n'))
                if not match:
                    continue
                job, step, _, text = match.groups()
                key = (job, step)
                running = RUNNING.match(text)
                if running:
                    binary[key] = running.group(1)
                    continue
                rust = RUST.match(text)
                if rust:
                    rows.append([f'{job}/{step}', binary.get(key, '?'), rust.group(1), rust.group(2)])
                    continue
                expr = EXPR.match(text)
                if expr and '/' in expr.group(2):
                    rows.append([f'{job}/{step}', 'expr-apps', expr.group(2) + ' ' + expr.group(3), 'ok' if expr.group(1) == 'PASS' else 'FAILED'])
                    continue
                node = NODE.match(text)
                if node:
                    mark = {'✔': 'ok', '✖': 'FAILED', '﹣': 'skipped'}[node.group(1)]
                    rows.append([f'{job}/{step}', 'node', node.group(2), mark])
        result[run_id] = rows
        print(run_id, len(rows), 'result lines', file=sys.stderr)
    json.dump(result, open(out, 'w'))


main()
