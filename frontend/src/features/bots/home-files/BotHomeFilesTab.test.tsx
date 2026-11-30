import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type {
  BotHomeFileContent,
  BotHomeFileEntry,
  BotRecord,
} from 'shared/types';
import { describe, expect, it, vi } from 'vitest';

import {
  type BackendTransport,
  BackendTransportProvider,
} from '@/lib/transport';

import { BotHomeFilesTab } from './BotHomeFilesTab';

const SAMPLE_ENTRIES: BotHomeFileEntry[] = [
  {
    relativePath: 'SOUL.md',
    isDir: false,
    sizeBytes: 240,
    modifiedAt: '2026-11-30T08:00:00Z',
    sha256: 'soul1111aaaa',
  },
  {
    relativePath: 'MEMORY.md',
    isDir: false,
    sizeBytes: 512,
    modifiedAt: '2026-11-30T08:00:00Z',
    sha256: 'mem2222bbbb',
  },
  {
    relativePath: 'connectors.json',
    isDir: false,
    sizeBytes: 180,
    modifiedAt: '2026-11-30T08:00:00Z',
    sha256: 'conn3333cccc',
  },
  {
    relativePath: 'AGENTS.md',
    isDir: false,
    sizeBytes: 310,
    modifiedAt: '2026-11-30T08:00:00Z',
    sha256: 'agnt4444dddd',
  },
  {
    relativePath: 'skills',
    isDir: true,
    sizeBytes: 0,
    modifiedAt: null,
    sha256: null,
  },
  {
    relativePath: 'skills/triage/SKILL.md',
    isDir: false,
    sizeBytes: 145,
    modifiedAt: '2026-11-30T08:00:00Z',
    sha256: 'skl5555eeee',
  },
  {
    relativePath: 'automations',
    isDir: true,
    sizeBytes: 0,
    modifiedAt: null,
    sha256: null,
  },
  {
    relativePath: 'automations/memory-tidy-up.json',
    isDir: false,
    sizeBytes: 120,
    modifiedAt: '2026-11-30T08:00:00Z',
    sha256: 'auto6666ffff',
  },
  {
    relativePath: 'artifacts',
    isDir: true,
    sizeBytes: 0,
    modifiedAt: null,
    sha256: null,
  },
  {
    relativePath: 'collection',
    isDir: true,
    sizeBytes: 0,
    modifiedAt: null,
    sha256: null,
  },
];

function createMockTransport(initialFiles: Record<string, string>): {
  transport: BackendTransport;
  callSpy: ReturnType<typeof vi.fn>;
} {
  const files = new Map<string, string>(Object.entries(initialFiles));
  let writeSeq = 0;

  const callSpy = vi.fn(
    async (command: string, args?: Record<string, unknown>) => {
      switch (command) {
        case 'bot_v2.home_list_files':
          return SAMPLE_ENTRIES;
        case 'bot_v2.home_read_file': {
          const relativePath = String(args?.relativePath ?? '');
          const content = files.get(relativePath) ?? '';
          const result: BotHomeFileContent = {
            relativePath,
            content,
            sha256: `sha-${relativePath}-${writeSeq}`,
            sizeBytes: content.length,
          };
          return result;
        }
        case 'bot_v2.home_write_file': {
          const relativePath = String(args?.relativePath ?? '');
          const content = String(args?.content ?? '');
          writeSeq += 1;
          files.set(relativePath, content);
          const result: BotHomeFileContent = {
            relativePath,
            content,
            sha256: `sha-${relativePath}-${writeSeq}`,
            sizeBytes: content.length,
          };
          return result;
        }
        case 'bot_v2.export_bundle':
          return {
            botId: String(args?.botId ?? 'bot-1'),
            archivePath: String(
              args?.destZipPath ?? '/tmp/release-bot.dimo-bot.zip'
            ),
            fileCount: 7,
            sha256: 'zip9999aaaa',
          };
        case 'bot_v2.import_bundle': {
          const imported: BotRecord = {
            id: 'bot-imported-1',
            slug: String(args?.overrideSlug ?? 'imported-bot'),
            name: String(args?.overrideName ?? 'Imported Bot'),
            homePath: '~/.dimo/bots/imported-bot',
            defaultAgentId: 'claude-code',
            defaultModel: null,
            status: 'active',
            createdAt: '2026-11-30T09:00:00Z',
            updatedAt: '2026-11-30T09:00:00Z',
          };
          return imported;
        }
        default:
          throw new Error(`Unexpected command: ${command}`);
      }
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call: callSpy,
  };

  return { transport, callSpy };
}

function renderWithProviders(
  ui: React.ReactElement,
  transport: BackendTransport
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });

  return render(
    <QueryClientProvider client={queryClient}>
      <BackendTransportProvider transport={transport}>
        {ui}
      </BackendTransportProvider>
    </QueryClientProvider>
  );
}

