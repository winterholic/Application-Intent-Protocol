# SDK / RC — emitted module closure and candidate proof

Base `eaefa6d249e1e7e82a0aa727253393cbc4eb2cf6`; candidate `3ed7e0aab53baae279ba270a6f7b30d6d1f2d01c`. No status promotion or release authorization.

## SDK package builder
- Preflight the recognized relative import/re-export specifiers of the entire emitted file map before writing output. Require the actual emitted dependency under its original source root, rather than a file that merely happens to have the same relocated path.
- JavaScript references must use .js; declaration references can retain .ts (confirmed by TypeScript 5.8.3 compiler output) or use .js, with the corresponding .d.ts required. Type-only modules need no runtime counterpart.
- Preserve the package paths and existing case-fold collision, symlink and no-overwrite checks. The existing builder owns cleanup on I/O failure. This is a check of the existing specifier recognizer, not a general JavaScript parser.

## RC aggregation
- A green needs-only result is not fixed-SHA job proof. Missing or empty job evidence, duplicate required workflow declarations, missing/duplicate aggregator declarations, unreadable/malformed evidence and duplicate JSON members fail closed. Existing allowed-skip and exact SHA rules remain. No workflow triggers, publishing or owner approval policy changed.

## Evidence
- Copied candidate relocation module and regression test to isolated local directories. Git blob hashes of local files match the connector source: fe557d5bc4c95358d103fa30c73ebc4695a3fc00 and 434fa9cc20ef066714864b161091331e91c0b2f5. Node 22.16.0 `node --test product/tests/sdk-relocation.test.mjs`: 16/16 passed, including the original 9 and 7 new cases.
- A source-only connector audit of the 16 public SDK modules found 57 recognized relative specifiers and no unresolved source target. Not an emitted package build.
- Copied candidate RC script, Git blob hash 38f2f08169cf563463c0d9b89ec80eb965323789 verified. Python 3.13.5 isolated CLI probes: 17/17 passed (one complete fixture; missing/empty/partial jobs, wrong SHA, skipped/running job, failed needs, duplicate workflow, missing/duplicate aggregator, malformed/duplicate needs and job JSON, unknown job, invalid record). The checked-in Python workflow-structure suite was not run as a whole.
- GitHub DNS unavailable in local sandbox and cargo absent; complete checkout, real SDK tarball build/install, full repository tests, live Actions RC and independent review remain unverified. No claim that historical fixtures or personal project dependencies were removed.

Next: native package and RC verification from a complete checkout, then acceptance review; release remains blocked.
