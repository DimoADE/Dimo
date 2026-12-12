import { describe, expect, it } from 'vitest';
// @ts-expect-error ESM worker helper
import { COMPUTER_CLI_HANDLERS, RPC_METHODS } from '../runtime/worker.mjs';

describe('computer-use worker CLI handler map', () => {
  it('exposes the 18 direct OS-level CLI handlers and omits per-window requestControl', () => {
    const keys = Object.keys(COMPUTER_CLI_HANDLERS);
    expect(keys).toHaveLength(18);
    expect(keys).toContain('cli.apps');
    expect(keys).toContain('cli.windows');
    expect(keys).toContain('cli.snapshot');
    expect(keys).toContain('cli.screenshot');
    expect(keys).toContain('cli.click');
    expect(keys).toContain('cli.clipboardRead');
    expect(keys).not.toContain('cli.requestControl');
  });

  it('includes settings, blocklist, stop, and activity RPC methods', () => {
    expect(RPC_METHODS).toContain('computer.getSettings');
    expect(RPC_METHODS).toContain('computer.setPreferences');
    expect(RPC_METHODS).toContain('computer.stop');
    expect(RPC_METHODS).toContain('computer.listLocalApps');
    expect(RPC_METHODS).toContain('computer.pickExecutableFile');
    expect(RPC_METHODS).toContain('computer.activity');
    expect(RPC_METHODS).toContain('computer.clearActivity');
  });
});
