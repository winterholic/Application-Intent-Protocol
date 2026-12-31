import { test } from "node:test";
import assert from "node:assert/strict";
import { connect } from "../../../product/sdk/index.ts";

const fingerprint = "c".repeat(64);
const scalar = (type: string, nullable = false) => ({ type, nullable });
const windowDescriptor = {
  maxRows: 5,
  fields: { id: scalar("Id"), market: scalar("Text"), symbol: scalar("Text"), volume: scalar("Int"), price: scalar("Decimal<10,2>", true), observed: scalar("Time", true), checked: scalar("Time") },
  windows: {
    top: { ranking: true, partition: ["market"], type: scalar("Int") },
    run: { ranking: false, partition: ["symbol"], type: scalar("Decimal<38,0>") },
    avg3: { ranking: false, partition: ["symbol"], type: scalar("Decimal<38,6>", true) },
  },
};
type Base = { root: true; maxRows: 5; fields: {}; traverse: {}; filterFields: {}; filter: never; sort: never };
type Contract = {
  Trade: Base & {
    window: {
      fields: { id: number; market: string; symbol: string; volume: number; price: string | null; observed: string | null; checked: string };
      windows: { top: number; run: string; avg3: string | null };
      partition: { market: string; symbol: string };
      ranking: "top";
    };
  };
  Other: Base;
};
function clientFor(rows: unknown[], seen: any[] = [], enabled = true) {
  const binding = {
    fingerprint, idWire: "safe-number-v13" as const,
    readDescriptors: {
      Trade: { root: true, maxRows: 5, fields: {}, traverse: {}, ...(enabled ? { window: windowDescriptor } : {}) },
      Other: { root: true, maxRows: 5, fields: {}, traverse: {} },
    },
  };
  return connect<Contract, {}>("https://api.example.test", null, binding, async (input, init) => {
    let body: unknown;
    if (String(input).endsWith("/session")) body = { ok: true, principal: { actorId: null }, remainingMs: null };
    else {
      seen.push(JSON.parse(String((init as RequestInit).body)));
      body = { ok: true, contractFingerprint: fingerprint, deps: [], rows, maxAgeMs: 0 };
    }
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  });
}

test("window reuses read transport, sends only declared names and validates exact rows", async () => {
  const row = { id: 7, market: "A", top: 1, run: "400", avg3: null };
  const seen: any[] = [];
  const result = await clientFor([row], seen).window("Trade", { window: ["top", "run", "avg3"], select: ["id", "market"], rankAtMost: { top: 2 }, limit: 3 });
  assert.deepEqual(result.rows, [row]);
  assert.deepEqual(seen[0].query, { read: "Trade", window: ["top", "run", "avg3"], select: ["id", "market"], rankAtMost: { top: 2 }, limit: 3 });
  const only = await clientFor([{ run: "5" }], seen).window("Trade", { window: ["run"], partition: { symbol: "s1" } });
  assert.deepEqual(only.rows, [{ run: "5" }]);
  assert.deepEqual(seen[1].query, { read: "Trade", window: ["run"], partition: { symbol: "s1" }, select: [] });
  for (const bad of [
    [{ ...row, run: 400 }], [{ ...row, top: "1" }], [{ ...row, extra: true }], [{ id: 7, market: "A", top: 1, run: "400" }],
    [{ ...row, avg3: 1.5 }], [row, row, row, row],
  ]) {
    await assert.rejects(clientFor(bad).window("Trade", { window: ["top", "run", "avg3"], select: ["id", "market"], limit: 3 }), { code: "CLIENT.PROTOCOL_ERROR" });
  }
  assert.deepEqual((await clientFor([]).window("Trade", { window: ["top"] })).rows, []);
});

test("window Time projections accept native UTC normalization and keep exact ordinary row validation", async () => {
  const values = ["10000-01-01T13:59:59+00:00", "0001-12-31T10:00:00+00:00 BC", "2026-12-28T01:15:02.345678+00:00"];
  const rows: { top: number; observed: string | null; checked: string }[] = values.map((value, i) => ({ top: i + 1, observed: value, checked: value }));
  rows.push({ top: 4, observed: null, checked: values[2] });
  const options = { window: ["top"], select: ["observed", "checked"] } as const;
  assert.deepEqual((await clientFor(rows).window("Trade", options)).rows, rows);
  for (const value of ["10000-02-30T00:00:00+00:00", "0001-12-31T25:00:00+00:00 BC", "2026-02-29T00:00:00Z"]) {
    await assert.rejects(clientFor([{ top: 1, observed: value, checked: values[0] }]).window("Trade", options), { code: "CLIENT.PROTOCOL_ERROR" });
  }
  for (const row of [{ top: 1, observed: values[0], checked: null }, { top: "1", observed: values[0], checked: values[1] },
    { top: 1, observed: values[0] }, { top: 1, observed: values[0], checked: values[1], extra: "ordinary" }]) {
    await assert.rejects(clientFor([row]).window("Trade", options), { code: "CLIENT.PROTOCOL_ERROR" });
  }
});

