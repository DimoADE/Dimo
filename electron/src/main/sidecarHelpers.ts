import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import type { ServerReadyMessage } from './sidecar';

/**
 * Windows NTSTATUS exit codes emitted by the OS during user logoff / system
 * shutdown (or console control termination). When `dimo-server` exits with one
 * of these codes on Windows, it is being torn down by the OS session manager
 * rather than crashing, so Electron must neither respawn it nor spam crash dumps.
 *
 * - `0x40010004` (`1073807364`): `DBG_CONTROL_C` / `STATUS_CONTROL_C_EXIT`
 * - `0xC0000142` (`3221225794`): `STATUS_DLL_INIT_FAILED` during shutdown
 */
export const WINDOWS_OS_SHUTDOWN_EXIT_CODES = new Set<number>([
  0x40010004,
  0xc0000142,
]);

export function isWindowsOsShutdownExitCode(
  code: number | null,
  platform: NodeJS.Platform = process.platform
): boolean {
  if (platform !== 'win32' || typeof code !== 'number' || !Number.isInteger(code)) {
    return false;
  }
  return WINDOWS_OS_SHUTDOWN_EXIT_CODES.has(code >>> 0);
}

export const DEFAULT_HOST_CALL_TIMEOUT_MS = 30_000;

/**
 * Long-running streaming, installation, git network, workspace script, or LLM
 * turn host commands that legitimately exceed the default 30s RPC timeout.
 */
export const HOST_CALL_TIMEOUT_EXEMPT_COMMANDS = new Set<string>([
  // Agent & LLM turns / history imports / installations
  'agent_send_prompt',
  'agent_import_local_history',
  'agent_import_local_history_batch',
  'agent_scan_local_history',
  'agent_management_account_flow',
  'agent_management_apply_update',
  'agent_management_install_version',
  'agent_management_repair',
  'agent_management_rollback',
  'agent_management_run_action',
  'agent_management_uninstall',
  'agent_registry_add_and_install',
  'agent_user_definition_add_and_install',
  'apply_host_upgrade',
  'bot_v2.chat_send',
  'bot_v2.export_bundle',
  'bot_v2.import_bundle',
  'bot_v2.memory_tidy_run',
  'conversation_export',
  'conversation_export_html',
  'conversation_export_markdown',
  'conversation_import',
  'conversation_side_chat_send',
  'conversation_start_turn',
  'enhance_prompt',
  'group_v2.chat_send',
  // Git / workspace network & script operations
  'clone_repo',
  'create_workspace',
  'create_workspace_from_pr',
  'db_optimize',
  'fetch_repo',
  'fetch_workspace',
  'merge_workspace',
  'pull_repo',
  'pull_workspace_branch',
  'push_repo',
  'push_workspace_branch',
  'rebase_back_workspace',
  'rebase_workspace',
  'retry_workspace_initialization',
  'run_archive_script',
  'run_cleanup_script',
  'run_setup_script',
  'start_workspace_dev_server',
  // Tooling, skill, MCP & plugin installation / runtime management
  'codex_poll_device_code',
  'gh_cli_setup',
  'install_github_cli',
  'install_market_skill',
  'install_official_instruction',
  'install_version_control_tools',
  'mcp_install_marketplace_server',
  'mcp_uninstall_server',
  'muse_plugin_install',
  'opencode_plugin_install',
  'plugin_control_gc_runtimes',
  'plugin_control_import',
  'plugin_control_import_cli',
  'plugin_control_install_runtime',
  'plugin_control_rollback',
  'plugin_control_update',
  'plugin_install',
  'plugin_marketplace_install',
  'plugin_uninstall',
  'plugin_update',
  'weixin_check_qrcode',
]);

export function resolveHostCallTimeoutMs(
  command: string,
  explicitTimeoutMs?: number,
  defaultTimeoutMs = DEFAULT_HOST_CALL_TIMEOUT_MS
): number | null {
  if (
    typeof explicitTimeoutMs === 'number' &&
    Number.isFinite(explicitTimeoutMs) &&
    explicitTimeoutMs > 0
  ) {
    return explicitTimeoutMs;
  }
  if (
    command.startsWith('subscribe_') ||
    HOST_CALL_TIMEOUT_EXEMPT_COMMANDS.has(command)
  ) {
    return null;
  }
  return typeof defaultTimeoutMs === 'number' &&
    Number.isFinite(defaultTimeoutMs) &&
    defaultTimeoutMs > 0
    ? defaultTimeoutMs
    : DEFAULT_HOST_CALL_TIMEOUT_MS;
}

export function generateDesktopToken(): string {
  return crypto.randomBytes(32).toString('hex');
}

export function serverBinaryFilename(
  platform: NodeJS.Platform = process.platform
): string {
  return platform === 'win32' ? 'dimo-server.exe' : 'dimo-server';
}

