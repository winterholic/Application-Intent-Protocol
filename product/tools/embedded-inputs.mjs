// Canonical formal source inputs consumed by both packaging entrypoints.
// Ownership stays with the formal engines; packages do not discover these
// compatibility-sensitive resources only by walking optional directories.
// Keep the registry itself in the provenance inventory.
export const FORMAL_ARTIFACT_SOURCE_FILES = Object.freeze([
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
