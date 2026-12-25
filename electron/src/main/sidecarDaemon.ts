import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import type {
  ElectronBackendConnectionInfo,
  SidecarEffectiveScheme,
  SidecarProtocolMode,
} from '../shared/ipcContract';
import {
  DEFAULT_TLS_PROBE_TIMEOUT_MS,
  buildWsUrlFromBaseUrl,
  normalizeSha256Fingerprint,
  probeSidecarHttpsWithPin,
  type PinnedSidecarTlsTarget,
} from './sidecarHelpers';

export const DESKTOP_DAEMON_LOCKFILE_NAME = 'desktop-daemon.json';

export interface DesktopDaemonRecord {
  pid: number;
  port: number;
  listenAddr: string;
  token: string;
  tlsFingerprint?: string | null;
  incarnation?: string | null;
  dualMode?: boolean;
  appVersion: string;
  dataDir: string;
  protocolVersion: string;
  startedAt: string;
}

export interface DesktopActiveWorkSnapshot {
  activeTurns: number;
  activeAsyncTasks: number;
  liveConnections: number;
  hasActiveWork: boolean;
  detached: boolean;
  pid: number;
}

export function daemonLockfilePath(dataDir: string): string {
  return path.join(dataDir, DESKTOP_DAEMON_LOCKFILE_NAME);
}

export function isProcessAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) {
    return false;
  }
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    const code = (error as NodeJS.ErrnoException | null)?.code;
    return code === 'EPERM';
  }
}

export function readDaemonRecord(dataDir: string): DesktopDaemonRecord | null {
  try {
    const raw = fs.readFileSync(daemonLockfilePath(dataDir), 'utf8');
    const parsed = JSON.parse(raw) as Partial<DesktopDaemonRecord> | null;
    if (
      !parsed ||
      typeof parsed.pid !== 'number' ||
      typeof parsed.port !== 'number' ||
      parsed.port <= 0 ||
      typeof parsed.token !== 'string' ||
      parsed.token.length === 0 ||
      typeof parsed.appVersion !== 'string'
    ) {
      return null;
    }
    return {
      pid: parsed.pid,
      port: parsed.port,
      listenAddr: parsed.listenAddr ?? `127.0.0.1:${parsed.port}`,
      token: parsed.token,
      tlsFingerprint: parsed.tlsFingerprint ?? null,
      incarnation: parsed.incarnation ?? null,
      dualMode: Boolean(parsed.dualMode),
      appVersion: parsed.appVersion,
      dataDir: parsed.dataDir ?? dataDir,
      protocolVersion: parsed.protocolVersion ?? 'v1',
      startedAt: parsed.startedAt ?? '',
    };
  } catch {
    return null;
  }
}

export function removeStaleDaemonRecord(dataDir: string): void {
  try {
    fs.unlinkSync(daemonLockfilePath(dataDir));
  } catch {
    // Best-effort cleanup.
  }
}

async function fetchWithTimeout(
  url: string,
  init: RequestInit,
  timeoutMs: number
): Promise<Response> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  timer.unref?.();
  try {
    return await fetch(url, { ...init, signal: controller.signal });
  } finally {
    clearTimeout(timer);
  }
}

