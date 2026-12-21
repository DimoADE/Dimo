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

test('desktop dev points official CLI sidecar at the debug cargo output', () => {
  const env = applySidecarDevEnv(
    { CARGO_TARGET_DIR: '/custom-target' },
    { repo: '/repo', platform: 'win32' }
  );

  assert.equal(
    env.DIMO_CLI_BIN,
    path.join('/custom-target', 'debug', 'dimo.exe')
  );
  assert.equal(env.DIMO_MCP_BIN, undefined);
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
});

test('explicit DIMO_CLI_BIN override is preserved', () => {
  const env = applySidecarDevEnv(
    { DIMO_CLI_BIN: '/opt/custom-dimo' },
    { repo: '/repo', platform: 'linux' }
  );

  assert.equal(env.DIMO_CLI_BIN, '/opt/custom-dimo');
  assert.equal(env.DIMO_MCP_BIN, undefined);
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
      path.join(repo, 'target/debug/dimo.exe'),
      repo
    ),
    false
  );
});

test('rebuildHostSidecars frees locked debug and deps binaries then cargo-builds dimo', () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-sidecar-rebuild-'));
  const debugDir = path.join(repo, 'target', 'debug');
  const depsDir = path.join(debugDir, 'deps');
  fs.mkdirSync(depsDir, { recursive: true });
  const lockedCliOuter = path.join(debugDir, `dimo${exe}`);
  const lockedCliDeps = path.join(depsDir, `dimo${exe}`);
  const lockedCliHashed = path.join(depsDir, `dimo-a1b2c3d4e5f6${exe}`);
  const staleRunning = path.join(debugDir, `dimo.running${exe}`);
  const staleOld = path.join(depsDir, `dimo${exe}.old-99-1`);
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
    'dimo-cli',
    '--bin',
    'dimo',
  ]);
  assert.equal(cargoCalls[0].cwd, repo);
  assert.deepEqual(staged, [path.join(repo, 'target')]);
});

test('watchHostSidecars rebuilds after a sidecar source change', async () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-sidecar-watch-'));
  const srcDir = path.join(repo, 'crates', 'dimo-cli', 'src');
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

  const helperOuter = path.join(debugDir, `dimo-helper${exe}`);
  const helperDeps = path.join(depsDir, `dimo_helper${exe}`);
  const cliOuter = path.join(debugDir, `dimo${exe}`);
  const cliDeps = path.join(depsDir, `dimo${exe}`);
  fs.writeFileSync(helperOuter, 'helper');
  fs.writeFileSync(helperDeps, 'helper-deps');
  fs.writeFileSync(cliOuter, 'cli');
  fs.writeFileSync(cliDeps, 'cli-deps');

  try {
    freeLockedSidecarOutputs({
      repo,
      env: { CARGO_TARGET_DIR: path.join(repo, 'target') },
      bins: ['dimo-helper'],
    });
    assert.equal(fs.existsSync(helperOuter), false);
    assert.equal(fs.existsSync(helperDeps), false);
    assert.equal(fs.existsSync(cliOuter), true, 'untargeted dimo binary must stay intact');
    assert.equal(fs.existsSync(cliDeps), true, 'untargeted dimo deps binary must stay intact');
  } finally {
    fs.rmSync(repo, { recursive: true, force: true });
  }
});

test('planDevCargoBuild builds dimo-server and dimo together in one cargo call', () => {
  const repo = path.join(os.tmpdir(), 'dimo-plan-sync');
  const env = applySidecarDevEnv({}, { repo, platform: 'win32' });
  const existing = new Set([
    path.join(repo, 'target', 'debug', 'dimo-server.exe'),
  ]);

  // Missing dimo.exe triggers a unified build of dimo-server and dimo.
  const missingCliPlan = planDevCargoBuild({
    workspaceRoot: repo,
    env,
    platform: 'win32',
    existsSync: (p) => existing.has(p),
    isServerStaleFn: () => false,
    isCliStaleFn: () => true,
  });

  assert.equal(missingCliPlan.shouldBuildCli, true);
  assert.deepEqual(missingCliPlan.targets, ['dimo-server', 'dimo']);
  assert.deepEqual(missingCliPlan.sidecarBinsToFree, ['dimo']);
  assert.deepEqual(missingCliPlan.cargoArgs, [
    'build',
    '-p',
    'server',
    '--bin',
    'dimo-server',
    '-p',
    'dimo-cli',
    '--bin',
    'dimo',
  ]);
  assert.equal(missingCliPlan.cliBin, path.join(repo, 'target', 'debug', 'dimo.exe'));
  assert.equal(missingCliPlan.shouldWatchSidecars, true);

  // Stale dimo-server also rebuilds dimo so freeLockedSidecarOutputs
  // can never leave dimo.exe deleted without rebuilding it.
  existing.add(path.join(repo, 'target', 'debug', 'dimo.exe'));
  const staleServerPlan = planDevCargoBuild({
    workspaceRoot: repo,
    env,
    platform: 'win32',
    existsSync: (p) => existing.has(p),
    isServerStaleFn: () => true,
    isCliStaleFn: () => false,
  });
  assert.deepEqual(staleServerPlan.targets, ['dimo-server', 'dimo']);
  assert.deepEqual(staleServerPlan.sidecarBinsToFree, ['dimo']);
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
    isCliStaleFn: () => false,
  });
  assert.equal(customCliPlan.usingDefaultCliBin, false);
  assert.equal(customCliPlan.cliBin, '/opt/custom/dimo');
  assert.deepEqual(customCliPlan.sidecarBinsToFree, []);
  assert.deepEqual(customCliPlan.targets, ['dimo-server']);
  assert.equal(customCliPlan.shouldWatchSidecars, false);

  // skipServerBuild skips cargo build when binaries exist, while reporting stale dimo in staleTargets.
  const defaultEnv = applySidecarDevEnv({}, { repo, platform: 'linux' });
  const skippedPlan = planDevCargoBuild({
    workspaceRoot: repo,
    env: defaultEnv,
    platform: 'linux',
    skipServerBuild: true,
    existsSync: () => true,
    isServerStaleFn: () => false,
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
