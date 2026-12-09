import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  BotConnectorOffer,
  GoogleSetupBlocker,
  GoogleSetupRunRecord,
  GoogleSetupSnapshot,
  GoogleSetupStepEntry,
} from 'shared/types';
import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import { ConnectorServiceOfferCard } from './ConnectorServiceOfferCard';
import { GoogleSetupFlowCards } from './GoogleSetupFlowCards';

function makeSteps(
  overrides: Partial<
    Record<GoogleSetupStepEntry['step'], GoogleSetupStepEntry['status']>
  > = {}
): GoogleSetupStepEntry[] {
  const order: GoogleSetupStepEntry['step'][] = [
    'account',
    'project',
    'apis',
    'branding',
    'links',
    'publish',
    'client',
    'connect',
  ];
  return order.map((step) => ({
    step,
    status: overrides[step] ?? 'pending',
    by: null,
    at: null,
    note: null,
  }));
}

function makeSnapshot(
  runOverrides: Partial<GoogleSetupRunRecord>,
  snapshotOverrides: Partial<GoogleSetupSnapshot> = {}
): GoogleSetupSnapshot {
  const run: GoogleSetupRunRecord = {
    id: 'gsetup-1',
    botId: 'bot-1',
    offerId: 'offer-google-1',
    state: 'running',
    mode: 'unchosen',
    personStep: null,
    steps: makeSteps(),
    account: null,
    accounts: [],
    kind: null,
    services: ['gmail'],
    projectId: null,
    browserPageId: null,
    hasClientKey: false,
    clientId: null,
    clientProjectId: null,
    keyMissed: false,
    connectedEmail: null,
    readiness: [],
    answers: {},
    cards: [],
    lastError: null,
    revision: 1,
    createdAt: '2026-12-07T12:00:00Z',
    updatedAt: '2026-12-07T12:00:00Z',
    ...runOverrides,
  };
  return {
    botId: 'bot-1',
    run,
    blocker: null,
    hasHostClient: false,
    hostClientProjectId: null,
    hostConnectedEmail: null,
    botConnectedEmail: null,
    botConnectedServices: [],
    redirectUri: 'http://127.0.0.1:43123/oauth/callback',
    ...snapshotOverrides,
  };
}

const GOOGLE_OFFER: BotConnectorOffer = {
  offerId: 'offer-google-1',
  botId: 'bot-1',
  provider: 'google',
  connectorKind: 'mcp_server',
  suggestedBindingId: 'google',
  reason: 'Connect Google',
  suggestedAccountId: null,
  suggestedAllowedTools: [],
  inheritableByWorkers: false,
};

