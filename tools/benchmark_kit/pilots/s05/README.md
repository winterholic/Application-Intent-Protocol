# S05 public rehearsal messaging draft

All six public S05 IDs remain unchanged. Initial: join channels, append ordered messages, resume from exclusive last-observed sequence and reject conflicting duplicate message IDs. Change 1: pin messages, preserve sequence and render pinned list in original message order. Change 2: retain prior messages and project archived member display label, including pinned views.

Provisional fixture rules: channel membership and message IDs scoped per channel, monotonically increasing sequence starting at 1, cursor 0 returns the full sequence, cursor beyond high-water mark conflicts, active membership required for appending/reading, departure archive is a one-way fixture action, no actual auth/transport/socket/broker semantics. Stable IDs remain unchanged. The integration output contains expected HTTP statuses and projected bodies, not actual network receipts. Node 18+ standard library only.

Run `node --test tools/benchmark_kit/pilots/s05/test.mjs`. Public example input is not a holdout. Executed pure JS control functions: 32 assertions, 6 case/mode rows, 90 observations; Node test runner not executed here. No real application, network, durable event sequence, concurrency, independent review, performance or release evidence. Reviewer must independently define/approve and seal final benchmark oracle.
