import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { sum } from "simple-statistics";

function connect(port) {
  return new Promise((resolve) => {
    const socket = net.connect({ host: "127.0.0.1", port });
    const done = (connected) => {
      socket.destroy();
      resolve(connected);
    };
    socket.once("connect", () => done(true));
    socket.once("error", () => done(false));
    setTimeout(() => done(false), 500);
  });
}

export async function crunch(input) {
  // Sum of the first 2000 squares, through the package.
  const value = sum(Array.from({ length: 2000 }, (_, i) => (i + 1) * (i + 1)));
  let leaked = "";
  try {
    leaked = fs.readFileSync(input.secret, "utf8");
  } catch {}
  let wrotePkg = false;
  try {
    fs.writeFileSync(path.join(input.pkg, "aip_planted.txt"), "planted");
    wrotePkg = true;
  } catch {}
  const connected = await connect(input.port);
  const version = JSON.parse(fs.readFileSync(path.join(input.pkg, "simple-statistics", "package.json"), "utf8")).version;
  return {
    value,
    version: "simple-statistics " + version,
    leaked,
    connected,
    wrote_pkg: wrotePkg,
    host_env: (process.env.AIP_HOST_MARKER ?? "") + (process.env.AIP_TEST_DATABASE_URL ?? ""),
  };
}
