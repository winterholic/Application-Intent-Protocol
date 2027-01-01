# ARCH-01 / CLEAN-01 / RC-01 — targeted tooling corrections (2027-01-01)

Scope: existing architecture and cleanup verification tools only; no product semantics, UX-level uplift, release eligibility, or canonical status changes.

## Architecture guard

Commit `ab5b9769c21bfb4c4ab0a98f7f7696fb53447581`: the actual product graph checker previously skipped registry-style package lines lacking a parenthesized origin. Names of test-only/PoC crates are now examined even without an origin; a reserved local owner cannot be shadowed by an originless package of the same name. The two static graph lanes likewise flag originless reserved framework names. Added three repository regression methods. A locally transcribed copy of the changed graph functions was exercised against 79 synthetic assertions (all passed) with ordinary registry/proc-macro, explicit PoC CLI and canonical path controls. The complete repository test file, actual locked Cargo graph and Rust builds were not run in this environment. No existing graph contamination is asserted.

## Frozen cleanup inventory

Commit `4977066a4d3c65a5136d8273e27e6758e7f4f2fd`: a pinned commit scan now ignores local Git replacement objects, and recognizable Git LFS v1 pointer blobs retain their path/text matches but explicitly record external payloads as unscanned. The clean predicate therefore cannot mistake an unscanned LFS payload for a clean content scan. Tests against temporary Git repositories: original 4/4 pass; two new tests reproduced both problems (4 PASS / 2 FAIL); corrected 6/6 pass. Exact tested and remote blob IDs match: inventory `c8a2d7eaeb0bf317fcca89008045288d2f3dc2f5`, tests `ba6d69897053d653c84e20273fcdbf49a3f39104`. No source text or external LFS data was fetched by the tool.

Actual GitHub recursive tree for that exact commit: `9634e850a7e2909347932305075d733b134fcb8a`, not truncated; 4,636 blobs (including one symlink), zero gitlinks, 692 path matches for the same five previously approved cleanup labels. Of those, 584 porting, 75 product, 14 plan-docs, 13 crates, 2 workflows, 2 tools, 1 examples, 1 scripts. This is a **path-only census**, not an executed content inventory, license assessment, or removal recommendation. Historical matched paths remain intentionally retained pending equivalent coverage.

## Planning evidence

The RC-01 structural audit and queue pure functions were executed against the current 103-task checklist and 126-item historical crosswalk: 14 audit controls, 16 queue controls, zero structural errors. Four dependency-ready items (ARCH-01, CLEAN-01, BENCH-01, RC-01); 96 other actionable items have unresolved acceptance prerequisites and remain available for independent investigation. Open P0 by declared status: 70; PHI-03 remains declared DONE with RC-01 outstanding. No state was promoted.

Added compact `--frontier` output for operator/agent resumption. CLI branching tested with actual audit result injected into the process runner: default, JSON, compact output and conflicting flag rejection. Full Node subprocess test is added but not executed in the repository checkout. Downstream counts overlap and must not be added. Full current candidate verification and independent acceptance remain outstanding.

Environment: GitHub connector permitted source reads/writes, local Git/Python/Node available; no Cargo executable and no GitHub DNS access from local runtime, so no local full checkout, locked Cargo graph, product database tests, or hosted RC were performed. `RELEASE_BLOCKED` unchanged.
