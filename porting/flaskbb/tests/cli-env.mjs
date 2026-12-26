export function requireCurrentCliBinary() {
  const binary = process.env.AIP_BINARY;
  if (!binary) throw new Error('AIP_BINARY must name the current CLI built from this source');
  return binary;
}
