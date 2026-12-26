import assert from "node:assert/strict";
import { test } from "node:test";
import { withTenant } from "../sdk/index.ts";

// SEC-02: the TypeScript caller SDK names the active tenant only on the data routes, and refuses a malformed tenant before any request.
function recorder() {
  const calls: { path: string; header: string | null }[] = [];
  const fetcher: typeof fetch = async (url, init) => {
    calls.push({ path: new URL(String(url)).pathname, header: new Headers(init?.headers).get("x-aip-tenant") });
    return new Response("{}");
  };
  return { calls, fetcher };
}

test("the tenant header goes to the data routes only, also under a path prefix", async () => {
  const r = recorder();
  const f = withTenant(7, r.fetcher);
  for (const path of ["/read", "/apply", "/status", "/extension", "/operation", "/api/read", "/session", "/capabilities", "/jobs/enqueue", "/events/read"]) {
    await f(`http://aip${path}`, { method: "POST", headers: { "content-type": "application/json" } });
  }
  assert.deepEqual(
    r.calls.map((c) => [c.path, c.header]),
    [["/read", "7"], ["/apply", "7"], ["/status", "7"], ["/extension", "7"], ["/operation", "7"], ["/api/read", "7"],
      ["/session", null], ["/capabilities", null], ["/jobs/enqueue", null], ["/events/read", null]],
  );
});

test("a malformed tenant or a Request object is refused before any request", () => {
  for (const bad of ["", "0", "01", "-1", "1;DROP", "x", "1".repeat(20), "0B8F0C1E-2D3A-4B5C-8D9E-0123456789AB", {} as unknown as string]) {
    assert.throws(() => withTenant(bad), { code: "WIRE.BAD_VALUE" }, String(bad));
  }
  const r = recorder();
  assert.throws(() => withTenant("7", r.fetcher)(new Request("http://aip/read", { method: "POST", body: "{}" })), { code: "WIRE.BAD_VALUE" });
  assert.deepEqual(r.calls, []);
  assert.equal(typeof withTenant("0b8f0c1e-2d3a-4b5c-8d9e-0123456789ab"), "function");
  assert.equal(typeof withTenant(9007199254740993n), "function");
});
