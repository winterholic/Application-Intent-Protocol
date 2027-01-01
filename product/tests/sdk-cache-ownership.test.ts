import assert from "node:assert/strict";
import {test} from "node:test";
import {createCache} from "../sdk/engine/cache.ts";
test("formal cache snapshots nested result trees and separates each caller",async()=>{
 const cache=createCache({now:()=>0});
 const source={record:{values:[{label:"first"}]}};
 const query={read:"Fixture",select:["record"]};
 let calls=0;
 const fetch=async()=>{calls++;return {rows:[source],deps:["Fixture"],maxAgeMs:1000};};
 const first=await cache.read(query,fetch);
 source.record.values[0].label="mutated";
 const second=await cache.read(query,fetch);
 assert.equal(calls,1);
 assert.deepEqual(first.rows,[{record:{values:[{label:"first"}]}}]);
 assert.deepEqual(second.rows,first.rows);
 assert.notEqual(first.rows,second.rows);
 assert.notEqual(first.rows[0],second.rows[0]);
 for(const result of [first,second]){
  const row=result.rows[0] as typeof source;
  assert.ok(Object.isFrozen(result.rows));
  assert.ok(Object.isFrozen(row.record));
  assert.ok(Object.isFrozen(row.record.values[0]));
 }
 cache.onWrite({status:"ok",changed:["Fixture"]});
 assert.deepEqual((await cache.read(query,fetch)).rows,[source]);
 assert.equal(calls,2);
});
