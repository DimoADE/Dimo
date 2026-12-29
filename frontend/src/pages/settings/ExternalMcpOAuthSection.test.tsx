import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { McpOAuthGrantSummary } from '@/lib/api/mcpOAuth';

const listMcpOAuthGrants = vi.hoisted(() =>
  vi.fn<() => Promise<McpOAuthGrantSummary[]>>()
);
const revokeMcpOAuthGrant = vi.hoisted(() =>
  vi.fn<(grantId: string) => Promise<void>>()
);

vi.mock('@/lib/api/mcpOAuth', async () => {
  const actual =
    await vi.importActual<typeof import('@/lib/api/mcpOAuth')>(
      '@/lib/api/mcpOAuth'
    );
  return {
    ...actual,
    listMcpOAuthGrants: () => listMcpOAuthGrants(),
    revokeMcpOAuthGrant: (grantId: string) => revokeMcpOAuthGrant(grantId),
  };
});

import { ExternalMcpOAuthSection } from './ExternalMcpOAuthSection';

function sampleGrant(
  overrides: Partial<McpOAuthGrantSummary> = {}
): McpOAuthGrantSummary {
  return {
    grant_id: 'grant-1',
    client_id: 'client-claude',
    client_name: 'Claude Code',
    scope: 'mcp:operate',
    created_at: '2026-12-01T08:00:00Z',
    last_used_at: '2026-12-02T04:30:00Z',
    last_rotated_at: '2026-12-02T04:30:00Z',
    access_token_expires_at: '2026-12-02T05:30:00Z',
    revoked_at: null,
    active: true,
    ...overrides,
  };
}

describe('ExternalMcpOAuthSection', () => {
  beforeEach(() => {
    listMcpOAuthGrants.mockReset();
    revokeMcpOAuthGrant.mockReset();
    listMcpOAuthGrants.mockResolvedValue([]);
    revokeMcpOAuthGrant.mockResolvedValue();
  });

  it('renders endpoint URL and Claude Code + Codex setup snippets with copy support', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });

    render(<ExternalMcpOAuthSection origin="http://127.0.0.1:43210" />);

    expect(screen.getByTestId('external-mcp-endpoint-url')).toHaveTextContent(
      'http://127.0.0.1:43210/mcp'
    );

    const claudeSnippet = screen.getByTestId(
      'external-mcp-snippet-claude-code'
    );
    expect(claudeSnippet).toHaveTextContent(
      'claude mcp add --transport http dimo http://127.0.0.1:43210/mcp'
    );
    expect(claudeSnippet).toHaveTextContent('claude mcp login dimo');

    const codexSnippet = screen.getByTestId('external-mcp-snippet-codex');
    expect(codexSnippet).toHaveTextContent(
      'codex mcp add dimo --url http://127.0.0.1:43210/mcp'
    );
    expect(codexSnippet).toHaveTextContent('codex mcp login dimo');

    fireEvent.click(screen.getByRole('button', { name: /复制 MCP 端点地址/ }));
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith('http://127.0.0.1:43210/mcp')
    );

    fireEvent.click(screen.getByRole('button', { name: /复制 Claude Code/ }));
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith(
        'claude mcp add --transport http dimo http://127.0.0.1:43210/mcp\nclaude mcp login dimo'
      )
    );
  });

  it('lists active authorized clients with scope badges and revokes a grant on click', async () => {
    listMcpOAuthGrants.mockResolvedValue([
      sampleGrant({
        grant_id: 'grant-1',
        client_name: 'Claude Code',
        scope: 'mcp:operate',
      }),
      sampleGrant({
        grant_id: 'grant-2',
        client_name: 'Codex CLI',
        scope: 'mcp:read',
        last_used_at: null,
      }),
      sampleGrant({
        grant_id: 'grant-revoked',
        client_name: 'Revoked Client',
        scope: 'mcp:full',
        active: false,
        revoked_at: '2026-12-01T10:00:00Z',
      }),
    ]);

    render(<ExternalMcpOAuthSection origin="http://127.0.0.1:43210" />);

    expect(
      await screen.findByTestId('external-mcp-grant-grant-1')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('external-mcp-grant-grant-2')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('external-mcp-grant-grant-revoked')
    ).not.toBeInTheDocument();
    expect(screen.getByTestId('external-mcp-grants-count')).toHaveTextContent(
      '2'
    );
    expect(
      screen.getByTestId('external-mcp-grant-scope-grant-1')
    ).toHaveTextContent('mcp:operate');
    expect(
      screen.getByTestId('external-mcp-grant-scope-grant-2')
    ).toHaveTextContent('mcp:read');

    const revokeButtons = screen.getAllByRole('button', { name: '撤销' });
    fireEvent.click(revokeButtons[0]!);

    await waitFor(() =>
      expect(revokeMcpOAuthGrant).toHaveBeenCalledWith('grant-1')
    );
    await waitFor(() =>
      expect(
        screen.queryByTestId('external-mcp-grant-grant-1')
      ).not.toBeInTheDocument()
    );
    expect(screen.getByTestId('external-mcp-grants-count')).toHaveTextContent(
      '1'
    );
  });
});
