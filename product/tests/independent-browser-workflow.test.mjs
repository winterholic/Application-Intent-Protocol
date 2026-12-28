import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { once } from "node:events";
import { mkdtempSync, mkdirSync, cpSync, readFileSync, writeFileSync, readdirSync, rmSync } from "node:fs";
import { join, dirname } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { test, after } from "node:test";
import { startFixture, cleanupTemp, run, root } from "../test-support/service-fixture.mjs";

const fixtures = join(dirname(fileURLToPath(import.meta.url)), "fixtures/independent-browser");
const stage = mkdtempSync(join(tmpdir(), "aip-independent-browser-"));
after(() => { cleanupTemp(); rmSync(stage, { recursive: true, force: true }); });

function runBrowser(config) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.env.AIP_BROWSER_PYTHON ?? "python3", [join(fixtures, "journey.py")], { stdio: ["pipe", "inherit", "inherit"] });
    const timeout = setTimeout(() => child.kill("SIGKILL"), 120_000);
    child.once("error", error => { clearTimeout(timeout); reject(error); });
    child.once("exit", (code, signal) => {
      clearTimeout(timeout);
      if (code === 0) resolve();
      else reject(new Error(`Browser journey failed: ${code ?? signal}`));
    });
    child.stdin.on("error", reject);
    child.stdin.end(JSON.stringify(config));
  });
}

function staticJs(directory, prefix, files) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    const route = prefix + "/" + entry.name;
    if (entry.isDirectory()) staticJs(path, route, files);
    else if (entry.isFile() && entry.name.endsWith(".js")) files.set(route, ["text/javascript", readFileSync(path)]);
  }
}

test("independent workshop browser consumes built generated SDK and checks persisted results", { timeout: 240_000 }, async () => {
  const baseline = [
    [10, "Circular saw", "wood", 9],
    [12, "Hand plane", "wood", 5],
    [11, "Lathe", "metal", 7],
    [13, "Vise", "metal", 3],
  ];
  const f = await startFixture({
    definition: readFileSync(join(fixtures, "app.aip"), "utf8"),
    actors: { steward: 42 }, python: false,
    seed: "INSERT INTO ${S}.steward(id,name) VALUES (42,'Taylor'); INSERT INTO ${S}.equipment(id,steward_id,label,category,quantity,archived) VALUES " +
      baseline.map(([id,label,category,qty])=>`(${id},42,'${label}','${category}',${qty},false)`).join(",") + ";",
  });
  let server;
  try {
    const sdk = join(stage, "sdk");
    const consumer = join(stage, "consumer");
    const pack = join(stage, "pack");
    mkdirSync(consumer);
    mkdirSync(pack);
    run(process.execPath, [join(root, "product/tools/build-sdk.mjs"), "--out", sdk]);
    const packed = JSON.parse(run("npm", ["pack", "--offline", "--ignore-scripts", "--json", "--pack-destination", pack, sdk]));
    writeFileSync(join(consumer, "package.json"), '{"private":true,"type":"module"}\n');
    run("npm", ["install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", "--prefix", consumer, join(pack, packed[0].filename)]);
    cpSync(join(f.dir, "binding.ts"), join(consumer, "binding.ts"));
    cpSync(join(fixtures, "app.ts"), join(consumer, "app.ts"));
    const tsc = process.env.AIP_BROWSER_TSC ?? join(root, "spikes/spike-0-ts/node_modules/.bin/tsc");
    run(tsc, ["--strict", "--target", "ES2022", "--module", "NodeNext", "--moduleResolution", "NodeNext", join(consumer, "app.ts"), join(consumer, "binding.ts")], { cwd: consumer });
    const files = new Map([["/", ["text/html", readFileSync(join(fixtures, "index.html"))]],
      ["/app.js", ["text/javascript",readFileSync(join(consumer, "app.js"))]],
      ["/binding.js", ["text/javascript",readFileSync(join(consumer, "binding.js"))]]]);
    staticJs(join(consumer, "node_modules/@aip/sdk/product/sdk"), "/sdk/product/sdk", files);
    server = createServer(async (req,res) => {
      try {
        const asset = files.get(req.url);
        if (req.method === "GET" && asset) {
          res.writeHead(200, { "content-type": asset[0] });
          res.end(asset[1]); return;
        }
        // Only the ordinary fixture endpoints are forwarded to the exact isolated local service.
        if (req.method === "POST" && ["/read", "/apply", "/session"].includes(req.url)) {
          const chunks = [];
          for await (const chunk of req) chunks.push(chunk);
          const headers = {};
          for (const name of ["content-type", "authorization", "x-aip-contract", "x-aip-request-id"]) {
            if (req.headers[name]) headers[name] = req.headers[name];
          }
          const response = await fetch(f.base + req.url, { method: "POST", headers, body: Buffer.concat(chunks) });
          res.writeHead(response.status, { "content-type": "application/json", ...(response.headers.get("x-aip-request-id") ? {"x-aip-request-id":response.headers.get("x-aip-request-id")} : {}) });
          res.end(Buffer.from(await response.arrayBuffer())); return;
        }
        res.writeHead(404); res.end();
      } catch { res.writeHead(502); res.end(); }
    });
    server.listen(0,"127.0.0.1");
    await once(server,"listening");
    await runBrowser({ url: `http://127.0.0.1:${server.address().port}/`, token: f.tokens.steward });
    assert.equal(f.sql("SELECT name FROM ${S}.steward WHERE id=42"), "Riley");
    assert.equal(f.sql("SELECT label||'|'||quantity||'|'||archived::text FROM ${S}.equipment WHERE label='Bench drill'"), "Bench drill|11|true");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.equipment WHERE label='Drill'"), "0");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.equipment WHERE archived=false"), "4");
    assert.equal(f.sql("SELECT sum(quantity) FROM ${S}.equipment WHERE category='metal' AND archived=false"), "10");
    assert.equal(f.sql("SELECT string_agg(label||':'||quantity,',' ORDER BY id) FROM ${S}.equipment WHERE archived=false"), "Circular saw:9,Lathe:7,Hand plane:5,Vise:3");
  } finally {
    if (server) { server.closeAllConnections(); await new Promise(done => server.close(done)); }
    await f.stop();
  }
});
