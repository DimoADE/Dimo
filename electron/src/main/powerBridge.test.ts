import { EventEmitter } from 'node:events';

import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  DEFAULT_POWER_RESUME_ENDPOINT,
  PowerResumeBridge,
  type PowerMonitorLike,
  type PowerResumeDispatchResult,
  type PowerResumePayload,
} from './powerBridge';

class FakePowerMonitor extends EventEmitter implements PowerMonitorLike {}

describe('Electron PowerResumeBridge', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('tracks suspend duration and coalesces rapid resume + unlock-screen pairs into one sidecar POST', async () => {
    vi.useFakeTimers();
    let clockMs = Date.parse('2026-11-30T08:00:00.000Z');
    const monitor = new FakePowerMonitor();
    const fetchMock = vi.fn<typeof fetch>(
      async () => new Response(JSON.stringify({ ok: true }), { status: 200 })
    );
    const onPowerResumed = vi.fn();
    const results: Array<{ result: PowerResumeDispatchResult; payload: PowerResumePayload }> = [];

    const bridge = new PowerResumeBridge({
      powerMonitor: monitor,
      getConnection: () => ({
        baseUrl: 'http://127.0.0.1:41234',
        token: 'desktop-secret-token',
      }),
      coalesceWindowMs: 1_500,
      fetchImpl: fetchMock,
      now: () => clockMs,
      onPowerResumed,
      onDispatchResult: (result, payload) => {
        results.push({ result, payload });
      },
      logger: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
    });

    bridge.start();

    monitor.emit('suspend');
    // Sleep for 45 minutes
    clockMs += 45 * 60 * 1_000;
    monitor.emit('resume');
    // Screen unlocked 400ms after resume
    clockMs += 400;
    monitor.emit('unlock-screen');

    // Still inside coalesce window
    expect(fetchMock).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(1_500);

    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0]!;
    expect(url).toBe(`http://127.0.0.1:41234${DEFAULT_POWER_RESUME_ENDPOINT}`);
    expect(init?.method).toBe('POST');
    expect(init?.headers).toEqual({
      Authorization: 'Bearer desktop-secret-token',
      'Content-Type': 'application/json',
    });

    const body = JSON.parse(String(init?.body)) as PowerResumePayload;
    expect(body).toEqual({
      event: 'coalesced',
      resumedAt: '2026-11-30T08:45:00.000Z',
      suspendedAt: '2026-11-30T08:00:00.000Z',
      sleepDurationMs: 45 * 60 * 1_000,
      sleepDurationSecs: 45 * 60,
      triggerEvents: ['resume', 'unlock-screen'],
    });
    expect(onPowerResumed).toHaveBeenCalledTimes(1);
    expect(results).toHaveLength(1);
    expect(results[0]?.result).toEqual({ delivered: true, status: 200 });

    bridge.dispose();
  });

  it('suppresses trailing unlock-screen within post-resume cooldown without a new suspend', async () => {
    vi.useFakeTimers();
    let clockMs = Date.parse('2026-11-30T09:00:00.000Z');
    const monitor = new FakePowerMonitor();
    const fetchMock = vi.fn<typeof fetch>(async () => new Response(null, { status: 204 }));

    const bridge = new PowerResumeBridge({
      powerMonitor: monitor,
      getConnection: () => ({ baseUrl: 'http://127.0.0.1:41234', token: 'tok' }),
      coalesceWindowMs: 500,
      postResumeCooldownMs: 3_000,
      fetchImpl: fetchMock,
      now: () => clockMs,
      logger: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
    });

    bridge.start();
    monitor.emit('suspend');
    clockMs += 10_000;
    monitor.emit('resume');
    await vi.advanceTimersByTimeAsync(500);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    // Trailing unlock-screen 1s after flush is ignored
    clockMs += 1_000;
    monitor.emit('unlock-screen');
    await vi.advanceTimersByTimeAsync(500);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    // Standalone unlock-screen after cooldown fires cleanly
    clockMs += 5_000;
    monitor.emit('unlock-screen');
    await vi.advanceTimersByTimeAsync(500);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    const secondBody = JSON.parse(
      String(fetchMock.mock.calls[1]?.[1]?.body)
    ) as PowerResumePayload;
    expect(secondBody.event).toBe('unlock-screen');
    expect(secondBody.sleepDurationMs).toBeNull();

    bridge.dispose();
  });

  it('handles missing sidecar, 404 responses, and network errors gracefully without throwing', async () => {
    const monitor = new FakePowerMonitor();
    const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn() };
    const samplePayload: PowerResumePayload = {
      event: 'resume',
      resumedAt: '2026-11-30T10:00:00.000Z',
      suspendedAt: null,
      sleepDurationMs: null,
      sleepDurationSecs: null,
      triggerEvents: ['resume'],
    };

    const notReadyBridge = new PowerResumeBridge({
      powerMonitor: monitor,
      getConnection: () => null,
      logger,
    });
    await expect(notReadyBridge.notifySidecar(samplePayload)).resolves.toEqual({
      delivered: false,
      reason: 'sidecar_not_ready',
    });

    const notFoundBridge = new PowerResumeBridge({
      powerMonitor: monitor,
      getConnection: () => ({ baseUrl: 'http://127.0.0.1:41234', token: 'tok' }),
      fetchImpl: vi.fn(async () => new Response('Not Found', { status: 404 })),
      logger,
    });
    await expect(notFoundBridge.notifySidecar(samplePayload)).resolves.toEqual({
      delivered: false,
      status: 404,
      reason: 'http_not_found',
    });

    const networkErrBridge = new PowerResumeBridge({
      powerMonitor: monitor,
      getConnection: () => ({ baseUrl: 'http://127.0.0.1:41234', token: 'tok' }),
      fetchImpl: vi.fn(async () => {
        throw new Error('ECONNREFUSED');
      }),
      logger,
    });
    await expect(networkErrBridge.notifySidecar(samplePayload)).resolves.toEqual({
      delivered: false,
      reason: 'network_error',
    });
  });

  it('detaches powerMonitor listeners and cancels pending wake notifications on dispose', async () => {
    vi.useFakeTimers();
    const monitor = new FakePowerMonitor();
    const fetchMock = vi.fn<typeof fetch>(async () => new Response(null, { status: 200 }));

    const bridge = new PowerResumeBridge({
      powerMonitor: monitor,
      getConnection: () => ({ baseUrl: 'http://127.0.0.1:41234', token: 'tok' }),
      coalesceWindowMs: 1_000,
      fetchImpl: fetchMock,
      logger: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
    });

    bridge.start();
    expect(monitor.listenerCount('suspend')).toBe(1);
    expect(monitor.listenerCount('resume')).toBe(1);
    expect(monitor.listenerCount('unlock-screen')).toBe(1);

    monitor.emit('resume');
    bridge.dispose();

    expect(monitor.listenerCount('suspend')).toBe(0);
    expect(monitor.listenerCount('resume')).toBe(0);
    expect(monitor.listenerCount('unlock-screen')).toBe(0);

    await vi.advanceTimersByTimeAsync(2_000);
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
