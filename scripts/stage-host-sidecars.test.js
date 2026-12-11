const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const {
  CLI_SIDECAR_BINS,
  COMPANION_SIDECAR_BINS,
  ELECTRON_SIDECAR_BINS,
  MCP_SIDECAR_BINS,
  copyPlainSidecar,
  copySidecar,
  isBuiltSidecar,
  parseCliArgs,
  resolveSidecarBinDir,
  resolveSidecarSource,
  sidecarBinsExist,
  stageElectronSidecars,
} = require('./stage-host-sidecars');

test('sidecar binaries are read from the cargo target triple directory', () => {
  const resolved = resolveSidecarBinDir({
    repo: '/repo',
    env: {
      TAURI_ENV_TARGET_TRIPLE: 'x86_64-unknown-linux-gnu',
    },
    hostTriple: 'aarch64-unknown-linux-gnu',
  });

  assert.equal(resolved.triple, 'x86_64-unknown-linux-gnu');
  assert.equal(resolved.profile, 'release');
  assert.equal(
    resolved.binDir,
    path.join('/repo/target', 'x86_64-unknown-linux-gnu', 'release')
  );
});

test('sidecar layout prefers DIMO_BUILD_TARGET and the active cargo profile', () => {
  const resolved = resolveSidecarBinDir({
    repo: '/repo',
    env: {
      CARGO_TARGET_DIR: '/custom-target',
      CARGO_PROFILE: 'debug',
      TAURI_ENV_TARGET_TRIPLE: 'ignored-triple',
      DIMO_BUILD_TARGET: 'aarch64-pc-windows-msvc',
    },
    hostTriple: 'x86_64-pc-windows-msvc',
  });

  assert.equal(resolved.triple, 'aarch64-pc-windows-msvc');
  assert.equal(resolved.profile, 'debug');
  assert.equal(
    resolved.binDir,
    path.join('/custom-target', 'aarch64-pc-windows-msvc', 'debug')
  );
});

test('sidecar rebuild is skipped only when both dimo CLI and Host MCP binaries are non-empty', () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-sidecars-'));
  const env = {
    CARGO_TARGET_DIR: path.join(repo, 'target'),
    DIMO_BUILD_TARGET: 'x86_64-unknown-linux-gnu',
    CARGO_PROFILE: 'release',
  };
  const binDir = path.join(
    env.CARGO_TARGET_DIR,
    'x86_64-unknown-linux-gnu',
    'release'
  );
  fs.mkdirSync(binDir, { recursive: true });

  const probe = {
    repo,
    env,
    hostTriple: 'x86_64-unknown-linux-gnu',
    platform: 'linux',
  };

  assert.equal(sidecarBinsExist(probe), false);

  fs.writeFileSync(path.join(binDir, 'dimo-mcp'), '');
  assert.equal(sidecarBinsExist(probe), false);
  assert.equal(isBuiltSidecar(path.join(binDir, 'dimo-mcp')), false);

  fs.writeFileSync(path.join(binDir, 'dimo-mcp'), 'mcp-bin');
  assert.equal(sidecarBinsExist(probe), false);
  assert.equal(sidecarBinsExist({ ...probe, bins: MCP_SIDECAR_BINS }), true);

  fs.writeFileSync(path.join(binDir, 'dimo'), '');
  assert.equal(sidecarBinsExist(probe), false);

  fs.writeFileSync(path.join(binDir, 'dimo'), 'cli-bin');
  assert.equal(sidecarBinsExist(probe), true);
  assert.equal(sidecarBinsExist({ ...probe, bins: CLI_SIDECAR_BINS }), true);
});

test('sidecar lookup accepts a native cargo profile binary when the triple dir is empty', () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-sidecars-native-'));
  const env = {
    CARGO_TARGET_DIR: path.join(repo, 'target'),
    DIMO_BUILD_TARGET: 'x86_64-pc-windows-msvc',
    CARGO_PROFILE: 'debug',
  };
  const { binDir, nativeBinDir } = resolveSidecarBinDir({
    repo,
    env,
    hostTriple: 'x86_64-pc-windows-msvc',
  });
  fs.mkdirSync(binDir, { recursive: true });
  fs.mkdirSync(nativeBinDir, { recursive: true });
  fs.writeFileSync(path.join(binDir, 'dimo.exe'), '');
  fs.writeFileSync(path.join(binDir, 'dimo-mcp.exe'), '');
  fs.writeFileSync(path.join(nativeBinDir, 'dimo.exe'), 'cli-bin');
  fs.writeFileSync(path.join(nativeBinDir, 'dimo-mcp.exe'), 'mcp-bin');

  assert.equal(
    sidecarBinsExist({
      repo,
      env,
      hostTriple: 'x86_64-pc-windows-msvc',
      platform: 'win32',
    }),
    true
  );
  assert.equal(
    resolveSidecarSource('dimo', binDir, nativeBinDir, 'win32'),
    path.join(nativeBinDir, 'dimo.exe')
  );
  assert.equal(
    resolveSidecarSource('dimo-mcp', binDir, nativeBinDir, 'win32'),
    path.join(nativeBinDir, 'dimo-mcp.exe')
  );
});

