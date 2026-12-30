# RT-11 bounded named model integration acceptance — 2026-12-26

Review base `b36c6ff7fc99968f2f0ca5ef75a214e5fa7a1561`. This is a retrospective evidence disposition, not a product or provider change.

## Actual hosted evidence

Both [357f217d worker CI](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/51942391006/job/160595666802) and [68ba12bc worker CI](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/51939484295/job/160586521227) completed successfully. Independently inspected raw test results include operation_stream 21/21, stream_operation compiler 4/4, integrations_stream 9/9 and four model unit tests, in each run.

The existing managed model fixtures use both Node and Python with an owned local mock provider and actual PostgreSQL records. The fixtures exercise typed streamed text, provider-reported usage reconciliation, call reservation and bounded budget, cancellation/request closure and retained reservation, provider errors and scoped data/credential handling. A synthetic provider-reported 7 input + 3 output tokens was reconciled as 10 in an actual usage row; absent usage retains the reservation, not fabricated token accounting. This is actual application integration with a local provider double, not actual external-model tokenization or billing.

Current review pins match operation_stream.rs `182dfdd6a806223f34dd0d38f1da10029428bfb9`, model.rs `68e1e755c44ec5114e1ba88d20eaa154c16316a5` and integrations.rs `aac461bf9d26a996b366b076487138cb5af9bbfb`. integrations_stream.rs `1e20651216ab1a44a6aadf78f663bfa87eacaf0e` matches the later 357f217d run/current, not the earlier 68ba12bc revision. Current server implementation differs from both historical runtime receipts. Separate provider_modules 5/5 in each run is payment/notification evidence, not model inference.

## Disposition

Original RT-11 named provider, typed output, usage budget, HTTP operation association, cancellation, token usage, error and secret/data boundary criterion has executed bounded managed fixture evidence. DONE is limited to that existing representative acceptance; no actual vendor inference, billed token accuracy, real provider-side cancellation guarantee, generalized model API, production credential handling, full exact-current adapter/worker or release certification is claimed. The formal support/capability classifications, original existing public contract and RELEASE_BLOCKED state are unchanged.
