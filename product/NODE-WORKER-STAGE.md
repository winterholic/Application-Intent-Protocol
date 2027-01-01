# Prepared Node worker dependency staging (explicit, experimental operator tool)

An AIP app package remains immutable. Existing packaging records a Node `package.json` and npm v2/v3 `package-lock.json` but deliberately never copies a workstation's `node_modules`, executes package scripts, or installs dependencies in the bundle. Installing inside the bundle breaks the exact file inventory. Giving a worker an arbitrary separate read-only directory is not enough for bare ESM imports: Node resolves `node_modules` along the importer's actual ancestor path.

This first-party explicit deployment action takes an **operator-approved, already-prepared local runtime dependency tree** and produces a fresh dedicated deployment root:

```text
OUT/
  bundle/                         # unchanged verified app package
    app/workers/...
    tools/app-deploy.mjs
    SHA256SUMS
  node_modules/                   # exact verified runtime lock closure, outside bundle
  WORKER_NODE_DEPENDENCIES.json   # generated observed stage receipt
```

Ordinary `install`, `preflight`, `serve` and package format stay unchanged. The installed definition's worker directory remains `OUT/bundle/app/<extensions.directory>`; Node's normal ancestor resolution reaches the sibling dependency tree, and Auto isolation receives only that additional read-only mount. No service config is written or overwritten; the tool returns an exact workers fragment for the operator to review. The app's existing manifest language/enable_writes are preserved, not widened.

## Stage, verify and use

Prepare the runtime-only npm tree separately using your trusted dependency process and lock. This command never invokes npm, package lifecycle scripts, package code, a network, provider, DB, service or runtime; it only copies regular approved local package files. Pass the actual canonical prepared `node_modules` directory, original immutable app bundle and a fresh output path whose parent already exists.

```sh
node /path/to/bundle/tools/app-deploy.mjs stage-node-worker \
  --package /path/to/bundle \
  --dependencies /approved/prepared/node_modules \
  --out /srv/my-app/version-instance

node /srv/my-app/version-instance/bundle/tools/app-deploy.mjs verify-node-worker \
  --package /srv/my-app/version-instance/bundle \
  --worker-stage /srv/my-app/version-instance
```

The stage report includes the immutable bundle and receipt paths, package/file counts, observed byte length and receipt digest, plus the reviewed worker fragment, e.g.:

```json
{
  "directory": "/srv/my-app/version-instance/bundle/app/workers",
  "language": "node",
  "enable_writes": false,
  "isolation": "auto",
  "read_only_paths": ["/srv/my-app/version-instance/node_modules"]
}
```

Keep external operator configuration outside the stage. Explicit staged preflight/serve re-verifies exact bundle checksum, lock, metadata, complete actual runtime inventory, observed files and receipt before using the existing deployment checks and engine, and requires the exact one staged dependency mount. NODE_PATH/NODE_OPTIONS overrides are refused in this explicit mode. No broad mount is added, credentials are not read by the staging command, and no runtime or isolation fallback is provided.

```sh
node /srv/my-app/version-instance/bundle/tools/app-deploy.mjs preflight \
  --package /srv/my-app/version-instance/bundle \
  --worker-stage /srv/my-app/version-instance \
  --config /srv/my-app/operator/service.json

# deploy only after actual supported-host worker/service readiness checks:
node /srv/my-app/version-instance/bundle/tools/app-deploy.mjs serve \
  --package /srv/my-app/version-instance/bundle \
  --worker-stage /srv/my-app/version-instance \
  --config /srv/my-app/operator/service.json
```

The stage can be relocated as a whole (use the actual canonical paths, then regenerate the reviewed workers fragment through verify). Do not edit either bundle or staged module bytes. Use a fresh stage for a new bundle/lock/observed dependency tree, and keep the existing job implementation/configuration compatibility checks and release process. The staged receipt is **not** a new worker ABI, dependency digest replacement, public deployment fingerprint or guarantee of prior durable job compatibility.

## Exact supported scope and limits

- Node worker manifest with a tracked package.json and npm lockfile v2/v3 packages map. Validate root direct maps, exact package slot/name/version and actual dependency/optional/peer metadata, complete runtime closure by Node ancestor package-slot resolution including nested/scoped dependencies. Literal exact semver must match its lock. Ranges remain resolved by the trusted lock; this is not a new npm semver resolver.
- Prepared runtime tree omits dev-only packages. Lock may contain a complete dev-only graph, but any unexplained non-runtime lock entry, missing selected package, unexpected prepared package, missing optional/peer dependency or alias/link/workspace/local-path dependency is refused. This strict initial scope does not stage optional platform omissions or support other package managers. Standard npm .bin and hidden .package-lock.json bookkeeping are omitted without reading/traversing; symlinks elsewhere, hard-linked files, special entries and native platform binaries are refused. Explicit incompatible OS/CPU or libc-bound packages are unsupported. This is pure Node delivery, not a Python environment builder or full npm package/platform compatibility guarantee.
- No unsafe paths or secrets-shaped files, no undeclared/global tree collection, exact fresh output with bounded regular files (512 lock packages, 25,000 files/dirs each, 512 MiB total, 64 MiB per file, bounded metadata/path/depth). No overwrite of an existing stage; cleanup only the newly owned output on failure. File/dir identities and exact observed bytes are checked during copy and independently reverified. The operator must not concurrently mutate the selected tree or stage. No claim of protection against an adversary who controls both the local directory and its receipt.
- Receipt binds exact immutable bundle checksum list, package.json/lock hashes, actual selected slot inventory, directories and each regular staged file's byte length/SHA-256. **Registry tarball integrity/signature, dependency source trust, code safety, actual installed native module compatibility, worker Auto isolation and deployment readiness are not proved by copying an unpacked prepared tree.** Trust the originating package source and preparation process explicitly. Actual runtime probe and real supported-host isolation/worker tests remain necessary; the existing host may block isolated execution even when a binary exists.
- Existing ordinary deployment path remains unchanged and this tool never invokes npm or a script; an explicit staged preflight or eventual serve performs only the existing product runtime/service actions. No automatic release, DB migration, provider access or authorization change.

Independent test fixture creates neutral local scoped/nested packages, stages the real filesystem bytes, deletes the original bundle/input, relocates the stage, verifies with the standalone installed tool and performs a synthetic direct Node ESM import to show actual sibling/nested resolution. This last test is **not** worker invocation, Auto proof or an unsandboxed fallback. Supported worker isolation, real package registry provenance and clean application deployment remain separate acceptance gates.
