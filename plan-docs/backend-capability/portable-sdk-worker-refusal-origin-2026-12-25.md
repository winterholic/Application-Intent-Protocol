# Portable SDK and worker refusal-origin verification — 2026-12-25

Reviewed base: `b42d01a77e2644ffca5eda2cf444e44256273223`. No WBS completion or release gate is changed.

## Broad supported portable regression

The post-`c5c1e6e9` selected portable regression was performed from 949 pinned inputs. The complete comparison chain from the earlier source anchor has 172, 151 and 33 changed files; nine changed SDK/app-package files were overlaid and checked against exact Git object IDs. The transport source/test blobs are `05ce2beb7047670a538942b0138d1ee49418912e` and `6427fc1c9017a43e66fe71defa038d0766078a5f`.

| Selected suite | Passed |
|---|---:|
| Node portable SDK and fixture suites (32 test paths) | 364/364 |
| Python portable SDK and generated-binding tests | 181/181 |
| Strict generated TypeScript type contract | 1/1 |
| Offline SDK package build/pack and argument/path/compiler guards | 3/3 |
| Portable worker-frame tests at reviewed base | 9/9 |
| Python job-data fixture | 8/8 |
| Total | 566/566 |

Independent reproduction of the same selection returned exit 0 with the same counts. Node 24.24, Python 3.12, installed TypeScript 7.0.2 and cached mypy 2.4.0 were used without dependency installation. Fresh bindings used the retained compatible codegen executable (SHA-256 `0f94d0e738ef6f98ddafe4be3adea7c12bc6cfb8c63c9d1fa166b343eff0d251`), not a freshly rebuilt current native executable. Initial tool-cache and missing copied contract-header fixture failures were preserved, then resolved without modifying tests or product sources. Live native SDK suites, installed-consumer package cases, managed-worker/provider and production application runs are excluded, not counted as passes.

## Actual portable worker defect

The documented `ctx.reject` API is intentional business refusal; ordinary exceptions should be generic extension errors. The exact Node bootstrap `ab667e0d16628b30c9feb30a5e16a8c4ea58ee47` misclassified ordinary Errors carrying a reserved code, copied business metadata and objects with getters as intentional refusal. Actual direct worker frames showed the Node ordinary error included synthetic private text and appCode, whereas the Python bootstrap `d6d4737bfc78fa79aa30ed57b2d3b96f5bfc763f` classified the same ordinary exception generically. The focused regression reproduced four failures in both original worker and independent reproduction.

The narrow Node change tracks Errors constructed by the valid `ctx.reject` API in a module-private WeakSet, returning generic refusal for an unbranded reserved code before accessing appCode/message. The unchanged Python worker and both runtimes' actual intentional Unicode/default business refusal, retry metadata and following-invocation recovery are checked. Candidate bootstrap blob `3ed251eb9161f7c1053fee02d51950708388f1c6`, test blob `3822e4fbbd89028382f372f4724cd37b0df763dc` (original test blob `0225482f49ccb0d0fb9f394eac7a7520217d17bb`). Full direct portable worker suite 10/10 in two independent runs, versus 9/9 original suite. This verifies portable frame classification, not security against deliberately malicious extensions or a fresh HTTP-visible disclosure.

PR #24 (head `e1c3c654513f261c2b6ed585fa768c3a16daf1cb`) remains open draft and unmerged: ahead 2/behind 173 at reviewed base, no current PR checks, positive added read HTTP worker assertions require an actual configured worker. Previously observed mandatory Bubblewrap NETLINK_ROUTE failure prevented that startup. No guard bypass, managed rerun, old-CI dispatch, or WBS promotion.

Durable raw receipt IDs (owner's Library):
- SDK full archive: `libfile_46b9cf7266988191966920c74f6ed7ba` (SHA-256 `5e0cc16c5cadd388a7cf6652589f779362bbd02c412ffb88994a38bacd410101`).
- Worker candidate and PR disposition: `libfile_8dcbc48dcbf88191927a78f1e14d8249` (SHA-256 `1fe080c4a9dea191bdb7f91b1deee5cc13ad5263a274bfd666610d0b4149e120`).
- Independent raw reproduction: `libfile_12d7f951280c8191aa8858bfa3c5984c` (SHA-256 `200537ae29c60c8979bec74de5829613c971bb95b53968eeddae6e401a89c9bf`).
