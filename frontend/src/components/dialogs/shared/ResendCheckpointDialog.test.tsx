import type { ComponentType } from 'react';
import NiceModal, { type NiceModalHocProps } from '@ebay/nice-modal-react';
import { fireEvent, render, screen } from '@testing-library/react';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { describe, expect, it } from 'vitest';
import i18n from '@/i18n';

import {
  ResendCheckpointDialog,
  shouldConfirmResendCheckpoint,
  type ResendCheckpointDialogProps,
} from './ResendCheckpointDialog';

const Dialog = ResendCheckpointDialog as ComponentType<
  ResendCheckpointDialogProps & NiceModalHocProps
>;

describe('shouldConfirmResendCheckpoint', () => {
  it('skips the dialog when rollback would change no files and safety is safe', () => {
    expect(
      shouldConfirmResendCheckpoint({
        files: [],
        previewUnavailable: false,
        safetyReport: { status: 'safe', engineSupportsRevert: true },
      })
    ).toBe(false);
  });

  it('asks before resend when files would roll back', () => {
    expect(
      shouldConfirmResendCheckpoint({
        files: [
          {
            path: 'src/app.ts',
            change_kind: 'modified',
          },
        ],
        previewUnavailable: false,
      })
    ).toBe(true);
  });

  it('asks before resend when rollback files cannot be previewed', () => {
    expect(
      shouldConfirmResendCheckpoint({
        files: [],
        previewUnavailable: true,
      })
    ).toBe(true);
  });

  it('asks before resend when safety report is degraded or unsafe even with zero file diff', () => {
    expect(
      shouldConfirmResendCheckpoint({
        files: [],
        previewUnavailable: false,
        safetyReport: { status: 'degraded', reason: 'ACP continuation' },
      })
    ).toBe(true);
    expect(
      shouldConfirmResendCheckpoint({
        files: [],
        previewUnavailable: false,
        safetyReport: { status: 'unsafe', reason: 'Workspace lease conflict' },
      })
    ).toBe(true);
  });
});

