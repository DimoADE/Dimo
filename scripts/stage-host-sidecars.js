#!/usr/bin/env node

const { execSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

function rustcHost() {
  const output = execSync("rustc -vV", { encoding: "utf8" });
  const match = output.match(/^host: (\S+)$/m);
  if (!match) {
    throw new Error("could not read rustc host triple");
  }
  return match[1];
}

function resolveTargetTriple(env = process.env, hostTriple = rustcHost()) {
  return env.DIMO_BUILD_TARGET || env.TAURI_ENV_TARGET_TRIPLE || hostTriple;
}

function resolveSidecarProfile(env = process.env) {
  if (env.CARGO_PROFILE) {
    return env.CARGO_PROFILE;
  }
  return env.TAURI_ENV_DEBUG === "true" ? "debug" : "release";
}

function resolveSidecarBinDir({
  repo,
  env = process.env,
  hostTriple,
} = {}) {
  const resolvedRepo = repo || path.resolve(__dirname, "..");
  const triple = resolveTargetTriple(env, hostTriple);
  const profile = resolveSidecarProfile(env);
  const targetDir = env.CARGO_TARGET_DIR || path.join(resolvedRepo, "target");
  return {
    triple,
    profile,
    binDir: path.join(targetDir, triple, profile),
    nativeBinDir: path.join(targetDir, profile),
  };
}

const CLI_SIDECAR_BINS = [
  "dimo",
];

const COMPANION_SIDECAR_BINS = [
  ...CLI_SIDECAR_BINS,
];

const ELECTRON_SIDECAR_BINS = [
  "dimo-server",
  ...CLI_SIDECAR_BINS,
];

const RETIRED_SIDECAR_BINS = [
  "dimo-mcp",
];

function platformForTargetTriple(triple, fallbackPlatform = process.platform) {
  if (typeof triple === "string" && triple.length > 0) {
    return triple.includes("windows") ? "win32" : "posix";
  }
  return fallbackPlatform;
}

function sidecarFileName(name, platform = process.platform) {
  return platform === "win32" ? `${name}.exe` : name;
}

function isBuiltSidecar(filePath) {
  try {
    const stat = fs.statSync(filePath);
    return stat.isFile() && stat.size > 0;
  } catch {
    return false;
  }
}

function sidecarBinsExist({
  repo,
  env = process.env,
  hostTriple,
  platform,
  bins = COMPANION_SIDECAR_BINS,
} = {}) {
  const { triple, binDir, nativeBinDir } = resolveSidecarBinDir({
    repo,
    env,
    hostTriple,
  });
  const effectivePlatform =
    platform || platformForTargetTriple(triple, process.platform);
  return bins.every((name) => {
    const file = sidecarFileName(name, effectivePlatform);
    return (
      isBuiltSidecar(path.join(binDir, file)) ||
      isBuiltSidecar(path.join(nativeBinDir, file))
    );
  });
}

function resolveSidecarSource(name, binDir, nativeBinDir, platform = process.platform) {
  const file = sidecarFileName(name, platform);
  const triplePath = path.join(binDir, file);
  if (isBuiltSidecar(triplePath)) {
    return triplePath;
  }
  const nativePath = path.join(nativeBinDir, file);
  if (isBuiltSidecar(nativePath)) {
    return nativePath;
  }
  throw new Error(`missing or empty sidecar ${triplePath}`);
}

function sweepRetiredStagedSidecars(destinationDir, baseFileName) {
  let entries;
  try {
    entries = fs.readdirSync(destinationDir);
  } catch {
    return;
  }
  const oldPrefix = `${baseFileName}.old-`;
  const tmpPrefix = `${baseFileName}.tmp-`;
  for (const entry of entries) {
    if (entry.startsWith(oldPrefix) || entry.startsWith(tmpPrefix)) {
      try {
        fs.unlinkSync(path.join(destinationDir, entry));
      } catch {
        // Still mapped on Windows; leave for a later sweep.
      }
    }
  }
}

function copyBinaryAtomic(sourcePath, destinationDir, baseFileName) {
  if (!isBuiltSidecar(sourcePath)) {
    throw new Error(`missing or empty sidecar ${sourcePath}`);
  }
  fs.mkdirSync(destinationDir, { recursive: true });
  sweepRetiredStagedSidecars(destinationDir, baseFileName);

  const to = path.join(destinationDir, baseFileName);
  const tmp = path.join(
    destinationDir,
    `${baseFileName}.tmp-${process.pid}-${Date.now()}`
  );
  fs.copyFileSync(sourcePath, tmp);
  if (process.platform !== "win32") {
    fs.chmodSync(tmp, 0o755);
  }

  try {
    fs.renameSync(tmp, to);
  } catch (error) {
    if (fs.existsSync(to)) {
      try {
        fs.renameSync(
          to,
          path.join(
            destinationDir,
            `${baseFileName}.old-${process.pid}-${Date.now()}`
          )
        );
        fs.renameSync(tmp, to);
      } catch (retryError) {
        fs.rmSync(tmp, { force: true });
        throw retryError;
      }
    } else {
      fs.rmSync(tmp, { force: true });
      throw error;
    }
  }

  if (!isBuiltSidecar(to)) {
    throw new Error(`staged sidecar is empty: ${to}`);
  }
  return to;
}

function copySidecar(name, sourcePath, destinationDir, triple, platform = process.platform) {
  const ext = platform === "win32" ? ".exe" : "";
  const baseFileName = `${name}-${triple}${ext}`;
  return copyBinaryAtomic(sourcePath, destinationDir, baseFileName);
}

function copyPlainSidecar(name, sourcePath, destinationDir, platform = process.platform) {
  const baseFileName = sidecarFileName(name, platform);
  return copyBinaryAtomic(sourcePath, destinationDir, baseFileName);
}

function stagePluginCli({ repo, destinationDir } = {}) {
  const resolvedRepo = repo || path.resolve(__dirname, "..");
  const sourceRoot = path.join(resolvedRepo, "packages", "plugin-cli");
  const sourceDistDir = path.join(sourceRoot, "dist");
  const sourceCliEntry = path.join(sourceDistDir, "cli.js");
  if (!isBuiltSidecar(sourceCliEntry)) {
    return null;
  }

  const targetDir =
    destinationDir ||
    path.join(resolvedRepo, "electron", "resources", "plugin-cli");
  const targetDistDir = path.join(targetDir, "dist");
  fs.mkdirSync(targetDir, { recursive: true });
  fs.rmSync(targetDistDir, { recursive: true, force: true });
  fs.cpSync(sourceDistDir, targetDistDir, { recursive: true, force: true });

  const sourcePackageJson = path.join(sourceRoot, "package.json");
  if (isBuiltSidecar(sourcePackageJson)) {
    fs.copyFileSync(sourcePackageJson, path.join(targetDir, "package.json"));
  }

  const stagedEntry = path.join(targetDistDir, "cli.js");
  if (!isBuiltSidecar(stagedEntry)) {
    throw new Error(`staged plugin-cli entry is empty: ${stagedEntry}`);
  }
  return stagedEntry;
}

function stageElectronSidecars({
  repo,
  env = process.env,
  hostTriple,
  platform,
  destinationDir,
  pluginCliDestinationDir,
  includePluginCli = true,
  bins = ELECTRON_SIDECAR_BINS,
} = {}) {
  const resolvedRepo = repo || path.resolve(__dirname, "..");
  const { triple, binDir, nativeBinDir } = resolveSidecarBinDir({
    repo: resolvedRepo,
    env,
    hostTriple,
  });
  const effectivePlatform =
    platform || platformForTargetTriple(triple, process.platform);
  const targetDir =
    destinationDir || path.join(resolvedRepo, "electron", "resources", "bin");
  const staged = [];
  for (const name of bins) {
    const src = resolveSidecarSource(name, binDir, nativeBinDir, effectivePlatform);
    staged.push(copyPlainSidecar(name, src, targetDir, effectivePlatform));
  }
  for (const retired of RETIRED_SIDECAR_BINS) {
    const fileName = sidecarFileName(retired, effectivePlatform);
    sweepRetiredStagedSidecars(targetDir, fileName);
    try {
      fs.rmSync(path.join(targetDir, fileName), { force: true });
    } catch {
      // Best-effort cleanup of retired sidecar.
    }
  }
  if (includePluginCli && bins.includes("dimo")) {
    stagePluginCli({
      repo: resolvedRepo,
      destinationDir: pluginCliDestinationDir,
    });
  }
  return staged;
}

function parseCliArgs(argv) {
  let target = null;
  let profile = null;
  let cliOnly = false;
  let companionsOnly = false;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--electron") {
      // Accepted for backwards compatibility; Electron staging is the default.
    } else if (arg === "--cli-only") {
      cliOnly = true;
    } else if (arg === "--companions-only") {
      companionsOnly = true;
    } else if (arg === "--target" && argv[i + 1]) {
      target = argv[i + 1];
      i += 1;
    } else if (arg.startsWith("--target=")) {
      target = arg.slice("--target=".length);
    } else if (arg === "--profile" && argv[i + 1]) {
      profile = argv[i + 1];
      i += 1;
    } else if (arg.startsWith("--profile=")) {
      profile = arg.slice("--profile=".length);
    }
  }
  return { target, profile, cliOnly, companionsOnly };
}

