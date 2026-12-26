# OPS06 / RT02 — bounded Python stream timeout admission

Reviewed exact integration parent `4913279ad65f1e6a3eb136c0aae8c55d011e352e`; all seven focused Python SDK source/test pins match the prior exact candidate.

The existing Python read SSE accepted unbounded or invalid socket timeouts and could leak raw urllib/socket exceptions. Query and event WebSocket admission already validated finite positive timeouts, but not those exceeding platform-representable timed I/O. The narrow common streaming validator checks exact numeric types (not bool), finite positive values by range, and the existing platform timeout ceiling before session/network dispatch. No global connect/default transport semantics, auth, provider, worker, frame or wire contract changes.

Original actual three new regression methods (real loopback HTTP server and existing injected WebSocket adapter): 15 expected refusal assertion failures plus 3 raw OverflowErrors. Patched exact current full read SSE/queryWS/eventWS suite **33/33** passes, zero errors/skips, independently repeated by supervisor. Positive finite timeout controls produce expected snapshots/session/stream and cooperative adapter closure; invalid values fail before any transport call.

Candidate blobs:
- SDK __init__ `610ef54418849e0d47bfacc7be065193f96abb95`
- Event WS `0488e556dce0ade248331c8b7ba57bab800c24be`
- SSE regression `e5e548e33f04f867a6fbb28e96b5d4082a56c118`
- Query WS regression `f177909331397aad5576064b9d5a6497030920d9`
- Event WS regression `a558f6c7a0978ab03fc13e2407c0994a176cd197`

Durable exact candidate source and independent logs `libfile_537c2024e3b88191ad33076c0f0316fd`, SHA-256 `306434d2da2afd2486600a01c1cd376e7a803c262a94a9eba5c45a03b10ebc6d`. This is supported portable client behavior, not actual managed event retention/reconnect or native provider. OPS06/RT02 remain IN_PROGRESS; no WBS/release change.
