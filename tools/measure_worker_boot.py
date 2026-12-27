#!/usr/bin/env python3
"""Measures how long an extension worker process needs to boot (FINAL-16 gap 5).

Each extension call starts a fresh Node or Python worker on purpose: reusing one across callers would carry module-global state from
one caller to the next. This script separates the boot cost into its parts by starting the real worker bootstraps
(`spikes/spike-v4-worker/workers/worker.{mjs,py}`) with empty stdin, interleaved so machine load hits every variant alike:

    python3 tools/measure_worker_boot.py [rounds]

It does not use the product sandbox profile of the platform (macOS `sandbox-exec` only here), so read the sandbox rows as "about".
"""
import os
import shutil
import statistics
import subprocess
import sys
import time

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
WORKERS = os.path.join(ROOT, "spikes", "spike-v4-worker", "workers")


def main():
    rounds = int(sys.argv[1]) if len(sys.argv) > 1 else 30
    node, py = shutil.which("node"), shutil.which("python3")
    node_src = open(os.path.join(WORKERS, "worker.mjs"), encoding="utf-8").read()
    py_src = open(os.path.join(WORKERS, "worker.py"), encoding="utf-8").read()
    variants = {
        "node bare (-e '')": [node, "-e", ""],
        "node worker boot": [node, "--input-type=module", "-e", node_src, "--", "/tmp"],
        "python bare (-c pass)": [py, "-c", "pass"],
        "python worker boot": [py, "-P", "-c", py_src, "/tmp"],
        "python import asyncio only": [py, "-P", "-c", "import asyncio"],
    }
    sandbox = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)(deny network*)"]
    if sys.platform == "darwin" and os.path.exists(sandbox[0]):
        variants["node worker boot (sandbox-exec)"] = sandbox + variants["node worker boot"]
        variants["python worker boot (sandbox-exec)"] = sandbox + variants["python worker boot"]
    samples = {name: [] for name in variants}
    for _ in range(rounds):
        for name, command in variants.items():
            start = time.perf_counter()
            done = subprocess.run(command, input=b"", capture_output=True)
            if done.returncode != 0:
                sys.exit(f"{name} failed: {done.stderr[:200]!r}")
            samples[name].append((time.perf_counter() - start) * 1000)
    for name, values in samples.items():
        print(f"{name:36s} median {statistics.median(values):4.0f} ms  p25 {statistics.quantiles(values, n=4)[0]:4.0f}  min {min(values):4.0f}")


if __name__ == "__main__":
    main()
