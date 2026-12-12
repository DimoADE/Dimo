const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const {
  applySidecarDevEnv,
  freeLockedSidecarOutputs,
  isHostSidecarSourcePath,
  rebuildHostSidecars,
  sidecarDebugBinary,
  watchHostSidecars,
} = require('./watch-host-sidecars');
const {
  isDimoCliStale,
  planDevCargoBuild,
} = require('./run-electron-dev');

const exe = process.platform === 'win32' ? '.exe' : '';

test('desktop dev points official CLI and MCP sidecars at the debug cargo output', () => {
  const env = applySidecarDevEnv(
    { CARGO_TARGET_DIR: '/custom-target' },
    { repo: '/repo', platform: 'win32' }
  );

  assert.equal(
    env.DIMO_CLI_BIN,
    path.join('/custom-target', 'debug', 'dimo.exe')
  );
  assert.equal(
    env.DIMO_MCP_BIN,
    path.join('/custom-target', 'debug', 'dimo-mcp.exe')
  );
  assert.equal(env.DIMO_WORKFLOW_MCP_BIN, undefined);
});

test('sidecar debug binaries fall back to the workspace target directory', () => {
  assert.equal(
    sidecarDebugBinary('dimo', {
      repo: '/repo',
      env: {},
      platform: 'linux',
    }),
    path.join('/repo', 'target', 'debug', 'dimo')
  );
  assert.equal(
    sidecarDebugBinary('dimo-mcp', {
      repo: '/repo',
      env: {},
      platform: 'linux',
    }),
    path.join('/repo', 'target', 'debug', 'dimo-mcp')
  );
});

test('explicit DIMO_CLI_BIN and DIMO_MCP_BIN overrides are preserved', () => {
  const env = applySidecarDevEnv(
    { DIMO_CLI_BIN: '/opt/custom-dimo', DIMO_MCP_BIN: '/opt/custom-mcp' },
    { repo: '/repo', platform: 'linux' }
  );

  assert.equal(env.DIMO_CLI_BIN, '/opt/custom-dimo');
  assert.equal(env.DIMO_MCP_BIN, '/opt/custom-mcp');
  assert.equal(env.DIMO_WORKFLOW_MCP_BIN, undefined);
});

test('only official host sidecar crates trigger a sidecar rebuild', () => {
  const repo = '/repo';
  assert.equal(
    isHostSidecarSourcePath(path.join(repo, 'crates/dimo-cli/src/main.rs'), repo),
    true
  );
  assert.equal(
    isHostSidecarSourcePath(path.join(repo, 'crates/dimo-cli/skills/bots.md'), repo),
    true
  );
  assert.equal(
    isHostSidecarSourcePath(
      path.join(repo, 'crates/dimo-host-client/src/lib.rs'),
      repo
    ),
    true
  );
  assert.equal(
    isHostSidecarSourcePath(path.join(repo, 'crates/dimo-mcp/src/main.rs'), repo),
    true
  );
  assert.equal(
    isHostSidecarSourcePath(
      path.join(repo, 'crates/dimo-mcp/tool_schema.json'),
      repo
    ),
    true
  );
  assert.equal(
    isHostSidecarSourcePath(
      path.join(repo, 'crates/delegation-proto/src/lib.rs'),
      repo
    ),
    true
  );
  assert.equal(
    isHostSidecarSourcePath(path.join(repo, 'crates/delegation/src/lib.rs'), repo),
    false
  );
  assert.equal(
    isHostSidecarSourcePath(path.join(repo, 'frontend/src/App.tsx'), repo),
    false
  );
  assert.equal(
    isHostSidecarSourcePath(
      path.join(repo, 'target/debug/dimo-mcp.exe'),
      repo
    ),
    false
  );
});

