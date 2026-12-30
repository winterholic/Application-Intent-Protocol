# Standalone deployment JSON input ambiguity, 2026-12-24

Partial OPS/DX deploy-integrity and SEC-10 secret-handling source evidence on exact main f3330442e461fcd5af673be5ca6ce4619d470f08. Connector-reconstructed deployment source, test file and author-side manifest parser matched Git tree blobs.

Packaging input validation was previously hardened in db7aae2, but the separately deployed, self-contained app-deploy module still parsed BUILD.json, APP_CONTRACT.json, and external operator config with plain JSON.parse. Duplicate keys could therefore be collapsed before metadata, plaintext-secret, schema and worker-write checks, while operator config is passed unchanged to engine. A resealed package with duplicate metadata also passed verifyPackage. These are ambiguity/refusal defects, not a claim of an exploitable native DB or compromised signature.

The deployment module now applies the same strict UTF-8/native JSON grammar/decoded object-local duplicate-key rules as author-side input parsing. The small parser is mirrored intentionally because this module ships verbatim as one standalone install/deploy helper; no additional file, npm dependency, layout or runtime policy is required. Existing BAD_JSON error and redaction are preserved. Identical names in different objects and quoted punctuation remain valid. The change does not provide race-free hostile filesystem handling or signed package provenance.

Actual local execution:
- Baseline real deploy helper focused suite: five failures, one positive pass. Each failure was a missing expected rejection: overwritten plaintext operator credential, ambiguous schema, ambiguous worker write grant, resealed BUILD.json, and resealed APP_CONTRACT.json. No real credentials or database used.
- Repaired focused suite: 6/6 PASS, including no installation output after malformed metadata.
- Complete existing plus new deployment test suite: 66/66 PASS (6.685s), including actual local package files, checksum validation, install/copy, subprocess shell fixtures and loopback readiness tests.
- `node --check product/tools/app-deploy.mjs`: exit 0.

Commands:
```
node --test --test-name-pattern='duplicate decoded keys|identical names' product/tests/app-deploy.test.mjs
node --test product/tests/app-deploy.test.mjs
```

No third-party packages installed, true native engine or operational database started, external provider contacted, publication performed, or full acceptance/release promotion asserted. Native deploy/upgrade and external runtime/provider gates remain separate.
