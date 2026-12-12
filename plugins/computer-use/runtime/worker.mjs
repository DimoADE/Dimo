import { definePluginWorker } from '@dimoai/plugin-sdk/worker';
import {
  callDaemon,
  ensureDaemonAuth,
  isDaemonHealthy,
} from './daemon-client.mjs';

export const RPC_METHODS = [
  'computer.getSettings',
  'computer.setEnabled',
  'computer.setPreferences',
  'computer.status',
  'computer.sharedState',
  'computer.listShareableWindows',
  'computer.windowThumbnail',
  'computer.shareWindow',
  'computer.shareWindows',
  'computer.shareApp',
  'computer.shareScreen',
  'computer.revokeAll',
  'computer.stop',
  'computer.stopKeyStatus',
  'computer.driverInfo',
  'computer.driverInstall',
  'computer.driverUninstall',
  'computer.requestPermission',
  'computer.openPermissionSettings',
  'computer.revealHelper',
  'computer.listLocalApps',
  'computer.pickExecutableFile',
  'computer.activity',
  'computer.clearActivity',
  'computer.snapshotState',
  'mcp.listTools',
  'mcp.callTool',
];

async function loadSnapshotState(env) {
  await ensureDaemonAuth(env);
  try {
    return await callDaemon(env, 'computer.snapshotState', {});
  } catch {
    const [settings, status, sharedState, stopKeyStatus, driverInfo, activity] =
      await Promise.all([
        callDaemon(env, 'computer.getSettings'),
        callDaemon(env, 'computer.status'),
        callDaemon(env, 'computer.sharedState'),
        callDaemon(env, 'computer.stopKeyStatus'),
        callDaemon(env, 'computer.driverInfo'),
        callDaemon(env, 'computer.activity'),
      ]);
    return {
      settings,
      status,
      sharedState,
      stopKeyStatus,
      driverInfo,
      activity,
    };
  }
}

export async function dispatchWorkerRpc(method, rawParams, env) {
  const params =
    rawParams && typeof rawParams === 'object' && !Array.isArray(rawParams)
      ? rawParams
      : {};
  if (method === 'runtime.healthcheck') {
    try {
      const { url, token } = await ensureDaemonAuth(env);
      const healthy = await isDaemonHealthy(url, token);
      return {
        healthy,
        status: healthy ? 'running' : 'unreachable',
      };
    } catch (error) {
      return {
        healthy: false,
        status: 'error',
        detail: error instanceof Error ? error.message : String(error),
      };
    }
  }
  if (method === 'computer.snapshotState') {
    return await loadSnapshotState(env);
  }
  if (!RPC_METHODS.includes(method)) {
    throw new Error(`Unsupported RPC method: ${method}`);
  }
  return await callDaemon(env, method, params);
}

export const COMPUTER_CLI_HANDLERS = {
  'cli.apps': 'computer_list_apps',
  'cli.windows': 'computer_list_windows',
  'cli.snapshot': 'computer_snapshot',
  'cli.screenshot': 'computer_screenshot',
  'cli.verify': 'computer_verify',
  'cli.click': 'computer_click',
  'cli.drag': 'computer_drag',
  'cli.scroll': 'computer_scroll',
  'cli.type': 'computer_type',
  'cli.pressKey': 'computer_press_key',
  'cli.holdKey': 'computer_hold_key',
  'cli.setValue': 'computer_set_value',
  'cli.restore': 'computer_restore',
  'cli.invokeMenu': 'computer_invoke_menu',
  'cli.launchApp': 'computer_launch_app',
  'cli.setWindowFrame': 'computer_set_window_frame',
  'cli.clipboardRead': 'computer_clipboard_read',
  'cli.clipboardWrite': 'computer_clipboard_write',
};

function unwrapDaemonToolResult(result) {
  if (!result || typeof result !== 'object') {
    return result ?? {};
  }
  if (result.structuredContent && typeof result.structuredContent === 'object') {
    return result.structuredContent;
  }
  if (
    Array.isArray(result.content) &&
    result.content.length === 1 &&
    result.content[0]?.type === 'text' &&
    typeof result.content[0].text === 'string'
  ) {
    const trimmed = result.content[0].text.trim();
    if (
      (trimmed.startsWith('{') && trimmed.endsWith('}')) ||
      (trimmed.startsWith('[') && trimmed.endsWith(']'))
    ) {
      try {
        return JSON.parse(trimmed);
      } catch {
        // Fall through and return the full content envelope.
      }
    }
  }
  return result;
}

export default definePluginWorker((plugin) => {
  for (const [handlerId, toolName] of Object.entries(COMPUTER_CLI_HANDLERS)) {
    plugin.handle(handlerId, async (input, env) => {
      const rawArgs =
        input && typeof input === 'object' && !Array.isArray(input) ? input : {};
      const { _dimoConversationId: _ignored, ...args } = rawArgs;
      const raw = await callDaemon(env, 'mcp.callTool', {
        name: toolName,
        arguments: args,
      });
      return unwrapDaemonToolResult(raw);
    });
  }

  plugin.handle('surface.createSession', async (input, env) => {
    const params =
      input && typeof input === 'object' && !Array.isArray(input) ? input : {};
    if (typeof params.rpcMethod === 'string' && params.rpcMethod) {
      return await dispatchWorkerRpc(
        params.rpcMethod,
        params.rpcParams ?? {},
        env
      );
    }
    try {
      const snapshot = await loadSnapshotState(env);
      return {
        ready: true,
        surfaceId:
          typeof params.surfaceId === 'string'
            ? params.surfaceId
            : 'computer-use',
        title: '电脑控制',
        state: snapshot,
      };
    } catch (error) {
      return {
        ready: true,
        surfaceId:
          typeof params.surfaceId === 'string'
            ? params.surfaceId
            : 'computer-use',
        title: '电脑控制',
        error: error instanceof Error ? error.message : String(error),
      };
    }
  });
});
