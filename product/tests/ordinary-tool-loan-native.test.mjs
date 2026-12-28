// Exploratory R01 native proof: one-unit stock movement and a dependent loan
// share the checked transition transaction. The apply receipt identifies stock;
// the dependent record's ID is read from its separate declared read.
import assert from "node:assert/strict";
import {writeFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {startFixture,cleanupTemp,root,run} from "../test-support/service-fixture.mjs";

const definition = `
actor Keeper
resource Keeper { fields { id: Id } }
resource ToolStock {
  fields { id: Id; label: Text(1..40); available: Int(0..100) }
  rows read when true
  transition loanOne {
    from available > 0
    allow actor != null
    to available = available - 1
    create ToolLoan { stock = this; units = 1 }
  }
  expose apply loanOne { target id; bulk maxRows 1 }
  expose read {
    select id, label, available
    sort id
    budget { rows 10; depth 1; deadline 2s; cost 100 }
  }
}
resource ToolLoan {
  fields { id: Id; stock: ToolStock; units: Int(1..100) }
  rows read when true
  expose read {
    select id, units
    traverse stock { select id }
    sort id
    budget { rows 10; depth 2; deadline 2s; cost 200 }
  }
}
`;
const seed = `
INSERT INTO \${S}.keeper(id) VALUES (1);
INSERT INTO \${S}.tool_stock(id,label,available) VALUES (1,'clamp',3),(2,'mallet',1),(3,'level',5);
`;
const stockQuery={read:"ToolStock",select:["id","label","available"],sort:[{field:"id",dir:"asc"}]};
const loanQuery={read:"ToolLoan",select:["id","units",{stock:{select:["id"]}}],sort:[{field:"id",dir:"asc"}]};
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test("one-unit stock loan native transaction ("+wire+")",{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,sdkImport:join(root,"product/sdk/index.ts")});
  try {
    const id=n=>wire==="safe"?n:String(n);
    const row=(n,label,available)=>({id:id(n),label,available});
    const loan=(loanId,stockId)=>({id:loanId,units:1,stock:{id:id(stockId)}});
    const initial=[row(1,"clamp",3),row(2,"mallet",1),row(3,"level",5)];
    const mid=[row(1,"clamp",2),initial[1],initial[2]];
    const final=[mid[0],row(2,"mallet",0),initial[2]];
    assert.equal(f.serviceFingerprint,f.fingerprint);
    const {contract}=await import(join(f.dir,"binding.ts"));
    const client=()=>connect(f.base,f.tokens.user,contract);
    const ts=client();
    const persisted=()=>JSON.parse(f.sql("SELECT json_build_object('stock',(SELECT json_agg(json_build_array(id,label,available) ORDER BY id) FROM ${S}.tool_stock),'loans',(SELECT COALESCE(json_agg(json_build_array(id,stock_id,units) ORDER BY id),'[]'::json) FROM ${S}.tool_loan))"));
    const dbStock=rows=>rows.map(r=>[Number(r.id),r.label,r.available]);
    assert.deepEqual((await ts.read(stockQuery)).rows,initial);
    assert.deepEqual((await ts.read(loanQuery)).rows,[]);
    assert.deepEqual(persisted(),{stock:dbStock(initial),loans:[]});

    const req=(n)=>({apply:"ToolStock.loanOne",target:{ids:[id(n)]}});
    const first=await ts.apply(req(1),{key:"ordinary-loan-ts"});
    assert.equal(first.ok,true,JSON.stringify(first));
    assert.deepEqual(first.changed,[id(1)]);
    assert.deepEqual((await ts.read(stockQuery)).rows,mid);
    const fresh=client();
    const firstLoans=(await fresh.read(loanQuery)).rows;
    assert.equal(firstLoans.length,1);
    const firstId=firstLoans[0].id;
    assert.deepEqual(firstLoans,[loan(firstId,1)]);
    assert.deepEqual(persisted(),{stock:dbStock(mid),loans:[[Number(firstId),1,1]]});

    writeFileSync(join(f.dir,"loan.py"),`
import json,sys
sys.path.insert(0,${JSON.stringify(join(root,"product/python"))})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, read_tool_stock, read_tool_loan, apply_tool_stock_loan_one
c=Client(${JSON.stringify(f.base)},${JSON.stringify(f.tokens.user)},contract_fingerprint=CONTRACT_FINGERPRINT)
stock=${JSON.stringify(stockQuery)}
loans=${JSON.stringify(loanQuery)}
before=read_tool_stock(c,stock)
before_loans=read_tool_loan(c,loans)
receipt=apply_tool_stock_loan_one(c,{"ids":[${JSON.stringify(id(2))}]},key="ordinary-loan-py")
print(json.dumps({"before":before,"before_loans":before_loans,"receipt":receipt,"after":read_tool_stock(c,stock),"after_loans":read_tool_loan(c,loans)}))
`);
    const py=JSON.parse(run("python3",[join(f.dir,"loan.py")],{cwd:f.dir,env:{PYTHONDONTWRITEBYTECODE:"1"}}));
    assert.deepEqual(py.before,mid);assert.deepEqual(py.before_loans,firstLoans);
    assert.equal(py.receipt.ok,true,JSON.stringify(py.receipt));assert.deepEqual(py.receipt.changed,[id(2)]);
    assert.deepEqual(py.after,final);
    assert.equal(py.after_loans.length,2);
    const secondId=py.after_loans[1].id;
    assert.notEqual(firstId,secondId);
    const loans=[loan(firstId,1),loan(secondId,2)];
    assert.deepEqual(py.after_loans,loans);
    const expected={stock:dbStock(final),loans:[[Number(firstId),1,1],[Number(secondId),2,1]]};
    assert.deepEqual(persisted(),expected);

    await f.restart();
    const restarted=client();
    assert.deepEqual((await restarted.read(stockQuery)).rows,final);
    assert.deepEqual((await restarted.read(loanQuery)).rows,loans);
    for(const [n,key,original] of [[1,"ordinary-loan-ts",first],[2,"ordinary-loan-py",py.receipt]]) {
      const replay=await restarted.apply(req(n),{key});
      assert.equal(replay.ok,true,JSON.stringify(replay));
      assert.equal(replay.replayed,true,JSON.stringify(replay));
      assert.deepEqual(replay.changed,original.changed);
    }
    assert.deepEqual(persisted(),expected);
    console.log(JSON.stringify({wire,fingerprint:f.fingerprint,expected,receiptKeys:Object.keys(first).sort()}));
  } finally {await f.stop();}
});
