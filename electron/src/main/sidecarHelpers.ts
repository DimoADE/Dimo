import crypto from 'node:crypto';
import fs from 'node:fs';
import https from 'node:https';
import os from 'node:os';
import path from 'node:path';
import type { TLSSocket } from 'node:tls';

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

export function resolveElectronUserDataDir(options: {
  isPackaged: boolean;
  appDataDir: string;
  env?: NodeJS.ProcessEnv;
}): string | undefined {
  const env = options.env ?? process.env;
  const explicit = env.DIMO_ELECTRON_USER_DATA_DIR?.trim();
  if (explicit) {
    return explicit;
  }
  if (options.isPackaged) {
    return undefined;
  }
  return path.join(options.appDataDir, 'Dimo-Dev');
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

export const DEFAULT_TLS_PROBE_TIMEOUT_MS = 3_000;

export interface PinnedSidecarTlsTarget {
  port: number;
  tlsFingerprint: string;
}

export type SidecarHttpsProbeResult =
  | { ok: true }
  | {
      ok: false;
      reason: 'cert_pin_mismatch' | 'tls_error' | 'timeout' | 'http_error';
      detail: string;
    };

export function buildWsUrlFromBaseUrl(baseUrl: string): string {
  const normalized = baseUrl.replace(/\/+$/, '');
  const wsBase = normalized.replace(/^https:/i, 'wss:').replace(/^http:/i, 'ws:');
  return `${wsBase}/api/v1/ws`;
}

export function isLoopbackHostname(hostname: string): boolean {
  const normalized = hostname.trim().toLowerCase();
  return (
    normalized === '127.0.0.1' ||
    normalized === 'localhost' ||
    normalized === '::1' ||
    normalized === '[::1]'
  );
}

/**
 * Normalizes a SHA-256 certificate fingerprint from any common representation:
 * - `"sha256:<64-hex>"`
 * - `"sha256/<base64>"` (Electron `Certificate.fingerprint`)
 * - `"AA:BB:..."` (Node `PeerCertificate.fingerprint256`)
 * - raw 64-character hex
 *
 * Returns canonical `"sha256:<64-lowercase-hex>"` or `null` when invalid.
 */
export function normalizeSha256Fingerprint(raw: unknown): string | null {
  if (typeof raw !== 'string') {
    return null;
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return null;
  }
  if (/^sha256\//i.test(trimmed)) {
    const b64 = trimmed.slice('sha256/'.length).trim();
    try {
      const decoded = Buffer.from(b64, 'base64');
      if (decoded.length === 32) {
        return `sha256:${decoded.toString('hex')}`;
      }
    } catch {
      return null;
    }
    return null;
  }
  const withoutPrefix = trimmed.replace(/^sha256:/i, '');
  const strippedHex = withoutPrefix.replace(/:/g, '').toLowerCase();
  if (/^[0-9a-f]{64}$/.test(strippedHex)) {
    return `sha256:${strippedHex}`;
  }
  return null;
}

export function computeDerCertSha256Fingerprint(der: Buffer): string {
  const hex = crypto.createHash('sha256').update(der).digest('hex');
  return `sha256:${hex}`;
}

export function computePemCertSha256Fingerprint(pem: unknown): string | null {
  if (typeof pem !== 'string' || pem.length === 0) {
    return null;
  }
  const match = pem.match(
    /-----BEGIN CERTIFICATE-----([\s\S]+?)-----END CERTIFICATE-----/
  );
  if (!match || !match[1]) {
    return null;
  }
  const b64 = match[1].replace(/\s+/g, '');
  if (b64.length === 0) {
    return null;
  }
  try {
    const der = Buffer.from(b64, 'base64');
    if (der.length === 0) {
      return null;
    }
    return computeDerCertSha256Fingerprint(der);
  } catch {
    return null;
  }
}

export function fingerprintsEqualConstantTime(a: string, b: string): boolean {
  const bufA = Buffer.from(a, 'utf8');
  const bufB = Buffer.from(b, 'utf8');
  if (bufA.length !== bufB.length) {
    return false;
  }
  return crypto.timingSafeEqual(bufA, bufB);
}

/**
 * Evaluates a Chromium `session.setCertificateVerifyProc` request against the
 * current sidecar's ephemeral TLS certificate pin.
 *
 * Returns:
 * - `0` (accept) ONLY when hostname is loopback AND the presented leaf cert's
 *   DER SHA-256 matches `target.tlsFingerprint` in constant time.
 * - `-3` (fall back to Chromium default verifier) for all non-loopback hosts
 *   or non-matching certificates.
 */
export function verifySidecarCertificate(
  request: {
    hostname?: string;
    certificate?: { data?: string; fingerprint?: string };
  },
  target: PinnedSidecarTlsTarget | null
): 0 | -2 | -3 {
  if (!target || !request?.hostname || !isLoopbackHostname(request.hostname)) {
    return -3;
  }
  const expected = normalizeSha256Fingerprint(target.tlsFingerprint);
  if (!expected) {
    return -3;
  }
  const presented =
    computePemCertSha256Fingerprint(request.certificate?.data) ??
    normalizeSha256Fingerprint(request.certificate?.fingerprint);
  if (!presented) {
    return -3;
  }
  return fingerprintsEqualConstantTime(presented, expected) ? 0 : -3;
}

/**
 * Probes `https://127.0.0.1:<port>/api/v1/health` with explicit DER SHA-256 certificate
 * pin verification within `timeoutMs` (default 3s). If a local enterprise WFP SSL-MITM
 * antivirus substitutes the certificate or TLS handshake fails, returns `{ ok: false }`
 * so Electron Main can silently fall back to plain `http://127.0.0.1:<port>`.
 */
export function probeSidecarHttpsWithPin(options: {
  port: number;
  expectedFingerprint: string;
  timeoutMs?: number;
  host?: string;
}): Promise<SidecarHttpsProbeResult> {
  const expected = normalizeSha256Fingerprint(options.expectedFingerprint);
  if (!expected) {
    return Promise.resolve({
      ok: false,
      reason: 'cert_pin_mismatch',
      detail: 'invalid expected TLS fingerprint format',
    });
  }
  const timeoutMs =
    typeof options.timeoutMs === 'number' &&
    Number.isFinite(options.timeoutMs) &&
    options.timeoutMs > 0
      ? options.timeoutMs
      : DEFAULT_TLS_PROBE_TIMEOUT_MS;
  const host = options.host ?? '127.0.0.1';

  return new Promise<SidecarHttpsProbeResult>((resolve) => {
    let settled = false;
    let pinVerified = false;

    const finish = (result: SidecarHttpsProbeResult) => {
      if (settled) {
        return;
      }
      settled = true;
      clearTimeout(timer);
      resolve(result);
    };

    const req = https.request(
      {
        host,
        port: options.port,
        path: '/api/v1/health',
        method: 'GET',
        rejectUnauthorized: false,
        agent: false,
        headers: {
          Connection: 'close',
        },
      },
      (res) => {
        res.resume();
        res.once('end', () => {
          if (!pinVerified) {
            finish({
              ok: false,
              reason: 'cert_pin_mismatch',
              detail: 'TLS peer certificate was not verified against pinned fingerprint',
            });
            return;
          }
          if (res.statusCode && res.statusCode >= 200 && res.statusCode < 300) {
            finish({ ok: true });
          } else {
            finish({
              ok: false,
              reason: 'http_error',
              detail: `HTTPS health probe returned HTTP ${res.statusCode ?? 0}`,
            });
          }
        });
      }
    );

    const timer = setTimeout(() => {
      req.destroy(new Error(`HTTPS startup probe timed out after ${timeoutMs}ms`));
      finish({
        ok: false,
        reason: 'timeout',
        detail: `HTTPS startup probe timed out after ${timeoutMs}ms`,
      });
    }, timeoutMs);
    timer.unref?.();

    req.on('socket', (socket) => {
      const tlsSocket = socket as TLSSocket;
      tlsSocket.once('secureConnect', () => {
        try {
          const peerCert = tlsSocket.getPeerCertificate(true);
          const presented =
            peerCert?.raw && Buffer.isBuffer(peerCert.raw) && peerCert.raw.length > 0
              ? computeDerCertSha256Fingerprint(peerCert.raw)
              : normalizeSha256Fingerprint(peerCert?.fingerprint256);
          if (!presented || !fingerprintsEqualConstantTime(presented, expected)) {
            req.destroy();
            finish({
              ok: false,
              reason: 'cert_pin_mismatch',
              detail: `TLS certificate fingerprint mismatch (presented=${presented ?? 'none'})`,
            });
            return;
          }
          pinVerified = true;
        } catch (error) {
          req.destroy();
          finish({
            ok: false,
            reason: 'tls_error',
            detail: error instanceof Error ? error.message : String(error),
          });
        }
      });
    });

    req.on('error', (error) => {
      finish({
        ok: false,
        reason: 'tls_error',
        detail: error instanceof Error ? error.message : String(error),
      });
    });

    req.end();
  });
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
        ...(typeof parsed.tlsFingerprint === 'string' &&
        parsed.tlsFingerprint.trim().length > 0
          ? { tlsFingerprint: parsed.tlsFingerprint.trim() }
          : {}),
        ...(typeof parsed.incarnation === 'string' &&
        parsed.incarnation.trim().length > 0
          ? { incarnation: parsed.incarnation.trim() }
          : {}),
        ...(typeof parsed.dualMode === 'boolean'
          ? { dualMode: parsed.dualMode }
          : {}),
      };
    }
  } catch {
    // Non-JSON diagnostic line on stdout; ignore while waiting for handshake.
  }
  return null;
}
