#!/usr/bin/env node

const { spawn, spawnSync } = require('child_process');
const fs = require('fs');
const http = require('http');
const path = require('path');
const { withNativeBuildEnv } = require('./cargo-path');
const { applyLocalEnvFile } = require('./load-local-env');
const { getPorts } = require('./setup-dev-environment');
const {
  formatBytes,
  pruneRustTargetCache,
} = require('./prune-rust-target-cache');
const {
  DIMO_CLI_SOURCE_DIRS,
  DIMO_MCP_SOURCE_DIRS,
  applySidecarDevEnv,
  freeLockedSidecarOutputs,
  rebuildHostSidecars,
  sidecarDebugBinary,
  watchHostSidecars,
} = require('./watch-host-sidecars');

const WORKSPACE_ROOT = path.join(__dirname, '..');
const ELECTRON_DIR = path.join(WORKSPACE_ROOT, 'electron');
const LOCAL_ENV_FILE = path.join(WORKSPACE_ROOT, '.env.local');
const SQLX_OFFLINE_DIR = path.join(WORKSPACE_ROOT, 'crates', 'db', '.sqlx');

function spawnShell(command, args, options = {}) {
  if (process.platform === 'win32') {
    return spawn(
      process.env.ComSpec || 'cmd.exe',
      ['/d', '/s', '/c', command, ...args],
      { ...options, windowsHide: true }
    );
  }
  return spawn(command, args, options);
}

function runSyncOrThrow(command, args, options = {}) {
  const result =
    process.platform === 'win32'
      ? spawnSync(
          process.env.ComSpec || 'cmd.exe',
          ['/d', '/s', '/c', command, ...args],
          { stdio: 'inherit', ...options }
        )
      : spawnSync(command, args, { stdio: 'inherit', ...options });
  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    throw new Error(
      `Command failed with exit code ${result.status}: ${command} ${args.join(' ')}`
    );
  }
}

function resolveElectronBinary() {
  const entry = require.resolve('electron', { paths: [ELECTRON_DIR] });
  const binaryPath = require(entry);
  if (typeof binaryPath !== 'string' || !fs.existsSync(binaryPath)) {
    throw new Error(`Electron binary not found at ${String(binaryPath)}`);
  }
  return binaryPath;
}

function ensureWindowsElectronIntegrity(electronBinary) {
  if (process.platform !== 'win32') {
    return;
  }
  const distDir = path.dirname(electronBinary);
  const inspect = spawnSync('icacls', [electronBinary], {
    encoding: 'utf8',
    windowsHide: true,
  });
  if (inspect.status === 0 && /Low Mandatory Level/i.test(inspect.stdout || '')) {
    console.log(
      '[electron:dev] Repairing Low Mandatory Level integrity on Electron dist directory...'
    );
    spawnSync('icacls', [distDir, '/setintegritylevel', '(OI)(CI)Medium', '/T', '/Q'], {
      stdio: 'ignore',
      windowsHide: true,
    });
  }
}

function resolveDimoserverBinary(
  workspaceRoot = WORKSPACE_ROOT,
  platform = process.platform,
  env = {}
) {
  const targetDir = env.CARGO_TARGET_DIR || path.join(workspaceRoot, 'target');
  const exeName = platform === 'win32' ? 'dimo-server.exe' : 'dimo-server';
  return path.join(targetDir, 'debug', exeName);
}

const RUST_WATCH_EXTENSIONS = new Set(['.rs', '.toml', '.sql', '.json', '.md']);
const RUST_SKIP_DIRS = new Set(['target', 'node_modules', '.git', 'dist', 'build']);

function hasNewerSourceFile(dirPath, targetMtimeMs) {
  let entries;
  try {
    entries = fs.readdirSync(dirPath, { withFileTypes: true });
  } catch {
    return false;
  }
  for (const entry of entries) {
    if (RUST_SKIP_DIRS.has(entry.name)) {
      continue;
    }
    const fullPath = path.join(dirPath, entry.name);
    if (entry.isDirectory()) {
      if (hasNewerSourceFile(fullPath, targetMtimeMs)) {
        return true;
      }
      continue;
    }
    if (!entry.isFile()) {
      continue;
    }
    const ext = path.extname(entry.name).toLowerCase();
    if (!RUST_WATCH_EXTENSIONS.has(ext)) {
      continue;
    }
    try {
      if (fs.statSync(fullPath).mtimeMs > targetMtimeMs) {
        return true;
      }
    } catch {
      // Ignore transient files disappearing during scan.
    }
  }
  return false;
}

