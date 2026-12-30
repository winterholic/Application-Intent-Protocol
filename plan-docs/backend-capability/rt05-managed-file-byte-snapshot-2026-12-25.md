# RT-05 / OPS-06 — managed file upload byte snapshot and bound

Independent exact original base 68d5ed844295f71f1deb6bbe179382c15040c4f5 (tree b2ecab56409e2395eeb33df12e019b732c78eff2). Actual baseline/focused candidate tested on this base; after previous SSE candidate integrated, independent exact current main f49c97ab470bf2259ab2afa8aa753379b83fd5cd (tree 1e87322284820ed3a58c689060704d6704f52df6) was reviewed. All 75 original portable Git blobs verified from the exact Git tree. Among source/test inputs only the already integrated infrastructure.ts and infrastructure.test.ts differ between base and current main; combined local 75-pin proof matches current except the two explicitly changed jobs paths. No infrastructure, RAG, typed or Python source edits in this batch.

Original jobs.ts b6d29839ccffffb9f9d271392ffbfee2a8642a49; candidate 2f87bb48ec95a2011bbb64ec853788c47018be98. Original jobs.test.ts 0b28d249e11a23e20f76022c721ed7da1d2a82ef; candidate b7e86b92fedf728ac1e22f8c12a9de1f8211df0e.

Native contract pinned: spikes/spike-v6-transport/src/durable.rs route /files/put decodes canonical base64 and rejects bytes over 768*1024-1024 (785,408 bytes / 767KiB), verifies allowed bucket and returns metadata based on actual stored bytes. crates/aip-execution/src/files.rs and product/MANAGED-EXECUTION.md describe bounded managed opaque bytes, not content inspection or large-object storage; SDK.md retains opaque file IDs and compares TS upload receipt with sent size. Four native/doc sources independently matched remote Git blob input hashes; none was changed. Native provider/PostgreSQL/worker tests not run.

## Actual defect and correction

Actual default product `connect` against a local synthetic HTTP server implementing exact file size/receipt behavior:
- Shadowing a genuine Uint8Array instance's byteLength with 1 bypassed the client limit: the fixture received >767KiB and replied WIRE.PAYLOAD_TOO_LARGE. Expected local WIRE.BAD_VALUE and no upload request.
- An instance-owned byteLength getter and subarray callback executed three caller callbacks during serialization and caused actual outgoing base64 CQk= instead of AQI= despite equal byte lengths; the fixture acknowledged the substituted bytes. Expected the real view bytes and no caller property callback.
- Detached view and out-of-bounds resizable ArrayBuffer view each silently became accepted empty-file uploads. These are not legitimate zero-length files. Expected no dispatch.
- Positive controls on baseline passed: valid empty, nonzero byteOffset, Node Buffer and exact 767KiB file.

Final identical regression baseline 1/6 pass; 4 distinct subtest failures plus parent aggregate (5 failures). First exploratory run had 3 distinct subtests before separation of detached/resizable and combined callback/body oracle; both raw logs retained. Corrected candidate 6/6 focus pass (all 5 subtests + parent aggregate), with authorization, contract and SDK header checks and exact body/metadata assertions. Native server itself already enforces bounds; no server vulnerability or auth bypass claim.

Narrow correction in jobs.ts reads intrinsic typed-array slots (actual Uint8Array brand, validated in-bounds view, actual byte length/offset/buffer), bounds size before allocating a fixed-length view/copy, encodes that owned snapshot, compares response against its sent byte length. Existing filename/media checks and opaque ID semantics unchanged. Node Buffer and empty-file behavior retained. Unavailable/detached/out-of-bounds or spoofed views give stable local WIRE.BAD_VALUE. Fixed-length copy also prevents a growable shared buffer length race bypassing allocation bound; no concurrent shared-buffer write atomicity claim. No changes to provider, auth, file contents inspection, native limits, request retry, DB, or public API shape.

## Actual verification

Node 24.24.0; synthetic loopback only; candidate plus exact current integrated SSE inputs: full 22-suite portable serial Node test run 269/269 pass, zero failures/skips, exit 0, 56.119 s elapsed. Focused 6 included in total, not additive. No native DB/storage provider/worker or pinned compiler/tsc claim. WBS stays under root authority.

Commands:
node --test --test-name-pattern='real product managed-file uploads' spikes/spike-v6-transport/client/jobs.test.ts
node --test --test-concurrency=1 $(cat receipts/portable-command.txt)

Next independent parity: Python managed _Files.put uses len(data) before base64.b64encode(data). Local Python probe confirms a bytes subclass with overridden __len__ can report 1 while actual bytes ABCD/base64 QUJDRA== contain 4 bytes. This is an exploratory probe, not a verified product loopback defect yet; fresh worker should reproduce before modifying. No Python changes here.

Raw archive 158,987 bytes SHA256 `4c1f9f016f244abc7d6e970261f49bbf9ee458ecdd155e023dcb092c9604c19c`; root independently verified 79 original TS/native/document pins against exact integrated main.
