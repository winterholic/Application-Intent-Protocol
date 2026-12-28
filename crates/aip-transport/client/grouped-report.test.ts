import { test } from "node:test";
import assert from "node:assert/strict";
import { connect } from "../../../product/sdk/index.ts";

const fingerprint = "b".repeat(64);
const report = { maxRows: 2, fields: {
  group0: {type:"Text", nullable:true}, group1: {type:"Date", nullable:false},
  count: {type:"Int", nullable:false}, sum: {type:"Decimal<38,2>", nullable:false},
}};
type Base = {root:true;maxRows:10;fields:{};traverse:{};filterFields:{};filter:never;sort:never};
type Contract = {
  Sale: Base & {report:{group0:string|null;group1:string;count:number;sum:string}};
  CountOnly: Base & {report:{group0:string;count:number}};
  Other: Base;
};
function clientFor(rows: unknown[], seen: any[] = [], enabled = true) {
  const binding = {
    fingerprint, idWire:"legacy" as const,
    readDescriptors: {
      Sale: {root:true,maxRows:10,fields:{},traverse:{},...(enabled ? {report} : {})},
      CountOnly: {root:true,maxRows:10,fields:{},traverse:{},report:{maxRows:2,fields:{group0:{type:"Text",nullable:false},count:{type:"Int",nullable:false}}}},
      Other: {root:true,maxRows:10,fields:{},traverse:{}},
    },
  };
  return connect<Contract, {}>("https://api.example.test", null, binding, async (input, init) => {
    let body: unknown;
    if (String(input).endsWith("/session")) body = {ok:true,principal:{actorId:null},remainingMs:null};
    else {
      seen.push(JSON.parse(String((init as RequestInit).body)));
      body = {ok:true,contractFingerprint:fingerprint,deps:[],rows,maxAgeMs:0};
    }
    return new Response(JSON.stringify(body), {status:200,headers:{"content-type":"application/json"}});
  });
}

test("report reuses read transport and validates exact grouped rows", async () => {
  const row = {group0:null, group1:"2026-12-01", count:2, sum:"9007199254740993.10"};
  const seen: any[] = [];
  const client = clientFor([row], seen);
  const result = await client.report("Sale", {order:"sumDesc",minCount:2,limit:1});
  assert.deepEqual(result.rows,[row]);
  assert.deepEqual(seen[0].query,{read:"Sale",report:true,order:"sumDesc",minCount:2,limit:1});
  for (const bad of [
    [{...row, sum:1}], [{...row, group1:"2026-02-30"}], [{...row, count:1}],
    [{...row, extra:true}], [{group0:null, group1:"2026-12-01", count:2}], [row,row],
  ]) {
    await assert.rejects(clientFor(bad).report("Sale",{limit:1,minCount:2}),{code:"CLIENT.PROTOCOL_ERROR"});
  }
  assert.deepEqual((await clientFor([]).report("Sale")).rows,[]);
});

test("undeclared report and bad options fail before read", async () => {
  const seen: any[] = [];
  await assert.rejects(clientFor([],seen,false).report("Sale"),{code:"WIRE.NOT_EXPOSED"});
  await assert.rejects(clientFor([],seen).report("Sale",{limit:3}),{code:"WIRE.BAD_VALUE"});
  await assert.rejects(clientFor([],seen).report("Sale",{minCount:0}),{code:"WIRE.BAD_VALUE"});
  assert.equal(seen.length,0);
});

export async function reportTypeCases() {
  const client = clientFor([]);
  const rows = (await client.report("Sale",{order:"sumDesc"})).rows;
  const sum: string = rows[0].sum;
  const group: string | null = rows[0].group0;
  void sum; void group;
  // @ts-expect-error an undeclared report cannot be called
  await client.report("Other");
  // @ts-expect-error a count-only report has no sum ordering
  await client.report("CountOnly",{order:"sumDesc"});
  // @ts-expect-error callers cannot choose raw dimensions
  await client.report("Sale",{groupBy:["secret"]});
}