describe('BotHomeFilesTab', () => {
  it('renders canonical Bot Home tree with special file and directory highlights and navigates files', async () => {
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Release Bot\n\n## Never\n- Never force push main.',
      'MEMORY.md': '- Always run cargo test before merge.',
      'connectors.json': '{"mcpServers": []}',
      'AGENTS.md': '<!-- Managed by Dimo Host -->\nRead SOUL.md and MEMORY.md.',
      'skills/triage/SKILL.md': '# Triage Skill',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    const tree = screen.getByRole('tree', { name: 'Bot Home files' });
    expect(await within(tree).findByText('SOUL.md')).toBeInTheDocument();
    expect(within(tree).getByText('MEMORY.md')).toBeInTheDocument();
    expect(within(tree).getByText('connectors.json')).toBeInTheDocument();
    expect(within(tree).getByText('AGENTS.md')).toBeInTheDocument();
    expect(within(tree).getByText('skills/')).toBeInTheDocument();
    expect(within(tree).getByText('automations/')).toBeInTheDocument();
    expect(within(tree).getByText('artifacts/')).toBeInTheDocument();
    expect(within(tree).getByText('collection/')).toBeInTheDocument();

    const soulEditor = await screen.findByRole('textbox', {
      name: 'Editor for SOUL.md',
    });
    expect(soulEditor).toHaveValue(
      '# Release Bot\n\n## Never\n- Never force push main.'
    );

    await user.click(
      within(tree).getByRole('button', { name: /connectors\.json/i })
    );

    const connectorsEditor = await screen.findByRole('textbox', {
      name: 'Editor for connectors.json',
    });
    expect(connectorsEditor).toHaveValue('{"mcpServers": []}');
    expect(callSpy).toHaveBeenCalledWith('bot_v2.home_read_file', {
      botId: 'bot-1',
      relativePath: 'connectors.json',
    });
  });

  it('enforces Host-managed read-only guard on AGENTS.md', async () => {
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Soul',
      'AGENTS.md': '<!-- Managed by Dimo Host -->\nBootstrap instructions.',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    const tree = screen.getByRole('tree', { name: 'Bot Home files' });
    const agentsButton = await within(tree).findByRole('button', {
      name: /AGENTS\.md/i,
    });
    await user.click(agentsButton);

    const agentsEditor = await screen.findByRole('textbox', {
      name: 'Editor for AGENTS.md',
    });
    expect(agentsEditor).toHaveAttribute('readonly');
    expect(screen.getByTestId('host-managed-readonly-badge')).toHaveTextContent(
      'Host-managed · Read-only'
    );
    expect(
      screen.queryByRole('button', { name: /^save$/i })
    ).not.toBeInTheDocument();

    await user.type(agentsEditor, 'attempted edit');
    expect(agentsEditor).toHaveValue(
      '<!-- Managed by Dimo Host -->\nBootstrap instructions.'
    );
    expect(callSpy).not.toHaveBeenCalledWith(
      'bot_v2.home_write_file',
      expect.anything()
    );
  });

  it('tracks dirty state and atomically saves edits to SOUL.md', async () => {
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Release Bot\nInitial persona.',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    const soulEditor = await screen.findByRole('textbox', {
      name: 'Editor for SOUL.md',
    });
    const saveButton = screen.getByRole('button', { name: /^save$/i });
    expect(saveButton).toBeDisabled();
    expect(screen.queryByTestId('dirty-indicator')).not.toBeInTheDocument();

    await user.clear(soulEditor);
    await user.type(soulEditor, '# Release Bot\nUpdated persona rules.');

    expect(screen.getByTestId('dirty-indicator')).toHaveTextContent(
      'Unsaved changes'
    );
    expect(saveButton).toBeEnabled();

    await user.click(saveButton);

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.home_write_file', {
        botId: 'bot-1',
        relativePath: 'SOUL.md',
        content: '# Release Bot\nUpdated persona rules.',
      });
    });

    await waitFor(() => {
      expect(screen.queryByTestId('dirty-indicator')).not.toBeInTheDocument();
    });
    expect(saveButton).toBeDisabled();
  });

  it('supports exporting and importing .dimo-bot.zip bundles', async () => {
    const user = userEvent.setup();
    const onImportedBot = vi.fn();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Release Bot',
    });

    renderWithProviders(
      <BotHomeFilesTab
        botId="bot-1"
        botSlug="release-bot"
        onImportedBot={onImportedBot}
      />,
      transport
    );

    await screen.findByRole('textbox', { name: 'Editor for SOUL.md' });

    await user.click(screen.getByRole('button', { name: /export bundle/i }));
    const exportPathInput = screen.getByLabelText('Export archive path');
    await user.clear(exportPathInput);
    await user.type(exportPathInput, '/tmp/custom.dimo-bot.zip');
    await user.click(screen.getByRole('button', { name: /^export$/i }));

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.export_bundle', {
        botId: 'bot-1',
        destZipPath: '/tmp/custom.dimo-bot.zip',
      });
    });
    expect(await screen.findByText(/exported 7 files to/i)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /import bundle/i }));
    await user.type(
      screen.getByLabelText('Import archive path'),
      '/tmp/shared.dimo-bot.zip'
    );
    await user.type(screen.getByLabelText('Override slug'), 'qa-bot');
    await user.click(screen.getByRole('button', { name: /^import$/i }));

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.import_bundle', {
        archivePath: '/tmp/shared.dimo-bot.zip',
        overrideSlug: 'qa-bot',
        overrideName: null,
      });
    });
    expect(onImportedBot).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'bot-imported-1', slug: 'qa-bot' })
    );
  });
});