export function resolveSidecarStdio(
  platform: NodeJS.Platform = process.platform
): ['ignore' | 'pipe', 'pipe', 'pipe'] {
  // On Windows, `--parent-pid` handles parent-exit monitoring and the stdin
  // watchdog is disabled; inheriting/piping stdin can deadlock child processes.
  return platform === 'win32'
    ? ['ignore', 'pipe', 'pipe']
    : ['pipe', 'pipe', 'pipe'];
}

/**
 * Strips or restores AppImage-injected `LD_LIBRARY_PATH` on Linux so external
 * editors, browsers, and terminals spawned by `dimo-server` do not load
 * incompatible libraries from the mounted AppImage squashfs tree.
 */
export function sanitizeSidecarEnv(
  baseEnv: NodeJS.ProcessEnv,
  platform: NodeJS.Platform = process.platform
): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...baseEnv };
  if (platform === 'linux' && baseEnv.APPIMAGE?.trim()) {
    const origLdPath = baseEnv.APPIMAGE_ORIG_LD_LIBRARY_PATH?.trim();
    if (origLdPath) {
      env.LD_LIBRARY_PATH = origLdPath;
    } else {
      delete env.LD_LIBRARY_PATH;
    }
  }
  return env;
}

export function resolveClaudeDriverScript(
  resourcesDir: string | undefined,
  env: NodeJS.ProcessEnv = process.env
): string | undefined {
  if (env.DIMO_CLAUDE_DRIVER_SCRIPT?.trim()) {
    return env.DIMO_CLAUDE_DRIVER_SCRIPT.trim();
  }
  if (!resourcesDir) {
    return undefined;
  }
  const candidate = path.join(
    resourcesDir,
    'scripts',
    'claude-native-driver.mjs'
  );
  return fs.existsSync(candidate) ? candidate : undefined;
}

function isAppBundleSegment(segment: string): boolean {
  return segment.length > 4 && segment.toLowerCase().endsWith('.app');
}

/**
 * Mirrors Rust `utils::assets::is_inside_macos_app_bundle`: writing runtime
 * data inside a `.app` bundle breaks macOS code signatures and loses data on
 * in-app updates.
 */
export function isInsideMacosAppBundle(
  targetPath: string,
  platform: NodeJS.Platform = process.platform
): boolean {
  const segments = targetPath
    .split(/[\\/]+/)
    .filter((segment) => segment.length > 0);
  if (platform === 'darwin' && segments.some(isAppBundleSegment)) {
    return true;
  }
  for (let i = 0; i + 1 < segments.length; i += 1) {
    if (
      isAppBundleSegment(segments[i]) &&
      segments[i + 1].toLowerCase() === 'contents'
    ) {
      return true;
    }
  }
  return false;
}

export function resolveBootstrapConfigPath(options?: {
  env?: NodeJS.ProcessEnv;
  platform?: NodeJS.Platform;
  homedir?: string;
}): string {
  const env = options?.env ?? process.env;
  const platform = options?.platform ?? process.platform;
  const home = options?.homedir ?? os.homedir();

  const explicit = env.DIMO_BOOTSTRAP_CONFIG_PATH?.trim();
  if (explicit) {
    return explicit;
  }
  if (platform === 'win32') {
    const appData = env.APPDATA || path.join(home, 'AppData', 'Roaming');
    return path.join(appData, 'dimo', 'dimo', 'config', 'bootstrap.json');
  }
  if (platform === 'darwin') {
    return path.join(
      home,
      'Library',
      'Application Support',
      'app.dimo.dimo',
      'bootstrap.json'
    );
  }
  const xdgConfig = env.XDG_CONFIG_HOME || path.join(home, '.config');
  return path.join(xdgConfig, 'dimo', 'bootstrap.json');
}

export function resolvePreRenameBootstrapConfigPath(options?: {
  env?: NodeJS.ProcessEnv;
  platform?: NodeJS.Platform;
  homedir?: string;
}): string {
  const env = options?.env ?? process.env;
  const platform = options?.platform ?? process.platform;
  const home = options?.homedir ?? os.homedir();

  if (platform === 'win32') {
    const appData = env.APPDATA || path.join(home, 'AppData', 'Roaming');
    return path.join(appData, 'vibex', 'vibex', 'config', 'bootstrap.json');
  }
  if (platform === 'darwin') {
    return path.join(
      home,
      'Library',
      'Application Support',
      'app.vibex.vibex',
      'bootstrap.json'
    );
  }
  const xdgConfig = env.XDG_CONFIG_HOME || path.join(home, '.config');
  return path.join(xdgConfig, 'vibex', 'bootstrap.json');
}

function readCustomDataDirFromFile(
  bootstrapPath: string,
  platform: NodeJS.Platform
): string | undefined {
  try {
    const raw = fs.readFileSync(bootstrapPath, 'utf8');
    const parsed = JSON.parse(raw) as { custom_data_dir?: unknown };
    if (typeof parsed.custom_data_dir !== 'string') {
      return undefined;
    }
    const trimmed = parsed.custom_data_dir.trim();
    if (trimmed.length === 0) {
      return undefined;
    }
    const isAbsolute =
      platform === 'win32'
        ? path.win32.isAbsolute(trimmed)
        : path.posix.isAbsolute(trimmed);
    if (!isAbsolute || isInsideMacosAppBundle(trimmed, platform)) {
      return undefined;
    }
    return trimmed;
  } catch {
    return undefined;
  }
}

