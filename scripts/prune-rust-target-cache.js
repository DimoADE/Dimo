#!/usr/bin/env node

const fs = require('node:fs');
const path = require('node:path');

const DEFAULT_KEEP_INCREMENTAL_PER_CRATE = 1;
const DEFAULT_DEPS_MIN_AGE_MS = 12 * 60 * 60 * 1000;
const HASHED_DEP_RE = /^(.+)-([0-9a-f]{16})(\.(?:rlib|rmeta|pdb|exe|d|lib|exp|dll|so|dylib|o))$/i;
const INCREMENTAL_DIR_RE = /^(.+)-([0-9a-z]{10,})$/i;

function safeStat(targetPath) {
  try {
    return fs.statSync(targetPath);
  } catch {
    return null;
  }
}

function measurePathBytes(targetPath) {
  const st = safeStat(targetPath);
  if (!st) return 0;
  if (!st.isDirectory()) return st.size;
  let total = 0;
  let entries;
  try {
    entries = fs.readdirSync(targetPath, { withFileTypes: true });
  } catch {
    return 0;
  }
  for (const entry of entries) {
    const full = path.join(targetPath, entry.name);
    if (entry.isDirectory()) {
      total += measurePathBytes(full);
    } else if (entry.isFile()) {
      const fileStat = safeStat(full);
      if (fileStat) total += fileStat.size;
    }
  }
  return total;
}

function removeFileBestEffort(filePath) {
  const st = safeStat(filePath);
  if (!st || !st.isFile()) return 0;
  try {
    fs.unlinkSync(filePath);
    return st.size;
  } catch {
    return 0;
  }
}

function removeDirBestEffort(dirPath) {
  const bytes = measurePathBytes(dirPath);
  try {
    fs.rmSync(dirPath, { recursive: true, force: true });
    return bytes;
  } catch {
    return 0;
  }
}

/**
 * Prunes stale Cargo `incremental` directories, duplicate-hash `deps` artifacts,
 * and retired `.old-*` / `.running*` files so repeated dev rebuilds never cause
 * unbounded disk growth on Windows/macOS/Linux.
 */
function pruneRustTargetCache({
  targetDir,
  keepIncrementalPerCrate = DEFAULT_KEEP_INCREMENTAL_PER_CRATE,
  depsMinAgeMs = DEFAULT_DEPS_MIN_AGE_MS,
  includeRelease = false,
  nowMs = Date.now(),
} = {}) {
  const summary = {
    removedBytes: 0,
    removedFiles: 0,
    removedDirs: 0,
  };
  if (!targetDir || !fs.existsSync(targetDir)) {
    return summary;
  }

  // 1. Prune `target/debug/incremental`: keep only the newest N fingerprint dirs per crate stem.
  const incrementalDir = path.join(targetDir, 'debug', 'incremental');
  if (fs.existsSync(incrementalDir)) {
    let dirEntries = [];
    try {
      dirEntries = fs.readdirSync(incrementalDir, { withFileTypes: true });
    } catch {
      dirEntries = [];
    }
    const groups = new Map();
    for (const entry of dirEntries) {
      if (!entry.isDirectory()) continue;
      const fullPath = path.join(incrementalDir, entry.name);
      const st = safeStat(fullPath);
      if (!st) continue;
      const match = INCREMENTAL_DIR_RE.exec(entry.name);
      const stem = match ? match[1] : entry.name;
      if (!groups.has(stem)) groups.set(stem, []);
      groups.get(stem).push({ fullPath, mtimeMs: st.mtimeMs });
    }
    for (const items of groups.values()) {
      items.sort((a, b) => b.mtimeMs - a.mtimeMs);
      const stale = items.slice(Math.max(0, keepIncrementalPerCrate));
      for (const item of stale) {
        const freed = removeDirBestEffort(item.fullPath);
        if (freed > 0 || !fs.existsSync(item.fullPath)) {
          summary.removedBytes += freed;
          summary.removedDirs += 1;
        }
      }
    }
  }

  // 2. Prune `target/debug/deps`: remove retired `.old-*`/`.running*` leftovers and older duplicate hashes.
  const depsDir = path.join(targetDir, 'debug', 'deps');
  if (fs.existsSync(depsDir)) {
    let entries = [];
    try {
      entries = fs.readdirSync(depsDir, { withFileTypes: true });
    } catch {
      entries = [];
    }
    const hashedGroups = new Map();
    for (const entry of entries) {
      if (!entry.isFile()) continue;
      const fullPath = path.join(depsDir, entry.name);
      if (entry.name.includes('.old-') || entry.name.includes('.running')) {
        const freed = removeFileBestEffort(fullPath);
        if (freed > 0) {
          summary.removedBytes += freed;
          summary.removedFiles += 1;
        }
        continue;
      }
      const match = HASHED_DEP_RE.exec(entry.name);
      if (!match) continue;
      const st = safeStat(fullPath);
      if (!st) continue;
      const key = `${match[1].toLowerCase()}${match[3].toLowerCase()}`;
      if (!hashedGroups.has(key)) hashedGroups.set(key, []);
      hashedGroups.get(key).push({ fullPath, mtimeMs: st.mtimeMs });
    }

    for (const items of hashedGroups.values()) {
      if (items.length <= 1) continue;
      items.sort((a, b) => b.mtimeMs - a.mtimeMs);
      // Always keep the newest hash; prune older duplicate hashes past depsMinAgeMs.
      for (const item of items.slice(1)) {
        if (nowMs - item.mtimeMs < depsMinAgeMs) continue;
        const freed = removeFileBestEffort(item.fullPath);
        if (freed > 0) {
          summary.removedBytes += freed;
          summary.removedFiles += 1;
        }
      }
    }
  }

  // 3. Optional full release directory cleanup when explicitly requested.
  if (includeRelease) {
    const releaseDir = path.join(targetDir, 'release');
    if (fs.existsSync(releaseDir)) {
      const freed = removeDirBestEffort(releaseDir);
      if (freed > 0 || !fs.existsSync(releaseDir)) {
        summary.removedBytes += freed;
        summary.removedDirs += 1;
      }
    }
  }

  return summary;
}

function formatBytes(bytes) {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

if (require.main === module) {
  const args = new Set(process.argv.slice(2));
  const repoRoot = path.join(__dirname, '..');
  const targetDir = process.env.CARGO_TARGET_DIR || path.join(repoRoot, 'target');
  const aggressive = args.has('--aggressive');
  const includeRelease = args.has('--include-release');
  const keepIncrementalPerCrate = args.has('--clear-incremental')
    ? 0
    : DEFAULT_KEEP_INCREMENTAL_PER_CRATE;

  const result = pruneRustTargetCache({
    targetDir,
    keepIncrementalPerCrate,
    depsMinAgeMs: aggressive ? 0 : DEFAULT_DEPS_MIN_AGE_MS,
    includeRelease,
  });

  console.log(
    `[rust-cache] Reclaimed ${formatBytes(result.removedBytes)} (${result.removedDirs} dirs, ${result.removedFiles} files).`
  );
}

module.exports = {
  DEFAULT_DEPS_MIN_AGE_MS,
  DEFAULT_KEEP_INCREMENTAL_PER_CRATE,
  formatBytes,
  pruneRustTargetCache,
};
