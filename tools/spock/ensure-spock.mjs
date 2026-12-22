#!/usr/bin/env node
// Downloads and caches the checksum-pinned Spock CLI binary (v0.18.0) for this host.
// Prints the absolute path to the binary when run directly.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const VERSION = "v0.18.0";
const ARCHIVES = {
  "darwin-arm64": ["aarch64-apple-darwin.tar.gz", "cb3fd0a39edd98c1d041ace0ef5afedc836e6079f7145d88aea2ce55d37ec4c0"],
  "darwin-x64": ["x86_64-apple-darwin.tar.gz", "ba2502f7e40ccceae4c48b4b1503f4e3addae9ec8d038f0e507ed60f7f79dab5"],
  "linux-arm64": ["aarch64-unknown-linux-musl.tar.gz", "a376ca271aed22c96e4f0fa9ac8600385dcd2c19b7c4e568f46ba27d8978a972"],
  "linux-x64": ["x86_64-unknown-linux-musl.tar.gz", "f7ae5ca79a7386361ebc39b60920ed438e6a8679867cfeaae2e8efba856f08ee"],
  "win32-x64": ["x86_64-pc-windows-msvc.zip", "371fd5cbea2efc034c9e9fc773af25d9eec06112af49e1ed5d7312880ed23e92"],
};

export function ensureSpock() {
  if (process.env.SPOCK_BIN && existsSync(process.env.SPOCK_BIN)) {
    return process.env.SPOCK_BIN;
  }
  const key = `${process.platform}-${process.arch}`;
  const entry = ARCHIVES[key];
  if (!entry) {
    throw new Error(`Unsupported host platform for pinned Spock ${VERSION}: ${key}`);
  }
  const [asset, expectedSha] = entry;
  const binaryName = process.platform === "win32" ? "spock.exe" : "spock";
  const cacheRoot = process.env.AXO_CACHE_DIR || join(homedir(), ".cache", "axo");
  const installDir = join(cacheRoot, "spock", VERSION, key);
  const binPath = join(installDir, binaryName);
  if (existsSync(binPath)) {
    return binPath;
  }

  const url = `https://github.com/leostera/spock/releases/download/${VERSION}/spock-${asset}`;
  const workDir = join(tmpdir(), `axo-spock-${process.pid}-${Date.now()}`);
  mkdirSync(workDir, { recursive: true });
  mkdirSync(installDir, { recursive: true });
  try {
    const archivePath = join(workDir, `spock-${asset}`);
    execFileSync("curl", ["-fsSL", "--retry", "3", "-o", archivePath, url], { stdio: "inherit" });
    const actualSha = createHash("sha256").update(readFileSync(archivePath)).digest("hex");
    if (actualSha !== expectedSha) {
      throw new Error(`Spock checksum mismatch for ${asset}: expected ${expectedSha}, got ${actualSha}`);
    }
    if (asset.endsWith(".zip")) {
      execFileSync("unzip", ["-oq", archivePath, "-d", installDir], { stdio: "inherit" });
    } else {
      execFileSync("tar", ["-xzf", archivePath, "-C", installDir], { stdio: "inherit" });
    }
    if (process.platform !== "win32") {
      chmodSync(binPath, 0o755);
    }
    if (!existsSync(binPath)) {
      throw new Error(`Spock binary missing after extracting ${asset} into ${installDir}`);
    }
    return binPath;
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  process.stdout.write(`${ensureSpock()}\n`);
}
