# SDK-02 direct cross-language operation stream business terminal validation

Stage base `7fbbd9acd27289e6ff592510cd15cd09619d7326` tree `7f75486f637418690827a0508837dbacbfbb3075`; exact test-only candidate `a2a7b2fae42df4547282597a1f1b782a0ca6e706` tree `d4b2a5cc35c14adc56cdfe194953b4029d153210`. Existing individual TypeScript/Python business terminal lifecycle evidence reused; this is a new direct shared actual HTTP parity scenario, not a further behavior patch, native product server, generated bindings or formal acceptance. SDK-02 remains incomplete.

Exact 26/26 source/test closure hash verified (16 TS, 7 Python, 3 prior shared fixture/harness files). Only shared fixture/harness three files changed. New neutral terminal frame scenarios use actual localhost HTTP and same typed SDK operation fixture, preserving previous route/method/header/body equality rules. Four streams per language: validated business code+Korean user message+valid header/retry; valid business refusal with absent header and invalid retry; malformed business code with header; ordinary extension failure with untrusted app code and invalid header. Frame body requestId deliberately unrelated; both clients retain only validated actual response header for frames, reject malformed diagnostic payload, preserve recognized retry, return already-read partial chunk and never publish final output. Python exercises both sync and async iterators; TypeScript result promise rejects the same error as iteration while Python result accessor returns CLIENT.STREAM_UNFINISHED. Test normalizes only result availability and independently asserts each documented native failure behavior. Four actual requests per language, no retries. Existing normal and truncated scenarios unchanged.

Actual command `node --test --test-reporter=spec product/tests/sdk-parity-wire.test.mjs`: 38/38 PASS (Node24.24.0, Python3.12, synthetic peer, ~902ms), no new product regression confirmed. No test-only churn or repeated unchanged suite needed; native RC, installed generated consumer and actual provider remain separate.

Exact changed test paths:
- `product/tests/sdk-parity-wire.test.mjs` `401abf5346efb23afefd64abc4739e7ed854c2c1`
- `product/tests/sdk_parity_driver.py` `8c95dcc2b2f72694041ec2b6620c6cab615a1225`
- `product/tests/fixtures/sdk-parity-routes.json` `c8506e48dd382b2c3c91b9f6ffd32713f85768d6`
