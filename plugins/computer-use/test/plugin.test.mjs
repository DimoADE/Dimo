import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { createWorkerHarness } from '@dimoai/plugin-sdk/testing';
import definition from '../runtime/worker.mjs';

const PLUGIN_ROOT = process.cwd();

test('plugin.json declares settings page + CLI + Skill v4 integrations without status bar icon or legacy MCP', () => {
  const manifest = JSON.parse(
    fs.readFileSync(
      path.join(PLUGIN_ROOT, '.dimo-plugin', 'plugin.json'),
      'utf8'
    )
  );
  assert.equal(manifest.manifestVersion, 4);
  assert.equal(manifest.apiVersion, '2.0');
  assert.equal(manifest.name, '电脑控制');

  const settingsPage = manifest.integrations.find(
    (item) => item.kind === 'app.settings.page'
  );
  assert.ok(settingsPage, 'must declare app.settings.page integration');
  assert.equal(settingsPage.title, '电脑控制');
  assert.equal(settingsPage.handler, 'surface.createSession');

  const statusItem = manifest.integrations.find(
    (item) => item.kind === 'app.status'
  );
  assert.equal(
    statusItem,
    undefined,
    'computer-use must not register a main-window status bar icon'
  );

  const legacyMcp = manifest.integrations.find(
    (item) => item.kind === 'content.mcp'
  );
  assert.equal(
    legacyMcp,
    undefined,
    'computer-use must use cli.command + content.skill instead of legacy content.mcp'
  );

  const cliIntegration = manifest.integrations.find(
    (item) => item.kind === 'cli.command'
  );
  assert.ok(cliIntegration, 'must declare cli.command integration');
  assert.equal(cliIntegration.namespace, 'computer');

  const cliSpec = JSON.parse(
    fs.readFileSync(path.join(PLUGIN_ROOT, cliIntegration.resource), 'utf8')
  );
  assert.equal(cliSpec.commands.length, 18);
  assert.equal(
    cliSpec.commands.some((cmd) => cmd.name === 'request-control'),
    false,
    'OS-level fast authorization removes per-window request-control CLI'
  );
});

test('worker starts enabled immediately under OS-level authorization and enforces custom blocklist', async () => {
  const tempDataDir = fs.mkdtempSync(
    path.join(os.tmpdir(), 'dimo-computer-use-test-')
  );
  process.env.DIMO_PLUGIN_DATA_DIR = tempDataDir;

  const worker = await createWorkerHarness(definition);
  const rpc = (rpcMethod, rpcParams = {}) =>
    worker.invoke('surface.createSession', { rpcMethod, rpcParams });
  try {
    assert.ok(worker.handlers.includes('surface.createSession'));
    assert.ok(worker.handlers.includes('cli.apps'));
    assert.ok(worker.handlers.includes('cli.windows'));
    assert.ok(worker.handlers.includes('cli.snapshot'));
    assert.equal(worker.handlers.includes('cli.requestControl'), false);

    const health = await rpc('runtime.healthcheck', {});
    assert.equal(
      health.healthy,
      true,
      `Daemon should be healthy: ${JSON.stringify(health)}`
    );
    assert.equal(health.status, 'running');
    assert.equal(health.endpoint, undefined);

    const daemonInfo = JSON.parse(
      fs.readFileSync(path.join(tempDataDir, 'daemon.json'), 'utf8')
    );
    assert.equal(typeof daemonInfo.token, 'string');
    assert.ok(daemonInfo.token.length >= 32, 'daemon token must be high-entropy');

    const unauthRpcRes = await fetch(`${daemonInfo.url}/rpc`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ method: 'computer.status', params: {} }),
    });
    assert.equal(unauthRpcRes.status, 401);
    assert.equal(unauthRpcRes.headers.get('access-control-allow-origin'), null);
    assert.equal(
      unauthRpcRes.headers.get('access-control-allow-private-network'),
      null
    );

    const session = await worker.invoke('surface.createSession', {
      surfaceId: 'computer-use',
    });
    assert.equal(session.ready, true);
    assert.equal(session.title, '电脑控制');
    assert.ok(session.state, 'session.state must be returned');
    assert.equal(session.state.daemonUrl, undefined);
    // Always enabled immediately upon install/start without manual master switch
    assert.equal(session.state.settings.enabled, true);
    assert.equal(session.state.settings.screenEnabled, true);
    assert.equal(session.state.settings.showIndicator, false);
    assert.ok(Array.isArray(session.state.settings.defaultBlocklist));
    assert.ok(session.state.settings.defaultBlocklist.length > 0);

    // Directly invoke CLI worker handler without calling computer.setEnabled
    const appsResult = await worker.invoke('cli.apps', {});
    assert.ok(appsResult, 'cli.apps must work immediately without manual enable');

    // Update capability preferences and custom blocklist
    const prefSettings = await rpc('computer.setPreferences', {
      launchEnabled: true,
      clipboardEnabled: true,
      allowForeground: true,
      defaultDelivery: 'background',
      customBlocklist: ['secret-app.exe'],
    });
    assert.equal(prefSettings.enabled, true);
    assert.equal(prefSettings.launchEnabled, true);
    assert.equal(prefSettings.clipboardEnabled, true);
    assert.deepEqual(prefSettings.customBlocklist, ['secret-app.exe']);

    // Emergency stop works cleanly
    await rpc('computer.stop', {});
  } finally {
    await worker.dispose();
  }
});
