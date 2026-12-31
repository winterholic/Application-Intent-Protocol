import assert from "node:assert/strict";
import { test } from "node:test";
import { markdownCell, parseAuthorArgs, validateUsage } from "../../tools/author-loop/arguments.mjs";

test("author CLI accepts only the documented command-specific arguments",()=>{
  const cases=[
    [["init","notes-archive","./-workspace","--agent","model-a"],"init",["notes-archive","./-workspace"],{agent:"model-a"}],
    [["evaluate","workspace"],"evaluate",["workspace"],{}],
    [["record-usage","workspace","--input","10","--output","5","--source","runtime"],"record-usage",["workspace"],{input:"10",output:"5",source:"runtime"}],
    [["report","--markdown","a","b"],"report",["a","b"],{markdown:true}],
  ];
  for(const [argv,command,positionals,flags] of cases){
    const parsed=parseAuthorArgs(argv);
    assert.equal(parsed.command,command);
    assert.deepEqual(parsed.positionals,positionals);
    assert.deepEqual({...parsed.flags},flags);
  }
  for(const argv of [[],["unknown"],["init","task"],["init","task","ws","extra"],
    ["init","task","ws","--agent"],["init","task","ws","--agent","x","--agent","y"],
    ["evaluate","ws","--markdown"],["evaluate","ws","extra"],["record-usage","ws","--source","--total","5"],
    ["record-usage","ws","--total","1","--total","2"],["record-usage","ws","--unknown","x"],
    ["report","--markdown"],["report","ws","--markdown","--markdown"],["report","ws","--bogus"],
    ["report","-ws"],["report"," "], ["report","--__proto__"]]) assert.throws(()=>parseAuthorArgs(argv),/invalid author-loop arguments/);
});

test("token measurement does not coerce malformed values or trailing separators",()=>{
  assert.equal(validateUsage({input:"10",output:5,source:"runtime"}).totalTokens,15);
  assert.equal(validateUsage({total:0,source:"runtime"}).totalTokens,0);
  assert.equal(validateUsage({total:"900",source:"runtime",input:"10",output:"20"}).totalTokens,900);
  for(const total of [null,true,[],["9"],{},9n,"9\n","9\r","9\u2028"," 9","9 ","-1","1.5","1e3",NaN,Infinity,1e12]){
    assert.throws(()=>validateUsage({total,source:"runtime"}),/non-negative integer/);
  }
  assert.throws(()=>validateUsage({input:"5",source:"runtime"}),/give --total/);
  assert.throws(()=>validateUsage({total:"5",source:" "}),/--source/);
});

test("report cells retain literal text without adding columns or lines",()=>{
  assert.equal(markdownCell("model | alpha\nnext"),"model \\| alpha next");
  assert.equal(markdownCell("<b>& `x`"),"&lt;b&gt;&amp; \\`x\\`");
  assert.equal(markdownCell("a\\b [c] *d*_e"),"a\\\\b \\[c\\] \\*d\\*\\_e");
  assert.equal(markdownCell(0),"0");
});