export function resolveEnvDataDir(options?: {
  env?: NodeJS.ProcessEnv;
  platform?: NodeJS.Platform;
}): string | undefined {
  const env = options?.env ?? process.env;
  const platform = options?.platform ?? process.platform;
  const candidate =
    env.DIMO_DATA_DIR?.trim() || env.VIBEX_DATA_DIR?.trim() || '';
  if (!candidate || isInsideMacosAppBundle(candidate, platform)) {
    return undefined;
  }
  return candidate;
}

export function resolveDefaultDataDir(options?: {
  repoRoot?: string;
  isPackaged?: boolean;
  env?: NodeJS.ProcessEnv;
  platform?: NodeJS.Platform;
  homedir?: string;
}): string {
  const env = options?.env ?? process.env;
  const platform = options?.platform ?? process.platform;
  const home = options?.homedir ?? os.homedir();

  const envDataDir = resolveEnvDataDir({ env, platform });
  if (envDataDir) {
    return envDataDir;
  }

  const currentBootstrap = resolveBootstrapConfigPath({
    env,
    platform,
    homedir: home,
  });
  const fromCurrent = readCustomDataDirFromFile(currentBootstrap, platform);
  if (fromCurrent) {
    return fromCurrent;
  }

  const preRenameBootstrap = resolvePreRenameBootstrapConfigPath({
    env,
    platform,
    homedir: home,
  });
  if (preRenameBootstrap !== currentBootstrap) {
    const fromPreRename = readCustomDataDirFromFile(
      preRenameBootstrap,
      platform
    );
    if (fromPreRename) {
      return fromPreRename;
    }
  }

  if (!options?.isPackaged && options?.repoRoot) {
    return path.join(options.repoRoot, 'dev_assets');
  }
  if (platform === 'win32') {
    const appData = env.APPDATA || path.join(home, 'AppData', 'Roaming');
    return path.join(appData, 'dimo', 'dimo', 'data');
  }
  if (platform === 'darwin') {
    return path.join(home, 'Library', 'Application Support', 'app.dimo.dimo');
  }
  const xdgData = env.XDG_DATA_HOME || path.join(home, '.local', 'share');
  return path.join(xdgData, 'dimo');
}

export function resolveSidecarBinaryPath(options: {
  explicitPath?: string;
  env?: NodeJS.ProcessEnv;
  resourcesDir?: string;
  repoRoot?: string;
  platform?: NodeJS.Platform;
}): string {
  const platform = options.platform ?? process.platform;
  const binName = serverBinaryFilename(platform);
  const env = options.env ?? process.env;

  const candidates: string[] = [];
  if (options.explicitPath) {
    candidates.push(options.explicitPath);
  }
  if (env.DIMO_SERVER_BIN) {
    candidates.push(env.DIMO_SERVER_BIN);
  }
  if (options.resourcesDir) {
    candidates.push(path.join(options.resourcesDir, 'bin', binName));
    candidates.push(path.join(options.resourcesDir, binName));
  }
  if (options.repoRoot) {
    candidates.push(path.join(options.repoRoot, 'target', 'debug', binName));
    candidates.push(path.join(options.repoRoot, 'target', 'release', binName));
  }

  for (const candidate of candidates) {
    if (candidate && fs.existsSync(candidate)) {
      return candidate;
    }
  }

  throw new Error(
    `Could not locate ${binName}. Checked: ${candidates.join(', ') || '(none)'}`
  );
}

export function parseReadyLine(line: string): ServerReadyMessage | null {
  const trimmed = line.trim();
  if (!trimmed.startsWith('{')) {
    return null;
  }
  try {
    const parsed = JSON.parse(trimmed) as Partial<ServerReadyMessage>;
    if (
      parsed.type === 'dimo-server-ready' &&
      typeof parsed.listen_addr === 'string' &&
      typeof parsed.port === 'number' &&
      Number.isInteger(parsed.port) &&
      parsed.port > 0 &&
      typeof parsed.pid === 'number'
    ) {
      return {
        type: 'dimo-server-ready',
        listen_addr: parsed.listen_addr,
        port: parsed.port,
        pid: parsed.pid,
        protocol_version:
          typeof parsed.protocol_version === 'string'
            ? parsed.protocol_version
            : '1.0',
        ...(typeof parsed.data_dir === 'string' &&
        parsed.data_dir.trim().length > 0
          ? { data_dir: parsed.data_dir.trim() }
          : {}),
      };
    }
  } catch {
    // Non-JSON diagnostic line on stdout; ignore while waiting for handshake.
  }
  return null;
}
