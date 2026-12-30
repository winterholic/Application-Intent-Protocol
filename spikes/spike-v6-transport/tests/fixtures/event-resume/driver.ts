// Live-server driver for the TypeScript SDK event consumer. The Rust test sends one JSON command per stdin line and reads one
// JSON line per outcome from stdout, so both SDK languages are exercised through the same scenario.
import readline from "node:readline";
import { connect, consumeEventWebSocket } from "../../../../../product/sdk/index.ts";

const env = (name: string): string => {
  const value = process.env[name];
  if (!value) throw new Error(`missing ${name}`);
  return value;
};
const base = env("AIP_BASE"), wsBase = env("AIP_WS_BASE"), token = env("AIP_TOKEN"), fingerprint = env("AIP_FINGERPRINT"), origin = env("AIP_ORIGIN");
const out = (value: unknown) => process.stdout.write(JSON.stringify(value) + "\n");

// Node's global WebSocket sends no Origin by default; the service requires one, as a browser would send.
class OriginSocket extends WebSocket {
  constructor(url: string | URL) { super(url, { headers: { origin } } as never); }
}

const binding = {
  fingerprint,
  idWire: "safe-number-v13" as const,
  readDescriptors: {},
  operations: {
    count: {
      input: { text: { type: "Text", nullable: false, range: [1, 1000] as const } },
      output: { length: { type: "Int", nullable: false, range: [0, 1000] as const } },
      lifetime: "durable" as const, effect: "none" as const, deadlineMs: 10000, dependencies: { worker: [], authorization: ["database"] },
    },
  },
};
const client = connect(base, token, binding as never) as any;

async function sessionExpiresAtMs(): Promise<number> {
  const response = await fetch(`${base}/session`, { method: "POST", headers: { authorization: `Bearer ${token}`, "content-type": "application/json" }, body: "{}" });
  const body = await response.json() as { remainingMs: number };
  return Date.now() + body.remainingMs;
}

let controller: AbortController | undefined;
let running: Promise<void> | undefined;
const lines = readline.createInterface({ input: process.stdin });
for await (const line of lines) {
  const command = JSON.parse(line);
  if (command.cmd === "consume") {
    controller = new AbortController();
    const signal = controller.signal;
    const expires = await sessionExpiresAtMs();
    running = (async () => {
      try {
        const cursor = await consumeEventWebSocket({
          url: `${wsBase}/events/socket`, token, sessionExpiresAtMs: expires, signal, WebSocket: OriginSocket as never,
          subscription: { stream: "notifications", after: command.after, contractFingerprint: fingerprint },
          reconnect: { maxReconnects: command.maxReconnects, initialDelayMs: command.initialDelayMs, maxDelayMs: command.maxDelayMs },
          onEvent: event => { out({ kind: "event", cursor: event.cursor, payload: event.payload }); },
        });
        out({ kind: "stopped", cursor });
      } catch (error: any) {
        out({ kind: "terminal", code: error.code, lastCursor: error.lastCursor });
      }
    })();
  } else if (command.cmd === "abort") {
    controller?.abort();
    await running;
  } else if (command.cmd === "head") {
    try { out({ kind: "head", cursor: await client.events.head("notifications") }); }
    catch (error: any) { out({ kind: "head-error", code: error.code }); }
  } else if (command.cmd === "read") {
    try {
      const page = await client.events.read("notifications", { after: command.after });
      out({ kind: "read", cursors: page.events.map((event: any) => event.cursor) });
    } catch (error: any) { out({ kind: "read-error", code: error.code }); }
  } else if (command.cmd === "exit") {
    controller?.abort();
    await running;
    process.exit(0);
  }
}
