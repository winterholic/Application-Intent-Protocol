import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { releaseConfig, wheelFileName, pythonVersion, workspaceVersion } from "../tools/version.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const script = join(repo, "scripts/build-python.sh");
const python = process.env.PYTHON ?? "python3";

const run = (args, env = {}) => spawnSync(script, args, { cwd: repo, encoding: "utf8", env: { ...process.env, ...env } });
const scratch = (t) => {
  const dir = mkdtempSync(join(tmpdir(), "aip-python-build-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
};

test("argument errors fail before building anything", (t) => {
  const dir = scratch(t);
  assert.equal(run([]).status, 2);
  assert.equal(run(["--out", join(dir, "o"), "--wheelhouse", dir, "--no-isolation"]).status, 2);
  assert.match(run(["--out", dir]).stderr, /already exists/u);
  assert.match(run(["--out", join(dir, "o"), "--wheelhouse", join(dir, "missing")]).stderr, /not a directory/u);
  assert.equal(existsSync(join(dir, "o")), false);
});

const hasBuildTools = spawnSync(python, ["-c", "import build, setuptools, sys; sys.exit(0 if int(setuptools.__version__.split('.')[0]) >= 77 else 1)"]).status === 0;

// Needs `build` and setuptools>=77 already installed in $PYTHON (the offline requirement, see product/INSTALL.md); without
// them the test is skipped and says so rather than passing.
test("--no-isolation builds the wheel and sdist without network and leaves the source tree clean", { skip: hasBuildTools ? false : "python with build and setuptools>=77 is not available" }, (t) => {
  const dir = scratch(t);
  const before = readdirSync(join(repo, "product/python")).sort();
  const result = run(["--out", join(dir, "dist"), "--no-isolation"], { PYTHON: python, HTTP_PROXY: "http://127.0.0.1:9", HTTPS_PROXY: "http://127.0.0.1:9", PIP_NO_INDEX: "1" });
  assert.equal(result.status, 0, result.stderr + result.stdout);
  assert.ok(readdirSync(join(dir, "dist")).includes(wheelFileName()));
  assert.deepEqual(readdirSync(join(repo, "product/python")).sort(), before, "the build must not add anything to product/python");
});

const packageEnv = { PIP_NO_INDEX: "1", HTTP_PROXY: "http://127.0.0.1:9", HTTPS_PROXY: "http://127.0.0.1:9" };
const helper = join(repo, "scripts/prepare-python-package.py");
const source = join(repo, "product/python");
const runPython = (args, env = {}, cwd = repo) => spawnSync(python, args, { cwd, encoding: "utf8", env: { ...process.env, ...packageEnv, ...env } });

test("copied-source preparation honors configured distribution, normalized wheel name and fixed import", (t) => {
  const dir = scratch(t);
  const copy = join(dir, "src");
  cpSync(source, copy, { recursive: true });
  const original = readFileSync(join(source, "pyproject.toml"), "utf8");
  const originalReadme = readFileSync(join(source, "README.md"), "utf8");
  const name = "Neutral.Probe_SDK";
  const bad = runPython([helper, copy], { AIP_PYPI_PACKAGE: "not valid!" });
  assert.notEqual(bad.status, 0);
  assert.equal(readFileSync(join(copy, "pyproject.toml"), "utf8"), original);
  assert.equal(readFileSync(join(copy, "README.md"), "utf8"), originalReadme);
  const prepared = runPython([helper, copy], { AIP_PYPI_PACKAGE: name });
  assert.equal(prepared.status, 0, prepared.stderr);
  assert.equal(readFileSync(join(copy, "pyproject.toml"), "utf8"), original.replace(/^name = "[^"]+"$/mu, `name = "${name}"`));
  const rendered = readFileSync(join(copy, "README.md"), "utf8");
  assert.ok(rendered.includes(`python -m pip install --no-index --no-deps ./${wheelFileName(name)}`));
  assert.ok(rendered.includes("import aip_sdk"));
  assert.equal(readFileSync(join(source, "pyproject.toml"), "utf8"), original);
  assert.equal(readFileSync(join(source, "README.md"), "utf8"), originalReadme);
});

const backendAvailable = spawnSync(python, ["-c", "import setuptools, sys; sys.exit(0 if int(setuptools.__version__.split('.')[0]) >= 77 else 1)"]).status === 0;
const assertArtifacts = String.raw`
import email, pathlib, sys, tarfile, zipfile
from importlib.metadata import distribution
root, selected, wheel_name, version = sys.argv[1:]
root = pathlib.Path(root)
wheel = root / wheel_name
sdists = list(root.glob("*.tar.gz"))
assert len(sdists) == 1
with zipfile.ZipFile(wheel) as archive:
    names = archive.namelist()
    metadata = email.message_from_bytes(archive.read(next(n for n in names if n.endswith(".dist-info/METADATA"))))
    assert metadata["Name"] == selected, metadata["Name"]
    assert metadata["Version"] == version
    assert not metadata.get_all("Requires-Dist")
    assert "aip_sdk/py.typed" in names
    assert any(n.endswith(".dist-info/licenses/LICENSE") for n in names)
    assert ("python -m pip install --no-index --no-deps ./" + wheel_name) in metadata.get_payload()
with tarfile.open(sdists[0]) as archive:
    names = archive.getnames()
    prefix = names[0].split("/")[0]
    metadata = email.message_from_binary_file(archive.extractfile(prefix + "/PKG-INFO"))
    assert metadata["Name"] == selected
    assert metadata["Version"] == version
    readme = archive.extractfile(prefix + "/README.md").read().decode()
    assert ("python -m pip install --no-index --no-deps ./" + wheel_name) in readme
    assert prefix + "/aip_sdk/py.typed" in names
    assert prefix + "/LICENSE" in names
# Install from exactly the wheel the metadata names.
installed = distribution(selected)
assert installed.version == version
assert not installed.requires
import aip_sdk
assert aip_sdk.__version__ == version
assert aip_sdk.PROTOCOL.startswith("aip-protocol/")
assert callable(aip_sdk.connect)
assert pathlib.Path(aip_sdk.__file__).resolve().is_relative_to(pathlib.Path(sys.prefix).resolve())
`;
for (const name of [releaseConfig({}).pypiDistribution, "Neutral.Probe_SDK"]) {
  test(`copied package backend builds wheel and sdist and installs ${name} offline`, { skip: backendAvailable ? false : "setuptools>=77 is not available", timeout: 120_000 }, (t) => {
    const dir = scratch(t);
    const copy = join(dir, "src");
    const dist = join(dir, "dist");
    cpSync(source, copy, { recursive: true });
    mkdirSync(dist);
    const prepared = runPython([helper, copy], { AIP_PYPI_PACKAGE: name });
    assert.equal(prepared.status, 0, prepared.stderr);
    // Actual pyproject build backend, not a stand-in for python -m build. The shell wrapper
    // test above separately exercises that frontend when it is installed.
    for (const method of ["build_sdist", "build_wheel"]) {
      const built = runPython(["-c", `from setuptools import build_meta; import sys; build_meta.${method}(sys.argv[1])`, dist], {}, copy);
      assert.equal(built.status, 0, built.stderr + built.stdout);
    }
    const venv = join(dir, "venv");
    const made = runPython(["-m", "venv", venv]);
    assert.equal(made.status, 0, made.stderr);
    const installedPython = join(venv, "bin/python");
    const wheel = wheelFileName(name);
    const inspection = runPython([join(repo, "scripts/verify-python-distribution.py"), "--name", name,
      "--version", pythonVersion(workspaceVersion()), "--module", "aip_sdk", "--wheel", join(dist, wheel),
      "--sdist", join(dist, wheel.replace(/-py3-none-any\.whl$/u, ".tar.gz"))]);
    assert.equal(inspection.status, 0, inspection.stderr);
    const installed = spawnSync(installedPython, ["-m", "pip", "install", "--no-index", "--no-deps", join(dist, wheel)], { cwd: dir, encoding: "utf8", env: { ...process.env, ...packageEnv } });
    assert.equal(installed.status, 0, installed.stderr);
    const verified = spawnSync(installedPython, ["-I", "-c", assertArtifacts, dist, name, wheel, pythonVersion(workspaceVersion())], { cwd: dir, encoding: "utf8", env: { ...process.env, ...packageEnv } });
    assert.equal(verified.status, 0, verified.stderr);
  });
}

test("configured distribution survives the real offline build frontend and clean install", { skip: hasBuildTools ? false : "python with build and setuptools>=77 is not available", timeout: 120_000 }, (t) => {
  const dir = scratch(t);
  const dist = join(dir, "dist");
  const original = readFileSync(join(source, "pyproject.toml"), "utf8");
  const originalReadme = readFileSync(join(source, "README.md"), "utf8");
  const name = "Neutral.Probe_SDK";
  const result = run(["--out", dist, "--no-isolation"], { ...packageEnv, PYTHON: python, AIP_PYPI_PACKAGE: name });
  assert.equal(result.status, 0, result.stderr + result.stdout);
  const wheel = wheelFileName(name);
  assert.ok(existsSync(join(dist, wheel)), "real build frontend must produce the configured wheel identity");
  const venv = join(dir, "venv");
  const made = runPython(["-m", "venv", venv]);
  assert.equal(made.status, 0, made.stderr);
  const installedPython = join(venv, "bin/python");
  const installed = spawnSync(installedPython, ["-m", "pip", "install", "--no-index", "--no-deps", join(dist, wheel)], { cwd: dir, encoding: "utf8", env: { ...process.env, ...packageEnv } });
  assert.equal(installed.status, 0, installed.stderr);
  const verified = spawnSync(installedPython, ["-I", "-c", assertArtifacts, dist, name, wheel, pythonVersion(workspaceVersion())], { cwd: dir, encoding: "utf8", env: { ...process.env, ...packageEnv } });
  assert.equal(verified.status, 0, verified.stderr);
  assert.equal(readFileSync(join(source, "pyproject.toml"), "utf8"), original);
  assert.equal(readFileSync(join(source, "README.md"), "utf8"), originalReadme);
});
