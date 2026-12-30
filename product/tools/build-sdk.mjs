import { execFile } from "node:child_process";
import { constants } from "node:fs";
import { access, copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { promisify } from "node:util";
import { npmTarballName, releaseConfig, repoRoot as root, sdkPackageManifest } from "./version.mjs";

import { relocateFormalSdk } from "./sdk-relocation.mjs";

const execute = promisify(execFile);

async function build(args) {
  if (args.length !== 2 || args[0] !== "--out" || !args[1].trim()) {
    throw { code: "BAD_ARGS", msg: "usage: node product/tools/build-sdk.mjs --out <fresh-directory>" };
  }

  const out = resolve(args[1]);
  const compiler = resolve(root, "product/sdk-toolchain/node_modules/.bin/tsc");
  try {
    await access(compiler, constants.X_OK);
  } catch {
    throw { code: "SDK_TOOLCHAIN_MISSING", msg: "저장소 루트에서 npm ci --prefix product/sdk-toolchain 실행 후 SDK를 빌드하십시오" };
  }
  let manifest;
  try {
    manifest = sdkPackageManifest(releaseConfig());
  } catch (error) {
    throw { code: "BAD_RELEASE_CONFIG", msg: error.message };
  }
  await mkdir(dirname(out), { recursive: true });
  try {
    await mkdir(out);
  } catch (error) {
    throw { code: error.code === "EEXIST" ? "OUTPUT_EXISTS" : "OUTPUT_IO", msg: "새 출력 디렉터리가 필요함" };
  }

  let staging;
  let compilerStderr;
  try {
    staging = await mkdtemp(join(tmpdir(), "aip-sdk-tsc-"));
    try {
      await execute(compiler, [
        // The formal SDK owns its entire TypeScript import closure. The compiler
        // rejects sources outside this root; the package layout remains unchanged.
        "--strict", "--declaration", "--rootDir", resolve(root, "product/sdk"), "--outDir", join(staging, "product/sdk"),
        "--module", "esnext", "--moduleResolution", "bundler", "--rewriteRelativeImportExtensions",
        "--target", "es2022", "--noEmitOnError", resolve(root, "product/sdk/index.ts"),
      ], { cwd: root, timeout: 30_000, maxBuffer: 1024 * 1024 });
    } catch (error) {
      const output = [error.stderr, error.stdout].filter(Boolean).join("\n");
      const lines = output.trim().split(/\r?\n/u).filter(Boolean).slice(0, 8);
      compilerStderr = lines.join(" | ").slice(0, 1200);
      throw error;
    }
    await relocateFormalSdk(staging, out);

    await writeFile(resolve(out, "package.json"), JSON.stringify(manifest, null, 2) + "\n");
    await copyFile(resolve(root, "LICENSE"), resolve(out, "LICENSE"));
    // The checked-in README uses the provisional default module name. Render the
    // selected package name into the artifact, including its install/import examples.
    const readme = await readFile(resolve(root, "product/sdk/README.md"), "utf8");
    await writeFile(resolve(out, "README.md"), readme.replaceAll("@aip/sdk", manifest.name)
      .replaceAll("<SDK-tarball>.tgz", npmTarballName(manifest.name, manifest.version)));
  } catch {
    await rm(out, { recursive: true, force: true });
    const detail = compilerStderr ? `: ${compilerStderr}` : "";
    throw { code: "BUILD_FAILED", msg: `SDK 컴파일 실패. 소유한 출력 디렉터리를 정리함${detail}` };
  } finally {
    if (staging) await rm(staging, { recursive: true, force: true });
  }
  return { ok: true, out };
}

try {
  console.log(JSON.stringify(await build(process.argv.slice(2))));
} catch (error) {
  console.error(JSON.stringify({ ok: false, code: error.code ?? "OUTPUT_IO", msg: error.msg ?? "SDK 출력 실패" }));
  process.exitCode = 1;
}
