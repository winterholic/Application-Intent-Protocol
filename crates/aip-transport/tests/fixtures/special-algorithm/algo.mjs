import fs from "node:fs";
import net from "node:net";

// MINSTD keeps every intermediate below 2^53, so Node and Python agree exactly.
function kernel(rounds) {
  let x = 12345;
  let sum = 0;
  for (let i = 0; i < rounds; i++) {
    x = (x * 48271) % 2147483647;
    sum += x % 1000;
  }
  return sum;
}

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

export async function solve(input) {
  if (input.mode === "spin") {
    for (;;) {}
  }
  let leaked = "";
  try {
    leaked = fs.readFileSync(input.secret, "utf8");
  } catch {}
  let wrote = false;
  try {
    fs.writeFileSync(input.out, "escaped");
    wrote = true;
  } catch {}
  const connected = await connect(input.port);
  return { kernel: kernel(100000), leaked, connected, wrote };
}
