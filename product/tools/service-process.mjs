// Shared lifecycle for disposable local service verification processes.
// Keep startup bounded and preserve refusal diagnostics until stdio is drained.
export function validListenAddress(address) {
  const match = typeof address === "string" && /^127\.0\.0\.1:([0-9]+)$/u.exec(address);
  return Boolean(match && match[0] === address && Number(match[1]) >= 1 && Number(match[1]) <= 65535);
}

export function waitForServiceStart(child, { timeoutMs = 20_000, maxBytes = 65_536, accept = line => validListenAddress(line.address) } = {}) {
  const prefix = Buffer.alloc(maxBytes);
  let used = 0, errors = "", refusal, settled = false;
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", chunk => { errors = (errors + chunk).slice(-4096); });
  return new Promise(resolve => {
    const finish = outcome => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      child.removeListener("close", onClose);
      child.stdout.removeListener("data", onData);
      // Drain subsequent output without keeping it in memory.
      child.stdout.resume?.();
      resolve({ ...outcome, errors: errors.slice(-400) });
    };
    const onClose = () => finish(refusal ?? { started: false, code: used ? "BAD_OUTPUT" : "EXITED_WITHOUT_OUTPUT" });
    const onData = chunk => {
      if (settled || refusal) return;
      const bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      const newline = bytes.indexOf(10);
      const length = newline < 0 ? bytes.length : newline;
      if (used + length > maxBytes) return finish({ started: false, code: "BAD_OUTPUT" });
      bytes.copy(prefix, used, 0, length);
      used += length;
      if (newline < 0) return;
      try {
        const line = JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(prefix.subarray(0, used)));
        if (line?.ok === true && line.event === "listening") {
          finish(accept(line) ? { started: true, address: line.address, line } : { started: false, code: "BAD_OUTPUT" });
        } else if (line?.ok === false && typeof line.code === "string") {
          refusal = { started: false, code: line.code, line };
        } else {
          finish({ started: false, code: "BAD_OUTPUT" });
        }
      } catch {
        finish({ started: false, code: "BAD_OUTPUT" });
      }
    };
    const timer = setTimeout(() => finish({ started: false, code: "START_TIMEOUT" }), timeoutMs);
    // Retain the error listener after readiness; a later child error must not
    // become an unhandled EventEmitter exception in the verification process.
    child.on("error", () => finish({ started: false, code: "SPAWN_FAILED" }));
    child.once("close", onClose);
    child.stdout.on("data", onData);
  });
}

export function stopServiceProcess(child, graceMs = 5000) {
  if (child.pid === undefined || child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise((resolve, reject) => {
    let timer, settled = false;
    const finish = error => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      child.off("exit", onExit);
      child.off("error", onError);
      error ? reject(error) : resolve();
    };
    const onExit = () => finish();
    const onError = () => finish(new Error("cannot signal owned service"));
    const signal = name => {
      try { child.kill(name); } catch { onError(); }
    };
    child.once("exit", onExit);
    child.once("error", onError);
    timer = setTimeout(() => {
      timer = setTimeout(() => finish(new Error("owned service did not exit after SIGKILL")), graceMs);
      signal("SIGKILL");
    }, graceMs);
    if (child.exitCode !== null || child.signalCode !== null) finish();
    else signal("SIGTERM");
  });
}
