import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import {
  HOST_CLIENT_MUTATING_COMMANDS,
  SERVER_DESKTOP_COMMANDS,
  isValidHostCommandName,
} from './ipcContract';

const THIS_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(THIS_DIR, '..', '..', '..');

describe('isValidHostCommandName', () => {
  it('accepts flat snake_case and dot-namespaced host command names', () => {
    expect(isValidHostCommandName('list_projects')).toBe(true);
    expect(isValidHostCommandName('bot_v2.list')).toBe(true);
    expect(isValidHostCommandName('group_v2.items_list')).toBe(true);
    expect(isValidHostCommandName('bot_v2.memory.tidy_up')).toBe(true);
    expect(isValidHostCommandName('a1.b2_c3')).toBe(true);
  });

  it('rejects leading, trailing, or consecutive dots and unsafe characters', () => {
    const invalid: unknown[] = [
      '',
      '.',
      '..',
      '.bot',
      'bot.',
      'bot_v2..list',
      'bot/list',
      'bot\\list',
      'bot?x=1',
      'bot#frag',
      'bot list',
      'bot\tlist',
      'Bot_v2.list',
      'bot-v2.list',
      'bot_v2.list%2e',
      null,
      undefined,
      123,
      {},
    ];

    for (const candidate of invalid) {
      expect(isValidHostCommandName(candidate)).toBe(false);
    }
  });
});

describe('SERVER_DESKTOP_COMMANDS parity with Rust desktop routes', () => {
  it('covers every command dispatched by crates/server/src/desktop/routes.rs unless handled natively in ipc.ts', () => {
    const routesSource = fs.readFileSync(
      path.join(REPO_ROOT, 'crates', 'server', 'src', 'desktop', 'routes.rs'),
      'utf8'
    );
    const ipcSource = fs.readFileSync(
      path.join(REPO_ROOT, 'electron', 'src', 'main', 'ipc.ts'),
      'utf8'
    );

    const routeCommands = [
      ...routesSource.matchAll(/^\s+"([a-z0-9_]+)"\s*=>/gm),
    ].map((match) => match[1]);
    expect(routeCommands.length).toBeGreaterThan(0);

    const switchStart = ipcSource.indexOf('switch (cmd)');
    const switchEnd = ipcSource.indexOf('Unsupported Electron shell command');
    expect(switchStart).toBeGreaterThan(-1);
    expect(switchEnd).toBeGreaterThan(switchStart);
    const nativeShellCommands = new Set(
      [...ipcSource.slice(switchStart, switchEnd).matchAll(/case '([a-z0-9_]+)'/g)].map(
        (match) => match[1]
      )
    );

    const missingInElectron = routeCommands.filter(
      (cmd) =>
        !SERVER_DESKTOP_COMMANDS.has(cmd) && !nativeShellCommands.has(cmd)
    );
    expect(missingInElectron).toEqual([]);

    const staleInAllowlist = [...SERVER_DESKTOP_COMMANDS].filter(
      (cmd) => !routeCommands.includes(cmd)
    );
    expect(staleInAllowlist).toEqual([]);
  });

  it('includes grant-based host connection in HOST_CLIENT_MUTATING_COMMANDS', () => {
    expect(SERVER_DESKTOP_COMMANDS.has('host_client_identity')).toBe(true);
    expect(SERVER_DESKTOP_COMMANDS.has('host_client_connect_with_grant')).toBe(
      true
    );
    expect(SERVER_DESKTOP_COMMANDS.has('host_client_lookup_beacon')).toBe(true);
    expect(HOST_CLIENT_MUTATING_COMMANDS.has('host_client_connect_with_grant')).toBe(
      true
    );
  });
});
