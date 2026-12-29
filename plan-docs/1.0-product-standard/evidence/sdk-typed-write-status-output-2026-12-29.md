# SDK-02 typed write-extension observational status validation

Exact stage base `f836b485e5a2769480dcac44ee17b823188ee5d0` tree `62785a28e92645b6de9e9673ad9f6de4d3f1acf1`; candidate code `bf8dc0fe418b3f1f131b7d0c79d47478dcdbc142` tree `6f3decda1cdeacdf8bc1fe4d170643000efd4372`. Existing write status semantics, product SDK known generated output shape and correlation only. No new wire, route, authorization, retry, settlement, release or checklist change.

Current typed write send path reuses generated write descriptor and pinned response fingerprint; a malformed success remains WriteUnsettled. Conversely status(request,key) checked that extension output was merely an object and accepted malformed known typed result or missing typed fingerprint as committed-looking output. Actual baseline specific local HTTP test failed with missing expected rejection when inspecting known typed extension whose initial write correctly remained pending. Such status can be relied on to observe a recovery, but must not certify ill-typed output.

Candidate reuses the existing generated write validator only for known descriptor status observation (internal optional observational flag). Known malformed extension output and missing typed fingerprint raise CLIENT.PROTOCOL_ERROR with validated actual response-header correlation, not malformed body requestId. Unknown historical and raw untyped inspection remain existing behavior. Explicit false outcome and ordinary write status unaffected. Observational status never creates, settles, changes or replays pending writes; valid typed result remains frozen, explicit same-key/body retry only then resolves. No server or behavior added.

Exact 16 current SDK TS files and original test source SHA matched 17/17; exact 3 additional sibling tests matched, final candidate 3/3 hash verified. Actual Node24.24.0 stdlib local HTTP synthetic peer. Baseline targeted test actual FAIL (Missing expected rejection); final scoped status-wait, recovery, request-id, extension-rejection modules 45/45 PASS. New test uses explicit typed binding with proper output type, validates ordinary read-only/historical compatibility and direct raw untyped status in same peer, no new writes except explicit retry. Actual pinned TypeScript7.0.2 strict noEmit public SDK index and status-wait test both pass (cached project compiler). No real native current-source AIP server/DB, generated consumer, provider or RC claim.

```
node --test --test-reporter=spec crates/aip-transport/client/status-wait.test.ts crates/aip-transport/client/recovery.test.ts crates/aip-transport/client/request-id.test.ts crates/aip-transport/client/extension-rejection.test.ts
```

Exact changed paths:
- `crates/aip-transport/client/transport.ts` `bfa206907f4e1093036adb666a73ed18d72db822`
- `crates/aip-transport/client/typed.ts` `cca8f7f49b41dc9b3b020614b732ec252704af58`
- `crates/aip-transport/client/status-wait.test.ts` `d75327ba7ec046806dfb90f66db27b5be4760c5c`