describe('ConnectorServiceOfferCard & GoogleSetupFlowCards', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('zh-CN');
  });

  it('renders Stage 0 ConnectorServiceOfferCard with actions, started lock, and connected badge', async () => {
    const user = userEvent.setup();
    const onConnect = vi.fn();
    const onDismiss = vi.fn();

    const { rerender } = render(
      <ConnectorServiceOfferCard
        offer={GOOGLE_OFFER}
        providerId="google"
        onConnect={onConnect}
        onDismiss={onDismiss}
      />
    );

    expect(screen.getByText('连接服务')).toBeInTheDocument();
    expect(screen.getByText('Google')).toBeInTheDocument();
    expect(
      screen.getByText(/Gmail、日历和云端硬盘/)
    ).toBeInTheDocument();

    await user.click(
      screen.getByTestId('connector-service-offer-dismiss-google')
    );
    expect(onDismiss).toHaveBeenCalledWith('offer-google-1');

    await user.click(
      screen.getByTestId('connector-service-offer-connect-google')
    );
    expect(onConnect).toHaveBeenCalledTimes(1);

    rerender(
      <ConnectorServiceOfferCard
        offer={GOOGLE_OFFER}
        providerId="google"
        started
        onConnect={onConnect}
        onDismiss={onDismiss}
      />
    );
    expect(
      screen.queryByTestId('connector-service-offer-connect-google')
    ).not.toBeInTheDocument();
    expect(screen.getByText('设置中')).toBeInTheDocument();

    rerender(
      <ConnectorServiceOfferCard
        offer={GOOGLE_OFFER}
        providerId="google"
        connectedLabel="alice@gmail.com"
        onConnect={onConnect}
        onDismiss={onDismiss}
      />
    );
    expect(
      screen.getByTestId('connector-service-offer-connected-google')
    ).toBeInTheDocument();
    expect(screen.getByText(/alice@gmail.com/)).toBeInTheDocument();
  });

  it('renders PathCard modes and submits path selection, then locks with receipt + Change link', async () => {
    const user = userEvent.setup();
    const nextSnap = makeSnapshot({
      mode: 'do-it-for-me',
      answers: {
        path: { values: ['do-it-for-me'], at: '2026-12-07T12:00:02Z' },
      },
      cards: [
        {
          cardId: 'c1',
          runId: 'gsetup-1',
          kind: 'path',
          step: null,
          copy: 1,
          createdAt: '2026-12-07T12:00:01Z',
        },
        {
          cardId: 'c2',
          runId: 'gsetup-1',
          kind: 'services',
          step: null,
          copy: 1,
          createdAt: '2026-12-07T12:00:02Z',
        },
      ],
    });
    const call = vi.fn(async () => nextSnap);
    const transport: BackendTransport = { environment: 'desktop', call };
    const onSnapshotChange = vi.fn();

    const initialSnap = makeSnapshot({
      cards: [
        {
          cardId: 'c1',
          runId: 'gsetup-1',
          kind: 'path',
          step: null,
          copy: 1,
          createdAt: '2026-12-07T12:00:01Z',
        },
      ],
    });

    const { rerender } = render(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={initialSnap}
          botName="Kiya"
          onSnapshotChange={onSnapshotChange}
        />
      </BackendTransportProvider>
    );

    expect(screen.getByTestId('google-setup-card-path')).toBeInTheDocument();
    expect(
      screen.getByTestId('google-setup-path-option-do-it-for-me')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('google-setup-path-option-guide-here')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('google-setup-path-option-guide-browser')
    ).toBeInTheDocument();
    expect(screen.getByTestId('google-setup-path-import')).toBeInTheDocument();
    expect(screen.getByTestId('google-setup-path-not-now')).toBeInTheDocument();

    await user.click(
      screen.getByTestId('google-setup-path-option-do-it-for-me')
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.google_setup_answer', {
        botId: 'bot-1',
        card: 'path',
        values: ['do-it-for-me'],
      });
    });
    expect(onSnapshotChange).toHaveBeenCalledWith(nextSnap);

    rerender(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={nextSnap}
          botName="Kiya"
          onSnapshotChange={onSnapshotChange}
        />
      </BackendTransportProvider>
    );
    expect(screen.getByTestId('google-setup-path-receipt')).toHaveTextContent(
      '帮我完成'
    );
    expect(
      screen.getByTestId('google-setup-card-services')
    ).toBeInTheDocument();
  });

  it('renders ServicesCard with Gmail/Calendar/Drive checkboxes, Contacts note, and submits Continue', async () => {
    const user = userEvent.setup();
    const afterServices = makeSnapshot({
      mode: 'do-it-for-me',
      services: ['gmail', 'calendar'],
      steps: makeSteps({ account: 'active' }),
      answers: {
        path: { values: ['do-it-for-me'], at: '2026-12-07T12:00:01Z' },
        services: {
          values: ['gmail', 'calendar'],
          at: '2026-12-07T12:00:03Z',
        },
      },
      cards: [
        {
          cardId: 'c2',
          runId: 'gsetup-1',
          kind: 'services',
          step: null,
          copy: 1,
          createdAt: '2026-12-07T12:00:02Z',
        },
        {
          cardId: 'c3',
          runId: 'gsetup-1',
          kind: 'progress',
          step: null,
          copy: 1,
          createdAt: '2026-12-07T12:00:03Z',
        },
      ],
    });
    const call = vi.fn(async () => afterServices);
    const transport: BackendTransport = { environment: 'desktop', call };
    const onSnapshotChange = vi.fn();

    const snap = makeSnapshot({
      mode: 'do-it-for-me',
      services: ['gmail'],
      cards: [
        {
          cardId: 'c2',
          runId: 'gsetup-1',
          kind: 'services',
          step: null,
          copy: 1,
          createdAt: '2026-12-07T12:00:02Z',
        },
      ],
    });

    render(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={snap}
          botName="Kiya"
          onSnapshotChange={onSnapshotChange}
        />
      </BackendTransportProvider>
    );

    expect(
      screen.getByText(/无论选择哪一项，我都能按姓名查找联系人/)
    ).toBeInTheDocument();

    await user.click(screen.getByTestId('google-setup-service-calendar'));
    await user.click(screen.getByTestId('google-setup-services-continue'));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.google_setup_answer', {
        botId: 'bot-1',
        card: 'services',
        values: ['gmail', 'calendar'],
      });
    });
  });

  it('renders ProgressCard omitting skipped work steps and supports hand-off & stop', async () => {
    const user = userEvent.setup();
    const call = vi.fn(async () => makeSnapshot({ state: 'cancelled' }));
    const transport: BackendTransport = { environment: 'desktop', call };
    const onSnapshotChange = vi.fn();

    const snap = makeSnapshot({
      mode: 'do-it-for-me',
      kind: 'work',
      state: 'running',
      services: ['gmail'],
      steps: makeSteps({
        account: 'done',
        project: 'done',
        apis: 'active',
        links: 'skipped',
        publish: 'skipped',
      }),
      cards: [
        {
          cardId: 'c3',
          runId: 'gsetup-1',
          kind: 'progress',
          step: null,
          copy: 1,
          createdAt: '2026-12-07T12:00:03Z',
        },
      ],
    });

    render(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={snap}
          botName="Kiya"
          onSnapshotChange={onSnapshotChange}
        />
      </BackendTransportProvider>
    );

    expect(screen.getByText('正在设置 Google')).toBeInTheDocument();
    expect(screen.getByText('工作中')).toBeInTheDocument();
    expect(
      screen.queryByTestId('google-setup-progress-step-links')
    ).not.toBeInTheDocument();
    expect(
      screen.queryByTestId('google-setup-progress-step-publish')
    ).not.toBeInTheDocument();
    expect(
      screen.getByTestId('google-setup-progress-step-apis')
    ).toBeInTheDocument();

    await user.click(screen.getByTestId('google-setup-let-me-do-this'));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.google_setup_answer', {
        botId: 'bot-1',
        card: 'progress',
        values: ['let-me-do-this'],
        step: 'apis',
      });
    });

    await user.click(screen.getByTestId('google-setup-stop'));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.google_setup_stop', {
        botId: 'bot-1',
        runId: 'gsetup-1',
      });
    });
  });

  it('hides Take over from here on branding StepCard (User Data Policy safety rule) but shows it on project StepCard', () => {
    const transport: BackendTransport = {
      environment: 'desktop',
      call: vi.fn(async () => null),
    };

    const projectSnap = makeSnapshot({
      mode: 'guide-here',
      state: 'running',
      personStep: 'project',
      steps: makeSteps({ account: 'done', project: 'needs-user' }),
      cards: [
        {
          cardId: 'step-proj',
          runId: 'gsetup-1',
          kind: 'step',
          step: 'project',
          copy: 1,
          createdAt: '2026-12-07T12:00:05Z',
        },
      ],
    });

    const { rerender } = render(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={projectSnap}
          botName="Kiya"
          onSnapshotChange={vi.fn()}
        />
      </BackendTransportProvider>
    );

    expect(
      screen.getByTestId('google-setup-step-takeover-project')
    ).toBeInTheDocument();

    const brandingSnap = makeSnapshot({
      mode: 'guide-here',
      state: 'running',
      personStep: 'branding',
      steps: makeSteps({
        account: 'done',
        project: 'done',
        apis: 'done',
        branding: 'needs-user',
      }),
      cards: [
        {
          cardId: 'step-branding',
          runId: 'gsetup-1',
          kind: 'step',
          step: 'branding',
          copy: 1,
          createdAt: '2026-12-07T12:00:06Z',
        },
      ],
    });

    rerender(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={brandingSnap}
          botName="Kiya"
          onSnapshotChange={vi.fn()}
        />
      </BackendTransportProvider>
    );

    expect(
      screen.getByTestId('google-setup-card-step-branding')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('google-setup-step-takeover-branding')
    ).not.toBeInTheDocument();
    expect(
      screen.getByTestId('google-setup-step-done-branding')
    ).toBeInTheDocument();
  });

  it('shows client StepCard import buttons (import key + scan Downloads)', () => {
    const transport: BackendTransport = {
      environment: 'desktop',
      call: vi.fn(async () => null),
    };
    const clientSnap = makeSnapshot({
      mode: 'guide-here',
      state: 'running',
      personStep: 'client',
      steps: makeSteps({
        account: 'done',
        project: 'done',
        apis: 'done',
        branding: 'done',
        links: 'done',
        publish: 'done',
        client: 'needs-user',
      }),
      cards: [
        {
          cardId: 'step-client',
          runId: 'gsetup-1',
          kind: 'step',
          step: 'client',
          copy: 1,
          createdAt: '2026-12-07T12:00:07Z',
        },
      ],
    });

    render(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={clientSnap}
          botName="Kiya"
          onSnapshotChange={vi.fn()}
        />
      </BackendTransportProvider>
    );

    expect(
      screen.getByTestId('google-setup-step-import-key')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('google-setup-step-scan-downloads')
    ).toBeInTheDocument();
  });

  it('renders ConnectCard with Sign in with Google and BlockerPanel recovery actions', async () => {
    const user = userEvent.setup();
    const afterCheck = makeSnapshot({
      state: 'done',
      cards: [
        {
          cardId: 'c-connected',
          runId: 'gsetup-1',
          kind: 'connected',
          step: null,
          copy: 1,
          createdAt: '2026-12-07T12:00:12Z',
        },
      ],
    });
    const call = vi.fn(async () => afterCheck);
    const transport: BackendTransport = { environment: 'desktop', call };
    const onSnapshotChange = vi.fn();

    const blocker: GoogleSetupBlocker = {
      kind: 'api-off',
      step: 'connect',
      detail: 'gmail.googleapis.com',
      signedInEmail: 'alice@gmail.com',
      wantedEmail: 'alice@gmail.com',
      missingServices: [],
      disabledApis: ['gmail.googleapis.com'],
      enableUrl:
        'https://console.cloud.google.com/apis/enableflow?apiid=gmail.googleapis.com',
      clientId: null,
      actions: ['open-api', 'recheck'],
    };

    const cleanSnap = makeSnapshot(
      {
        mode: 'do-it-for-me',
        state: 'running',
        hasClientKey: true,
        steps: makeSteps({
          account: 'done',
          project: 'done',
          apis: 'done',
          branding: 'done',
          links: 'done',
          publish: 'done',
          client: 'done',
          connect: 'needs-user',
        }),
        cards: [
          {
            cardId: 'c-connect',
            runId: 'gsetup-1',
            kind: 'connect',
            step: 'connect',
            copy: 1,
            createdAt: '2026-12-07T12:00:10Z',
          },
        ],
      },
      { hasHostClient: true, blocker: null }
    );

    const { rerender } = render(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={cleanSnap}
          botName="Kiya"
          onSnapshotChange={onSnapshotChange}
        />
      </BackendTransportProvider>
    );

    expect(
      screen.getByTestId('google-setup-card-connect')
    ).toBeInTheDocument();
    expect(screen.getByTestId('google-setup-sign-in-btn')).toBeInTheDocument();

    // When api-off blocker occurs after sign-in, BlockerPanel replaces the sign-in button with recovery actions
    rerender(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={{ ...cleanSnap, blocker }}
          botName="Kiya"
          onSnapshotChange={onSnapshotChange}
        />
      </BackendTransportProvider>
    );

    expect(
      screen.getByTestId('google-setup-blocker-api-off')
    ).toBeInTheDocument();

    await user.click(
      screen.getByTestId('google-setup-blocker-action-recheck')
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.google_setup_check_readiness', {
        botId: 'bot-1',
      });
    });
  });

  it('renders ConnectedCard with connected email, service pills, and Add more services button', async () => {
    const user = userEvent.setup();
    const restarted = makeSnapshot({
      cards: [
        {
          cardId: 'c-svc',
          runId: 'gsetup-2',
          kind: 'services',
          step: null,
          copy: 1,
          createdAt: '2026-12-07T12:01:00Z',
        },
      ],
    });
    const call = vi.fn(async () => restarted);
    const transport: BackendTransport = { environment: 'desktop', call };
    const onSnapshotChange = vi.fn();

    const snap = makeSnapshot(
      {
        mode: 'do-it-for-me',
        state: 'done',
        connectedEmail: 'alice@gmail.com',
        services: ['gmail'],
        cards: [
          {
            cardId: 'c-done',
            runId: 'gsetup-1',
            kind: 'connected',
            step: null,
            copy: 1,
            createdAt: '2026-12-07T12:00:20Z',
          },
        ],
      },
      {
        hasHostClient: true,
        botConnectedEmail: 'alice@gmail.com',
        botConnectedServices: ['gmail'],
      }
    );

    render(
      <BackendTransportProvider transport={transport}>
        <GoogleSetupFlowCards
          snapshot={snap}
          botName="Kiya"
          onSnapshotChange={onSnapshotChange}
        />
      </BackendTransportProvider>
    );

    expect(
      screen.getByTestId('google-setup-card-connected')
    ).toBeInTheDocument();
    expect(screen.getByText('Google 已连接')).toBeInTheDocument();
    expect(screen.getByText('alice@gmail.com')).toBeInTheDocument();

    await user.click(screen.getByTestId('google-setup-add-more-services'));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.google_setup_start', {
        botId: 'bot-1',
        newApp: false,
      });
    });
  });
});
