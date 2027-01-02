# Formal SDK source-local regression suite

The 19 TypeScript test owners here directly exercise the current product SDK's implementation and public entrypoint. They are source-local: pinned Node, the product SDK source tree and existing neutral JSON parity fixtures are sufficient; no Spike source, generated prototype binding, npm install, database, worker, private application or external provider is needed. Existing local Node loopback fixtures remain.

```sh
node --experimental-strip-types --test product/tests/sdk-source/*.test.ts
```

The full and portable developer Verify commands name these same test files once; applicable fast, contract preflight, focused recovery, operations parity/strict compile, worker-event and SDK parity-matrix proof paths point to the same formal definitions. Existing old test paths under `spikes/spike-v6-transport/client` are forwarding entrypoints for historical standalone commands, not duplicate test implementations or a reverse dependency of this suite.

Seven separately historical/mock-app-shaped portable tests, the historical Python fixtures and all applicable generated compatibility/other product/native/legacy gates remain outside this independent subset. This is neither the complete portable Verify nor RC acceptance. During migration, verify exact before/after identities, old standalone forwarders, and an isolated copy containing only this suite and its formal SDK/neutral fixture import closure (no `spikes/` tree) before integration. Do not infer independent release eligibility from the standalone pass alone.