export async function probeDaemonAttach(
  record: DesktopDaemonRecord,
  parentPid: number,
  timeoutMs = 2_000
): Promise<{ ok: boolean; pid?: number; activeTurns?: number; activeAsyncTasks?: number }> {
  try {
    const response = await fetchWithTimeout(
      `http://127.0.0.1:${record.port}/api/v1/desktop/attach`,
      {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${record.token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({ parentPid }),
      },
      timeoutMs
    );
    if (!response.ok) {
      return { ok: false };
    }
    const body = (await response.json()) as {
      ok?: boolean;
      pid?: number;
      activeTurns?: number;
      activeAsyncTasks?: number;
    };
    if (body?.ok !== true || body.pid !== record.pid) {
      return { ok: false };
    }
    return {
      ok: true,
      pid: body.pid,
      activeTurns: body.activeTurns ?? 0,
      activeAsyncTasks: body.activeAsyncTasks ?? 0,
    };
  } catch {
    return { ok: false };
  }
}

export async function fetchDesktopActiveWork(
  internalBaseUrl: string,
  token: string,
  timeoutMs = 1_500
): Promise<DesktopActiveWorkSnapshot | null> {
  try {
    const response = await fetchWithTimeout(
      `${internalBaseUrl}/api/v1/desktop/active-work`,
      {
        method: 'GET',
        headers: {
          Authorization: `Bearer ${token}`,
        },
      },
      timeoutMs
    );
    if (!response.ok) {
      return null;
    }
    const body = (await response.json()) as Partial<DesktopActiveWorkSnapshot>;
    const activeTurns = Number(body.activeTurns ?? 0);
    const activeAsyncTasks = Number(body.activeAsyncTasks ?? 0);
    const liveConnections = Number(body.liveConnections ?? 0);
    return {
      activeTurns,
      activeAsyncTasks,
      liveConnections,
      hasActiveWork:
        Boolean(body.hasActiveWork) || activeTurns > 0 || activeAsyncTasks > 0,
      detached: Boolean(body.detached),
      pid: Number(body.pid ?? 0),
    };
  } catch {
    return null;
  }
}

export async function requestDesktopDetach(
  internalBaseUrl: string,
  token: string,
  timeoutMs = 1_500
): Promise<boolean> {
  try {
    const response = await fetchWithTimeout(
      `${internalBaseUrl}/api/v1/desktop/detach`,
      {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({}),
      },
      timeoutMs
    );
    return response.ok;
  } catch {
    return false;
  }
}

export async function findAndAttachDaemon(params: {
  dataDir: string;
  appVersion: string;
  port?: number;
  parentPid: number;
}): Promise<{
  record: DesktopDaemonRecord;
  activeTurns: number;
  activeAsyncTasks: number;
} | null> {
  const record = readDaemonRecord(params.dataDir);
  if (!record) {
    return null;
  }
  if (!isProcessAlive(record.pid)) {
    removeStaleDaemonRecord(params.dataDir);
    return null;
  }
  if (
    record.appVersion !== params.appVersion ||
    (typeof params.port === 'number' &&
      params.port > 0 &&
      record.port !== params.port)
  ) {
    return null;
  }
  const attached = await probeDaemonAttach(record, params.parentPid);
  if (!attached.ok) {
    return null;
  }
  return {
    record,
    activeTurns: attached.activeTurns ?? 0,
    activeAsyncTasks: attached.activeAsyncTasks ?? 0,
  };
}

export async function buildReattachedSidecarConnection(params: {
  record: DesktopDaemonRecord;
  dataDir?: string;
  tlsProbeTimeoutMs?: number;
  probeHttpsWithPin?: typeof probeSidecarHttpsWithPin;
  onTlsPinUpdated: (target: PinnedSidecarTlsTarget | null) => void;
}): Promise<{
  connection: ElectronBackendConnectionInfo;
  internalHttpBaseUrl: string;
  incarnation: string;
}> {
  const { record } = params;
  const plainBaseUrl = `http://127.0.0.1:${record.port}`;
  const httpsBaseUrl = `https://127.0.0.1:${record.port}`;
  let rendererBaseUrl = plainBaseUrl;
  let effectiveScheme: SidecarEffectiveScheme = 'http';
  let protocolMode: SidecarProtocolMode = 'http1-fallback';

  const normalizedFingerprint =
    record.dualMode && record.tlsFingerprint
      ? normalizeSha256Fingerprint(record.tlsFingerprint)
      : null;
  if (normalizedFingerprint) {
    params.onTlsPinUpdated({
      port: record.port,
      tlsFingerprint: normalizedFingerprint,
    });
    const probeFn = params.probeHttpsWithPin ?? probeSidecarHttpsWithPin;
    const probe = await probeFn({
      port: record.port,
      expectedFingerprint: normalizedFingerprint,
      timeoutMs: params.tlsProbeTimeoutMs ?? DEFAULT_TLS_PROBE_TIMEOUT_MS,
    });
    if (probe.ok) {
      effectiveScheme = 'https';
      protocolMode = 'h2-tls';
      rendererBaseUrl = httpsBaseUrl;
    } else {
      params.onTlsPinUpdated(null);
    }
  } else {
    params.onTlsPinUpdated(null);
  }

  const incarnation = record.incarnation ?? crypto.randomUUID();
  return {
    internalHttpBaseUrl: plainBaseUrl,
    incarnation,
    connection: {
      baseUrl: rendererBaseUrl,
      wsUrl: buildWsUrlFromBaseUrl(rendererBaseUrl),
      token: record.token,
      incarnation,
      protocolMode,
      effectiveScheme,
      dataDir: params.dataDir ?? record.dataDir,
    },
  };
}

export function startAttachedDaemonMonitor(params: {
  pid: number;
  isActive: () => boolean;
  onLost: (pid: number) => void;
  intervalMs?: number;
}): ReturnType<typeof setInterval> {
  const timer = setInterval(() => {
    if (!params.isActive()) {
      return;
    }
    if (!isProcessAlive(params.pid)) {
      params.onLost(params.pid);
    }
  }, params.intervalMs ?? 5_000);
  timer.unref?.();
  return timer;
}

export async function requestDesktopShutdownHttp(
  internalBaseUrl: string,
  token: string,
  timeoutMs = 1_500
): Promise<void> {
  try {
    await fetchWithTimeout(
      `${internalBaseUrl}/api/v1/desktop/shutdown`,
      {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${token}`,
        },
      },
      timeoutMs
    );
  } catch {
    // Best-effort graceful shutdown.
  }
}

export async function killProcessTreeWindows(
  pid: number,
  timeoutMs = 5_000
): Promise<void> {
  await new Promise<void>((resolve) => {
    let settled = false;
    const done = () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve();
    };

    let killer: ChildProcess;
    try {
      killer = spawn('taskkill.exe', ['/PID', String(pid), '/T', '/F'], {
        windowsHide: true,
        stdio: 'ignore',
      });
    } catch {
      resolve();
      return;
    }

    const timer = setTimeout(() => {
      try {
        killer.kill();
      } catch {
        // Best-effort cleanup of timed-out taskkill process.
      }
      done();
    }, timeoutMs);
    timer.unref?.();

    killer.once('error', done);
    killer.once('exit', done);
    killer.once('close', done);
  });
}

export async function tryDetachBusySidecar(params: {
  internalBaseUrl: string;
  token: string;
  child: import('node:child_process').ChildProcess | null;
  logger: Pick<Console, 'info' | 'warn' | 'error'>;
}): Promise<boolean> {
  const activeWork = await fetchDesktopActiveWork(
    params.internalBaseUrl,
    params.token
  );
  if (!activeWork?.hasActiveWork) {
    return false;
  }
  const detached = await requestDesktopDetach(
    params.internalBaseUrl,
    params.token
  );
  if (!detached) {
    return false;
  }
  params.logger.info(
    `[electron:sidecar] detaching from live dimo-server (activeTurns=${activeWork.activeTurns}, activeTasks=${activeWork.activeAsyncTasks}); agents will keep running in background`
  );
  if (params.child) {
    params.child.removeAllListeners('exit');
    params.child.removeAllListeners('error');
    params.child.stdout?.destroy();
    params.child.stderr?.destroy();
    try {
      params.child.stdin?.end();
    } catch {
      // Ignore already-closed stdin.
    }
    params.child.unref?.();
  }
  return true;
}
