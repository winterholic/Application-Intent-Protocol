// Runner-only evidence policy; no product CLI or wire change.
export function parseRunnerArgs(argv) {
  const options = {};
  const values = new Set(["--app", "--lang", "--json"]);
  const flags = new Set(["--keep-pg", "--require-clean-build"]);
  for (let i = 0; i < argv.length; i++) {
    const key = argv[i];
    if ((!values.has(key) && !flags.has(key)) || Object.hasOwn(options, key)) {
      throw new Error("Unknown or repeated runner option");
    }
    if (flags.has(key)) options[key] = true;
    else {
      const value = argv[++i];
      if (!value || value.startsWith("--") || !value.trim()) throw new Error("Missing runner option value");
      options[key] = value;
    }
  }
  return options;
}

export function buildEvidence(revision, dirty, verboseVersion) {
  const valid = value => /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/u.test(value);
  const commits = [...verboseVersion.matchAll(/^commit: ([^\r\n]+)\r?$/gm)].map(match => match[1]);
  const buildCommit = commits.length === 1 && valid(commits[0]) ? commits[0] : null;
  const commitMatches = valid(revision) && buildCommit === revision;
  return {
    buildCommit, commitMatches, cleanCheckout: !dirty,
    eligible: commitMatches && !dirty,
    // A matching embedded SHA alone is not cryptographic build provenance.
    scope: "reported-build-commit-and-checkout-state",
  };
}

export function requireBuildEvidence(evidence, strict) {
  if (strict && !evidence.eligible) throw new Error("Clean checkout and matching reported binary build commit required");
}

export function redactEvidence(text, secrets) {
  let result = String(text ?? "");
  for (const secret of [...new Set(secrets.filter(value => typeof value === "string" && value.length > 0))].sort((a, b) => b.length - a.length)) {
    result = result.split(secret).join("[redacted]");
  }
  return result;
}

/** Exact contract identity for this decimal-wire app fixture, not a support verdict. */
export function requireContractReceipt(receipt, expected = undefined) {
  if (receipt?.ok !== true || receipt.idWire !== "decimal-string-v13"
      || typeof receipt.fingerprint !== "string" || receipt.fingerprint.length !== 64
      || !/^[a-f0-9]{64}$/u.test(receipt.fingerprint)) {
    throw new Error("Invalid contract receipt");
  }
  if (expected !== undefined && (receipt.idWire !== expected.idWire || receipt.fingerprint !== expected.fingerprint)) {
    throw new Error("Contract receipt differs from generated SDK");
  }
  return { fingerprint: receipt.fingerprint, idWire: receipt.idWire };
}
