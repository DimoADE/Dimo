import { describe, expect, it, vi, beforeEach } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import i18n from '@/i18n';
import { SessionMcpTray } from './SessionMcpTray';
import { sessionMcpApi } from '@/lib/api/sessionMcp';

vi.mock('@/lib/api/sessionMcp', () => ({
  sessionMcpApi: {
    getStatus: vi.fn(),
    toggleServer: vi.fn(),
    reconnectServer: vi.fn(),
    readResource: vi.fn(),
  },
}));

describe('SessionMcpTray', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('translates status and controls for an open MCP tray', async () => {
    vi.mocked(sessionMcpApi.getStatus).mockResolvedValue({
      conversationId: 'conv-1',
      connectedCount: 0,
      totalCount: 1,
      servers: [
        {
          name: 'linear',
          displayName: 'Linear',
          source: 'local',
          transport: 'http',
          status: 'needs_auth',
          enabled: true,
          toolCount: 0,
          tools: [],
        },
      ],
    });
    render(<SessionMcpTray open sessionId="conv-1" onClose={vi.fn()} />);
    expect(await screen.findByText('待授权')).toBeVisible();

    await act(async () => {
      await i18n.changeLanguage('en');
    });
    expect(screen.getByText('Session MCP servers')).toBeVisible();
    expect(screen.getByText('Needs authorization')).toBeVisible();
    expect(screen.getByTitle('Reconnect')).toBeVisible();
  });

  it('loads session MCP servers, toggles enabled state, and auto-closes on session switch', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();

    vi.mocked(sessionMcpApi.getStatus).mockResolvedValue({
      conversationId: 'conv-1',
      connectedCount: 1,
      totalCount: 1,
      servers: [
        {
          name: 'linear',
          displayName: 'Linear',
          source: 'local',
          transport: 'http',
          status: 'connected',
          enabled: true,
          toolCount: 2,
          tools: ['list_issues', 'create_issue'],
        },
      ],
    });
    vi.mocked(sessionMcpApi.toggleServer).mockResolvedValue({
      conversationId: 'conv-1',
      connectedCount: 0,
      totalCount: 1,
      servers: [
        {
          name: 'linear',
          displayName: 'Linear',
          source: 'local',
          transport: 'http',
          status: 'disabled',
          enabled: false,
          toolCount: 2,
          tools: ['list_issues', 'create_issue'],
        },
      ],
    });

    const { rerender } = render(
      <SessionMcpTray open={true} sessionId="conv-1" onClose={onClose} />
    );

    expect(await screen.findByText('Linear')).toBeInTheDocument();
    expect(screen.getByText('1/1')).toBeInTheDocument();

    const toggle = screen.getByRole('switch', { name: 'Toggle Linear' });
    await user.click(toggle);

    await waitFor(() => {
      expect(sessionMcpApi.toggleServer).toHaveBeenCalledWith({
        conversationId: 'conv-1',
        serverName: 'linear',
        enabled: false,
        pluginId: null,
      });
    });
    expect(await screen.findByText('0/1')).toBeInTheDocument();

    // Switching sessions must auto-close the tray.
    onClose.mockClear();
    rerender(
      <SessionMcpTray open={true} sessionId="conv-2" onClose={onClose} />
    );
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
