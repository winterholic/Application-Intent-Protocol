// FINAL-09 공용 도구: 공식 CLI(`aip service serve`)로 띄운 서비스에 대한 시나리오 시험이 함께 쓴다.
// 서비스 기동은 product/test-support/service-fixture.mjs(check → gen → init → principal bind → serve)를 그대로 쓰고,
// 여기서는 SDK 소비자(생성 TypeScript binding, 공식 Python SDK), 로컬 fake provider, 대기 도구만 더한다.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { isAbsolute, join } from "node:path";
import { root } from "../test-support/service-fixture.mjs";

// Default source-mode tests remain unchanged. An explicit installed-mode
// receipt must use the requested installed paths, never fall back to source.
const installedTsSdk = process.env.AIP_INSTALLED_TS_SDK;
const installedPythonSdk = process.env.AIP_INSTALLED_PY_SDK;
if (installedTsSdk !== undefined) assert.ok(isAbsolute(installedTsSdk), "installed TypeScript SDK path must be absolute");
if (installedPythonSdk !== undefined) assert.ok(isAbsolute(installedPythonSdk), "installed Python SDK directory must be absolute");
export const sdkEntry = installedTsSdk ?? join(root, "product/sdk/index.ts");

export async function until(what, check, { tries = 300, ms = 100 } = {}) {
  let last;
  for (let i = 0; i < tries; i++) {
    last = await check();
    if (last) return last;
    await new Promise((resolve) => setTimeout(resolve, ms));
  }
  assert.fail(`timed out waiting for ${what}`);
}

/** 생성 TypeScript binding(`aip service gen`)을 제품 SDK 소스에 연결해 `connect`로 연다. */
export async function tsClient(fixture, token = "user") {
  const binding = await import(`file://${join(fixture.dir, "binding.ts")}?${Math.random()}`);
  const { connect } = await import(`file://${sdkEntry}`);
  return connect(fixture.base, fixture.tokens[token] ?? token, binding.contract);
}

/** 공식 Python SDK와 생성 binding으로 실행한다. 기본 source mode 또는 명시적 설치 환경의 실제 import를 검증한다. */
export function pythonRun(fixture, script, { token = "user", env = {} } = {}) {
  const sourceImport = installedPythonSdk === undefined ? `sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})` : "";
  // Installed mode uses the actual selected interpreter/venv's import system;
  // no source or alternate SDK path is inserted into sys.path.
  const installedCheck = installedPythonSdk === undefined ? "" : `
from pathlib import Path
import aip_sdk
installed_file = Path(aip_sdk.__file__).resolve()
assert installed_file.is_relative_to(Path(${JSON.stringify(installedPythonSdk)}).resolve()), 'unexpected installed SDK path'
assert installed_file.is_relative_to(Path(sys.prefix).resolve()), 'SDK is not installed in the selected interpreter environment'
`;
  const preamble = `
import json, os, sys
${sourceImport}
sys.path.insert(0, ${JSON.stringify(fixture.dir)})
from aip_sdk import connect
${installedCheck}
import binding
client = connect(os.environ["AIP_BASE"], os.environ["AIP_TOKEN"], binding.CONTRACT_FINGERPRINT)
`;
  const result = spawnSync("python3", ["-I", "-c", preamble + script], {
    encoding: "utf8", timeout: 120_000,
    env: { PATH: process.env.PATH, AIP_BASE: fixture.base, AIP_TOKEN: fixture.tokens[token] ?? token, ...env },
  });
  assert.equal(result.status, 0, `python failed:\n${result.stdout}\n${result.stderr}`);
  const lines = result.stdout.trim().split("\n");
  return JSON.parse(lines[lines.length - 1]);
}

/** 로컬 fake provider. 받은 요청을 기록하고 `handler`로 응답을 정한다. 시험 소유 서버이므로 실제 provider 성공으로 세지 않는다. */
export async function fakeProvider(handler) {
  const requests = [];
  const server = createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const record = { method: req.method, url: req.url, headers: req.headers, body: Buffer.concat(chunks).toString("utf8") };
      requests.push(record);
      Promise.resolve().then(() => handler(record, requests.length)).then(
        (reply) => { res.writeHead(reply.status ?? 200, { "content-type": "application/json", ...(reply.headers ?? {}) }); res.end(JSON.stringify(reply.body ?? {})); },
        () => { res.destroy(); },
      );
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  return { url: `http://127.0.0.1:${port}`, requests, close: () => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }) };
}

/** SSE(`POST /events/subscribe`)를 열어 이벤트를 모으는 소비자. `body`를 주면 읽기 결과 구독(`{query, contractFingerprint}`)처럼 다른 본문을 보낸다. */
export async function sseSubscribe(fixture, token, stream, { after = "0", body } = {}) {
  const controller = new AbortController();
  const response = await fetch(`${fixture.base}/events/subscribe`, {
    method: "POST", signal: controller.signal,
    headers: { authorization: `Bearer ${fixture.tokens[token] ?? token}`, "content-type": "application/json", accept: "text/event-stream", "x-aip-contract": fixture.fingerprint },
    body: JSON.stringify(body ?? { stream, after, contractFingerprint: fixture.fingerprint }),
  });
  const seen = { status: response.status, events: [], errors: [], frames: [], ended: false };
  if (response.status !== 200 || !response.headers.get("content-type")?.includes("text/event-stream")) {
    seen.body = await response.text();
    return { seen, close() {} };
  }
  (async () => {
    const decoder = new TextDecoder();
    let buffer = "";
    try {
      for await (const chunk of response.body) {
        buffer += decoder.decode(chunk, { stream: true });
        let split;
        while ((split = buffer.indexOf("\n\n")) >= 0) {
          const frame = buffer.slice(0, split);
          buffer = buffer.slice(split + 2);
          const type = frame.match(/^event: (.*)$/mu)?.[1];
          const data = frame.match(/^data: (.*)$/mu)?.[1];
          const id = frame.match(/^id: (.*)$/mu)?.[1];
          seen.frames.push(frame);
          if (!data) continue;
          const parsed = JSON.parse(data);
          if (type === "error" || parsed.ok === false) seen.errors.push(parsed);
          else seen.events.push({ type, id, data: parsed });
        }
      }
    } catch { /* aborted */ }
    seen.ended = true;
  })();
  return { seen, close: () => controller.abort() };
}
