import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type {
  BotHomeFileContent,
  BotHomeFileEntry,
  BotRecord,
} from 'shared/types';
import { describe, expect, it, vi } from 'vitest';

import { HotkeysProvider } from 'react-hotkeys-hook';
import i18n from '@/i18n';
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
  let entries = [...SAMPLE_ENTRIES];
  let writeSeq = 0;

  const callSpy = vi.fn(
    async (command: string, args?: Record<string, unknown>) => {
      switch (command) {
        case 'bot_v2.home_list_files':
          return entries;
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
          if (!entries.some((entry) => entry.relativePath === relativePath)) {
            entries = [
              ...entries,
              {
                relativePath,
                isDir: false,
                sizeBytes: content.length,
                modifiedAt: '2026-12-01T00:00:00Z',
                sha256: `sha-${relativePath}-${writeSeq}`,
              },
            ];
          }
          const result: BotHomeFileContent = {
            relativePath,
            content,
            sha256: `sha-${relativePath}-${writeSeq}`,
            sizeBytes: content.length,
          };
          return result;
        }
        case 'bot_v2.home_delete_file': {
          const relativePath = String(args?.relativePath ?? '');
          files.delete(relativePath);
          entries = entries.filter(
            (entry) => entry.relativePath !== relativePath
          );
          return true;
        }
        case 'reveal_in_file_manager':
          return null;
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
    <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          {ui}
        </BackendTransportProvider>
      </QueryClientProvider>
    </HotkeysProvider>
  );
}

