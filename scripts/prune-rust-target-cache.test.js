const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const { pruneRustTargetCache } = require('./prune-rust-target-cache');

function writeSizedFile(filePath, bytes, mtimeMs) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, Buffer.alloc(bytes, 1));
  const seconds = mtimeMs / 1000;
  fs.utimesSync(filePath, seconds, seconds);
}

function setMtime(targetPath, mtimeMs) {
  const seconds = mtimeMs / 1000;
  fs.utimesSync(targetPath, seconds, seconds);
}

test('pruneRustTargetCache keeps newest incremental dir per crate and prunes older hashes', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-prune-cache-'));
  try {
    const incDir = path.join(root, 'debug', 'incremental');
    const oldServer = path.join(incDir, 'server-aaaaaaaaaaaa');
    const newServer = path.join(incDir, 'server-bbbbbbbbbbbb');
    const agentsDir = path.join(incDir, 'agents-cccccccccccc');

    const now = Date.now();
    writeSizedFile(path.join(oldServer, 'work.bin'), 2048, now - 10_000);
    setMtime(oldServer, now - 10_000);
    writeSizedFile(path.join(newServer, 'work.bin'), 1024, now - 1_000);
    setMtime(newServer, now - 1_000);
    writeSizedFile(path.join(agentsDir, 'work.bin'), 512, now - 5_000);
    setMtime(agentsDir, now - 5_000);

    const result = pruneRustTargetCache({
      targetDir: root,
      keepIncrementalPerCrate: 1,
      nowMs: now,
    });

    assert.equal(fs.existsSync(oldServer), false);
    assert.equal(fs.existsSync(newServer), true);
    assert.equal(fs.existsSync(agentsDir), true);
    assert.equal(result.removedDirs, 1);
    assert.equal(result.removedBytes, 2048);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('pruneRustTargetCache prunes old duplicate-hash deps artifacts and retired lock files', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-prune-deps-'));
  try {
    const depsDir = path.join(root, 'debug', 'deps');
    const now = Date.now();
    const dayMs = 24 * 60 * 60 * 1000;

    const oldRlib = path.join(depsDir, 'libserver-0123456789abcdef.rlib');
    const newRlib = path.join(depsDir, 'libserver-fedcba9876543210.rlib');
    const recentDup = path.join(depsDir, 'libagents-1111111111111111.rlib');
    const newestAgents = path.join(depsDir, 'libagents-2222222222222222.rlib');
    const retired = path.join(depsDir, 'dimo_mcp.exe.old-123-456');

    writeSizedFile(oldRlib, 4096, now - 2 * dayMs);
    writeSizedFile(newRlib, 4096, now - 1_000);
    writeSizedFile(recentDup, 1024, now - 60_000);
    writeSizedFile(newestAgents, 1024, now - 1_000);
    writeSizedFile(retired, 512, now - 1_000);

    const result = pruneRustTargetCache({
      targetDir: root,
      depsMinAgeMs: 12 * 60 * 60 * 1000,
      nowMs: now,
    });

    assert.equal(fs.existsSync(oldRlib), false);
    assert.equal(fs.existsSync(newRlib), true);
    // Recent duplicate within depsMinAgeMs is preserved
    assert.equal(fs.existsSync(recentDup), true);
    assert.equal(fs.existsSync(newestAgents), true);
    assert.equal(fs.existsSync(retired), false);
    assert.equal(result.removedFiles, 2);
    assert.equal(result.removedBytes, 4096 + 512);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('pruneRustTargetCache removes target/release only when includeRelease is true', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-prune-rel-'));
  try {
    const relFile = path.join(root, 'release', 'dimo-mcp.exe');
    writeSizedFile(relFile, 8192, Date.now());

    const dry = pruneRustTargetCache({ targetDir: root, includeRelease: false });
    assert.equal(fs.existsSync(relFile), true);
    assert.equal(dry.removedDirs, 0);

    const cleaned = pruneRustTargetCache({
      targetDir: root,
      includeRelease: true,
    });
    assert.equal(fs.existsSync(path.join(root, 'release')), false);
    assert.equal(cleaned.removedDirs, 1);
    assert.equal(cleaned.removedBytes, 8192);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