test("undeclared windows and caller-chosen shapes fail before the read", async () => {
  const seen: any[] = [];
  const call = (options: any) => (clientFor([], seen) as any).window("Trade", options);
  await assert.rejects((clientFor([], seen, false) as any).window("Trade", { window: ["top"] }), { code: "WIRE.NOT_EXPOSED" });
  await assert.rejects((clientFor([], seen) as any).window("Other", { window: ["top"] }), { code: "WIRE.NOT_EXPOSED" });
  for (const bad of [
    { window: [] }, { window: ["nope"] }, { window: ["top", "top"] }, { window: "top" }, {},
    { window: ["top"], select: ["secret"] }, { window: ["top"], select: ["id", "id"] },
    { window: ["top"], limit: 0 }, { window: ["top"], limit: 6 }, { window: ["top"], limit: 1.5 },
    { window: ["top"], partition: { symbol: "s1" } }, { window: ["top"], partition: { volume: 1 } }, { window: ["top", "run"], partition: { market: "A" } },
    { window: ["top"], partition: { market: { $ne: "A" } } },
    { window: ["run"], rankAtMost: { run: 1 } }, { window: ["top"], rankAtMost: { top: 0 } }, { window: ["top"], rankAtMost: { top: 1001 } },
    { window: ["top"], orderBy: "volume" }, { window: ["top"], over: "sum(volume)" }, { window: ["top", "run", "avg3", "top", "run"] },
  ]) {
    await assert.rejects(call(bad), { code: "WIRE.BAD_VALUE" }, JSON.stringify(bad));
  }
  assert.equal(seen.length, 0);
});

export async function windowTypeCases() {
  const client = clientFor([]);
  const rows = (await client.window("Trade", { window: ["top", "run"], select: ["id", "market"] })).rows;
  const id: number = rows[0].id;
  const market: string = rows[0].market;
  const top: number = rows[0].top;
  const run: string = rows[0].run;
  void id; void market; void top; void run;
  // @ts-expect-error an unrequested window is not on the row
  rows[0].avg3;
  // @ts-expect-error an unselected field is not on the row
  rows[0].volume;
  // @ts-expect-error an undeclared window cannot be called
  await client.window("Other", { window: ["top"] });
  // @ts-expect-error callers cannot name a window that was not declared
  await client.window("Trade", { window: ["median"] });
  // @ts-expect-error only ranking windows take rankAtMost
  await client.window("Trade", { window: ["run"], rankAtMost: { run: 1 } });
  // @ts-expect-error callers cannot choose partitions or frames
  await client.window("Trade", { window: ["top"], partitionBy: ["market"] });
}

test("window defaults apply only to omitted projection options and preserve explicit empty selection",async()=>{
  const seen:any[]=[];
  for(const options of [{window:["top"]},{window:["top"],select:[]}]) {
    const rows=[{top:1}];
    assert.deepEqual((await clientFor(rows,seen).window("Trade",options as any)).rows,rows);
  }
  assert.deepEqual(seen.map(request=>request.query),Array(2).fill({read:"Trade",window:["top"],select:[]}));
  // Raw wire requests distinguish explicit null and absent select. The
  // TypeScript helper's declared options deliberately use [] or omission.
  const outcomes=[];
  for(const rows of [[],[{top:1}]]) {
    const client=clientFor(rows);
    try{await (client as any).read({read:"Trade",window:["top"],select:null});outcomes.push("ACCEPTED");}
    catch(error:any){outcomes.push(error.code);}
  }
  assert.deepEqual(outcomes,Array(2).fill("CLIENT.PROTOCOL_ERROR"));
  for(const invalid of [{select:null},{partition:null},{rankAtMost:null},{limit:null}]) {
    const calls:any[]=[];
    await assert.rejects((clientFor([],calls) as any).window("Trade",{window:["top"],...invalid}),{code:"WIRE.BAD_VALUE"});
    assert.equal(calls.length,0);
  }
});
