# Local neutral command receipt runner (2026-12-29)

The existing `scripts/validate-purification-receipt.py` verifies a bounded receipt and retained output bytes, but deliberately does not execute or establish provenance. The hosted RC aggregator remains separate and mandatory. The local companion records actual subprocess outcomes against a clean pinned Git checkout without changing either required workflow or validator.

Use a dedicated clean checkout, an externally reviewed local plan, and a fresh output directory outside that checkout. The plan schema is `aip-local-stage-plan/1` with a `stages` list; each item has exactly `id` (one of relational, sequence, browser, managed, mysql-cache, independent-product), `argv` (literal trusted command and arguments), and `timeout_seconds` (integer 1–86400). Commands must enforce their own assertions and fail if intended tests skip or are absent; exit zero alone cannot establish that. Never put secrets in the plan or command output. This is not an untrusted command sandbox and commands must not detach background work or modify the checkout. Ignored generated build artifacts are permitted by Git cleanliness checks; this is not a reproducible-build claim. The collector is POSIX only.

```sh
python3 scripts/record-purification-receipt.py --repo /path/to/dedicated-checkout \
  --sha FULL_SHA --plan /path/to/reviewed-plan.json --out /path/to/fresh-evidence
python3 scripts/validate-purification-receipt.py --sha FULL_SHA \
  --receipt /path/to/fresh-evidence/receipt.json --outputs /path/to/fresh-evidence
```

Each stage records observed source SHA, actual exit code (or null if not completed), status, and SHA-256 of merged stdout/stderr bytes. Missing commands, launch failures, timeouts, output limit (16 MiB/stage), and source changes are explicit failures. A normal nonzero exit, including a skip exit code, stays nonzero. The runner captures all independently eligible stages after a command failure; later stages are blocked if source identity/cleanliness ceases to match. The plan is retained alongside the six stage logs and receipt. Duplicate/unknown plan stages, invalid plan fields, wrong initial SHA, dirty initial checkout or non-fresh output refuse execution. The independent existing validator remains authoritative for receipt shape and retained-byte equality only.

**Verification status:** source and actual subprocess/Git test implementation only, NOT_RUN until independent exact-source execution. No hosted workflow, provider, full RC, old mandatory gate replacement or product acceptance claim. No checklist status change.