function isBinaryStaleAgainst(binPath, sourceDirs, workspaceRoot = WORKSPACE_ROOT) {
  if (!fs.existsSync(binPath)) {
    return true;
  }
  let binMtimeMs;
  try {
    binMtimeMs = fs.statSync(binPath).mtimeMs;
  } catch {
    return true;
  }
  for (const rootFile of ['Cargo.toml', 'Cargo.lock']) {
    const candidate = path.join(workspaceRoot, rootFile);
    try {
      if (fs.existsSync(candidate) && fs.statSync(candidate).mtimeMs > binMtimeMs) {
        return true;
      }
    } catch {
      // Ignore unreadable root manifest.
    }
  }
  return sourceDirs.some((dir) => hasNewerSourceFile(dir, binMtimeMs));
}

function isDimoserverStale(serverBin, workspaceRoot = WORKSPACE_ROOT) {
  return isBinaryStaleAgainst(
    serverBin,
    [path.join(workspaceRoot, 'crates')],
    workspaceRoot
  );
}

function isDimoMcpStale(mcpBin, workspaceRoot = WORKSPACE_ROOT) {
  return isBinaryStaleAgainst(
    mcpBin,
    DIMO_MCP_SOURCE_DIRS.map((dir) => path.join(workspaceRoot, dir)),
    workspaceRoot
  );
}

function isDimoCliStale(cliBin, workspaceRoot = WORKSPACE_ROOT) {
  return isBinaryStaleAgainst(
    cliBin,
    DIMO_CLI_SOURCE_DIRS.map((dir) => path.join(workspaceRoot, dir)),
    workspaceRoot
  );
}

function planDevCargoBuild({
  workspaceRoot = WORKSPACE_ROOT,
  env = {},
  forceRebuildServer = false,
  skipServerBuild = false,
  platform = process.platform,
  existsSync = fs.existsSync,
  isServerStaleFn = (bin) => isDimoserverStale(bin, workspaceRoot),
  isMcpStaleFn = (bin) => isDimoMcpStale(bin, workspaceRoot),
  isCliStaleFn = (bin) => isDimoCliStale(bin, workspaceRoot),
} = {}) {
  const defaultServerBin = resolveDimoserverBinary(workspaceRoot, platform, env);
  const serverBin = env.DIMO_SERVER_BIN || defaultServerBin;
  const usingDefaultServerBin =
    !env.DIMO_SERVER_BIN ||
    path.resolve(serverBin) === path.resolve(defaultServerBin);
  const serverStale = usingDefaultServerBin && isServerStaleFn(serverBin);
  const shouldBuildServer =
    forceRebuildServer ||
    !existsSync(serverBin) ||
    (!skipServerBuild && serverStale);

  const defaultMcpBin = sidecarDebugBinary('dimo-mcp', {
    repo: workspaceRoot,
    env,
    platform,
  });
  const mcpBin = env.DIMO_MCP_BIN || defaultMcpBin;
  const usingDefaultMcpBin = path.resolve(mcpBin) === path.resolve(defaultMcpBin);
  const mcpStale = usingDefaultMcpBin && isMcpStaleFn(mcpBin);
  const shouldBuildMcp =
    forceRebuildServer ||
    !existsSync(mcpBin) ||
    (!skipServerBuild && mcpStale);

  const defaultCliBin = sidecarDebugBinary('dimo', {
    repo: workspaceRoot,
    env,
    platform,
  });
  const cliBin = env.DIMO_CLI_BIN || defaultCliBin;
  const usingDefaultCliBin = path.resolve(cliBin) === path.resolve(defaultCliBin);
  const cliStale = usingDefaultCliBin && isCliStaleFn(cliBin);
  const shouldBuildCli =
    forceRebuildServer ||
    !existsSync(cliBin) ||
    (!skipServerBuild && cliStale);

  const staleTargets = [
    serverStale ? 'dimo-server' : null,
    mcpStale ? 'dimo-mcp' : null,
    cliStale ? 'dimo' : null,
  ].filter(Boolean);

  const anyNeedsBuild = shouldBuildServer || shouldBuildMcp || shouldBuildCli;
  // Always compile default-location dimo-server, dimo-mcp, and dimo together
  // in one Cargo invocation so dev sidecars never drift out of sync.
  const buildServerTogether = anyNeedsBuild && usingDefaultServerBin;
  const buildMcpTogether = anyNeedsBuild && usingDefaultMcpBin;
  const buildCliTogether = anyNeedsBuild && usingDefaultCliBin;

  const sidecarBinsToFree = [
    buildCliTogether ? 'dimo' : null,
    buildMcpTogether ? 'dimo-mcp' : null,
  ].filter(Boolean);

  const cargoArgs = ['build'];
  if (buildServerTogether) {
    cargoArgs.push('-p', 'server', '--bin', 'dimo-server');
  }
  if (buildMcpTogether) {
    cargoArgs.push('-p', 'dimo-mcp', '--bin', 'dimo-mcp');
  }
  if (buildCliTogether) {
    cargoArgs.push('-p', 'dimo-cli', '--bin', 'dimo');
  }

  const targets = [
    buildServerTogether ? 'dimo-server' : null,
    buildMcpTogether ? 'dimo-mcp' : null,
    buildCliTogether ? 'dimo' : null,
  ].filter(Boolean);

  return {
    serverBin,
    mcpBin,
    cliBin,
    usingDefaultServerBin,
    usingDefaultMcpBin,
    usingDefaultCliBin,
    serverStale,
    mcpStale,
    cliStale,
    shouldBuildServer,
    shouldBuildMcp,
    shouldBuildCli,
    buildServerTogether,
    buildMcpTogether,
    buildCliTogether,
    staleTargets,
    sidecarBinsToFree,
    cargoArgs: targets.length > 0 ? cargoArgs : [],
    targets,
    shouldWatchSidecars: usingDefaultMcpBin || usingDefaultCliBin,
  };
}

