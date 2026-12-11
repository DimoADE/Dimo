#!/usr/bin/env node

/**
 * Cross-platform backend dev:watch launcher.
 * Replaces: DISABLE_WORKTREE_CLEANUP=1 RUST_LOG=debug cargo watch -w crates -x 'run --bin dimo-server'
 */

const { spawn } = require("child_process");
const fs = require("fs");
const path = require("path");
const {
  applySidecarDevEnv,
  rebuildHostSidecars,
} = require("./watch-host-sidecars");
const { pruneRustTargetCache } = require("./prune-rust-target-cache");

const WORKSPACE_ROOT = path.join(__dirname, "..");

const env = applySidecarDevEnv(
  {
    ...process.env,
    DISABLE_WORKTREE_CLEANUP: "1",
    RUST_LOG: process.env.RUST_LOG || "debug",
    CARGO_INCREMENTAL: process.env.CARGO_INCREMENTAL || "0",
  },
  { repo: WORKSPACE_ROOT }
);

if (env.CARGO_INCREMENTAL === "0") {
  const incrementalPath = path.join(process.cwd(), "target", "debug", "incremental");
  if (fs.existsSync(incrementalPath)) {
    fs.rmSync(incrementalPath, { recursive: true, force: true });
  }
}

rebuildHostSidecars({ repo: WORKSPACE_ROOT, env });
pruneRustTargetCache({
  targetDir: env.CARGO_TARGET_DIR || path.join(WORKSPACE_ROOT, "target"),
});

// Don't use shell: true — pass args as an array so they aren't re-split.
// Keep dimo and dimo-mcp synchronized with dimo-server on every Rust rebuild.
const child = spawn(
  "cargo",
  [
    "watch",
    "-w",
    "crates",
    "-x",
    "build -p server --bin dimo-server -p dimo-mcp --bin dimo-mcp -p dimo-cli --bin dimo",
    "-x",
    "run --bin dimo-server",
  ],
  {
    env,
    stdio: "inherit",
  }
);

child.on("error", (err) => {
  console.error("Failed to start cargo watch:", err.message);
  process.exit(1);
});

child.on("exit", (code) => process.exit(code ?? 1));
