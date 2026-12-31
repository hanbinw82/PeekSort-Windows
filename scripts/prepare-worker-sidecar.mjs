#!/usr/bin/env node
/**
 * Reproducible cross-platform Tauri sidecar builder for `peeksort-preview-worker`.
 *
 * Builds `peeksort-preview-worker` from `./preview-engine` in release mode and
 * stages it to `src-tauri/binaries/peeksort-preview-worker-<target-triple>(.exe)` so
 * `tauri build --config src-tauri/tauri.sidecar.conf.json` bundles the isolated worker.
 *
 * Usage:
 *   node scripts/prepare-worker-sidecar.mjs [--target <triple>] [--offline]
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const winRoot = path.resolve(__dirname, "..");
const sharedEngineDir = path.resolve(winRoot, "preview-engine");
const binariesDir = path.join(winRoot, "src-tauri", "binaries");

function parseArgs(argv) {
  let target = process.env.TAURI_ENV_TARGET_TRIPLE || "";
  let offline = process.env.PEEKSORT_OFFLINE === "1";
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--offline") {
      offline = true;
    } else if (arg === "--target" && argv[i + 1]) {
      target = argv[++i];
    } else if (arg.startsWith("--target=")) {
      target = arg.slice("--target=".length);
    }
  }
  return { target, offline };
}

function detectHostTriple() {
  const out = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const match = out.match(/^host:\s*(\S+)/m);
  if (!match) {
    throw new Error("Unable to determine Rust host target triple from `rustc -vV`.");
  }
  return match[1];
}

function main() {
  const { target: explicitTarget, offline } = parseArgs(process.argv.slice(2));
  const targetTriple = explicitTarget || detectHostTriple();
  const isWindowsTarget = targetTriple.includes("windows");
  const exeSuffix = isWindowsTarget ? ".exe" : "";

  if (!fs.existsSync(path.join(sharedEngineDir, "Cargo.toml"))) {
    throw new Error(`preview-engine workspace not found at: ${sharedEngineDir}`);
  }

  const cargoArgs = ["build", "--release", "-p", "peeksort-preview-worker"];
  if (offline) {
    cargoArgs.push("--offline");
  }
  if (explicitTarget) {
    cargoArgs.push("--target", explicitTarget);
  }

  console.log(
    `[prepare-worker-sidecar] Building peeksort-preview-worker for ${targetTriple} (${offline ? "offline" : "default"})...`
  );
  execFileSync("cargo", cargoArgs, {
    cwd: sharedEngineDir,
    stdio: "inherit",
  });

  const builtBinary = explicitTarget
    ? path.join(sharedEngineDir, "target", explicitTarget, "release", `peeksort-preview-worker${exeSuffix}`)
    : path.join(sharedEngineDir, "target", "release", `peeksort-preview-worker${exeSuffix}`);

  if (!fs.existsSync(builtBinary)) {
    throw new Error(`Expected worker binary not found after build: ${builtBinary}`);
  }

  fs.mkdirSync(binariesDir, { recursive: true });
  const stagedBinary = path.join(binariesDir, `peeksort-preview-worker-${targetTriple}${exeSuffix}`);
  fs.copyFileSync(builtBinary, stagedBinary);
  if (!isWindowsTarget) {
    fs.chmodSync(stagedBinary, 0o755);
  }

  const stat = fs.statSync(stagedBinary);
  console.log(
    `[prepare-worker-sidecar] Staged ${stagedBinary} (${(stat.size / 1024).toFixed(1)} KiB)`
  );
}

main();