function waitForHttpReady(url, timeoutMs = 60_000) {
  const deadline = Date.now() + timeoutMs;
  return new Promise((resolve, reject) => {
    const probe = () => {
      const req = http.get(url, (res) => {
        res.resume();
        if (res.statusCode && res.statusCode < 500) {
          resolve();
          return;
        }
        retry();
      });
      req.on('error', retry);
      req.setTimeout(1000, () => {
        req.destroy();
        retry();
      });
    };
    const retry = () => {
      if (Date.now() > deadline) {
        reject(new Error(`Timed out waiting for dev server at ${url}`));
        return;
      }
      setTimeout(probe, 250);
    };
    probe();
  });
}

function terminateTree(child) {
  if (!child || child.exitCode !== null || child.killed) {
    return;
  }
  if (process.platform === 'win32' && child.pid) {
    spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], {
      stdio: 'ignore',
      windowsHide: true,
    });
  } else {
    try {
      child.kill('SIGTERM');
    } catch {
      // Ignore termination errors for already-exited processes.
    }
  }
}

async function main() {
  const args = new Set(process.argv.slice(2));
  const forceRebuildServer =
    args.has('--rebuild-server') || process.env.DIMO_REBUILD_SERVER === '1';
  const skipServerBuild =
    args.has('--skip-server-build') || process.env.DIMO_SKIP_SERVER_BUILD === '1';

  const baseEnv = applyLocalEnvFile(LOCAL_ENV_FILE, process.env);
  const ports = await getPorts();
  const env = applySidecarDevEnv(
    withNativeBuildEnv({
      ...baseEnv,
      FRONTEND_PORT: String(ports.frontend),
      BACKEND_PORT: String(ports.backend),
      SQLX_OFFLINE: baseEnv.SQLX_OFFLINE || 'true',
      SQLX_OFFLINE_DIR: baseEnv.SQLX_OFFLINE_DIR || SQLX_OFFLINE_DIR,
    }),
    { repo: WORKSPACE_ROOT }
  );

  const buildPlan = planDevCargoBuild({
    workspaceRoot: WORKSPACE_ROOT,
    env,
    forceRebuildServer,
    skipServerBuild,
  });

  if (skipServerBuild && buildPlan.staleTargets.length > 0) {
    console.warn(
      `[electron:dev] WARNING: ${buildPlan.staleTargets.join(', ')} binary is older than Rust sources (skipped via --skip-server-build / DIMO_SKIP_SERVER_BUILD).`
    );
  }

  if (buildPlan.targets.length > 0) {
    if (buildPlan.sidecarBinsToFree.length > 0) {
      freeLockedSidecarOutputs({
        repo: WORKSPACE_ROOT,
        env,
        bins: buildPlan.sidecarBinsToFree,
      });
    }
    console.log(
      `[electron:dev] Building ${buildPlan.targets.join(' & ')} sidecar binary...`
    );
    runSyncOrThrow('cargo', buildPlan.cargoArgs, {
      cwd: WORKSPACE_ROOT,
      env,
    });

    const targetDir = env.CARGO_TARGET_DIR || path.join(WORKSPACE_ROOT, 'target');
    const pruned = pruneRustTargetCache({ targetDir });
    if (pruned.removedBytes >= 50 * 1024 * 1024) {
      console.log(
        `[electron:dev] Pruned stale Cargo cache: ${formatBytes(pruned.removedBytes)} reclaimed.`
      );
    }
  }

  console.log('[electron:dev] Building @dimo/electron main & preload...');
  runSyncOrThrow('pnpm', ['--filter', '@dimo/electron', 'build'], {
    cwd: WORKSPACE_ROOT,
    env,
  });

  const devUrl = `http://127.0.0.1:${ports.frontend}`;
  console.log(`[electron:dev] Starting Vite dev server on ${devUrl}...`);
  const viteProc = spawnShell(
    'pnpm',
    [
      '--filter',
      './frontend',
      'run',
      'dev',
      '--',
      '--host',
      '127.0.0.1',
      '--port',
      String(ports.frontend),
      '--strictPort',
    ],
    {
      cwd: WORKSPACE_ROOT,
      env,
      stdio: 'inherit',
    }
  );

  let electronProc = null;
  let shuttingDown = false;
  const sidecarWatcher = buildPlan.shouldWatchSidecars
    ? watchHostSidecars({
        repo: WORKSPACE_ROOT,
        rebuild: () => rebuildHostSidecars({ repo: WORKSPACE_ROOT, env }),
      })
    : null;
  const cleanup = () => {
    if (shuttingDown) return;
    shuttingDown = true;
    sidecarWatcher?.close();
    terminateTree(electronProc);
    terminateTree(viteProc);
  };

  process.on('SIGINT', () => {
    cleanup();
    process.exit(130);
  });
  process.on('SIGTERM', () => {
    cleanup();
    process.exit(143);
  });

  viteProc.once('exit', (code) => {
    if (!shuttingDown) {
      console.error(`[electron:dev] Vite dev server exited unexpectedly (code=${code})`);
      cleanup();
      process.exit(code ?? 1);
    }
  });

  try {
    await waitForHttpReady(devUrl);
  } catch (error) {
    cleanup();
    throw error;
  }

  const electronBinary = resolveElectronBinary();
  ensureWindowsElectronIntegrity(electronBinary);

  const electronEnv = {
    ...env,
    DIMO_DEV_URL: devUrl,
    DIMO_DEV_MODE: '1',
    DIMO_SERVER_BIN: buildPlan.serverBin,
    DIMO_MCP_BIN: buildPlan.mcpBin,
    DIMO_CLI_BIN: buildPlan.cliBin,
    DIMO_ALLOW_MULTI_INSTANCE: env.DIMO_ALLOW_MULTI_INSTANCE || '1',
  };
  delete electronEnv.ELECTRON_RUN_AS_NODE;

  console.log(`[electron:dev] Launching Electron (${electronBinary})...`);
  electronProc = spawn(electronBinary, [ELECTRON_DIR], {
    cwd: WORKSPACE_ROOT,
    env: electronEnv,
    stdio: 'inherit',
    windowsHide: false,
  });

  electronProc.once('exit', (code) => {
    cleanup();
    process.exit(code ?? 0);
  });
}

if (require.main === module) {
  main().catch((error) => {
    console.error('[electron:dev] Failed:', error);
    process.exit(1);
  });
}

module.exports = {
  resolveElectronBinary,
  ensureWindowsElectronIntegrity,
  resolveDimoserverBinary,
  isDimoserverStale,
  isDimoMcpStale,
  isDimoCliStale,
  planDevCargoBuild,
};
