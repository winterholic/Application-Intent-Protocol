// Cross-language checker selection is owned by the stdlib Python resolver.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {join} from "node:path";

export function resolvePythonCheckers(root) {
  const resolved=spawnSync("python3",[join(root,"scripts/python_typecheck_tools.py"),"all"],{
    cwd:root,encoding:"utf8",timeout:45000,maxBuffer:1<<20,
  });
  assert.equal(resolved.error,undefined,String(resolved.error));
  assert.equal(resolved.status,0,resolved.stderr);
  const result=JSON.parse(resolved.stdout);
  assert.ok(Array.isArray(result.mypy)&&result.mypy.length>0,"pinned mypy runner required");
  assert.ok(result.pyright===null||(Array.isArray(result.pyright)&&result.pyright.length>0),"invalid pyright resolver output");
  return result;
}
