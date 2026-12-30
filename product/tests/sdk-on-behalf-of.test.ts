import assert from "node:assert/strict";
import { test } from "node:test";
import { onBehalfOf } from "../sdk/index.ts";

// SEC-07: the TypeScript caller SDK names the delegation subject only on the routes that honor it.
function recorder() {
  const calls: { path: string; header: string | null }[] = [];
  const fetcher: typeof fetch = async (url, init) => {
    calls.push({ path: new URL(String(url)).pathname, header: new Headers(init?.headers).get("x-aip-on-behalf-of") });
    return new Response("{}");
  };
  return { calls, fetcher };
}

test("the subject header goes to read, apply, extension and job enqueue only, also under a path prefix", async () => {
  const r = recorder();
  const f = onBehalfOf("42-abc", r.fetcher);
  for (const path of ["/read", "/apply", "/extension", "/jobs/enqueue", "/api/read", "/session", "/status", "/jobs/status", "/events/read", "/capabilities"]) {
    await f(`http://aip${path}`, { method: "POST", headers: { "content-type": "application/json" } });
  }
  assert.deepEqual(
    r.calls.map((c) => [c.path, c.header]),
    [["/read", "42-abc"], ["/apply", "42-abc"], ["/extension", "42-abc"], ["/jobs/enqueue", "42-abc"], ["/api/read", "42-abc"],
      ["/session", null], ["/status", null], ["/jobs/status", null], ["/events/read", null], ["/capabilities", null]],
  );
});

test("a malformed subject or a Request object is refused before any request", async () => {
  for (const bad of ["", "a b", "x;DROP", "../1", "é", "1".repeat(65), 7 as unknown as string]) {
    assert.throws(() => onBehalfOf(bad), { code: "WIRE.BAD_VALUE" }, String(bad));
  }
  const r = recorder();
  const f = onBehalfOf("42", r.fetcher);
  assert.throws(() => f(new Request("http://aip/apply", { method: "POST", body: "{}" })), { code: "WIRE.BAD_VALUE" });
  assert.deepEqual(r.calls, []);
});
