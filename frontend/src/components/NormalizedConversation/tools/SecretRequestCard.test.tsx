import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  PendingSecretRequest,
  SecretResolutionSummary,
} from '@/lib/api/secrets';
import type { ToolResultBlock, ToolUseBlock } from '../messageTurnBlocks';

const listPendingSecretRequests = vi.hoisted(() =>
  vi.fn<(conversationId: string) => Promise<PendingSecretRequest[]>>()
);
const submitSecretRequest = vi.hoisted(() =>
  vi.fn<
    (
      requestId: string,
      values: Record<string, string>
    ) => Promise<SecretResolutionSummary>
  >()
);
const declineSecretRequest = vi.hoisted(() =>
  vi.fn<(requestId: string) => Promise<void>>()
);

vi.mock('@/lib/api/secrets', () => ({
  listPendingSecretRequests: (conversationId: string) =>
    listPendingSecretRequests(conversationId),
  submitSecretRequest: (requestId: string, values: Record<string, string>) =>
    submitSecretRequest(requestId, values),
  declineSecretRequest: (requestId: string) => declineSecretRequest(requestId),
}));

import {
  SecretRequestCard,
  isRequestSecretToolName,
} from './SecretRequestCard';

function makePendingRequest(
  overrides: Partial<PendingSecretRequest> = {}
): PendingSecretRequest {
  return {
    request_id: 'req-secret-1',
    conversation_id: 'conv-123',
    spec: {
      title: 'Deploy credentials',
      reason: 'Authenticate with the staging registry.',
      fields: [
        {
          id: 'api_token',
          label: 'API Token',
          description: 'Scoped deployment token',
          required: true,
          placeholder: 'tok_...',
          delivery: 'secret_ref',
        },
        {
          id: 'tls_cert',
          label: 'TLS Certificate',
          description: 'Optional client certificate',
          required: false,
          placeholder: null,
          delivery: 'file',
        },
      ],
    },
    created_at: '2026-12-02T05:00:00Z',
    expires_at: '2026-12-02T05:30:00Z',
    ...overrides,
  };
}

function makeToolUse(input: unknown): ToolUseBlock {
  return {
    type: 'tool_use',
    tool_use_id: 'tool-secret-1',
    tool_name: 'mcp__Dimo-superagent-mcp__request_secret',
    kind: null,
    input_preview: JSON.stringify(input),
    meta: null,
  };
}

function makeToolResult(output: unknown, isError = false): ToolResultBlock {
  return {
    type: 'tool_result',
    tool_use_id: 'tool-secret-1',
    output_preview:
      typeof output === 'string' ? output : JSON.stringify(output),
    is_error: isError,
    agent_stats: null,
  };
}

