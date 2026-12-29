import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type {
  BotHomeFileContent,
  BotHomeFileEntry,
  BotRecord,
} from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { HotkeysProvider } from 'react-hotkeys-hook';
import i18n from '@/i18n';
import {
  type BackendTransport,
  BackendTransportProvider,
} from '@/lib/transport';

import { BotHomeFilesTab } from './BotHomeFilesTab';

const hostFsMocks = vi.hoisted(() => ({
  pickHostFile: vi.fn(),
  pickHostSavePath: vi.fn(),
}));

vi.mock('@/lib/hostFs', () => ({
  pickHostFile: hostFsMocks.pickHostFile,
  pickHostSavePath: hostFsMocks.pickHostSavePath,
}));

vi.mock('@/components/previews/MarkdownRichTextEditor', () => ({
  default: ({
    markdown,
    label,
    workspacePath,
    isReadOnly,
    onMarkdownChange,
    onSave,
  }: {
    markdown: string;
    label: string;
    workspacePath: string | null;
    isReadOnly?: boolean;
    onMarkdownChange: (markdown: string) => void;
    onSave: () => void;
  }) => (
    <div
      data-testid="astryx-rich-text-editor"
      data-value={markdown}
      data-workspace-path={workspacePath ?? ''}
      data-readonly={isReadOnly ? 'true' : 'false'}
    >
      <div>{markdown}</div>
      <textarea
        aria-label={label}
        readOnly={isReadOnly}
        value={markdown}
        onChange={(event) => {
          if (!isReadOnly) onMarkdownChange(event.target.value);
        }}
        onKeyDown={(event) => {
          if (!isReadOnly && event.ctrlKey && event.key === 's') onSave();
        }}
      />
    </div>
  ),
}));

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
  let entries: BotHomeFileEntry[] = [...SAMPLE_ENTRIES];
  for (const [relativePath, content] of files.entries()) {
    if (!entries.some((entry) => entry.relativePath === relativePath)) {
      entries.push({
        relativePath,
        isDir: false,
        sizeBytes: content.length,
        modifiedAt: '2026-11-30T08:00:00Z',
        sha256: `init-${relativePath}`,
      });
    }
  }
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
  beforeEach(() => {
    hostFsMocks.pickHostFile.mockReset();
    hostFsMocks.pickHostSavePath.mockReset();
  });

  it('renders clean Bot Home tree without search or path, supports interactive empty folders, and shows breadcrumb + default Markdown rich text', async () => {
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
      <BotHomeFilesTab
        botId="bot-1"
        botSlug="release-bot"
        homePath="/home/tester/.dimo/bots/release-bot"
      />,
      transport
    );

    expect(
      screen.queryByText('/home/tester/.dimo/bots/release-bot')
    ).not.toBeInTheDocument();
    expect(screen.queryByRole('searchbox')).not.toBeInTheDocument();

    const dropzone = screen.getByTestId('home-files-dropzone');
    expect(dropzone.className).not.toContain('settings-surface');
    expect(dropzone.className).not.toContain('rounded-lg');

    const treePane = screen.getByTestId('home-files-tree-pane');
    expect(treePane.className).not.toContain('bg-[var(--surface-sidebar)]');
    expect(screen.getByTestId('home-file-tree-list')).toBeInTheDocument();

    const tree = screen.getByRole('tree', { name: 'Bot files' });
    expect(await within(tree).findByText('SOUL.md')).toBeInTheDocument();
    expect(within(tree).getByText('MEMORY.md')).toBeInTheDocument();
    expect(within(tree).getByText('connectors.json')).toBeInTheDocument();
    expect(within(tree).getByText('AGENTS.md')).toBeInTheDocument();
    expect(within(tree).getByText('skills')).toBeInTheDocument();
    expect(within(tree).getByText('automations')).toBeInTheDocument();
    expect(within(tree).getByText('artifacts')).toBeInTheDocument();
    expect(within(tree).getByText('collection')).toBeInTheDocument();

    // Non-empty directory toggles chevron + closed/open folder icons
    const skillsItem = within(tree)
      .getByText('skills')
      .closest('[role="treeitem"]');
    expect(skillsItem).not.toBeNull();
    expect(
      skillsItem?.querySelector(
        '[data-home-tree-dir-icon] .home-tree-folder-closed'
      )
    ).not.toBeNull();
    expect(
      skillsItem?.querySelector(
        '[data-home-tree-dir-icon] .home-tree-folder-open'
      )
    ).not.toBeNull();
    const skillsChevron = skillsItem?.querySelector(
      '.astryx-tree-list-chevron'
    );
    expect(skillsChevron).toHaveClass('expanded');
    await user.click(skillsChevron as HTMLElement);
    expect(skillsChevron).toHaveClass('collapsed');
    await user.click(skillsChevron as HTMLElement);
    expect(skillsChevron).toHaveClass('expanded');

    // Empty directory is clickable and toggles closed -> open -> closed folder icon
    const artifactsButton = within(tree).getByRole('button', {
      name: /^artifacts$/i,
    });
    const artifactsItem = artifactsButton.closest('[role="treeitem"]');
    expect(
      artifactsItem?.querySelector('[data-home-tree-dir-icon]')
    ).toHaveAttribute('data-empty-dir-open', 'false');
    await user.click(artifactsButton);
    expect(
      artifactsItem?.querySelector('[data-home-tree-dir-icon]')
    ).toHaveAttribute('data-empty-dir-open', 'true');
    expect(
      artifactsItem?.querySelector('.home-tree-folder-open')
    ).not.toBeNull();
    await user.click(artifactsButton);
    expect(
      artifactsItem?.querySelector('[data-home-tree-dir-icon]')
    ).toHaveAttribute('data-empty-dir-open', 'false');

    // Markdown defaults directly to rich text preview without Edit/Preview toggle or Save/Delete buttons
    const preview = await screen.findByTestId('home-file-markdown-preview');
    expect(preview.className).not.toContain('rounded-md');
    expect(preview.className).not.toContain('border ');
    const richText = await within(preview).findByTestId(
      'astryx-rich-text-editor'
    );
    expect(richText).toHaveAttribute('data-readonly', 'false');
    expect(
      screen.queryByTestId('home-file-preview-toggle')
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole('button', { name: /^save$/i })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole('button', { name: /^delete$/i })
    ).not.toBeInTheDocument();
    expect(screen.getByTestId('home-file-breadcrumb')).toHaveTextContent(
      'SOUL.md'
    );

    // Selecting a nested file renders breadcrumb path segments
    const triageChevron = within(tree)
      .getByText('triage')
      .closest('[role="treeitem"]')
      ?.querySelector('.astryx-tree-list-chevron');
    if (triageChevron?.classList.contains('collapsed')) {
      await user.click(triageChevron as HTMLElement);
    }
    await user.click(within(tree).getByRole('button', { name: /SKILL\.md/i }));
    const breadcrumb = await screen.findByTestId('home-file-breadcrumb');
    expect(within(breadcrumb).getByText('skills')).toBeInTheDocument();
    expect(within(breadcrumb).getByText('triage')).toBeInTheDocument();
    expect(within(breadcrumb).getByText('SKILL.md')).toBeInTheDocument();

    // Non-markdown files render monospace textarea editor directly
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

  it('enforces Host-managed read-only guard on AGENTS.md in rich text view', async () => {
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

    const preview = await screen.findByTestId('home-file-markdown-preview');
    const richText = await within(preview).findByTestId(
      'astryx-rich-text-editor'
    );
    expect(richText).toHaveAttribute('data-readonly', 'true');
    const agentsEditor = within(richText).getByRole('textbox', {
      name: 'Editor for AGENTS.md',
    });
    expect(agentsEditor).toHaveAttribute('readonly');
    expect(screen.getByTestId('host-managed-readonly-badge')).toHaveTextContent(
      'Read-only'
    );

    await user.type(agentsEditor, 'attempted edit');
    expect(agentsEditor).toHaveValue(
      '<!-- Managed by Dimo Host -->\nBootstrap instructions.'
    );
    expect(callSpy).not.toHaveBeenCalledWith(
      'bot_v2.home_write_file',
      expect.anything()
    );
  });

  it('auto-saves edits to SOUL.md and opens folder from overflow menu', async () => {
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
    await user.clear(soulEditor);
    await user.type(soulEditor, '# Release Bot\nUpdated persona rules.');

    await waitFor(
      () => {
        expect(callSpy).toHaveBeenCalledWith('bot_v2.home_write_file', {
          botId: 'bot-1',
          relativePath: 'SOUL.md',
          content: '# Release Bot\nUpdated persona rules.',
        });
      },
      { timeout: 3000 }
    );
    expect(
      await screen.findByTestId('autosave-status-saved')
    ).toHaveTextContent('Saved');

    // Editing and switching files immediately flushes the pending auto-save without a blocking modal
    await user.type(soulEditor, '\n- Auto flushed.');
    const tree = screen.getByRole('tree', { name: 'Bot files' });
    await user.click(within(tree).getByRole('button', { name: /MEMORY\.md/i }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.home_write_file', {
        botId: 'bot-1',
        relativePath: 'SOUL.md',
        content: '# Release Bot\nUpdated persona rules.\n- Auto flushed.',
      });
    });

    // Open Folder is tucked inside the vertical three-dot overflow menu
    expect(
      screen.queryByRole('button', { name: /open folder/i })
    ).not.toBeInTheDocument();
    await user.click(screen.getByTestId('home-files-more-actions'));
    await user.click(
      await screen.findByRole('menuitem', { name: /open folder/i })
    );
    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('reveal_in_file_manager', {
        path: '/home/tester/.dimo/bots/release-bot',
      });
    });
  });

  it('supports exporting and importing .dimo-bot.zip bundles from the overflow menu', async () => {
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

    expect(
      screen.queryByRole('button', { name: /^export$/i })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole('button', { name: /^import$/i })
    ).not.toBeInTheDocument();

    await user.click(screen.getByTestId('home-files-more-actions'));
    await user.click(
      await screen.findByRole('menuitem', { name: /^export$/i })
    );
    const exportPathInput = screen.getByLabelText(/export destination/i);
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

    await user.click(screen.getByTestId('home-files-more-actions'));
    await user.click(
      await screen.findByRole('menuitem', { name: /^import$/i })
    );
    await user.type(
      screen.getByLabelText(/import archive/i),
      '/tmp/shared.dimo-bot.zip'
    );
    await user.type(screen.getByLabelText(/override folder name/i), 'qa-bot');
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

  it('uploads Markdown files into collection/ and opens them directly in rich text view', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Release Bot\n\n- Keep builds green.',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    await screen.findByTestId('astryx-rich-text-editor');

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
    const breadcrumb = await screen.findByTestId('home-file-breadcrumb');
    expect(within(breadcrumb).getByText('collection')).toBeInTheDocument();
    expect(within(breadcrumb).getByText('runbook.md')).toBeInTheDocument();
  });

  it('blocks unsupported binary uploads by extension/MIME and binary NUL bytes without writing', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Release Bot',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    await screen.findByTestId('astryx-rich-text-editor');

    const uploadInput = screen.getByLabelText(
      'Upload files to bot collection'
    ) as HTMLInputElement;

    const pngFile = new File(
      [new Uint8Array([0x89, 0x50, 0x4e, 0x47])],
      'architecture.png',
      { type: 'image/png' }
    );
    await user.upload(uploadInput, pngFile);

    const pngAlert = await screen.findByRole('alert');
    expect(pngAlert).toHaveTextContent(/architecture\.png/i);
    expect(pngAlert).toHaveTextContent(/utf-8/i);
    expect(callSpy).not.toHaveBeenCalledWith(
      'bot_v2.home_write_file',
      expect.anything()
    );

    const pdfFile = new File(['%PDF-1.7'], 'release-report.pdf', {
      type: 'application/pdf',
    });
    await user.upload(uploadInput, pdfFile);

    const pdfAlert = await screen.findByRole('alert');
    expect(pdfAlert).toHaveTextContent(/release-report\.pdf/i);
    expect(callSpy).not.toHaveBeenCalledWith(
      'bot_v2.home_write_file',
      expect.anything()
    );

    const spoofedBinaryFile = new File(
      [new Uint8Array([0x48, 0x65, 0x6c, 0x00, 0x01, 0x02])],
      'spoofed.txt',
      { type: 'text/plain' }
    );
    await user.upload(uploadInput, spoofedBinaryFile);

    const spoofedAlert = await screen.findByRole('alert');
    expect(spoofedAlert).toHaveTextContent(/spoofed\.txt/i);
    expect(callSpy).not.toHaveBeenCalledWith(
      'bot_v2.home_write_file',
      expect.anything()
    );

    const spoofedTsFile = new File(
      [new Uint8Array([0x47, 0x40, 0x00, 0x10, 0x00])],
      'spoofed.ts',
      { type: 'video/mp2t' }
    );
    await user.upload(uploadInput, spoofedTsFile);

    const spoofedTsAlert = await screen.findByRole('alert');
    expect(spoofedTsAlert).toHaveTextContent(/spoofed\.ts/i);
    expect(spoofedTsAlert).toHaveTextContent(/utf-8/i);
    expect(callSpy).not.toHaveBeenCalledWith(
      'bot_v2.home_write_file',
      expect.anything()
    );
  });

  it('allows UTF-8 source and config uploads even when browser reports video/mp2t or application/octet-stream', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Release Bot',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    await screen.findByTestId('astryx-rich-text-editor');

    const uploadInput = screen.getByLabelText(
      'Upload files to bot collection'
    ) as HTMLInputElement;

    const tsFile = new File(['export const answer = 42;\n'], 'helper.ts', {
      type: 'video/mp2t',
    });
    await user.upload(uploadInput, tsFile);

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.home_write_file', {
        botId: 'bot-1',
        relativePath: 'collection/helper.ts',
        content: 'export const answer = 42;\n',
      });
    });

    const tomlFile = new File(
      ['[package]\nname = "dimo-bot"\nversion = "0.1.0"\n'],
      'Cargo.toml',
      { type: 'application/octet-stream' }
    );
    await user.upload(uploadInput, tomlFile);

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.home_write_file', {
        botId: 'bot-1',
        relativePath: 'collection/Cargo.toml',
        content: '[package]\nname = "dimo-bot"\nversion = "0.1.0"\n',
      });
    });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('shows dirty badge, retries failed save inline, and resets save error when switching files', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Initial Soul',
      'MEMORY.md': '# Memory',
    });

    let failCount = 2;
    const baseCall = transport.call;
    const wrappedCall = vi.fn(
      async (command: string, args?: Record<string, unknown>) => {
        if (command === 'bot_v2.home_write_file' && failCount > 0) {
          failCount -= 1;
          throw new Error('Disk temporarily busy');
        }
        return baseCall(command, args);
      }
    );
    const flakyTransport: BackendTransport = {
      environment: 'desktop',
      call: wrappedCall,
    };

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      flakyTransport
    );

    const soulEditor = await screen.findByRole('textbox', {
      name: 'Editor for SOUL.md',
    });
    await user.type(soulEditor, ' updated');
    expect(screen.getByTestId('home-file-dirty-badge')).toHaveTextContent(
      'Unsaved'
    );

    // Wait for debounced save to fail and display inline Retry button
    const retryButton = await screen.findByTestId(
      'home-file-save-retry',
      {},
      { timeout: 3000 }
    );
    expect(screen.getByRole('alert')).toHaveTextContent(
      'Disk temporarily busy'
    );

    // Retry once (fails 2nd time), then switch files and assert error resets cleanly
    await user.click(retryButton);
    await waitFor(() => {
      expect(wrappedCall).toHaveBeenCalledWith(
        'bot_v2.home_write_file',
        expect.objectContaining({ relativePath: 'SOUL.md' })
      );
    });
    expect(screen.getByRole('alert')).toHaveTextContent(
      'Disk temporarily busy'
    );

    const tree = screen.getByRole('tree', { name: 'Bot files' });
    await user.click(within(tree).getByRole('button', { name: /MEMORY\.md/i }));
    await screen.findByRole('textbox', { name: 'Editor for MEMORY.md' });
    expect(
      screen.queryByTestId('home-file-save-retry')
    ).not.toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();

    // Verify retry succeeds once transient error clears
    await user.click(within(tree).getByRole('button', { name: /SOUL\.md/i }));
    const soulAgain = await screen.findByRole('textbox', {
      name: 'Editor for SOUL.md',
    });
    await user.type(soulAgain, ' v2');
    await waitFor(
      () => {
        expect(callSpy).toHaveBeenCalledWith(
          'bot_v2.home_write_file',
          expect.objectContaining({ relativePath: 'SOUL.md' })
        );
      },
      { timeout: 3000 }
    );
  });

  it('safely deletes deletable files after confirmation and hides delete on protected files', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Soul',
      'AGENTS.md': '<!-- Managed by Dimo Host -->\nBootstrap.',
      'bot.json': '{"id":"bot-1"}',
      'collection/notes.md': '# Temporary Note',
    });

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    const tree = screen.getByRole('tree', { name: 'Bot files' });
    // Protected files do not expose delete button
    await user.click(
      await within(tree).findByRole('button', { name: /AGENTS\.md/i })
    );
    await screen.findByTestId('host-managed-readonly-badge');
    expect(
      screen.queryByTestId('home-file-delete-btn')
    ).not.toBeInTheDocument();

    await user.click(within(tree).getByRole('button', { name: /bot\.json/i }));
    await screen.findByRole('textbox', { name: 'Editor for bot.json' });
    expect(
      screen.queryByTestId('home-file-delete-btn')
    ).not.toBeInTheDocument();

    // Deletable file triggers confirmation dialog and calls bot_v2.home_delete_file
    await user.click(within(tree).getByRole('button', { name: /notes\.md/i }));
    await screen.findByRole('textbox', {
      name: 'Editor for collection/notes.md',
    });
    await user.click(screen.getByTestId('home-file-delete-btn'));
    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveTextContent('collection/notes.md');
    await user.click(within(dialog).getByTestId('home-file-delete-confirm'));

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.home_delete_file', {
        botId: 'bot-1',
        relativePath: 'collection/notes.md',
      });
    });
  });

  it('allows dismissing upload status notice and picking native host paths for bundle import/export', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Soul',
    });
    hostFsMocks.pickHostFile.mockResolvedValueOnce(
      '/Users/tester/backups/shared.dimo-bot.zip'
    );
    hostFsMocks.pickHostSavePath.mockResolvedValueOnce(
      '/Users/tester/exports/release-bot.dimo-bot.zip'
    );

    renderWithProviders(
      <BotHomeFilesTab botId="bot-1" botSlug="release-bot" />,
      transport
    );

    await screen.findByTestId('astryx-rich-text-editor');

    // Upload status notice can be dismissed manually
    const uploadInput = screen.getByLabelText(
      'Upload files to bot collection'
    ) as HTMLInputElement;
    await user.upload(
      uploadInput,
      new File(['# Guide'], 'guide.md', { type: 'text/markdown' })
    );
    expect(await screen.findByRole('status')).toHaveTextContent(/uploaded 1/i);
    await user.click(screen.getByTestId('upload-status-dismiss'));
    expect(screen.queryByRole('status')).not.toBeInTheDocument();

    // Bundle import uses native host file picker (pickHostFile) instead of <input type="file">
    await user.click(screen.getByTestId('home-files-more-actions'));
    await user.click(
      await screen.findByRole('menuitem', { name: /^import$/i })
    );
    expect(
      screen.queryByTestId('bundle-import-file-input')
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /choose file/i }));
    expect(hostFsMocks.pickHostFile).toHaveBeenCalledWith({
      title: 'Choose bot backup archive (.dimo-bot.zip)',
      extensions: ['zip'],
      value: '',
    });
    await waitFor(() => {
      expect(screen.getByLabelText(/import archive/i)).toHaveValue(
        '/Users/tester/backups/shared.dimo-bot.zip'
      );
    });
    await user.click(screen.getByRole('button', { name: /^import$/i }));

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.import_bundle', {
        archivePath: '/Users/tester/backups/shared.dimo-bot.zip',
        overrideSlug: null,
        overrideName: null,
      });
    });

    // Bundle export supports native host save path picker (pickHostSavePath)
    await user.click(screen.getByTestId('home-files-more-actions'));
    await user.click(
      await screen.findByRole('menuitem', { name: /^export$/i })
    );
    await user.click(screen.getByTestId('bundle-export-choose-path'));
    expect(hostFsMocks.pickHostSavePath).toHaveBeenCalledWith({
      title: 'Export bot backup (.zip)',
      defaultName: 'release-bot.dimo-bot.zip',
      extensions: ['zip'],
    });
    await waitFor(() => {
      expect(screen.getByLabelText(/export destination/i)).toHaveValue(
        '/Users/tester/exports/release-bot.dimo-bot.zip'
      );
    });
    await user.click(screen.getByRole('button', { name: /^export$/i }));

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.export_bundle', {
        botId: 'bot-1',
        destZipPath: '/Users/tester/exports/release-bot.dimo-bot.zip',
      });
    });
  });

  it('reveals configured data-dir Bot ID homePath and disables Open Folder when homePath is absent', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMockTransport({
      'SOUL.md': '# Helper',
    });

    const customHomePath =
      'D:/DimoData/bots/550e8400-e29b-41d4-a716-446655440000';
    const { unmount } = renderWithProviders(
      <BotHomeFilesTab
        botId="550e8400-e29b-41d4-a716-446655440000"
        botSlug="helper"
        homePath={customHomePath}
      />,
      transport
    );

    await user.click(screen.getByTestId('home-files-more-actions'));
    await user.click(
      await screen.findByRole('menuitem', { name: /open folder/i })
    );
    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('reveal_in_file_manager', {
        path: customHomePath,
      });
    });
    unmount();

    callSpy.mockClear();
    renderWithProviders(
      <BotHomeFilesTab botId="bot-no-home" botSlug="helper" />,
      transport
    );
    await user.click(screen.getByTestId('home-files-more-actions'));
    const openFolderItem = await screen.findByRole('menuitem', {
      name: /open folder/i,
    });
    expect(openFolderItem).toHaveAttribute('data-disabled');
    expect(callSpy).not.toHaveBeenCalledWith(
      'reveal_in_file_manager',
      expect.anything()
    );
  });
});
