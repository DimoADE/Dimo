import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';

import {
  daemonLockfilePath,
  fetchDesktopActiveWork,
  findAndAttachDaemon,
  readDaemonRecord,
  requestDesktopDetach,
  type DesktopDaemonRecord,
} from './sidecarDaemon';

const tmpDirs: string[] = [];
const servers: http.Server[] = [];

afterEach(async () => {
  for (const srv of servers.splice(0)) {
    await new Promise<void>((resolve) => srv.close(() => resolve()));
  }
  for (const dir of tmpDirs.splice(0)) {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

describe('sidecarDaemon', () => {
  it('attaches to a live kept dimo-server daemon matching version and token, and supports active-work + detach', async () => {
    const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-daemon-test-'));
    tmpDirs.push(dataDir);

    const token = 'test-desktop-token';
    let lastAttachedParentPid: number | null = null;
    let detached = false;

    const srv = http.createServer((req, res) => {
      if (req.headers.authorization !== `Bearer ${token}`) {
        res.statusCode = 401;
        res.end();
        return;
      }
      const chunks: Buffer[] = [];
      req.on('data', (c: Buffer) => chunks.push(c));
      req.on('end', () => {
        const body = chunks.length > 0 ? JSON.parse(Buffer.concat(chunks).toString('utf8')) : {};
        res.setHeader('Content-Type', 'application/json');
        if (req.url === '/api/v1/desktop/attach' && req.method === 'POST') {
          lastAttachedParentPid = body.parentPid ?? null;
          detached = false;
          res.end(
            JSON.stringify({
              ok: true,
              pid: process.pid,
              activeTurns: 2,
              activeAsyncTasks: 1,
            })
          );
          return;
        }
        if (req.url === '/api/v1/desktop/active-work' && req.method === 'GET') {
          res.end(
            JSON.stringify({
              activeTurns: 2,
              activeAsyncTasks: 1,
              liveConnections: 2,
              hasActiveWork: true,
              detached,
              pid: process.pid,
            })
          );
          return;
        }
        if (req.url === '/api/v1/desktop/detach' && req.method === 'POST') {
          detached = true;
          res.end(JSON.stringify({ ok: true, detached: true }));
          return;
        }
        res.statusCode = 404;
        res.end();
      });
    });
    servers.push(srv);
    await new Promise<void>((resolve) => srv.listen(0, '127.0.0.1', resolve));
    const addr = srv.address();
    if (!addr || typeof addr === 'string') {
      throw new Error('unexpected server address');
    }

    const record: DesktopDaemonRecord = {
      pid: process.pid,
      port: addr.port,
      listenAddr: `127.0.0.1:${addr.port}`,
      token,
      appVersion: '0.9.0',
      dataDir,
      protocolVersion: 'v1',
      startedAt: new Date().toISOString(),
    };
    fs.writeFileSync(daemonLockfilePath(dataDir), JSON.stringify(record));

    expect(readDaemonRecord(dataDir)?.port).toBe(addr.port);

    // Version mismatch must refuse reattach.
    const wrongVersion = await findAndAttachDaemon({
      dataDir,
      appVersion: '0.9.1',
      parentPid: 12345,
    });
    expect(wrongVersion).toBeNull();

    // Matching version attaches cleanly.
    const attached = await findAndAttachDaemon({
      dataDir,
      appVersion: '0.9.0',
      parentPid: 54321,
    });
    expect(attached).not.toBeNull();
    expect(attached?.activeTurns).toBe(2);
    expect(attached?.activeAsyncTasks).toBe(1);
    expect(lastAttachedParentPid).toBe(54321);

    // Active-work and detach endpoints work cleanly.
    const baseUrl = `http://127.0.0.1:${addr.port}`;
    const work = await fetchDesktopActiveWork(baseUrl, token);
    expect(work?.hasActiveWork).toBe(true);
    expect(work?.activeTurns).toBe(2);

    const didDetach = await requestDesktopDetach(baseUrl, token);
    expect(didDetach).toBe(true);
    expect(detached).toBe(true);
  });
});
