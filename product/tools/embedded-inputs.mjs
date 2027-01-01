import { lstat, stat } from "node:fs/promises";
import { join } from "node:path";

// Canonical formal source inputs consumed by both packaging entrypoints.
// Ownership stays with the formal engines; packages do not discover these
// compatibility-sensitive resources only by walking optional directories.
// Keep the registry itself in the provenance inventory.
export const FORMAL_ARTIFACT_SOURCE_FILES = Object.freeze([
  // Cargo resolves the root workspace dev/optional path package even when
  // the default CLI normal/build graph does not link this test guard. Keep
  // the actual local resolver inputs in both package provenance inventories.
  "crates/aip-test-support/Cargo.toml",
  "crates/aip-test-support/build.rs",
  "crates/aip-test-support/src/lib.rs",
  "crates/aip-service/src/effective_config/service-defaults-v1.json",
  "engine/aip-definition/src/syntax_card.rs",
  "engine/aip-definition/examples/sensor-network.aip",
  "engine/aip-definition/examples/equipment-maintenance.aip",
  "engine/aip-read/src/catalog.rs",
  "engine/aip-read/src/schema_catalog_v1.sql",
  "engine/aip-worker/src/bootstrap.rs",
  "engine/aip-worker/workers/worker.mjs",
  "engine/aip-worker/workers/worker.py",
  "engine/aip-worker/workers/ctx.d.ts",
  "engine/aip-worker/workers/aip_ctx.py",
  "product/examples/default-starter/app.aip",
  "product/examples/default-starter/extensions/event.mjs",
  "product/examples/default-starter/extensions/event.py",
  "product/sdk-toolchain/package.json",
  "product/sdk-toolchain/package-lock.json",
  "product/tools/embedded-inputs.mjs",
]);

// Compatibility test wrappers are not product compiler inputs. A complete
// checkout retains their entire existing checksum inventory. An independent
// formal checkout may omit the whole group, but cannot claim a partial group.
export const HISTORICAL_COMPATIBILITY_SOURCE_DIRS = Object.freeze([
  "spikes/spike-v1-fixture", "spikes/spike-v2-read", "spikes/spike-v3-write", "spikes/spike-v4-worker",
  "spikes/spike-v5-sdk", "spikes/spike-v6-transport", "spikes/spike-v11-dev-checks",
]);

async function historicalInput(root, name, inspect) {
  try { return await inspect(join(root, name)); }
  catch (error) {
    if (error.code === "ENOENT") return undefined;
    throw Object.assign(new Error(`historical compatibility source 입력을 확인할 수 없습니다: ${name}`), { code: "SOURCE_IO" });
  }
}

export async function historicalCompatibilitySourceDirs(root) {
  const group = HISTORICAL_COMPATIBILITY_SOURCE_DIRS;
  // lstat detects even a broken symlink as present; never accidentally
  // interpret a malformed partial historical checkout as formal-only.
  const present = await Promise.all(group.map(name => historicalInput(root, name, lstat)));
  if (present.every(info => !info)) return [];
  for (const name of group) {
    const directory = await historicalInput(root, name, stat);
    const manifest = `${name}/Cargo.toml`;
    if (!directory?.isDirectory() || !(await historicalInput(root, manifest, stat))?.isFile()) {
      throw Object.assign(new Error(`historical compatibility source 입력이 없습니다: ${!directory?.isDirectory() ? name : manifest}`), { code: "SOURCE_MISSING" });
    }
  }
  return group;
}