function main(env = process.env, argv = process.argv.slice(2)) {
  const parsed = parseCliArgs(argv);
  const effectiveEnv = {
    ...env,
    ...(parsed.target ? { DIMO_BUILD_TARGET: parsed.target } : {}),
    ...(parsed.profile ? { CARGO_PROFILE: parsed.profile } : {}),
  };
  const repo = path.resolve(__dirname, "..");
  const bins = parsed.companionsOnly
    ? COMPANION_SIDECAR_BINS
    : parsed.cliOnly
      ? CLI_SIDECAR_BINS
      : ELECTRON_SIDECAR_BINS;
  const staged = stageElectronSidecars({
    repo,
    env: effectiveEnv,
    bins,
    includePluginCli: false,
  });
  for (const file of staged) {
    console.log(`[stage-electron-sidecars] staged ${file}`);
  }
  if (bins.includes("dimo")) {
    const stagedPluginCli = stagePluginCli({ repo });
    if (stagedPluginCli) {
      console.log(`[stage-electron-sidecars] staged ${stagedPluginCli}`);
    }
  }
}

if (require.main === module) {
  main();
}

module.exports = {
  CLI_SIDECAR_BINS,
  COMPANION_SIDECAR_BINS,
  ELECTRON_SIDECAR_BINS,
  main,
  copySidecar,
  copyPlainSidecar,
  parseCliArgs,
  platformForTargetTriple,
  stageElectronSidecars,
  stagePluginCli,
  isBuiltSidecar,
  resolveSidecarBinDir,
  resolveSidecarSource,
  resolveTargetTriple,
  sidecarBinsExist,
};
