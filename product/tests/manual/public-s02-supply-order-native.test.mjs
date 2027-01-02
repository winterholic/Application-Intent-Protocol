// Public S02 exploratory native implementation; no external provider or comparator.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {binary,cleanupTemp,run,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const phases=["initial","change1","change2"];
const root=new URL("../../examples/public-s02-supply-order/",import.meta.url);
const seed="INSERT INTO ${S}.grower(id,fixture_operator) VALUES (1,false),(2,true); INSERT INTO ${S}.supply_stock(id,sku,unit_cents,available,reserved,committed) VALUES (1,'mulch',101,20,0,0),(2,'stakes',7,10,0,0);";
after(cleanupTemp);
for(const [phaseIndex,phase] of phases.entries())for(const wire of ["decimal","safe"])test("public S02 native order "+phase+" "+wire,{timeout:120000},async()=>{
 const definition=readFileSync(new URL(phase+"/app.aip",root),"utf8");
 const {placement}=await import(new URL(phase+"/request.mjs",root).href);
 const f=await startFixture({definition,seed,wire,actors:{buyer:1,fixture:2},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?Number(n):String(n),tier=phaseIndex>0,cancel=phaseIndex>1;
  const buyer=await tsClient(f,"buyer"),operator=await tsClient(f,"fixture");
  const declared=JSON.parse(run(binary,["service","catalog",f.appPath,"--wire",wire,"--public"])).declarations.resources.SupplyOrder;
  assert.deepEqual(Object.keys(declared.apply).sort(),cancel?["cancelA","cancelB","confirm","decline"]:["confirm","decline"]);
  assert.ok(declared.compose.transitions.includes("prepareQuote")&&declared.compose.transitions.includes("reserve"));
  for(const name of declared.compose.transitions)assert.ok(!Object.hasOwn(declared.apply,name));
  const query={read:"SupplyOrder",select:["id","code","firstCode","secondCode","stockA","stockB","qtyA","qtyB","unitA","unitB","totalA","totalB","state",...(tier?["discountA","discountB"]:[]),...(cancel?["activeA","activeB"]:[])],sort:[{field:"id",dir:"asc"}]};
  const stockQuery={read:"SupplyStock",select:["id","sku","unitCents","available","reserved","committed"],sort:[{field:"id",dir:"asc"}]};
  const inputs=(code,stockA,qtyA,stockB,qtyB)=>({owner:id(1),code,firstCode:code+"-a",secondCode:code+"-b",stockA:id(stockA),stockB:id(stockB),qtyA,qtyB});
  const stockSQL=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(available,reserved,committed) ORDER BY id) FROM ${S}.supply_stock"));
  const observe=async(expected)=>{
   const reader=await tsClient(f,"buyer");
   const stocks=(await reader.read(stockQuery)).rows;
   const balances=stocks.map(x=>[x.available,x.reserved,x.committed]);
   assert.deepEqual(balances,expected);
   assert.deepEqual(stockSQL(),expected);
   assert.deepEqual(balances.map(x=>x.reduce((a,b)=>a+b,0)),[20,10],"stock conservation at every observation");
   const orders=(await reader.read(query)).rows;
   assert.equal(orders.length,Number(f.sql("SELECT count(*) FROM ${S}.supply_order")));
   return orders;
  };
  const original=[[20,0,0],[10,0,0]];
  assert.deepEqual(await observe(original),[]);
  const fail=async(request,key,expectedStocks,expectedOrders,expectedCode)=>{
   const r=await f.post("/apply",{request,key},{token:"buyer"});
   assert.equal(r.body.ok,false,JSON.stringify(r.body));
   if(expectedCode!==undefined)assert.equal(r.body.code,expectedCode,JSON.stringify(r.body));
   assert.deepEqual(await observe(expectedStocks),expectedOrders,"ordinary refusal rolls back all reservation/order writes");
  };
  const partial=placement(inputs("uncommitted",1,2,2,2));
  await fail(partial.atomic[0],"draft-direct",original,[],"WIRE.CHECK_FAILED");
  await fail({atomic:[partial.atomic[0]]},"draft-bundle",original,[],"WIRE.CHECK_FAILED");
  const prefix=structuredClone(partial);prefix.atomic[1].steps=[{transition:"prepareQuote"}];
  await fail(prefix,"truncated-compose",original,[],"WIRE.CHECK_FAILED");
  await fail(placement(inputs("insufficient-other",1,3,2,11)),"insufficient-other",original,[]);
  await fail(placement(inputs("insufficient-same",1,12,1,9)),"insufficient-same",original,[]);
  if(tier){
   const incorrect=placement(inputs("wrong-tier",1,4,2,5));
   incorrect.atomic[1].steps.find(x=>x.transition==="tierSecond").transition="tierFirst";
   await fail(incorrect,"wrong-tier",original,[]);
  }
  const request=placement(inputs("first",1,4,2,5));
  const forged=structuredClone(request);forged.atomic[0].values.totalA=999;
  await fail(forged,"incorrect-quote-seed",original,[]);
  const place=async(request,key)=>{
   const r=await buyer.bundle(request,{key});assert.equal(r.ok,true,JSON.stringify(r));
   assert.equal(r.created.length,1);assert.equal(r.created[0].resource,"SupplyOrder");
   assert.equal(typeof r.created[0].id,wire==="safe"?"number":"string");
   return r.created[0].id;
  };
  const first=await place(request,"first");
  assert.equal(await place(request,"first"),first);
  let expected=[[16,4,0],[5,5,0]];
  let orders=await observe(expected);
  const quoted=orders[0];
  assert.equal(quoted.id,first);assert.equal(quoted.state,"reserved");
  assert.deepEqual([quoted.unitA,quoted.unitB,quoted.totalA,quoted.totalB],[101,7,404,tier?31:35]);
  if(tier)assert.deepEqual([quoted.discountA,quoted.discountB],[0,4]);
  // The exact compose-only stages are named publicly only in that contract;
  // direct apply must fail even against a real visible committed order.
  for(const name of declared.compose.transitions){
   await fail({apply:"SupplyOrder."+name,target:{ids:[first]}},"standalone-"+name,expected,orders,"WIRE.NOT_EXPOSED");
  }
  await fail({compose:"SupplyOrder",targets:{ids:[first]},steps:[{transition:"prepareQuote"}]},"restart-placement",expected,orders,"WIRE.INVALID_STATE");
  const apply=async(client,operation,target,key)=>{
   const r=await client.apply({apply:"SupplyOrder."+operation,target:{ids:[target]}},{key});
   assert.equal(r.ok,true,JSON.stringify(r));return r;
  };
  const reject=async(token,operation,target,key,expectedStocks,expectedOrders)=>{
   const r=await f.post("/apply",{request:{apply:"SupplyOrder."+operation,target:{ids:[target]}},key},{token});
   assert.equal(r.body.ok,false,JSON.stringify(r.body));
   assert.deepEqual(await observe(expectedStocks),expectedOrders);
  };
  await reject("buyer","confirm",first,"not-fixture",expected,orders);
  if(cancel){
   await apply(buyer,"cancelA",first,"cancel-first-a");
   await apply(buyer,"cancelA",first,"cancel-first-a");
   expected=[[20,0,0],[5,5,0]];
   orders=await observe(expected);
   assert.deepEqual([orders[0].activeA,orders[0].activeB],[false,true]);
   assert.deepEqual([orders[0].totalA,orders[0].totalB],[quoted.totalA,quoted.totalB]);
   await reject("buyer","cancelB",first,"second-cancel",expected,orders);
  }
  await apply(operator,"confirm",first,"confirm-first");
  await apply(operator,"confirm",first,"confirm-first");
  expected=cancel?[[20,0,0],[5,0,5]]:[[16,0,4],[5,0,5]];
  orders=await observe(expected);assert.equal(orders[0].state,"confirmed");
  await reject("fixture","decline",first,"opposite-first",expected,orders);
  if(cancel)await reject("buyer","cancelB",first,"terminal-cancel",expected,orders);
  const secondRequest=placement(inputs("same-sku",1,5,1,2));
  const second=await place(secondRequest,"same-sku");
  expected=cancel?[[13,7,0],[5,0,5]]:[[9,7,4],[5,0,5]];
  orders=await observe(expected);
  const same=orders[1];
  assert.equal(same.id,second);assert.equal(same.stockA,same.stockB);
  assert.deepEqual([same.totalA,same.totalB],[tier?454:505,202],"per-line quantity, with half-up tie 505/10");
  if(tier)assert.deepEqual([same.discountA,same.discountB],[51,0]);
  if(cancel){
   await apply(buyer,"cancelB",second,"cancel-second-b");
   expected=[[15,5,0],[5,0,5]];orders=await observe(expected);
   assert.deepEqual([orders[1].activeA,orders[1].activeB],[true,false]);
   await reject("buyer","cancelA",second,"second-cancel-b",expected,orders);
  }
  await apply(operator,"decline",second,"decline-second");
  await apply(operator,"decline",second,"decline-second");
  expected=cancel?[[20,0,0],[5,0,5]]:[[16,0,4],[5,0,5]];
  orders=await observe(expected);
  assert.deepEqual(orders.map(r=>r.state),["confirmed","declined"]);
  assert.deepEqual(orders.map(r=>[r.id,r.totalA,r.totalB]),[[first,quoted.totalA,quoted.totalB],[second,same.totalA,same.totalB]]);
  const py=pythonRun(f,`
rows=binding.read_supply_order(client,json.loads(os.environ["ORDERS"]))
stocks=binding.read_supply_stock(client,json.loads(os.environ["STOCKS"]))
print(json.dumps({"orders":rows,"stocks":stocks}))
`,{token:"buyer",env:{ORDERS:JSON.stringify(query),STOCKS:JSON.stringify(stockQuery)}});
  assert.deepEqual(py.orders,orders);
  assert.deepEqual(py.stocks.map(r=>[r.available,r.reserved,r.committed]),expected);
  console.log(JSON.stringify({phase,wire,orders:orders.map(r=>({code:r.code,state:r.state,quote:[r.totalA,r.totalB]})),balances:expected,illustrationOnly:true}));
 }finally{await f.stop();}
});
