import { spawn } from "node:child_process";

const LOG_LIMIT = 16 * 1024;
const tail = (previous, chunk) => (previous + chunk).slice(-LOG_LIMIT);

export function stopService(child, graceMs = 2000) {
  return new Promise((resolve, reject) => {
    if (child.exitCode !== null || child.signalCode !== null || child.pid === undefined) return resolve();
    let hardTimer;
    const finish = (error) => {
      clearTimeout(softTimer);
      clearTimeout(hardTimer);
      child.removeListener("exit", exited);
      error ? reject(error) : resolve();
    };
    const exited = () => finish();
    const softTimer = setTimeout(() => {
      child.kill("SIGKILL");
      hardTimer = setTimeout(() => finish(new Error("service did not exit after SIGKILL")), graceMs);
    }, graceMs);
    child.once("exit", exited);
    child.kill("SIGTERM");
  });
}

export async function startServiceProcess(binary, args, options, timeoutMs = 20_000) {
  const child = spawn(binary, args, { ...options, stdio: ["ignore", "pipe", "pipe"] });
  let stderr = "";
  const prefix = Buffer.alloc(LOG_LIMIT);
  let prefixLength = 0;
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", chunk => { stderr = tail(stderr, chunk); });
  try {
    return await new Promise((resolve, reject) => {
      const finish = (error, message) => {
        clearTimeout(timer);
        child.stdout.removeListener("data", onData);
        child.removeListener("exit", onExit);
        error ? reject(error) : resolve({ child, message, log: () => stderr });
      };
      const onExit = code => finish(new Error(`service exited before readiness: ${code}`));
      const onData = chunk => {
        const newline = chunk.indexOf(0x0a);
        const length = newline < 0 ? chunk.length : newline;
        if (prefixLength + length > LOG_LIMIT) return finish(new Error("oversized service readiness record"));
        chunk.copy(prefix, prefixLength, 0, length);
        prefixLength += length;
        if (newline < 0) return;
        try {
          const message = JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(prefix.subarray(0, prefixLength)));
          const port = typeof message?.address === "string" && /^127\.0\.0\.1:([1-9][0-9]{0,4})$/u.exec(message.address);
          if (message?.ok !== true || message.event !== "listening" || !port || port[0] !== message.address || Number(port[1]) > 65535
              || typeof message.fingerprint !== "string" || message.fingerprint.length !== 64 || !/^[a-f0-9]{64}$/u.test(message.fingerprint)
              || message.idWire !== "decimal-string-v13" || message.authentication !== "jwt-access-token") {
            throw new Error("service refused readiness");
          }
          finish(null, message);
        } catch {
          finish(new Error("invalid or refused service readiness record"));
        }
      };
      const timer = setTimeout(() => finish(new Error("service readiness deadline exceeded")), timeoutMs);
      child.on("error", () => finish(new Error("service process error")));
      child.once("exit", onExit);
      child.stdout.on("data", onData);
    });
  } catch (error) {
    try { await stopService(child); }
    catch { throw Object.assign(new Error("service startup cleanup failed"), { code: "SERVICE_CLEANUP_FAILED" }); }
    throw error;
  } finally {
    // Keep draining stdout, even after the readiness record, without retaining it.
    child.stdout.resume();
  }
}
