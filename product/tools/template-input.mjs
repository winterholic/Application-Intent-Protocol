// Preserve the exact UTF-8 bytes used by compiler checks, execution and locks.
export function decodeTemplateText(bytes) {
  return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
}

export function featureRegistry(report) {
  const features = report?.featureCatalog?.features;
  if (!Array.isArray(features) || !features.length) throw new Error("feature catalog must contain features");
  const registry = new Map();
  for (const feature of features) {
    if (!feature || typeof feature.id !== "string" || !feature.id.trim() ||
        typeof feature.title !== "string" || !feature.title.trim() ||
        !Array.isArray(feature.adapters) || !feature.adapters.every(adapter => typeof adapter === "string")) {
      throw new Error("invalid feature catalog entry");
    }
    if (registry.has(feature.id)) throw new Error(`duplicate feature catalog id ${feature.id}`);
    registry.set(feature.id, feature);
  }
  return registry;
}
