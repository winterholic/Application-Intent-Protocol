# Main-specific typed write extension observational status validation

Exact main `e64b042f1797d56b6e1d22914d17b62ce00d923f` tree `4abe8899e0ed3757b595dc2df527e100868020cf`. Candidate code `133f77c1ac6a4f37ebe3e7b2e0cd4946b796897d` tree `f385d9ec8289f2977b91c5d80e0d9c8c20a5cf76`. Old-main source closure 20/20 exact Git hashes matched (16 existing TS SDK source modules, four relevant test modules). Changed old-main transport.ts and typed.ts were exact stage source equivalent after replacing only existing old-path imports `../../aip-sdk-gen/sdk/` → `../../spike-v5-sdk/sdk/`; original old paths preserved. The added status-wait test is byte-identical to stage. Final candidate 3/3 exact Git hashes matched.

Actual new targeted baseline local HTTP scenario FAIL (Missing expected rejection) because known typed extension status returned malformed output despite write uncertainty. Candidate actual 45/45 PASS across exact status wait, recovery, request-id and extension rejection modules; pinned TypeScript 7.0.2 strict public SDK index+status-wait.test.ts noEmit also PASS. Valid known descriptor and fingerprint are required only when typed information exists; historical unknown and raw untyped status retain previous inspection, pending status remains read-only, no settle/retry/extra write, actual header correlation rather than bad result frame identity, same key+body explicitly replayed. No new wire, auth, feature, server, D1/D2 policy, gate, release or checklist change. Synthetic local peer, no claim current native DB/worker/generated consumer or RC.

```
node --test --test-reporter=spec spikes/spike-v6-transport/client/status-wait.test.ts spikes/spike-v6-transport/client/recovery.test.ts spikes/spike-v6-transport/client/request-id.test.ts spikes/spike-v6-transport/client/extension-rejection.test.ts
```

Exact modified blobs:
- `spikes/spike-v6-transport/client/transport.ts` `b46d82c86a3c9ff006b99f251b9b30013db9f79d`
- `spikes/spike-v6-transport/client/typed.ts` `3f7d79721154ffdbba673b1068bb28d3607ce8a2`
- `spikes/spike-v6-transport/client/status-wait.test.ts` `d75327ba7ec046806dfb90f66db27b5be4760c5c`
