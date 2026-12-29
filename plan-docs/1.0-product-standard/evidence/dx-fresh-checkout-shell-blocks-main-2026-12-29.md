# DX fresh-checkout README shell semantics — 2026-12-29

Scope: existing committed-clone README walkthrough, old-main compatibility; no new template format, public contract, server behavior, release gate retirement or native acceptance claim. Base `541f86e1a4b5d08c36a26c6c145cfea94bc689c3` tree `fb84359332d625a244d40b2ae1579a5604b9617b`; code `426772b5c8db57fb50e4a06a9c7a1031c2a22946` tree `2bbd66750049b1d6eafc0caaf4c279f092520c33`.

The runner previously executed every physical shell line in a new `bash -ceu`, losing normal environment variables, working directory and continuation state; replacing the documented output placeholder with unquoted temp path broke ordinary paths with spaces. The corrected runner runs a whole README shell block in one bounded shell (existing 300s cap, same committed clone and binding-file requirement). The documented pathname placeholder uses a quoted environment value in bare or directly quoted pathname tokens, including suffixes, not raw directory text inserted into shell source.

Preserved current acceptance independently: all six exact existing generated blocks contain five known independent commands. Strict exact detection allows marking each completed command after successful exit in the one shell, using a random marker namespace and an owned separate receipt file rather than interpreting stdout. Failed or incomplete blocks are not credited; later commands do not run. Other shell blocks receive one actual block success/failure, never a fabricated physical-line count. The existing mandatory native walkthrough test still requires `ok>=24`, successful process and no FAIL; it imports the controlled local regressions without replacing or relaxing that gate.

## Exact source and fixtures

- `tools/fresh-checkout-walkthrough.mjs`: `0c21b0fb5892847772381b985234878cf90868af`
- `product/tests/fresh-checkout-shell.test.mjs`: `4e1da1d32fa6e63aabbe4abe972189acc5bf8064`
- `product/tests/fresh-checkout.test.mjs`: `242e1dc28b36bc6d2ed4e92875daf310fdc8b39f`
- Original runner `a1e322795fa6bfe3aa7019919f0f7472ab52aa1e`, existing native test `447c5319be16aa304490d3b92378a932c4d3d255`, same in both base trees.
- Exact unchanged `product/templates/order-compose/README.md`: `1685c2d25e37f3bd3ba9270f379dafd7822d8e9b`
- Exact unchanged `product/templates/order-extension/README.md`: `2538318478a1ac33a9a82f126775e004454b66e6`
- Exact unchanged `product/templates/private-notes/README.md`: `4bcc84aacc19e1875b04e49c06b4196eafb59fc4`
- Exact unchanged `product/templates/ranked-trades/README.md`: `efec8a3b092af85e9c66ae1a4dba70c0d0f109f1`
- Exact unchanged `product/templates/stock-ledger/README.md`: `feb4f11bf4a8c8913d0d85d94f2010647f65c202`
- Exact unchanged `product/templates/visit-counter/README.md`: `49078977cc06928e4bfaede68c3f1bd9540b044a`

## Actual scoped results

Node24.24.0; actual local Git init/add/commit/clone and Bash execution on tiny controlled fixtures with the six real committed README text blocks. Executables for manifest, native command and run actions are deterministic controlled shell test adapters, NOT native AIP compiler/service/DB/Worker. Actual baseline 2/6 PASS and 4/6 FAIL (ordinary simple path and canonical gen failure already worked; spaces path, multiline state, and honest generic block reporting fail, plus parent test). Candidate actual 6/6 PASS independently on this source layout. Each normal and literal spaces/apostrophe/dollar-character temp path run executes all six exact documented blocks: 30 actual per-command completion receipts, plus final check = 31 success lines, exact 24 controlled manifest/check/gen/run invocations + final check, six scoped binding paths and no FAIL. Uncommitted README edit ignored by real clone. The multi-line block retains export, cwd and continuation state, both directly quoted pathname forms, and gives exactly one block outcome. Canonical controlled gen failure gives precisely its three completed step receipts, no gen/run receipt, real failure and absent binding; receipt-like arbitrary stdout is not counted. Failed generic block gives no block success and absent binding remains a failure.

Commands: `node --test product/tests/fresh-checkout-shell.test.mjs` (actual baseline/candidate final same tests) and `node --check product/tests/fresh-checkout.test.mjs` PASS. Raw logs `/tmp/aip-fresh-shell-main/baseline.log` and `candidate.log`. Existing native AIP/PG six-template fresh-clone walkthrough remains required and NOT_RUN here; no native compiler, service, provider, Worker, or full RC claim.
