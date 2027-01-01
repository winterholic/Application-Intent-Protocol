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

test("direct report value groups retain declared stored ranges without affecting other groups", async()=>{
  const positive={group0:7,group1:"가😀",group2:"0001-12-01 BC",count:1,sum:"2.00"};
  const errors=[];
  for(const idWire of ["decimal-string-v13","safe-number-v13"] as const) {
    const valueFields={
      reading:{type:"Int",nullable:true,range:[-10,10]},
      label:{type:"Text",nullable:true,range:[1,2]},
      occurred:{type:"Time",nullable:false},
    };
    const reportFields={
      group0:{type:"Int",nullable:true},group1:{type:"Text",nullable:true},group2:{type:"Date",nullable:false},
      count:{type:"Int",nullable:false},sum:{type:"Decimal<38,2>",nullable:false},
    };
    const reportSpec={maxRows:2,fields:reportFields,definition:{dimensions:[
      {field:"reading",bucket:"value"},{field:"label",bucket:"value"},{field:"occurred",bucket:"month"},
    ]}};
    const make=(rows:unknown[],legacy=false)=>connect("https://api.example.test",null,{
      fingerprint,idWire,readDescriptors:{Sample:{root:true,maxRows:2,fields:valueFields,traverse:{},report:legacy?{maxRows:2,fields:reportFields}:reportSpec}},
    } as any,async input=>new Response(JSON.stringify(String(input).endsWith("/session")?
      {ok:true,principal:{actorId:null},remainingMs:null}:
      {ok:true,contractFingerprint:fingerprint,deps:[],rows,maxAgeMs:0})));
    for(const row of [positive,{...positive,group0:-10,group1:null},{...positive,group0:null,group1:"😀"},{...positive,group0:10,group1:"x"}]) {
      assert.deepEqual((await (make([row]) as any).report("Sample")).rows,[row]);
    }
    for(const row of [{...positive,group0:-11},{...positive,group0:11},
      {...positive,group1:""},{...positive,group1:"가😀a"},{...positive,group2:"0001-12-31 BC"},
      {...positive,count:0},{...positive,sum:2}]) {
      try{await (make([row]) as any).report("Sample");errors.push("ACCEPTED");}
      catch(error:any){errors.push(error.code);}
    }
    // Old manual bindings without dimension metadata retain their existing
    // scalar contract, as only generated direct groups can attest bounds.
    const legacy={...positive,group0:11,group1:"abc",group2:"2026-01-01"};
    assert.deepEqual((await (make([legacy],true) as any).report("Sample")).rows,[legacy]);
  }
  assert.deepEqual(errors,Array(14).fill("CLIENT.PROTOCOL_ERROR"));
});


for (const idWire of ["decimal-string-v13", "safe-number-v13"] as const) {
  test(`exact repeated report dimension tuples refuse before cache, ${idWire}`, async () => {
    const first = {group0:null, group1:"2026-12-01", count:2, sum:"2.00"};
    const duplicate = {...first, count:3, sum:"3.00"};
    const distinct = {...first, group0:"null"};
    let rows: {group0:string|null;group1:string;count:number;sum:string}[] = [first, duplicate];
    let reads = 0;
    const client = connect<Contract, {}>("https://api.example.test", null, {
      fingerprint, idWire, readDescriptors: {
        Sale:{root:true,maxRows:10,fields:{},traverse:{},report},
        CountOnly:{root:true,maxRows:10,fields:{},traverse:{},report:{maxRows:2,fields:{group0:{type:"Text",nullable:false},count:{type:"Int",nullable:false}}}},
        Other:{root:true,maxRows:10,fields:{},traverse:{}},
      },
    }, async input => {
      if (String(input).endsWith("/session")) return new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null}));
      reads++;
      return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,deps:["Sale"],rows,maxAgeMs:1000}));
    });
    const options = {limit:2,minCount:2} as const;
    // Two valid rows fit the declared limit; only the identical group tuple
    // violates the report's grouping contract. The measure values differ.
    await assert.rejects(client.report("Sale", options), {code:"CLIENT.PROTOCOL_ERROR"});
    assert.equal(reads,1);
    assert.equal(client.cache.size(),0);
    rows = [first, distinct];
    const fresh = await client.report("Sale", options);
    assert.deepEqual(fresh.rows,rows);
    assert.equal(fresh.cached,false);
    assert.equal(reads,2);
    // The null and literal "null" dimensions are distinct, not string-coerced.
    assert.deepEqual((await client.report("Sale", options)).rows,rows);
    assert.equal(reads,2);
    assert.equal(client.cache.size(),1);
    rows = [first,{...first,group1:"2026-12-02"}];
    assert.deepEqual((await client.report("Sale",{limit:2,minCount:1})).rows,rows);
    assert.equal(reads,3);
  });
}

