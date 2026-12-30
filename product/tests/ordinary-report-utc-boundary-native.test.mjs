// DATA-03: a declared UTC report should represent dates derived from all
// existing valid Time inputs. Ordinary Date input remains unchanged.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import { after,test } from "node:test";
import { cleanupTemp,root,startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun,sdkEntry,tsClient } from "./final-support.mjs";
import {connect} from "../sdk/index.ts";
const buckets=[
  {resource:"DayReading",table:"day_reading",bucket:"day",helper:"report_day_reading"},
  {resource:"WeekReading",table:"week_reading",bucket:"week",helper:"report_week_reading"},
  {resource:"MonthReading",table:"month_reading",bucket:"month",helper:"report_month_reading"},
];
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-report-utc-boundary/app.aip"),"utf8");
const seed="INSERT INTO ${S}.recorder(id) VALUES (1),(2)";
const success={ok:true};
after(cleanupTemp);
for(const wire of ["decimal","safe"])test(`ordinary generated UTC report boundary (${wire})`,{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{reader:1,other:2},sdkImport:sdkEntry});
  try{
    const id=n=>wire==="safe"?n:String(n);
    const ts=await tsClient(f,"reader");
    const rawRead=async(resource,options={})=>{
      const r=await f.post("/read",{query:{read:resource,report:true,...options}},{token:"reader"});
      assert.equal(r.body.ok,true,JSON.stringify(r.body));return r.body.rows;
    };
    const submit=async(resource,values,key,token="reader")=>(await f.post("/apply",{request:{atomic:[{create:resource,values}]},key},{token})).body;
    const create=async(resource,token,key,values)=>{
      const result=await submit(resource,{owner:id(token==="reader"?1:2),...values},key,token);
      assert.equal(result.ok,true,JSON.stringify(result));return result.created[0].id;
    };
    const oracle=({table,bucket},order="dimensions",minCount=1)=>{
      const expr=bucket==="day"?"d":bucket==="week"?"d-(extract(isodow from d)::int-1)":"d-(extract(day from d)::int-1)";
      const orderSql=order==="sumDesc"?"total DESC, category, bucket NULLS LAST":"category, bucket NULLS LAST";
      return JSON.parse(f.sql(`SELECT COALESCE(json_agg(json_build_object('group0',category,'group1',bucket,'count',records,'sum',total::text) ORDER BY ${orderSql}),'[]')
      FROM (SELECT category,${expr} AS bucket,count(*) AS records,COALESCE(sum(amount),0)::numeric(38,2) AS total
        FROM (SELECT category,(occurred AT TIME ZONE 'UTC')::date AS d,amount FROM ${"${S}"}.${table} WHERE owner_id=1) own
        GROUP BY category,bucket HAVING count(*)>=${minCount}) r`));
    };
    const clientResults=async({resource,helper},options={})=>{
      // Raw fixture writes use another client; bypass documented local TTL
      // by opening a fresh generated client for every report comparison.
      const reportClient=await tsClient(f,"reader");
      let tsResult;
      try{tsResult={...success,rows:(await reportClient.report(resource,options)).rows}}
      catch(error){tsResult={ok:false,code:error.code}}
      const pyResult=pythonRun(f,`
from aip_sdk import AipError
try:
    rows=getattr(binding,os.environ["HELPER"])(client,**json.loads(os.environ["OPTIONS"]))
    print(json.dumps({"ok":True,"rows":rows}))
except AipError as error:
    print(json.dumps({"ok":False,"code":error.code}))
`,{token:"reader",env:{HELPER:helper,OPTIONS:JSON.stringify(Object.fromEntries(Object.entries(options).map(([k,v])=>[k==="minCount"?"min_count":k,v])))}});
      return {ts:tsResult,py:pyResult};
    };
    const {contract}=await import(join(f.dir,"binding.ts"));
    // Inject malformed fields into an otherwise actual authorized reply to
    // test the official consumer's result validation, never server policy.
    const brokenClient=(field,value)=>connect(f.base,f.tokens.reader,contract,async(input,init)=>{
      const response=await fetch(input,init);
      if(new URL(String(input)).pathname!=="/read")return response;
      const body=await response.json();
      if(body.ok&&body.rows.length)body.rows[0][field]=value;
      const headers=new Headers(response.headers);headers.delete("content-length");
      return new Response(JSON.stringify(body),{status:response.status,headers});
    });
    const pythonNegative=(helper,baseRow,field,wrong)=>pythonRun(f,`
from aip_sdk import AipError
class Reply:
    def __init__(self,row): self.row=row
    def read(self,query): return [self.row]
observed=[]
for value in json.loads(os.environ["WRONG"]):
    row=json.loads(os.environ["ROW"])
    row[os.environ["FIELD"]]=value
    try: getattr(binding,os.environ["HELPER"])(Reply(row))
    except AipError as error: observed.append(error.code)
    else: observed.append("ACCEPTED")
print(json.dumps(observed))
`,{token:"reader",env:{HELPER:helper,ROW:JSON.stringify(baseRow),FIELD:field,WRONG:JSON.stringify(wrong)}});
    const boundaryFailures=[];
    for(const info of buckets){
      const {resource}=info;
      for(const [index,values]of [
        ["normal-1",{category:"Normal",occurred:"2026-12-31T23:30:00-02:00",amount:"1.25"}],
        ["normal-2",{category:"Normal",occurred:"2027-01-01T05:00:00+01:00",amount:"2.50"}],
        ["null",{category:"Normal",occurred:null,amount:null}],
      ])await create(resource,"reader",resource+"-"+index,values);
      await create(resource,"other",resource+"-hidden",{category:"Normal",occurred:"2026-12-31T23:30:00-02:00",amount:"999.99"});
      const expected=oracle(info);
      assert.deepEqual(await rawRead(resource),expected);
      assert.deepEqual(await clientResults(info),{ts:{ok:true,rows:expected},py:{ok:true,rows:expected}});
      const expectedCount=oracle(info,"sumDesc",2);
      assert.deepEqual(await rawRead(resource,{order:"sumDesc",minCount:2}),expectedCount);
      assert.deepEqual(await clientResults(info,{order:"sumDesc",minCount:2}),{ts:{ok:true,rows:expectedCount},py:{ok:true,rows:expectedCount}});
      assert.deepEqual(expected.map(r=>r.count),[2,1]);assert.deepEqual(expected.map(r=>r.sum),["3.75","0.00"]);
      for(const [dateIndex,date] of ["10000-01-01","0001-12-31 BC","0000-12-31"].entries()){
        const denied=await submit(resource,{owner:id(1),category:"Invalid date",occurred:null,amount:null,calendarDate:date},resource+"-invalid-date-"+dateIndex);
        assert.equal(denied.ok,false,JSON.stringify(denied));assert.equal(denied.code,"WIRE.BAD_VALUE");
      }
      await create(resource,"reader",resource+"-future",{category:"Future",occurred:"9999-12-31T23:30:00-02:00",amount:"4.75"});
      await create(resource,"reader",resource+"-past",{category:"Past",occurred:"0001-01-01T00:30:00+02:00",amount:"-0.25"});
      // The ordinary existing Time read canonicalizes both legitimate boundary inputs.
      const q={read:resource,select:["category","occurred"],sort:[{field:"id"}]};
      const rows=(await ts.read(q)).rows;
      assert.equal(rows.find(r=>r.category==="Future").occurred,"10000-01-01T01:30:00+00:00");
      assert.equal(rows.find(r=>r.category==="Past").occurred,"0001-12-31T22:30:00+00:00 BC");
      const output=oracle(info);
      assert.deepEqual(await rawRead(resource),output,"raw service result agrees with independent UTC SQL date bucket oracle");
      const result=await clientResults(info);
      const want={ts:{ok:true,rows:output},py:{ok:true,rows:output}};
      try{assert.deepEqual(result,want)}catch{boundaryFailures.push({bucket:info.bucket,output,result,want});}
      assert.deepEqual(await rawRead(resource,{order:"sumDesc",minCount:2}),expectedCount,"hidden/one-row boundary groups must not change two-row group");
      // All malformed/out-of-range and *other granularity* boundary values
      // remain rejected in both official generated SDKs.
      const wrong=["10001-01-01","10000-01-02","0000-12-31","0001-12-30 BC","0001-12-31 BC\n",
        ...(info.bucket==="day"?["0001-12-25 BC","0001-12-01 BC"]:
          info.bucket==="week"?["10000-01-01","0001-12-31 BC","0001-12-01 BC"]:
          ["0001-12-31 BC","0001-12-25 BC"])];
      for(const value of wrong){
        // Force other groups to be valid while mutating one report result in
        // the response. This avoids misattributing rejection to an unchanged
        // boundary row elsewhere in the report.
        const injected=connect(f.base,f.tokens.reader,contract,async(input,init)=>{
          const response=await fetch(input,init);
          if(new URL(String(input)).pathname!=="/read")return response;
          const body=await response.json();
          if(body.ok)body.rows=[{group0:"Normal",group1:value,count:1,sum:"1.00"}];
          const headers=new Headers(response.headers);headers.delete("content-length");
          return new Response(JSON.stringify(body),{status:response.status,headers});
        });
        await assert.rejects(injected.report(resource),error=>error.code==="CLIENT.PROTOCOL_ERROR");
      }
      assert.deepEqual(pythonNegative(info.helper,{group0:"Normal",group1:"2027-01-01",count:1,sum:"1.00"},"group1",wrong),wrong.map(()=>"CLIENT.PROTOCOL_ERROR"));
    }
    // Date-sourced report and ordinary Date row/output grammar are unchanged,
    // even for one of the precise strings that a Time-derived report emits.
    const calendar={resource:"CalendarReading",helper:"report_calendar_reading"};
    await create(calendar.resource,"reader","calendar-normal",{category:"Calendar",calendarDate:"2027-01-01",amount:"1.00"});
    const calendarRows=[{group0:"Calendar",group1:"2027-01-01",count:1,sum:"1.00"}];
    assert.deepEqual(await rawRead(calendar.resource),calendarRows);
    assert.deepEqual(await clientResults(calendar),{ts:{ok:true,rows:calendarRows},py:{ok:true,rows:calendarRows}});
    for(const value of ["10000-01-01","0001-12-31 BC"]){
      await assert.rejects(brokenClient("group1",value).report(calendar.resource),error=>error.code==="CLIENT.PROTOCOL_ERROR");
      await assert.rejects(brokenClient("calendarDate",value).read({read:calendar.resource,select:["calendarDate"]}),error=>error.code==="CLIENT.PROTOCOL_ERROR");
    }
    assert.deepEqual(pythonNegative(calendar.helper,calendarRows[0],"group1",["10000-01-01","0001-12-31 BC"]),["CLIENT.PROTOCOL_ERROR","CLIENT.PROTOCOL_ERROR"]);
    const generic=pythonRun(f,`
from aip_sdk import AipError,validate_operation_output,validate_read_rows
observed=[]
for date in ["10000-01-01","0001-12-31 BC"]:
    for fn in [lambda:validate_operation_output({"date":date},{"date":{"type":"Date","nullable":False}},binding.ID_WIRE),
               lambda:validate_read_rows([{"calendarDate":date}],{"read":"CalendarReading","select":["calendarDate"]},binding.READ_DESCRIPTORS,binding.ID_WIRE)]:
        try: fn()
        except AipError as error: observed.append(error.code)
        else: observed.append("ACCEPTED")
print(json.dumps(observed))
`,{token:"reader"});
    assert.deepEqual(generic,Array(4).fill("CLIENT.PROTOCOL_ERROR"));
    assert.deepEqual(boundaryFailures,[],"all existing server report outputs must be accepted by generated SDKs on both boundaries");
  }finally{await f.stop()}
});

