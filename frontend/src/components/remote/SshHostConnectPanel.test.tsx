import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import {
  classifySshError,
  extractSshTargetFromProfile,
  formatElapsed,
  historyIdentity,
  jobProgress,
} from './sshHostModel';
import { SshHostConnectPanel } from './SshHostConnectPanel';

const listenMock = vi.fn();
const sshLoadMock = vi.fn();
const sshTestMock = vi.fn();
const sshProvisionStartMock = vi.fn();
const sshProvisionStatusMock = vi.fn();
const sshProvisionCancelMock = vi.fn();
const sshHistorySaveMock = vi.fn();
const connectMock = vi.fn();

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, params?: Record<string, unknown>) =>
      params ? `${key}:${JSON.stringify(params)}` : key,
  }),
}));

vi.mock('@/lib/transport', () => ({
  getLocalDesktopTransport: () => ({
    listen: listenMock,
  }),
}));

vi.mock('@/lib/api', () => ({
  hostClientApi: {
    sshLoad: (...args: unknown[]) => sshLoadMock(...args),
    sshTest: (...args: unknown[]) => sshTestMock(...args),
    sshProvisionStart: (...args: unknown[]) => sshProvisionStartMock(...args),
    sshProvisionStatus: (...args: unknown[]) => sshProvisionStatusMock(...args),
    sshProvisionCancel: (...args: unknown[]) => sshProvisionCancelMock(...args),
    sshHistorySave: (...args: unknown[]) => sshHistorySaveMock(...args),
    connect: (...args: unknown[]) => connectMock(...args),
  },
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    info: vi.fn(),
  },
}));

describe('sshHostModel', () => {
  it('classifies common SSH and provisioning errors', () => {
    expect(classifySshError('Permission denied (publickey,password)')).toBe(
      'auth'
    );
    expect(classifySshError('Host key verification failed.')).toBe('hostKey');
    expect(
      classifySshError('ssh: connect to host port 22: Connection refused')
    ).toBe('refused');
    expect(classifySshError('glibc 2.31 is older than 2.34')).toBe('glibc');
    expect(classifySshError('cancelled')).toBe('cancelled');
  });

  it('formats elapsed time, progress, history identity, and profile prefill', () => {
    expect(formatElapsed(65_000)).toBe('1:05');
    expect(
      jobProgress({
        id: 'j1',
        status: 'running',
        step: 'download',
        steps: [
          { id: 'login', state: 'done', detail: '' },
          { id: 'probe', state: 'done', detail: '' },
          { id: 'download', state: 'running', detail: '' },
        ],
        log: [],
        startedAt: 0,
        updatedAt: 0,
      })
    ).toBe(34);
    expect(
      historyIdentity({
        name: 'GPU',
        host: '10.0.0.5',
        port: 2222,
        user: 'alice',
        password: '',
        jump: 'bastion',
        profileId: '',
        origin: '',
        status: 'completed',
        at: 0,
      })
    ).toBe('alice@10.0.0.5:2222 via bastion');
    expect(
      extractSshTargetFromProfile({
        name: 'GPU Box',
        provision: { host: '10.0.0.8', port: 2200, user: 'ubuntu', jump: 'gw' },
      })
    ).toEqual({
      name: 'GPU Box',
      host: '10.0.0.8',
      port: 2200,
      user: 'ubuntu',
      jump: 'gw',
      dataDir: '',
    });
  });
});

describe('SshHostConnectPanel', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    listenMock.mockResolvedValue(() => {});
    sshLoadMock.mockResolvedValue({
      settings: {
        name: 'Lab Box',
        host: '10.0.0.10',
        port: 22,
        user: 'ubuntu',
        jump: '',
        dataDir: '',
        rememberPassword: true,
      },
      history: [
        {
          name: 'Lab Box',
          host: '10.0.0.10',
          port: 22,
          user: 'ubuntu',
          password: 'secret',
          jump: '',
          profileId: 'prof-1',
          origin: 'http://10.0.0.10:17891',
          status: 'completed',
          at: 1700000000000,
        },
      ],
    });
    sshTestMock.mockResolvedValue({ ok: true, os: 'linux', arch: 'x86_64' });
    connectMock.mockResolvedValue({
      profile: { id: 'prof-1', connected: true },
    });
  });

  it('loads saved SSH settings and history, tests connection, and starts provisioning', async () => {
    let emittedListener: ((payload: unknown) => void) | undefined;
    listenMock.mockImplementation(
      async (_event: string, cb: (payload: unknown) => void) => {
        emittedListener = cb;
        return () => {};
      }
    );
    sshProvisionStartMock.mockResolvedValue({
      jobId: 'job-1',
      job: {
        id: 'job-1',
        status: 'running',
        step: 'login',
        steps: [{ id: 'login', state: 'running', detail: '' }],
        log: [],
        startedAt: Date.now(),
        updatedAt: Date.now(),
      },
    });
    const onConnected = vi.fn();

    render(<SshHostConnectPanel onConnected={onConnected} />);

    await waitFor(() => {
      expect(screen.getByTestId('ssh-host-connect-panel')).toBeTruthy();
    });

    fireEvent.click(screen.getByText('webService.ssh.test'));
    await waitFor(() => {
      expect(sshTestMock).toHaveBeenCalledWith(
        expect.objectContaining({
          host: '10.0.0.10',
          port: 22,
          user: 'ubuntu',
        })
      );
      expect(screen.getByTestId('ssh-status-banner').textContent).toContain(
        'webService.ssh.testOk'
      );
    });

    fireEvent.click(screen.getByTestId('ssh-connect-submit'));
    await waitFor(() => {
      expect(sshProvisionStartMock).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId('ssh-provision-progress')).toBeTruthy();
    });

    emittedListener?.({
      id: 'job-1',
      status: 'completed',
      step: 'connect',
      steps: [{ id: 'connect', state: 'done', detail: '' }],
      log: [],
      profileId: 'prof-1',
      origin: 'http://127.0.0.1:45555',
      startedAt: Date.now() - 1000,
      updatedAt: Date.now(),
    });

    await waitFor(() => {
      expect(connectMock).toHaveBeenCalledWith({
        profile_id: 'prof-1',
        origin: 'http://127.0.0.1:45555',
      });
      expect(onConnected).toHaveBeenCalledWith({
        profileId: 'prof-1',
        origin: 'http://127.0.0.1:45555',
      });
    });
  });
});