test('rebuildHostSidecars frees locked debug and deps binaries then cargo-builds dimo-mcp and dimo', () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-sidecar-rebuild-'));
  const debugDir = path.join(repo, 'target', 'debug');
  const depsDir = path.join(debugDir, 'deps');
  fs.mkdirSync(depsDir, { recursive: true });
  const lockedOuter = path.join(debugDir, `dimo-mcp${exe}`);
  const lockedDeps = path.join(depsDir, `dimo_mcp${exe}`);
  const lockedHashed = path.join(depsDir, `dimo_mcp-a1b2c3d4e5f6${exe}`);
  const lockedCliOuter = path.join(debugDir, `dimo${exe}`);
  const lockedCliDeps = path.join(depsDir, `dimo${exe}`);
  const lockedCliHashed = path.join(depsDir, `dimo-a1b2c3d4e5f6${exe}`);
  const staleRunning = path.join(debugDir, `dimo-mcp.running${exe}`);
  const staleOld = path.join(depsDir, `dimo_mcp${exe}.old-99-1`);
  fs.writeFileSync(lockedOuter, 'old');
  fs.writeFileSync(lockedDeps, 'old-deps');
  fs.writeFileSync(lockedHashed, 'old-hashed');
  fs.writeFileSync(lockedCliOuter, 'old-cli');
  fs.writeFileSync(lockedCliDeps, 'old-cli-deps');
  fs.writeFileSync(lockedCliHashed, 'old-cli-hashed');
  fs.writeFileSync(staleRunning, 'stale-running');
  fs.writeFileSync(staleOld, 'stale-old');

  const cargoCalls = [];
  const staged = [];
  rebuildHostSidecars({
    repo,
    env: { CARGO_TARGET_DIR: path.join(repo, 'target') },
    spawnSyncFn: (command, args, options) => {
      cargoCalls.push({ command, args, cwd: options.cwd });
      return { status: 0 };
    },
    stageFn: (env) => {
      staged.push(env.CARGO_TARGET_DIR);
    },
  });

  assert.equal(fs.existsSync(lockedOuter), false);
  assert.equal(fs.existsSync(lockedDeps), false);
  assert.equal(fs.existsSync(lockedHashed), false);
  assert.equal(fs.existsSync(lockedCliOuter), false);
  assert.equal(fs.existsSync(lockedCliDeps), false);
  assert.equal(fs.existsSync(lockedCliHashed), false);
  assert.equal(fs.existsSync(staleRunning), false);
  assert.equal(fs.existsSync(staleOld), false);
  assert.equal(cargoCalls.length, 1);
  assert.equal(cargoCalls[0].command, 'cargo');
  assert.deepEqual(cargoCalls[0].args, [
    'build',
    '-p',
    'dimo-mcp',
    '--bin',
    'dimo-mcp',
    '-p',
    'dimo-cli',
    '--bin',
    'dimo',
  ]);
  assert.equal(cargoCalls[0].cwd, repo);
  assert.deepEqual(staged, [path.join(repo, 'target')]);
});

test('watchHostSidecars rebuilds after a sidecar source change', async () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-sidecar-watch-'));
  const srcDir = path.join(repo, 'crates', 'dimo-mcp', 'src');
  fs.mkdirSync(srcDir, { recursive: true });
  const file = path.join(srcDir, 'main.rs');
  fs.writeFileSync(file, 'fn main() {}\n');

  let calls = 0;
  const watch = watchHostSidecars({
    repo,
    debounceMs: 40,
    rebuild: () => {
      calls += 1;
    },
  });

  try {
    fs.writeFileSync(file, 'fn main() { /* hot */ }\n');
    const started = Date.now();
    while (calls < 1 && Date.now() - started < 2000) {
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    assert.ok(calls >= 1, `expected a sidecar rebuild, got ${calls}`);
  } finally {
    watch.close();
    fs.rmSync(repo, { recursive: true, force: true });
  }
});