describe('SecretRequestCard', () => {
  beforeEach(() => {
    listPendingSecretRequests.mockReset();
    submitSecretRequest.mockReset();
    declineSecretRequest.mockReset();
    listPendingSecretRequests.mockResolvedValue([]);
  });

  it('recognizes standalone and namespaced request_secret tool names', () => {
    expect(isRequestSecretToolName('request_secret')).toBe(true);
    expect(
      isRequestSecretToolName('mcp__Dimo-superagent-mcp__request_secret')
    ).toBe(true);
    expect(isRequestSecretToolName('Dimo-superagent-mcp:request_secret')).toBe(
      true
    );
    expect(isRequestSecretToolName('ask_user_question')).toBe(false);
  });

  it('renders password-masked inputs with show/hide toggle, delivery badges, and allows omitting optional fields', async () => {
    const pending = makePendingRequest();
    const summary: SecretResolutionSummary = {
      request_id: pending.request_id,
      conversation_id: pending.conversation_id,
      fields: [
        {
          delivery: 'secret_ref',
          field_id: 'api_token',
          secret_ref: 'sec_1234',
          expires_at: '2026-12-02T05:15:00Z',
        },
        {
          delivery: 'omitted',
          field_id: 'tls_cert',
        },
      ],
    };
    submitSecretRequest.mockResolvedValue(summary);

    render(<SecretRequestCard pendingRequest={pending} />);

    const apiInput = screen.getByLabelText(/API Token/, {
      selector: 'input',
    }) as HTMLInputElement;
    const certInput = screen.getByLabelText(/TLS Certificate/, {
      selector: 'input',
    }) as HTMLInputElement;

    expect(apiInput.type).toBe('password');
    expect(apiInput).toHaveAttribute('autocomplete', 'off');
    expect(apiInput).toHaveAttribute('spellcheck', 'false');
    expect(certInput.type).toBe('password');

    expect(
      screen.getByTestId('secret-field-delivery-api_token')
    ).toHaveTextContent('secret_ref');
    expect(
      screen.getByTestId('secret-field-delivery-tls_cert')
    ).toHaveTextContent('file');

    const submitButton = screen.getByRole('button', { name: '提交' });
    expect(submitButton).toBeDisabled();

    // Show/hide toggle reveals and re-masks input.
    fireEvent.click(screen.getByRole('button', { name: '显示 API Token' }));
    expect(apiInput.type).toBe('text');
    fireEvent.click(screen.getByRole('button', { name: '隐藏 API Token' }));
    expect(apiInput.type).toBe('password');

    // Fill only the required field; optional field remains empty and does not block submit.
    const secretPlaintext = 'super-secret-value-999';
    fireEvent.change(apiInput, { target: { value: secretPlaintext } });
    expect(submitButton).not.toBeDisabled();

    fireEvent.click(submitButton);

    await waitFor(() =>
      expect(submitSecretRequest).toHaveBeenCalledWith('req-secret-1', {
        api_token: secretPlaintext,
      })
    );

    // Transitions to compact confirmed state with delivery badges and NEVER renders plaintext.
    expect(
      await screen.findByTestId('secret-request-summary')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('secret-delivery-badge-api_token')
    ).toHaveAttribute('data-delivery', 'secret_ref');
    expect(
      screen.getByTestId('secret-delivery-badge-tls_cert')
    ).toHaveAttribute('data-delivery', 'omitted');
    expect(screen.queryByText(secretPlaintext)).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/API Token/)).not.toBeInTheDocument();
  });

  it('fetches pending secret request by conversationId and supports declining', async () => {
    const pending = makePendingRequest();
    listPendingSecretRequests.mockResolvedValue([pending]);
    declineSecretRequest.mockResolvedValue();

    render(
      <SecretRequestCard
        use={makeToolUse(pending.spec)}
        conversationId="conv-123"
      />
    );

    await waitFor(() =>
      expect(listPendingSecretRequests).toHaveBeenCalledWith('conv-123')
    );

    const declineButton = await screen.findByRole('button', { name: '拒绝' });
    fireEvent.click(declineButton);

    await waitFor(() =>
      expect(declineSecretRequest).toHaveBeenCalledWith('req-secret-1')
    );

    expect(
      await screen.findByTestId('secret-request-status')
    ).toHaveTextContent('已拒绝');
    expect(
      screen.queryByRole('button', { name: '提交' })
    ).not.toBeInTheDocument();
  });

  it('renders a read-only summary for completed historical tool blocks without inputs', () => {
    const pending = makePendingRequest();
    render(
      <SecretRequestCard
        use={makeToolUse(pending.spec)}
        result={makeToolResult({
          request_id: 'req-hist-1',
          conversation_id: 'conv-123',
          fields: [
            {
              delivery: 'secret_ref',
              field_id: 'api_token',
              secret_ref: 'sec_hist',
              expires_at: '2026-12-02T05:15:00Z',
            },
            {
              delivery: 'file',
              field_id: 'tls_cert',
              file_path: '/tmp/dimo-secret/cert',
              trailing_newline: false,
              expires_at: '2026-12-03T05:00:00Z',
            },
          ],
        })}
        conversationId="conv-123"
      />
    );

    expect(listPendingSecretRequests).not.toHaveBeenCalled();
    expect(screen.getByTestId('secret-request-card')).toHaveAttribute(
      'data-status',
      'submitted'
    );
    expect(
      screen.getByTestId('secret-delivery-badge-api_token')
    ).toHaveAttribute('data-delivery', 'secret_ref');
    expect(
      screen.getByTestId('secret-delivery-badge-tls_cert')
    ).toHaveAttribute('data-delivery', 'file');
    expect(screen.queryByLabelText(/API Token/)).not.toBeInTheDocument();
  });

  it('renders declined badge for historical declined request_secret tool blocks', () => {
    const pending = makePendingRequest();
    render(
      <SecretRequestCard
        use={makeToolUse(pending.spec)}
        result={makeToolResult({
          status: 'declined',
          request_id: 'req-hist-2',
        })}
      />
    );

    expect(screen.getByTestId('secret-request-card')).toHaveAttribute(
      'data-status',
      'declined'
    );
    expect(screen.getByTestId('secret-request-status')).toHaveTextContent(
      '已拒绝'
    );
    expect(screen.queryByLabelText(/API Token/)).not.toBeInTheDocument();
  });
});
