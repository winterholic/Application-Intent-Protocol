# DX-08 acceptance: independent human walkthrough (not yet executed)

This is the one remaining explicit acceptance criterion, not an intermediate design decision. A real reader (the owner later when evaluating results, or another consenting human tester familiar with terminal usage but not the implementation) runs the written docs without an AI executing the commands for them. Do not log their identity beyond agreed receipt attribution, infer a person from automation, record tokens/passwords, or use production. They may report any friction; do not pre-fill success.

## 1. Fresh checkout / static checks
Start from a new clone using authorized GitHub access and a clean detached commit (record actual SHA, preferably the latest independently reviewed stable snapshot). Supported prerequisites per product docs: Rust 1.98.1, Node 26, Python 3.9+, PostgreSQL 17. Follow official docs if OS paths differ.

```sh
git rev-parse HEAD
git status --short
cargo build -p aip-cli --locked
npm ci --prefix spikes/spike-0-ts --ignore-scripts --no-audit --no-fund
node --test product/tests/doc-aip-examples.test.mjs
node product/tools/app-manifest.mjs product/examples/event-checkin
node product/tools/package.mjs --manifest product/examples/event-checkin --validate-only
node product/tools/app-manifest.mjs product/examples/folder-notes
node product/tools/package.mjs --manifest product/examples/folder-notes --validate-only
```

Expected: clean source, 5 doc tests passing including 11 complete AIP blocks, 2 explicit intentional fragments. Manifest outputs pairwise equivalent. Capture unexpected commands or unclear text too.

## 2. Run actual guide outside checkout
Use the repository's `product/GETTING-STARTED.md`, method 2, from clean checkout. Build package per doc (release profile as documented, or explicitly log debug profile with matching `cargo build` and `package.mjs --profile debug`; do not assert release verification from debug). Move package to a new directory outside repo. Prepare a disposable PostgreSQL 17 database, local loopback only, never an existing schema/production DB. Follow guide sections 1–5 from a newly created folder as written: local dev JWT, service config, check/init, synthetic member/event rows, principal bind, generate binding, start service, ready/read/write and replay, then install and execute TS and Python SDK examples. Actual Python wheel can be built locally from this same checkout and installed into the guide's venv; no unpublished registry access or external provider required. Do not upload tokens, private keys, DB URLs or sensitive app data. Record only exit/result shape (owner row present, anonymous hidden, write/unchanged, replay, no duplicate).

## 3. Shipped independent apps
Follow `product/examples/README.md` for both event-checkin and folder-notes: validate, build into nonexistent output directories, move outside repo, install/check using packaged app-deploy commands; follow `product/APP-DEPLOY.md` for isolated local config/init/serve/ready. Use separate disposable schemas/DB and synthetic actor rows; follow SDK contract links to generate/consume bindings as appropriate (event integer Id vs folder UUID). Record actual commands and outcomes, not simply a glance at docs. Stop all owned processes and clean disposable schemas only.

## Receipt (blank until a human runs)
- Human execution independently confirmed by: ____ (no AI or scripted impersonation)
- Date/time, OS, versions, exact SHA, clean checkout: ____
- Doc examples 5/5 and both manifests: ____
- Actual outside-checkout guide read/write/replay, TS and Python: ____
- Both shipped apps package/move/install/ready: ____
- Unexpected friction, missing docs/example, second attempt details: ____
- Redacted terminal output attached: ____ 
- Disposable processes/DB cleaned: ____

Only after real receipt may a reviewer reconcile DX-08 DONE. Full worker/matrix/release are separate; do not expand this test beyond original DX08 criteria.