test('freeLockedSidecarOutputs only vacates the requested sidecar bins', () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-free-subset-'));
  const debugDir = path.join(repo, 'target', 'debug');
  const depsDir = path.join(debugDir, 'deps');
  fs.mkdirSync(depsDir, { recursive: true });

  const mcpOuter = path.join(debugDir, `dimo-mcp${exe}`);
  const mcpDeps = path.join(depsDir, `dimo_mcp${exe}`);
  const cliOuter = path.join(debugDir, `dimo${exe}`);
  const cliDeps = path.join(depsDir, `dimo${exe}`);
  fs.writeFileSync(mcpOuter, 'mcp');
  fs.writeFileSync(mcpDeps, 'mcp-deps');
  fs.writeFileSync(cliOuter, 'cli');
  fs.writeFileSync(cliDeps, 'cli-deps');

  try {
    freeLockedSidecarOutputs({
      repo,
      env: { CARGO_TARGET_DIR: path.join(repo, 'target') },
      bins: ['dimo-mcp'],
    });
    assert.equal(fs.existsSync(mcpOuter), false);
    assert.equal(fs.existsSync(mcpDeps), false);
    assert.equal(fs.existsSync(cliOuter), true, 'untargeted dimo binary must stay intact');
    assert.equal(fs.existsSync(cliDeps), true, 'untargeted dimo deps binary must stay intact');
  } finally {
    fs.rmSync(repo, { recursive: true, force: true });
  }
});

test('planDevCargoBuild builds dimo-server, dimo-mcp, and dimo together in one cargo call', () => {
  const repo = path.join(os.tmpdir(), 'dimo-plan-sync');
  const env = applySidecarDevEnv({}, { repo, platform: 'win32' });
  const existing = new Set([
    path.join(repo, 'target', 'debug', 'dimo-server.exe'),
    path.join(repo, 'target', 'debug', 'dimo-mcp.exe'),
  ]);

  // Missing dimo.exe triggers a unified build of all three binaries.
  const missingCliPlan = planDevCargoBuild({
    workspaceRoot: repo,
    env,
    platform: 'win32',
    existsSync: (p) => existing.has(p),
    isServerStaleFn: () => false,
    isMcpStaleFn: () => false,
    isCliStaleFn: () => true,
  });

  assert.equal(missingCliPlan.shouldBuildCli, true);
  assert.deepEqual(missingCliPlan.targets, ['dimo-server', 'dimo-mcp', 'dimo']);
  assert.deepEqual(missingCliPlan.sidecarBinsToFree, ['dimo', 'dimo-mcp']);
  assert.deepEqual(missingCliPlan.cargoArgs, [
    'build',
    '-p',
    'server',
    '--bin',
    'dimo-server',
    '-p',
    'dimo-mcp',
    '--bin',
    'dimo-mcp',
    '-p',
    'dimo-cli',
    '--bin',
    'dimo',
  ]);
  assert.equal(missingCliPlan.cliBin, path.join(repo, 'target', 'debug', 'dimo.exe'));
  assert.equal(missingCliPlan.shouldWatchSidecars, true);

  // Stale dimo-server also rebuilds dimo alongside dimo-mcp so freeLockedSidecarOutputs
  // can never leave dimo.exe deleted without rebuilding it.
  existing.add(path.join(repo, 'target', 'debug', 'dimo.exe'));
  const staleServerPlan = planDevCargoBuild({
    workspaceRoot: repo,
    env,
    platform: 'win32',
    existsSync: (p) => existing.has(p),
    isServerStaleFn: () => true,
    isMcpStaleFn: () => false,
    isCliStaleFn: () => false,
  });
  assert.deepEqual(staleServerPlan.targets, ['dimo-server', 'dimo-mcp', 'dimo']);
  assert.deepEqual(staleServerPlan.sidecarBinsToFree, ['dimo', 'dimo-mcp']);
  assert.ok(staleServerPlan.cargoArgs.includes('dimo-cli'));
});

