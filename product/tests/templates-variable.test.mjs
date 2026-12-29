// The actual template runner, using a controlled fixture adapter (no database or compiler needed).
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import * as tools from "../tools/templates.mjs";

const original = { templates: tools.templatesDir, cookbook: join(tools.root, "product/COOKBOOK.md") };

test("the committed firstId starter retains exact decimal string substitution and step behavior", async () => {
  tools.relocate(original);
  const template = tools.loadTemplate("private-notes");
  const calls = [], sqlCalls = [];
  let stopped = 0;
  const fixtureModule = {
    async startFixture(config) {
      assert.equal(config.definition, template.files["app.aip"]);
      assert.equal(config.seed, template.files["seed.sql"]);
      assert.deepEqual(config.actors, template.meta.actors);
      assert.equal(config.wire, "decimal");
      assert.equal(config.python, true);
      return {
        sql(query) {
          sqlCalls.push(query);
          if (query === template.meta.vars.firstId) return "71";
          assert.equal(query, "SELECT count(*) FROM ${S}.note");
          return "1";
        },
        async post(route, body, options) {
          const expected = template.meta.steps[calls.length];
          calls.push({ route, body, options });
          assert.equal(route, expected.post);
          assert.deepEqual(options, { token: expected.actor });
          return { body: { ...expected.expect } };
        },
        async stop() { stopped++; },
      };
    },
  };
  const result = await tools.runTemplate("private-notes", fixtureModule);
  assert.ok(result.every(step => step.ok), JSON.stringify(result));
  assert.equal(result.length, 7);
  assert.deepEqual(sqlCalls, ["SELECT count(*) FROM ${S}.note", template.meta.vars.firstId, template.meta.vars.firstId]);
  for (const index of [4, 5]) assert.deepEqual(calls[index].body.request.target.ids, ["71"]);
  assert.equal(stopped, 1);
});

test("variables substitute complete original tokens as literal strings; never reinterpret SQL text", async (t) => {
  const temp = mkdtempSync(join(tmpdir(), "aip-template-vars-"));
  const templates = join(temp, "templates"), dir = join(templates, "sample");
  mkdirSync(dir, { recursive: true });
  const text = '한글 "quote" \\ path\nline\t$& $$ $\x60 $\x27 $idLong';
  const vars = { id:"SELECT id", idLong:"SELECT other_id", text:"SELECT label", dynamic:"SELECT counter",
                 bad:"", wrong:7 };
  const steps = [
    { name:"prefix and repetition", body:{ first:"$id", long:"$idLong", embedded:"pre/$id/$idLong/post",
                                          nested:[{ again:"$id" },true,123,null] } },
    { name:"literal SQL text", body:{ value:"$text", embedded:"[$text]-$idLong", key:"$idLong", dollar:"$9.50" } },
    { name:"historical string key", body:{ "item-$id":"$idLong" } },
    { name:"fresh lookup first step", body:{ first:"$dynamic", repeat:"$dynamic" } },
    { name:"fresh lookup second step", body:{ first:"$dynamic" } },
    { name:"missing variable", body:{ good:"$id", bad:"$missing" } },
    { name:"empty query", body:{ bad:"$bad" } },
    { name:"wrong query type", body:{ bad:"$wrong" } },
    { name:"following step succeeds", body:{ normal:"$id", nontext:[42,false,null] } },
  ].map(step => ({ actor:"visitor", post:"/read", expect:{ok:true}, ...step }));
  const meta = {title:"Independent sample",summary:"Tests existing variable substitution only",
                actors:{visitor:1},vars,steps};
  writeFileSync(join(dir,"app.aip"),"resource Visitor { fields { id: Id } }\nactor Visitor\n");
  writeFileSync(join(dir,"aip.app.json"), JSON.stringify({name:"sample",definition:"app.aip"}));
  writeFileSync(join(dir,"seed.sql"),"-- controlled fixture, not executed SQL\n");
  writeFileSync(join(dir,"template.json"),JSON.stringify(meta));
  const calls = [], sqlCalls = [];
  let stopped = 0, dynamic = 0, starts = 0;
  try {
    tools.relocate({templates,cookbook:join(temp,"COOKBOOK.md")});
    const result = await tools.runTemplate("sample", {
      async startFixture(config) {
        starts++;
        assert.equal(config.python,true);
        assert.equal(config.wire,"decimal");
        return {
          sql(query) {
            sqlCalls.push(query);
            if (query === vars.id) return "8";
            if (query === vars.idLong) return "81";
            if (query === vars.text) return text;
            if (query === vars.dynamic) return String(++dynamic);
            throw new Error("unexpected query " + query);
          },
          async post(route, body, options) {
            assert.equal(route,"/read");
            assert.deepEqual(options,{token:"visitor"});
            calls.push(body);
            return {body:{ok:true}};
          },
          async stop() { stopped++; },
        };
      },
    });
    await t.test("complete token names and repetition", () => {
      assert.deepEqual(calls[0], {
        first:"8",long:"81",embedded:"pre/8/81/post",nested:[{again:"8"},true,123,null],
      });
    });
    await t.test("SQL text stays literal, including quotes, backslash, line breaks and dollar tokens", () => {
      assert.deepEqual(calls.find(body=>Object.hasOwn(body,"value")), {
        value:text,embedded:"["+text+"]-81",key:"81",dollar:"$9.50",
      });
    });
    await t.test("existing string-key interpolation", () => {
      assert.deepEqual(calls.find(body=>Object.keys(body).some(key=>key.startsWith("item-"))), {"item-8":"81"});
    });
    await t.test("one lookup per token per step, not a cross-step cache", () => {
      assert.deepEqual(calls.find(body=>Object.hasOwn(body,"repeat")), {first:"1",repeat:"1"});
      assert.deepEqual(calls.find(body=>body.first==="2"), {first:"2"});
      assert.equal(dynamic,2);
    });
    await t.test("missing or invalid declared variables fail before query or post", () => {
      assert.equal(result[5].why,"step uses $missing but template.json has no vars.missing");
      assert.equal(result[6].why,"step uses $bad but template.json vars.bad must be a non-empty SQL string");
      assert.equal(result[7].why,"step uses $wrong but template.json vars.wrong must be a non-empty SQL string");
      assert.equal(calls.some(body=>Object.hasOwn(body,"bad")),false);
      assert.deepEqual(sqlCalls,[vars.id,vars.idLong,vars.text,vars.idLong,vars.id,vars.idLong,
                                 vars.dynamic,vars.dynamic,vars.id]);
    });
    await t.test("failed steps do not stop following steps, fixture cleanup remains intact", () => {
      assert.deepEqual(result.map(x=>x.ok),[true,true,true,true,true,false,false,false,true],JSON.stringify(result));
      assert.deepEqual(calls.at(-1),{normal:"8",nontext:[42,false,null]});
      assert.equal(calls.length,6);
      assert.equal(starts,1);
      assert.equal(stopped,1);
    });
  } finally {
    tools.relocate(original);
    rmSync(temp,{recursive:true,force:true});
  }
});