test("exact grouped tuples distinguish positions, booleans and text boundaries", async () => {
  const fields = {
    group0:{type:"Text",nullable:false},
    group1:{type:"Text",nullable:false},
    group2:{type:"Bool",nullable:false},
    count:{type:"Int",nullable:false},
  };
  const first={group0:"a,b",group1:"c",group2:true,count:1};
  const distinct=[first,{group0:"a",group1:"b,c",group2:true,count:1},{...first,group2:false}];
  const make=(rows:unknown[])=>connect("https://api.example.test",null,{
    fingerprint,idWire:"decimal-string-v13",readDescriptors:{
      Sample:{root:true,maxRows:3,fields:{},traverse:{},report:{maxRows:3,fields}},
    },
  } as any,async input=>new Response(JSON.stringify(String(input).endsWith("/session")?
    {ok:true,principal:{actorId:null},remainingMs:null}:
    {ok:true,contractFingerprint:fingerprint,deps:[],rows,maxAgeMs:0})));
  assert.deepEqual((await (make(distinct) as any).report("Sample")).rows,distinct);
  await assert.rejects((make([first,{...first,count:2}]) as any).report("Sample"),{code:"CLIENT.PROTOCOL_ERROR"});
});


for (const idWire of ["decimal-string-v13", "safe-number-v13"] as const) {
  test(`canonical manual report dimensions preserve Int/null values and legacy noncanonical shapes, ${idWire}`, async () => {
    const group = {type:"Int",nullable:true};
    const count = {type:"Int",nullable:false};
    const canonical = {group0:group,count};
    const noncanonical = {group0:group,group2:group,count};
    const make=(fields:Record<string,unknown>,rows:unknown[])=>connect("https://api.example.test",null,{
      fingerprint,idWire,readDescriptors:{
        Sample:{root:true,maxRows:3,fields:{},traverse:{},report:{maxRows:3,fields}},
      },
    } as any,async input=>new Response(JSON.stringify(String(input).endsWith("/session")?
      {ok:true,principal:{actorId:null},remainingMs:null}:
      {ok:true,contractFingerprint:fingerprint,deps:[],rows,maxAgeMs:0})));
    const distinct=[{group0:0,count:1},{group0:null,count:1},{group0:-1,count:2}];
    assert.deepEqual((await (make(canonical,distinct) as any).report("Sample")).rows,distinct);
    await assert.rejects((make(canonical,[{group0:0,count:1},{group0:-0,count:2}]) as any).report("Sample"),{code:"CLIENT.PROTOCOL_ERROR"});
    // The historical per-row validator also accepted a manual report with
    // a noncanonical group-name gap. Preserve that compatibility; never
    // infer group uniqueness from a shape outside the generated contract.
    const legacyRows=[{group0:0,group2:null,count:1},{group0:0,group2:null,count:2}];
    assert.deepEqual((await (make(noncanonical,legacyRows) as any).report("Sample")).rows,legacyRows);
  });
}
