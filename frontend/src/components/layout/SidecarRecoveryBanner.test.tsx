import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';

import type {
  ElectronBackendConnectionInfo,
  ElectronDesktopBridge,
  ElectronSidecarStatus,
} from '@/lib/desktopShell';
import { resetElectronBackendTransportForTests } from '@/lib/transport/electronTransport';
import { SidecarRecoveryBanner } from './SidecarRecoveryBanner';

function setupMockDesktop(options?: {
  initialStatus?: ElectronSidecarStatus;
  restartSidecar?: () => Promise<ElectronBackendConnectionInfo>;
}) {
  const listeners = new Map<string, Set<(payload: unknown) => void>>();
  let status: ElectronSidecarStatus = options?.initialStatus ?? 'running';
  const restartSidecar = vi.fn(
    options?.restartSidecar ??
      (async () => ({
        baseUrl: 'http://127.0.0.1:4200',
        token: 'b'.repeat(64),
      }))
  );

  const bridge = {
    getSidecarStatus: () => status,
    get sidecarStatus() {
      return status;
    },
    restartSidecar,
    events: {
      listen: vi.fn(
        async (event: string, handler: (payload: unknown) => void) => {
          let set = listeners.get(event);
          if (!set) {
            set = new Set();
            listeners.set(event, set);
          }
          set.add(handler);
          return () => {
            set?.delete(handler);
          };
        }
      ),
      emit: vi.fn(async () => undefined),
    },
  } as unknown as ElectronDesktopBridge;

  window.dimoDesktop = bridge;

  return {
    restartSidecar,
    setStatus(next: ElectronSidecarStatus) {
      status = next;
    },
    emit(event: string, payload: unknown) {
      for (const handler of listeners.get(event) ?? []) {
        handler(payload);
      }
    },
  };
}

afterEach(() => {
  delete (window as unknown as Record<string, unknown>).dimoDesktop;
  resetElectronBackendTransportForTests();
  vi.restoreAllMocks();
});

describe('SidecarRecoveryBanner', () => {
  it('renders nothing outside Electron or while sidecar is healthy / auto-restarting', async () => {
    const { unmount } = render(<SidecarRecoveryBanner />);
    expect(screen.queryByRole('alert')).toBeNull();
    unmount();

    const desktop = setupMockDesktop({ initialStatus: 'running' });
    render(<SidecarRecoveryBanner />);
    expect(screen.queryByRole('alert')).toBeNull();

    // Auto-restarting exit (`willRestart: true`) must NOT show the permanent exit banner.
    act(() => {
      desktop.emit('sidecar-exited', { willRestart: true, attempt: 1 });
    });
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('shows recovery banner on permanent sidecar-exited and restarts on Restart Engine click', async () => {
    const user = userEvent.setup();
    let resolveRestart!: (conn: ElectronBackendConnectionInfo) => void;
    const desktop = setupMockDesktop({
      initialStatus: 'running',
      restartSidecar: () =>
        new Promise((resolve) => {
          resolveRestart = resolve;
        }),
    });

    render(<SidecarRecoveryBanner />);

    act(() => {
      desktop.emit('sidecar-exited', {
        willRestart: false,
        code: 1,
        exhausted: true,
      });
    });

    expect(screen.getByRole('alert')).toBeInTheDocument();
    expect(screen.getByText('Dimo engine stopped.')).toBeInTheDocument();

    const button = screen.getByRole('button', { name: 'Restart Engine' });
    await user.click(button);

    expect(desktop.restartSidecar).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('button', { name: /Restarting/i })).toBeDisabled();

    await act(async () => {
      resolveRestart({
        baseUrl: 'http://127.0.0.1:4201',
        token: 'c'.repeat(64),
      });
    });

    await waitFor(() => {
      expect(screen.queryByRole('alert')).toBeNull();
    });
  });

  it('surfaces restart errors concisely and stays visible for retry, then hides on sidecar-restarted', async () => {
    const user = userEvent.setup();
    const desktop = setupMockDesktop({
      initialStatus: 'stopped',
      restartSidecar: async () => {
        throw new Error('spawn EACCES');
      },
    });

    render(<SidecarRecoveryBanner />);
    expect(screen.getByRole('alert')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Restart Engine' }));

    await waitFor(() => {
      expect(screen.getByText('spawn EACCES')).toBeInTheDocument();
    });
    expect(
      screen.getByRole('button', { name: 'Restart Engine' })
    ).not.toBeDisabled();

    act(() => {
      desktop.emit('sidecar-restarted', {
        backend: { baseUrl: 'http://127.0.0.1:4202', token: 'd'.repeat(64) },
      });
    });
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('renders as a fixed bottom floating overlay and catches fast sidecar exits during mount', async () => {
    let status: ElectronSidecarStatus = 'running';
    const pendingResolvers: Array<() => void> = [];
    window.dimoDesktop = {
      getSidecarStatus: () => status,
      get sidecarStatus() {
        return status;
      },
      restartSidecar: vi.fn(),
      events: {
        listen: vi.fn(
          () =>
            new Promise<() => void>((resolve) => {
              pendingResolvers.push(() => resolve(() => {}));
            })
        ),
        emit: vi.fn(async () => undefined),
      },
    } as unknown as ElectronDesktopBridge;

    render(<SidecarRecoveryBanner />);
    expect(screen.queryByRole('alert')).toBeNull();

    // Sidecar stops BEFORE events.listen promises resolve.
    status = 'stopped';
    await act(async () => {
      for (const resolve of pendingResolvers) {
        resolve();
      }
      await Promise.resolve();
    });

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveClass(
      'fixed',
      'bottom-9',
      'z-[19000]',
      'bg-background'
    );
  });
});