test('planDevCargoBuild honors custom overrides, skipServerBuild warnings, and watcher gate', () => {
  const repo = path.join(os.tmpdir(), 'dimo-plan-overrides');

  // Custom DIMO_CLI_BIN is preserved and neither freed nor rebuilt.
  const customCliEnv = applySidecarDevEnv(
    { DIMO_CLI_BIN: '/opt/custom/dimo' },
    { repo, platform: 'linux' }
  );
  const customCliPlan = planDevCargoBuild({
    workspaceRoot: repo,
    env: customCliEnv,
    platform: 'linux',
    existsSync: () => true,
    isServerStaleFn: () => true,
    isMcpStaleFn: () => false,
    isCliStaleFn: () => false,
  });
  assert.equal(customCliPlan.usingDefaultCliBin, false);
  assert.equal(customCliPlan.cliBin, '/opt/custom/dimo');
  assert.deepEqual(customCliPlan.sidecarBinsToFree, ['dimo-mcp']);
  assert.deepEqual(customCliPlan.targets, ['dimo-server', 'dimo-mcp']);
  assert.equal(customCliPlan.shouldWatchSidecars, true);

  // Custom DIMO_MCP_BIN still watches sidecars and builds dimo when default DIMO_CLI_BIN is used.
  const customMcpEnv = applySidecarDevEnv(
    { DIMO_MCP_BIN: '/opt/custom/dimo-mcp' },
    { repo, platform: 'linux' }
  );
  const customMcpPlan = planDevCargoBuild({
    workspaceRoot: repo,
    env: customMcpEnv,
    platform: 'linux',
    existsSync: () => true,
    isServerStaleFn: () => false,
    isMcpStaleFn: () => false,
    isCliStaleFn: () => true,
  });
  assert.equal(customMcpPlan.usingDefaultMcpBin, false);
  assert.equal(customMcpPlan.usingDefaultCliBin, true);
  assert.equal(customMcpPlan.shouldWatchSidecars, true);
  assert.deepEqual(customMcpPlan.sidecarBinsToFree, ['dimo']);
  assert.deepEqual(customMcpPlan.targets, ['dimo-server', 'dimo']);

  // skipServerBuild skips cargo build when binaries exist, while reporting stale dimo in staleTargets.
  const defaultEnv = applySidecarDevEnv({}, { repo, platform: 'linux' });
  const skippedPlan = planDevCargoBuild({
    workspaceRoot: repo,
    env: defaultEnv,
    platform: 'linux',
    skipServerBuild: true,
    existsSync: () => true,
    isServerStaleFn: () => false,
    isMcpStaleFn: () => false,
    isCliStaleFn: () => true,
  });
  assert.deepEqual(skippedPlan.staleTargets, ['dimo']);
  assert.deepEqual(skippedPlan.targets, []);
  assert.deepEqual(skippedPlan.cargoArgs, []);
});

test('isDimoCliStale detects newer sources in dimo-cli, dimo-host-client, and delegation-proto', () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-cli-stale-'));
  const binPath = path.join(repo, 'target', 'debug', `dimo${exe}`);
  fs.mkdirSync(path.dirname(binPath), { recursive: true });
  fs.writeFileSync(binPath, 'bin');

  const oldTime = new Date(Date.now() - 60_000);
  const newerTime = new Date(Date.now() + 5_000);
  fs.utimesSync(binPath, oldTime, oldTime);

  try {
    assert.equal(isDimoCliStale(binPath, repo), false);

    for (const relDir of [
      'crates/dimo-cli/src',
      'crates/dimo-host-client/src',
      'crates/delegation-proto/src',
    ]) {
      const dir = path.join(repo, relDir);
      fs.mkdirSync(dir, { recursive: true });
      const file = path.join(dir, 'lib.rs');
      fs.writeFileSync(file, '// fresh\n');
      fs.utimesSync(file, newerTime, newerTime);
      assert.equal(
        isDimoCliStale(binPath, repo),
        true,
        `expected ${relDir} change to mark dimo CLI stale`
      );
      fs.utimesSync(file, oldTime, oldTime);
      assert.equal(isDimoCliStale(binPath, repo), false);
    }
  } finally {
    fs.rmSync(repo, { recursive: true, force: true });
  }
});
