import { Worker } from "node:worker_threads";

export async function fault(input, ctx) {
  // The committed outcome the fault must not lose. The key makes a retry replay the receipt instead of writing again.
  await ctx.data.apply("Counter", "record", [input.id], "record-seven", { hits: 7 });
  switch (input.mode) {
    case "ok":
      return { done: "ok" };
    case "exit":
      process.exit(3);
    case "memory": {
      const held = [];
      for (;;) held.push(Buffer.alloc(16 * 1024 * 1024, 1));
    }
    case "threads": {
      // Each thread counts against pids.max. Creation failures arrive as asynchronous `error` events.
      const threads = [];
      let online = 0;
      for (let i = 0; i < 200; i++) {
        try {
          const thread = new Worker("setTimeout(() => {}, 60000)", { eval: true });
          thread.on("error", () => {});
          thread.on("online", () => { online += 1; });
          threads.push(thread);
        } catch {
          break;
        }
      }
      await new Promise((resolve) => setTimeout(resolve, 1500));
      const started = online;
      await Promise.all(threads.map((thread) => thread.terminate().catch(() => {})));
      return { done: `started ${started}` };
    }
    default:
      throw ctx.reject("UNKNOWN_MODE", "unknown mode");
  }
}