describe('ResendCheckpointDialog', () => {
  it('renders one bounded dialog material without a nested glass renderer', async () => {
    const { baseElement } = render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <NiceModal.Provider>
          <Dialog
            id="resend-checkpoint-test"
            defaultVisible
            title="重发这条消息"
            files={[]}
          />
        </NiceModal.Provider>
      </HotkeysProvider>
    );

    await screen.findByText('重发这条消息');

    const surface = baseElement.querySelector('.dialog-surface');
    expect(surface).not.toBeNull();
    expect(surface?.querySelector('.glass')).toBeNull();
    expect(baseElement.querySelectorAll('.dialog-surface')).toHaveLength(1);
  });

  it('renders Safe state with restore button enabled and engine memory rewind description', async () => {
    render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <NiceModal.Provider>
          <Dialog
            id="resend-checkpoint-safe"
            defaultVisible
            title="重发这条消息"
            files={[{ path: 'src/index.ts', change_kind: 'modified' }]}
            safetyReport={{ status: 'safe', engineSupportsRevert: true }}
          />
        </NiceModal.Provider>
      </HotkeysProvider>
    );

    await screen.findByText(
      i18n.t('panels:timeline.restoreAndResendSafeDescription')
    );
    const restoreBtn = screen.getByTestId('resend-checkpoint-restore-btn');
    expect(restoreBtn).not.toBeDisabled();
    expect(screen.queryByTestId('rollback-safety-degraded')).toBeNull();
    expect(screen.queryByTestId('rollback-safety-unsafe')).toBeNull();
  });

  it('renders Degraded state with explicit file-only continuation notice and enabled restore button', async () => {
    render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <NiceModal.Provider>
          <Dialog
            id="resend-checkpoint-degraded"
            defaultVisible
            title="重发这条消息"
            files={[{ path: 'src/index.ts', change_kind: 'modified' }]}
            safetyReport={{
              status: 'degraded',
              reason: 'ACP 引擎不支持会话内存回退',
            }}
          />
        </NiceModal.Provider>
      </HotkeysProvider>
    );

    const degradedBanner = await screen.findByTestId(
      'rollback-safety-degraded'
    );
    expect(degradedBanner).toHaveTextContent(
      i18n.t('panels:timeline.rollbackDegradedNotice')
    );
    expect(degradedBanner).toHaveTextContent('ACP 引擎不支持会话内存回退');

    const restoreBtn = screen.getByTestId('resend-checkpoint-restore-btn');
    expect(restoreBtn).not.toBeDisabled();
  });

  it('renders Unsafe state with blocking reason and disables confirm rollback button', async () => {
    let resolvedChoice: string | null = null;

    function TriggerHarness() {
      return (
        <button
          type="button"
          data-testid="open-unsafe"
          onClick={() => {
            void ResendCheckpointDialog.show({
              title: '重发这条消息',
              files: [{ path: 'src/index.ts', change_kind: 'modified' }],
              safetyReport: {
                status: 'unsafe',
                reason: '其他活跃线程正在使用此工作区',
              },
            }).then((res) => {
              resolvedChoice = res;
            });
          }}
        >
          open
        </button>
      );
    }

    render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <NiceModal.Provider>
          <TriggerHarness />
        </NiceModal.Provider>
      </HotkeysProvider>
    );

    fireEvent.click(screen.getByTestId('open-unsafe'));

    const unsafeBanner = await screen.findByTestId('rollback-safety-unsafe');
    expect(unsafeBanner).toHaveTextContent(
      i18n.t('panels:timeline.rollbackUnsafeTitle')
    );
    expect(unsafeBanner).toHaveTextContent('其他活跃线程正在使用此工作区');

    const restoreBtn = screen.getByTestId('resend-checkpoint-restore-btn');
    expect(restoreBtn).toBeDisabled();

    fireEvent.click(restoreBtn);
    expect(resolvedChoice).toBeNull();
  });

  it('renders grouped repos with checkboxes when 2+ repo_ids exist and passes only selected repoIds on restore', async () => {
    const { vi } = await import('vitest');
    const onRestoreRepoIds = vi.fn();
    let resolvedChoice: string | null = null;

    function MultiRepoHarness() {
      return (
        <button
          type="button"
          data-testid="open-multi-repo"
          onClick={() => {
            void ResendCheckpointDialog.show({
              title: '重发这条消息',
              files: [
                {
                  path: 'src/app.ts',
                  change_kind: 'modified',
                  repo_id: 'repo-primary',
                  repo_name: 'dimo-app',
                },
                {
                  path: 'src/util.ts',
                  change_kind: 'modified',
                  repo_id: 'repo-primary',
                  repo_name: 'dimo-app',
                },
                {
                  path: 'lib/client.ts',
                  change_kind: 'added',
                  repo_id: 'repo-sdk',
                  repo_name: 'dimo-sdk',
                },
              ],
              onRestoreRepoIds,
            }).then((res) => {
              resolvedChoice = res;
            });
          }}
        >
          open multi
        </button>
      );
    }

    render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <NiceModal.Provider>
          <MultiRepoHarness />
        </NiceModal.Provider>
      </HotkeysProvider>
    );

    fireEvent.click(screen.getByTestId('open-multi-repo'));

    const repoList = await screen.findByTestId('resend-checkpoint-repo-list');
    expect(repoList).toHaveTextContent('dimo-app');
    expect(repoList).toHaveTextContent('dimo-sdk');
    expect(repoList).toHaveTextContent('2 / 2');

    const primaryCheckbox = screen.getByTestId(
      'checkpoint-repo-checkbox-repo-primary'
    );
    const sdkCheckbox = screen.getByTestId('checkpoint-repo-checkbox-repo-sdk');
    expect(primaryCheckbox).toHaveAttribute('aria-checked', 'true');
    expect(sdkCheckbox).toHaveAttribute('aria-checked', 'true');

    // Uncheck secondary repo
    fireEvent.click(sdkCheckbox);
    expect(sdkCheckbox).toHaveAttribute('aria-checked', 'false');
    expect(repoList).toHaveTextContent('1 / 2');

    // Unchecking both disables restore
    fireEvent.click(primaryCheckbox);
    const restoreBtn = screen.getByTestId('resend-checkpoint-restore-btn');
    expect(restoreBtn).toBeDisabled();

    // Re-check primary repo only and restore
    fireEvent.click(primaryCheckbox);
    expect(restoreBtn).not.toBeDisabled();
    fireEvent.click(restoreBtn);

    expect(onRestoreRepoIds).toHaveBeenCalledWith(['repo-primary']);
    await vi.waitFor(() => {
      expect(resolvedChoice).toBe('restore');
    });
  });

  it('preserves checkbox state across parent re-renders with new files array reference and displays files without repo_id', async () => {
    const baseFiles = [
      {
        path: 'src/app.ts',
        change_kind: 'modified' as const,
        repo_id: 'repo-primary',
        repo_name: 'dimo-app',
      },
      {
        path: 'lib/client.ts',
        change_kind: 'added' as const,
        repo_id: 'repo-sdk',
        repo_name: 'dimo-sdk',
      },
      {
        path: 'notes/scratch.md',
        change_kind: 'modified' as const,
        repo_id: null,
        repo_name: null,
      },
    ];

    const { rerender } = render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <NiceModal.Provider>
          <Dialog
            id="resend-checkpoint-rerender"
            defaultVisible
            title="重发这条消息"
            files={baseFiles}
          />
        </NiceModal.Provider>
      </HotkeysProvider>
    );

    const sdkCheckbox = await screen.findByTestId(
      'checkpoint-repo-checkbox-repo-sdk'
    );
    expect(sdkCheckbox).toHaveAttribute('aria-checked', 'true');

    // Uncheck repo-sdk
    fireEvent.click(sdkCheckbox);
    expect(sdkCheckbox).toHaveAttribute('aria-checked', 'false');

    // Expand unscoped fallback group and verify file without repo_id is not dropped
    const unscopedGroup = screen.getByTestId('checkpoint-unscoped-files-group');
    const unscopedToggle = unscopedGroup.querySelector('button');
    expect(unscopedToggle).not.toBeNull();
    fireEvent.click(unscopedToggle!);
    expect(unscopedGroup).toHaveTextContent('notes/scratch.md');

    // Parent re-renders with a new array reference containing the same repo IDs
    const nextFiles = baseFiles.map((file) => ({ ...file }));
    rerender(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <NiceModal.Provider>
          <Dialog
            id="resend-checkpoint-rerender"
            defaultVisible
            title="重发这条消息"
            files={nextFiles}
          />
        </NiceModal.Provider>
      </HotkeysProvider>
    );

    // Checkbox and expanded fallback group state must survive the rerender
    expect(
      screen.getByTestId('checkpoint-repo-checkbox-repo-sdk')
    ).toHaveAttribute('aria-checked', 'false');
    expect(
      screen.getByTestId('checkpoint-unscoped-files-group')
    ).toHaveTextContent('notes/scratch.md');
  });

  it('resets repo selections and expanded sections on reopen and renders localized timeline.otherFiles', async () => {
    const { vi } = await import('vitest');
    const files = [
      {
        path: 'src/app.ts',
        change_kind: 'modified' as const,
        repo_id: 'repo-primary',
        repo_name: 'dimo-app',
      },
      {
        path: 'lib/client.ts',
        change_kind: 'added' as const,
        repo_id: 'repo-sdk',
        repo_name: 'dimo-sdk',
      },
      {
        path: 'notes/scratch.md',
        change_kind: 'modified' as const,
        repo_id: null,
        repo_name: null,
      },
    ];

    function ReopenHarness() {
      return (
        <button
          type="button"
          data-testid="open-reopen-dialog"
          onClick={() => {
            void ResendCheckpointDialog.show({
              title: '重发这条消息',
              files,
            });
          }}
        >
          open
        </button>
      );
    }

    render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <NiceModal.Provider>
          <ReopenHarness />
        </NiceModal.Provider>
      </HotkeysProvider>
    );

    // Open first time
    fireEvent.click(screen.getByTestId('open-reopen-dialog'));
    const sdkCheckbox = await screen.findByTestId(
      'checkpoint-repo-checkbox-repo-sdk'
    );
    expect(sdkCheckbox).toHaveAttribute('aria-checked', 'true');

    // Verify localized timeline.otherFiles label is rendered
    const unscopedGroup = screen.getByTestId('checkpoint-unscoped-files-group');
    expect(unscopedGroup).toHaveTextContent(
      i18n.t('panels:timeline.otherFiles')
    );

    // Mutate state: uncheck repo-sdk, expand primary repo, expand unscoped group
    fireEvent.click(sdkCheckbox);
    expect(sdkCheckbox).toHaveAttribute('aria-checked', 'false');

    const primaryToggle = screen.getByText('dimo-app').closest('button');
    expect(primaryToggle).not.toBeNull();
    fireEvent.click(primaryToggle!);
    expect(screen.getByText('src/app.ts')).toBeInTheDocument();

    const unscopedToggle = unscopedGroup.querySelector('button');
    expect(unscopedToggle).not.toBeNull();
    fireEvent.click(unscopedToggle!);
    expect(screen.getByText('notes/scratch.md')).toBeInTheDocument();

    // Close dialog via Cancel
    fireEvent.click(
      screen.getByRole('button', { name: i18n.t('common:buttons.cancel') })
    );
    await vi.waitFor(() => {
      expect(screen.queryByTestId('resend-checkpoint-repo-list')).toBeNull();
    });

    // Reopen with identical files — all selections and expansions must reset
    fireEvent.click(screen.getByTestId('open-reopen-dialog'));
    const reopenedSdkCheckbox = await screen.findByTestId(
      'checkpoint-repo-checkbox-repo-sdk'
    );
    expect(reopenedSdkCheckbox).toHaveAttribute('aria-checked', 'true');
    expect(screen.queryByText('src/app.ts')).toBeNull();
    expect(screen.queryByText('notes/scratch.md')).toBeNull();
  });
});
