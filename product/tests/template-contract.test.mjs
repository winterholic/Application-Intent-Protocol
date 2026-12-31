import assert from "node:assert/strict";
import { test } from "node:test";
import { assertTemplateReply, interpolateTemplateBody, validateTemplateStep } from "../tools/template-contract.mjs";
const template = {meta:{actors:{alice:1},vars:{id:"select id",other:"select other"}}};
const step = {name:"example",actor:"alice",post:"/read",body:{id:"$id"},expect:{ok:true}};

test("step admission checks own actors and exact expectation types", () => {
  validateTemplateStep(template,step);
  for (const patch of [null, {actor:"toString"}, {actor:"constructor"}, {name:" "}, {post:"/unknown"}, {body:undefined},
    {expect:{ok:true,rows:null}}, {expect:{ok:true,rows:false}}, {expect:{ok:true,replayed:1}}, {expect:{ok:true,code:""}},
    {expect:{ok:true,unknown:true}}, {expect:{ok:"true"}}, {sql:{query:"select 1",equals:1}}, {sql:{query:"",equals:"1"}}]) {
    assert.throws(()=>validateTemplateStep(template,patch===null?null:{...step,...patch}));
  }
  validateTemplateStep(template,{...step,expect:{ok:true,replayed:false,rows:[]},sql:{query:"select 1",equals:""}});
});

test("reply comparison preserves object subsets but never confuses arrays or inherited keys", () => {
  assertTemplateReply({ok:true,rows:[{id:1,extra:"kept"}]},{ok:true,rows:[{id:1}]});
  assertTemplateReply({ok:true,rows:[],replayed:false},{ok:true,rows:[],replayed:false});
  assertTemplateReply({ok:false,code:"WIRE.CONFLICT"},{ok:false,code:"WIRE.CONFLICT"});
  for(const [reply,want] of [
    [{ok:true,rows:[[]]},{ok:true,rows:[{}]}],
    [{ok:true,rows:[Object.create({id:1})]},{ok:true,rows:[{id:1}]}],
    [{ok:true,rows:[{}]},{ok:true,rows:[{id:1}]}],
    [{ok:true,rows:[{}]},{ok:true,rows:[]}],
    [{ok:true},{ok:true,replayed:false}],
    [{ok:true,replayed:true},{ok:true,replayed:false}],
    [{ok:true,replayed:false},{ok:true,replayed:true}],
    [{ok:false,code:"OTHER"},{ok:false,code:"WIRE.CONFLICT"}],
    [null,{ok:true}],
  ]) assert.throws(()=>assertTemplateReply(reply,want));
});

test("literal substitution rejects ambiguous keys at any depth and preserves valid values", () => {
  const calls=[];
  const fixture={sql(query){calls.push(query);return "same";}};
  assert.throws(()=>interpolateTemplateBody(template,{nested:{"$id":1,same:2}},fixture),/duplicate object keys/);
  assert.throws(()=>interpolateTemplateBody(template,{"$id":1,"$other":2},fixture),/duplicate object keys/);
  assert.deepEqual(interpolateTemplateBody(template,{"$id":"$id",nested:{"$other":"$id"}},fixture),{same:"same",nested:{same:"same"}});
  const literal=interpolateTemplateBody(template,{"$id":"$id"},{sql(){return "__proto__";}});
  assert.equal(Object.hasOwn(literal,"__proto__"),true);
  assert.equal(Object.getPrototypeOf(literal),Object.prototype);
  assert.equal(literal.__proto__,"__proto__");
  assert.equal(calls.length,5);
});