// DATA-07: an explicit offset identifies an instant, including the two
// occurrences of a daylight-saving fold. Date is an independent civil-day
// fact supplied by the caller, not an inferred business-timezone engine.
for(const wire of ["decimal","safe"])test(`ordinary DST offsets and explicit calendar date (${wire})`,{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{reader:1,other:2},sdkImport:sdkEntry});
  try{
    const id=n=>wire==="safe"?n:String(n);
    const cases=[
      ["Fold","2026-10-31T23:45:00-04:00","2026-10-31","1.00","2026-11-01T03:45:00+00:00"],
      ["Fold","2026-11-01T01:30:00-04:00","2026-11-01","2.00","2026-11-01T05:30:00+00:00"],
      ["Fold","2026-11-01T01:30:00-05:00","2026-11-01","4.00","2026-11-01T06:30:00+00:00"],
      ["Fold","2026-11-01T05:30:00Z","2026-11-01","8.00","2026-11-01T05:30:00+00:00"],
      ["Spring","2026-03-08T01:59:00-05:00","2026-03-08","16.00","2026-03-08T06:59:00+00:00"],
      ["Spring","2026-03-08T03:00:00-04:00","2026-03-08","32.00","2026-03-08T07:00:00+00:00"],
    ];
    const pair=([category,occurred,calendarDate,amount],owner=1)=>({atomic:[
      {create:"DayReading",values:{owner:id(owner),category,occurred,calendarDate,amount}},
      {create:"CalendarReading",values:{owner:id(owner),category,calendarDate,amount}},
    ]});
    const ts=await tsClient(f,"reader");
    const counts=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT count(*) FROM ${S}.day_reading),(SELECT count(*) FROM ${S}.calendar_reading),(SELECT count(*) FROM ${S}.aip_idem))"));
    for(const [i,row] of cases.slice(0,4).entries())assert.equal((await ts.bundle(pair(row),{key:"dst-ts-"+i})).ok,true);
    const py=pythonRun(f,`
requests=json.loads(os.environ["REQUESTS"])
results=[client.bundle(r["atomic"], key="dst-py-"+str(i)) for i,r in enumerate(requests)]
print(json.dumps([r["ok"] for r in results]))
`,{token:"reader",env:{REQUESTS:JSON.stringify(cases.slice(4).map(row=>pair(row)))}});
    assert.deepEqual(py,[true,true]);
    assert.equal((await (await tsClient(f,"other")).bundle(pair(["Fold","2026-11-01T01:30:00-05:00","2026-11-01","999.99"],2),{key:"dst-other"})).ok,true);
    assert.deepEqual(counts(),[7,7,7]);
    // Reject missing offsets before either row in an otherwise atomic write
    // can persist. The explicit Date itself remains valid.
    const malformed=pair(["Fold","2026-11-01T01:30:00","2026-11-01","99.00"]);
    malformed.atomic.reverse();
    const denied=(await f.post("/apply",{request:malformed,key:"dst-unqualified"},{token:"reader"})).body;
    assert.equal(denied.ok,false);assert.equal(denied.code,"WIRE.BAD_VALUE");assert.deepEqual(counts(),[7,7,7]);
    const q={read:"DayReading",select:["category","occurred","calendarDate","amount"],sort:[{field:"id"}]};
    const expectedRows=cases.map(([category,_occurred,calendarDate,amount,occurred])=>({category,occurred,calendarDate,amount}));
    const sqlRows=JSON.parse(f.sql(`SELECT json_agg(json_build_object('category',category,'occurred',to_char(occurred AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS')||'+00:00','calendarDate',calendar_date,'amount',amount::text) ORDER BY id) FROM ${"${S}"}.day_reading WHERE owner_id=1`));
    assert.deepEqual(sqlRows,expectedRows);
    const reportOracle=(table,day)=>JSON.parse(f.sql(`SELECT json_agg(json_build_object('group0',category,'group1',d,'count',n,'sum',total::text) ORDER BY category,d) FROM (SELECT category,${day} d,count(*) n,sum(amount)::numeric(38,2) total FROM ${"${S}"}.${table} WHERE owner_id=1 GROUP BY category,d) groups`));
    const utc=reportOracle("day_reading","(occurred AT TIME ZONE 'UTC')::date");
    const civil=reportOracle("calendar_reading","calendar_date");
    assert.deepEqual(utc,[{group0:"Fold",group1:"2026-11-01",count:4,sum:"15.00"},{group0:"Spring",group1:"2026-03-08",count:2,sum:"48.00"}]);
    assert.deepEqual(civil,[{group0:"Fold",group1:"2026-10-31",count:1,sum:"1.00"},{group0:"Fold",group1:"2026-11-01",count:3,sum:"14.00"},{group0:"Spring",group1:"2026-03-08",count:2,sum:"48.00"}]);
    async function observed(){
      const fresh=await tsClient(f,"reader");
      const rows=(await fresh.read(q)).rows;
      const utcRows=(await fresh.report("DayReading")).rows,civilRows=(await fresh.report("CalendarReading")).rows;
      const py=pythonRun(f,`
rows=binding.read_day_reading(client,json.loads(os.environ["Q"]))
print(json.dumps({"rows":rows,"utc":binding.report_day_reading(client),"civil":binding.report_calendar_reading(client)}))
`,{token:"reader",env:{Q:JSON.stringify(q)}});
      assert.deepEqual({rows,utc:utcRows,civil:civilRows},{rows:sqlRows,utc,civil});
      assert.deepEqual(py,{rows:sqlRows,utc,civil});
    }
    await observed();await f.restart();await observed();
    assert.deepEqual(counts(),[7,7,7]);
  }finally{await f.stop()}
});