test('copySidecar refuses to stage an empty placeholder', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-sidecars-copy-'));
  const empty = path.join(root, 'dimo-mcp');
  fs.writeFileSync(empty, '');
  assert.throws(
    () => copySidecar('dimo-mcp', empty, path.join(root, 'out'), 'x86_64-unknown-linux-gnu'),
    /empty sidecar/
  );
});

test('copySidecar replaces existing staged binary and sweeps retired leftovers', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-sidecars-atomic-'));
  const src = path.join(root, 'dimo-mcp-src');
  const outDir = path.join(root, 'out');
  const ext = process.platform === 'win32' ? '.exe' : '';
  const triple = 'x86_64-pc-windows-msvc';
  const baseName = `dimo-mcp-${triple}${ext}`;
  fs.mkdirSync(outDir, { recursive: true });
  fs.writeFileSync(path.join(outDir, baseName), 'v1');
  fs.writeFileSync(path.join(outDir, `${baseName}.old-100-1`), 'retired');
  fs.writeFileSync(src, 'v2-fresh');

  copySidecar('dimo-mcp', src, outDir, triple);

  assert.equal(fs.readFileSync(path.join(outDir, baseName), 'utf8'), 'v2-fresh');
  assert.equal(fs.existsSync(path.join(outDir, `${baseName}.old-100-1`)), false);
});

test('stageElectronSidecars stages dimo-server, dimo, and dimo-mcp into electron/resources/bin', () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-electron-sidecars-'));
  const targetDir = path.join(repo, 'target');
  const triple = 'x86_64-pc-windows-msvc';
  const binDir = path.join(targetDir, triple, 'release');
  fs.mkdirSync(binDir, { recursive: true });
  fs.writeFileSync(path.join(binDir, 'dimo-server.exe'), 'server-bin');
  fs.writeFileSync(path.join(binDir, 'dimo.exe'), 'cli-bin');
  fs.writeFileSync(path.join(binDir, 'dimo-mcp.exe'), 'mcp-bin');

  const staged = stageElectronSidecars({
    repo,
    env: {
      CARGO_TARGET_DIR: targetDir,
      DIMO_BUILD_TARGET: triple,
      CARGO_PROFILE: 'release',
    },
    hostTriple: triple,
    platform: 'win32',
  });

  const expectedDir = path.join(repo, 'electron', 'resources', 'bin');
  assert.deepEqual(ELECTRON_SIDECAR_BINS, ['dimo-server', 'dimo', 'dimo-mcp']);
  assert.deepEqual(CLI_SIDECAR_BINS, ['dimo']);
  assert.deepEqual(COMPANION_SIDECAR_BINS, ['dimo', 'dimo-mcp']);
  assert.deepEqual(staged, [
    path.join(expectedDir, 'dimo-server.exe'),
    path.join(expectedDir, 'dimo.exe'),
    path.join(expectedDir, 'dimo-mcp.exe'),
  ]);
  assert.equal(
    fs.readFileSync(path.join(expectedDir, 'dimo-server.exe'), 'utf8'),
    'server-bin'
  );
  assert.equal(
    fs.readFileSync(path.join(expectedDir, 'dimo.exe'), 'utf8'),
    'cli-bin'
  );
  assert.equal(
    fs.readFileSync(path.join(expectedDir, 'dimo-mcp.exe'), 'utf8'),
    'mcp-bin'
  );
});

test('copyPlainSidecar atomically replaces dimo and sweeps retired leftovers', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-cli-atomic-'));
  const src = path.join(root, 'dimo-src.exe');
  const outDir = path.join(root, 'out');
  fs.mkdirSync(outDir, { recursive: true });
  fs.writeFileSync(path.join(outDir, 'dimo.exe'), 'cli-v1');
  fs.writeFileSync(path.join(outDir, 'dimo.exe.old-100-1'), 'retired-old');
  fs.writeFileSync(path.join(outDir, 'dimo.exe.tmp-100-2'), 'retired-tmp');
  fs.writeFileSync(src, 'cli-v2-fresh');

  const stagedPath = copyPlainSidecar('dimo', src, outDir, 'win32');

  assert.equal(stagedPath, path.join(outDir, 'dimo.exe'));
  assert.equal(fs.readFileSync(stagedPath, 'utf8'), 'cli-v2-fresh');
  assert.equal(fs.existsSync(path.join(outDir, 'dimo.exe.old-100-1')), false);
  assert.equal(fs.existsSync(path.join(outDir, 'dimo.exe.tmp-100-2')), false);
});

test('parseCliArgs supports --cli-only, --companions-only, and --mcp-only flags', () => {
  assert.deepEqual(parseCliArgs(['--cli-only', '--profile', 'debug']), {
    target: null,
    profile: 'debug',
    mcpOnly: false,
    cliOnly: true,
    companionsOnly: false,
  });
  assert.deepEqual(parseCliArgs(['--companions-only', '--target=x86_64-pc-windows-msvc']), {
    target: 'x86_64-pc-windows-msvc',
    profile: null,
    mcpOnly: false,
    cliOnly: false,
    companionsOnly: true,
  });
  assert.deepEqual(parseCliArgs(['--mcp-only']), {
    target: null,
    profile: null,
    mcpOnly: true,
    cliOnly: false,
    companionsOnly: false,
  });
});