describe('BotHomeFilesTab', () => {
  it('renders canonical Bot Home tree with special file and directory highlights and navigates files', async () => {
    await i18n.changeLanguage('en');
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

    const tree = screen.getByRole('tree', { name: 'Bot files' });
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
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Soul',
      'AGENTS.md': '<!-- Managed by Dimo Host -->\nBootstrap instructions.',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    const tree = screen.getByRole('tree', { name: 'Bot files' });
    const agentsButton = await within(tree).findByRole('button', {
      name: /AGENTS\.md/i,
    });
    await user.click(agentsButton);

    const agentsEditor = await screen.findByRole('textbox', {
      name: 'Editor for AGENTS.md',
    });
    expect(agentsEditor).toHaveAttribute('readonly');
    expect(screen.getByTestId('host-managed-readonly-badge')).toHaveTextContent(
      'Read-only'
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

  it('tracks dirty state, confirms before switching away while dirty, and saves SOUL.md', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Release Bot\nInitial persona.',
      'MEMORY.md': '# Memory',
    });

    renderWithProviders(
      <BotHomeFilesTab
        botId="bot-1"
        botSlug="release-bot"
        homePath="/home/tester/.dimo/bots/release-bot"
      />,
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

    expect(screen.getByTestId('dirty-indicator')).toHaveTextContent('Unsaved');
    expect(saveButton).toBeEnabled();

    // Switching files while dirty asks for confirmation first
    const tree = screen.getByRole('tree', { name: 'Bot files' });
    await user.click(within(tree).getByRole('button', { name: /MEMORY\.md/i }));
    const confirmDialog = await screen.findByRole('dialog');
    await user.click(
      within(confirmDialog).getByRole('button', { name: /keep editing/i })
    );
    expect(
      screen.getByRole('textbox', { name: 'Editor for SOUL.md' })
    ).toHaveValue('# Release Bot\nUpdated persona rules.');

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

    // Open Folder calls reveal_in_file_manager
    await user.click(screen.getByRole('button', { name: /open folder/i }));
    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('reveal_in_file_manager', {
        path: '/home/tester/.dimo/bots/release-bot',
      });
    });
  });

  it('supports exporting and importing .dimo-bot.zip bundles', async () => {
    await i18n.changeLanguage('en');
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

    await user.click(screen.getByRole('button', { name: /^export$/i }));
    const exportPathInput = screen.getByLabelText(/export destination/i);
    await user.clear(exportPathInput);
    await user.type(exportPathInput, '/tmp/custom.dimo-bot.zip');
    const exportButtons = screen.getAllByRole('button', { name: /^export$/i });
    await user.click(exportButtons[exportButtons.length - 1]);

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.export_bundle', {
        botId: 'bot-1',
        destZipPath: '/tmp/custom.dimo-bot.zip',
      });
    });
    expect(await screen.findByText(/exported 7 files to/i)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /^import$/i }));
    await user.type(
      screen.getByLabelText(/import archive/i),
      '/tmp/shared.dimo-bot.zip'
    );
    await user.type(screen.getByLabelText(/override folder name/i), 'qa-bot');
    const importButtons = screen.getAllByRole('button', { name: /^import$/i });
    await user.click(importButtons[importButtons.length - 1]);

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

  it('toggles Markdown preview while preserving unsaved edits and uploads files into collection/', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Release Bot\n\n- Keep builds green.',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    const soulEditor = await screen.findByRole('textbox', {
      name: 'Editor for SOUL.md',
    });
    await user.type(soulEditor, '\n- Always run tests.');

    const toggle = screen.getByTestId('home-file-preview-toggle');
    await user.click(within(toggle).getByRole('button', { name: 'Preview' }));

    const preview = await screen.findByTestId('home-file-markdown-preview');
    expect(preview).toHaveTextContent('Release Bot');
    expect(preview).toHaveTextContent('Always run tests.');

    await user.click(within(toggle).getByRole('button', { name: 'Edit' }));
    expect(
      screen.getByRole('textbox', { name: 'Editor for SOUL.md' })
    ).toHaveValue('# Release Bot\n\n- Keep builds green.\n- Always run tests.');

    // Save first so uploading can switch selection cleanly
    await user.click(screen.getByRole('button', { name: /^save$/i }));
    await waitFor(() => {
      expect(screen.queryByTestId('dirty-indicator')).not.toBeInTheDocument();
    });

    const uploadInput = screen.getByLabelText(
      'Upload files to bot collection'
    ) as HTMLInputElement;
    const uploadedFile = new File(['# Runbook\nCheck metrics.'], 'runbook.md', {
      type: 'text/markdown',
    });
    await user.upload(uploadInput, uploadedFile);

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.home_write_file', {
        botId: 'bot-1',
        relativePath: 'collection/runbook.md',
        content: '# Runbook\nCheck metrics.',
      });
    });
    expect(
      await screen.findByText(/uploaded 1 file\(s\) to collection\//i)
    ).toBeInTheDocument();
  });

  it('hides delete action for host-managed files and deletes user files after confirmation', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Release Bot',
      'AGENTS.md': '<!-- Managed by Dimo Host -->\nBootstrap.',
      'MEMORY.md': '# Memory',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    const tree = screen.getByRole('tree', { name: 'Bot files' });
    await within(tree).findByText('SOUL.md');

    // Host-managed AGENTS.md must not render a delete button
    await user.click(within(tree).getByRole('button', { name: /AGENTS\.md/i }));
    await screen.findByRole('textbox', { name: 'Editor for AGENTS.md' });
    expect(
      screen.queryByTestId('home-file-delete-btn')
    ).not.toBeInTheDocument();

    // User-editable SOUL.md shows delete button and requires confirmation
    await user.click(within(tree).getByRole('button', { name: /SOUL\.md/i }));
    await screen.findByRole('textbox', { name: 'Editor for SOUL.md' });

    await user.click(screen.getByTestId('home-file-delete-btn'));
    const confirmDialog = await screen.findByRole('dialog');
    await user.click(
      within(confirmDialog).getByTestId('home-file-delete-confirm-btn')
    );

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.home_delete_file', {
        botId: 'bot-1',
        relativePath: 'SOUL.md',
      });
    });

    await waitFor(() => {
      expect(within(tree).queryByText('SOUL.md')).not.toBeInTheDocument();
    });
  });
});
