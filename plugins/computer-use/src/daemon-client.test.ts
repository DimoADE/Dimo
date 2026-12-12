import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

import {
  callDaemonIfHealthy,
  resolveHelperBinary,
} from '../runtime/daemon-client.mjs';

describe('daemon-client helper resolution and fast health check', () => {
  it('resolves prebuilt helper binary from ancestor repo plugins/computer-use even from deep snapshot paths', () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-cu-resolve-'));
    try {
      const exeName =
        process.platform === 'win32'
          ? 'dimo-computer-helper.exe'
          : 'dimo-computer-helper';
      const repoHelper = path.join(
        tmp,
        'plugins',
        'computer-use',
        'native',
        'target',
        'release',
        exeName
      );
      fs.mkdirSync(path.dirname(repoHelper), { recursive: true });
      fs.writeFileSync(repoHelper, 'stub');

      // 6 levels deep under repo root (matches dev_assets/plugins/runtimes/plugins/snapshots/<id>)
      const snapshotRoot = path.join(
        tmp,
        'dev_assets',
        'plugins',
        'runtimes',
        'plugins',
        'snapshots',
        'dimo-plugin-computer-use'
      );
      fs.mkdirSync(snapshotRoot, { recursive: true });

      expect(resolveHelperBinary(snapshotRoot)).toBe(repoHelper);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it('callDaemonIfHealthy returns null immediately when no daemon is running', async () => {
    const emptyDataDir = fs.mkdtempSync(
      path.join(os.tmpdir(), 'dimo-cu-nodmn-')
    );
    try {
      const result = await callDaemonIfHealthy(
        { pluginDataDir: emptyDataDir },
        'mcp.listTools',
        {}
      );
      expect(result).toBeNull();
    } finally {
      fs.rmSync(emptyDataDir, { recursive: true, force: true });
    }
  });
});
