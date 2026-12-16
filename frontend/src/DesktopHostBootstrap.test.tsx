import { act, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { useBackendTransport } from '@/lib/transport';

const hostClientStatus = vi.hoisted(() => vi.fn());
const tauriListen = vi.hoisted(() => vi.fn(async () => () => undefined));
const getCurrentWindow = vi.hoisted(() => vi.fn(() => ({ label: 'main' })));
const isTauriDesktopShell = vi.hoisted(() => vi.fn(() => true));

vi.mock('@/lib/desktopShell', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/desktopShell')>();
  return {
    ...actual,
    getDesktopWindowLabel: () => getCurrentWindow().label,
    getDesktopShell: () => {
      const shell = actual.getDesktopShell();
      return {
        ...shell,
        events: {
          ...shell.events,
          listen: tauriListen,
        },
      };
    },
  };
});

vi.mock('@/utils/platform', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/utils/platform')>()),
  isDesktopShell: isTauriDesktopShell,
}));

vi.mock('@/lib/api', () => ({
  hostClientApi: {
    status: hostClientStatus,
    connect: vi.fn(),
  },
}));

import { RemoteDesktopTransport } from '@/lib/transport';
import { DesktopHostBootstrap } from './DesktopHostBootstrap';

function Probe() {
  const transport = useBackendTransport();
  return <div>env:{transport.environment}</div>;
}

function renderBootstrap() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <DesktopHostBootstrap>
        <Probe />
      </DesktopHostBootstrap>
    </QueryClientProvider>
  );
}

describe('DesktopHostBootstrap', () => {
  afterEach(() => {
    vi.clearAllMocks();
    getCurrentWindow.mockReturnValue({ label: 'main' });
    isTauriDesktopShell.mockReturnValue(true);
    tauriListen.mockResolvedValue(() => undefined);
  });

  it('keeps the main window on the local Host after a remote window is opened', async () => {
    const attach = vi.spyOn(RemoteDesktopTransport, 'attach');
    hostClientStatus.mockResolvedValue({
      connected: true,
      profile: { origin: 'http://127.0.0.1:61091' },
      profiles: [
        {
          id: 'ssh-1',
          origin: 'http://127.0.0.1:61091',
          connected: true,
        },
      ],
    });
    renderBootstrap();
    expect(await screen.findByText('env:desktop')).toBeInTheDocument();
    await waitFor(() => {
      expect(hostClientStatus).toHaveBeenCalled();
    });
    expect(attach).not.toHaveBeenCalled();
  });

  it('keeps extra local App windows on the local Host', async () => {
    getCurrentWindow.mockReturnValue({ label: 'app-local-1' });
    const attach = vi.spyOn(RemoteDesktopTransport, 'attach');
    hostClientStatus.mockResolvedValue({
      connected: true,
      profile: { origin: 'http://127.0.0.1:61091' },
      profiles: [],
    });
    renderBootstrap();
    expect(await screen.findByText('env:desktop')).toBeInTheDocument();
    await waitFor(() => {
      expect(hostClientStatus).toHaveBeenCalled();
    });
    expect(attach).not.toHaveBeenCalled();
  });

  it('keeps the settings window on the local Host', async () => {
    getCurrentWindow.mockReturnValue({ label: 'settings' });
    const attach = vi.spyOn(RemoteDesktopTransport, 'attach');
    hostClientStatus.mockResolvedValue({
      connected: false,
      profile: null,
      profiles: [
        {
          id: 'ssh-1',
          origin: 'http://127.0.0.1:61091',
          connected: false,
        },
      ],
    });
    renderBootstrap();
    expect(await screen.findByText('env:desktop')).toBeInTheDocument();
    await waitFor(() => {
      expect(hostClientStatus).toHaveBeenCalled();
    });
    expect(attach).not.toHaveBeenCalled();
  });

  it('binds the Host window Settings companion to the same Host', async () => {
    getCurrentWindow.mockReturnValue({ label: 'settings-host-ssh-1' });
    const attach = vi.spyOn(RemoteDesktopTransport, 'attach');
    hostClientStatus.mockResolvedValue({
      connected: true,
      profile: { origin: 'http://127.0.0.1:61091' },
      profiles: [],
    });
    renderBootstrap();
    expect(await screen.findByText('env:remote-desktop')).toBeInTheDocument();
    expect(attach).toHaveBeenCalledWith({
      profileId: 'active-host-client',
      baseUrl: 'http://127.0.0.1:61091',
    });
  });

  it('binds only the Host window to the connected Host', async () => {
    getCurrentWindow.mockReturnValue({ label: 'host-ssh-1' });
    const attach = vi.spyOn(RemoteDesktopTransport, 'attach');
    hostClientStatus.mockResolvedValue({
      connected: true,
      profile: { origin: 'http://127.0.0.1:61091' },
      profiles: [],
    });
    renderBootstrap();
    expect(await screen.findByText('env:remote-desktop')).toBeInTheDocument();
    expect(attach).toHaveBeenCalledWith({
      profileId: 'active-host-client',
      baseUrl: 'http://127.0.0.1:61091',
    });
  });

  it('rebinds the same origin after a sidecar restart and never mounts local data while waiting', async () => {
    getCurrentWindow.mockReturnValue({ label: 'host-recovery' });
    const attach = vi.spyOn(RemoteDesktopTransport, 'attach');
    hostClientStatus
      .mockRejectedValueOnce(new Error('starting'))
      .mockResolvedValue({
        connected: true,
        profile: { origin: 'https://remote.example' },
        profiles: [],
      });
    renderBootstrap();
    await waitFor(() => expect(hostClientStatus).toHaveBeenCalledOnce());
    expect(screen.queryByText('env:desktop')).toBeNull();
    const calls = vi.mocked(tauriListen).mock.calls as unknown as [
      string,
      () => void,
    ][];
    const recover = calls.find(
      ([event]) => event === 'sidecar-host-restored'
    )?.[1];
    expect(recover).toBeDefined();
    await act(async () => recover?.());
    expect(await screen.findByText('env:remote-desktop')).toBeInTheDocument();
    await act(async () => recover?.());
    expect(attach).toHaveBeenCalledTimes(2);
  });

  it('stays on the local Host when nothing is connected', async () => {
    const attach = vi.spyOn(RemoteDesktopTransport, 'attach');
    hostClientStatus.mockResolvedValue({
      connected: false,
      profile: null,
      profiles: [],
    });
    renderBootstrap();
    expect(await screen.findByText('env:desktop')).toBeInTheDocument();
    await waitFor(() => {
      expect(hostClientStatus).toHaveBeenCalled();
    });
    expect(attach).not.toHaveBeenCalled();
  });
});
