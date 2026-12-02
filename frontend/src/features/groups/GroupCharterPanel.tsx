import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Check, FileText, RotateCcw, Save } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Textarea } from '@/components/ui/textarea';
import { HomeFileTree } from '@/features/bots/home-files/HomeFileTree';
import '@/features/collaboration/collaboration.css';

import {
  useGroupHomeFile,
  useGroupHomeList,
  useSaveGroupHomeFile,
} from './useGlobalGroups';

export interface GroupCharterPanelProps {
  groupId: string;
}

const DEFAULT_GROUP_FILE = 'GROUP.md';

export function GroupCharterPanel({ groupId }: GroupCharterPanelProps) {
  const { t } = useTranslation('bots');
  const [selectedPath, setSelectedPath] = useState<string>(DEFAULT_GROUP_FILE);
  const listQuery = useGroupHomeList(groupId);
  const fileQuery = useGroupHomeFile(groupId, selectedPath);
  const saveFile = useSaveGroupHomeFile();

  const [draft, setDraft] = useState('');
  const [savedNotice, setSavedNotice] = useState(false);

  useEffect(() => {
    setSelectedPath(DEFAULT_GROUP_FILE);
    setSavedNotice(false);
  }, [groupId]);

  const { reset: resetSaveFile } = saveFile;
  const entries = listQuery.data ?? [];
  const serverContent = fileQuery.data?.content ?? '';
  const serverPath =
    fileQuery.data?.fullPath ?? fileQuery.data?.relativePath ?? selectedPath;

  useEffect(() => {
    setDraft(serverContent);
    setSavedNotice(false);
    resetSaveFile();
  }, [groupId, resetSaveFile, selectedPath, serverContent]);

  const isDirty = draft !== serverContent;
  const isCharterFile = selectedPath === DEFAULT_GROUP_FILE;
  const editorTitle = isCharterFile ? t('groups.charter.title') : selectedPath;

  const handleSelectFile = useCallback((relativePath: string) => {
    setSelectedPath(relativePath);
    setSavedNotice(false);
  }, []);

  const handleSave = useCallback(async () => {
    if (!isDirty || saveFile.isPending) return;
    setSavedNotice(false);
    try {
      await saveFile.mutateAsync({
        groupId,
        path: selectedPath,
        content: draft,
        expectedSha256: fileQuery.data?.sha256 || null,
        preferCharterFallback: Boolean(
          fileQuery.data?.loadedViaCharterFallback
        ),
      });
      setSavedNotice(true);
    } catch {
      // Error surfaced via saveFile.error below
    }
  }, [
    draft,
    fileQuery.data?.loadedViaCharterFallback,
    fileQuery.data?.sha256,
    groupId,
    isDirty,
    saveFile,
    selectedPath,
  ]);

  const handleRevert = useCallback(() => {
    setDraft(serverContent);
    setSavedNotice(false);
    resetSaveFile();
  }, [resetSaveFile, serverContent]);

  const handleKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
      event.preventDefault();
      void handleSave();
    }
  };

  const saveLabel = isCharterFile
    ? t('groups.charter.save')
    : t('homeFiles.save', { defaultValue: 'Save' });

  return (
    <div className="group-charter-grid-host">
      <section
        aria-label={t('groups.charter.title')}
        className="settings-surface group-charter-grid overflow-hidden rounded-lg"
        data-testid="group-charter-panel"
      >
        <aside
          className="group-charter-sidebar flex flex-col bg-[var(--surface-panel-subtle)] p-2"
          aria-label={t('groups.files.treeAria', {
            defaultValue: 'Group files',
          })}
          data-testid="group-home-file-tree"
        >
          <div className="px-2 pb-1.5 pt-1 text-2xs font-semibold uppercase tracking-wide text-muted-foreground">
            {t('groups.files.treeHeading', {
              defaultValue: 'Group Home',
            })}
          </div>
          <HomeFileTree
            entries={entries}
            selectedPath={selectedPath}
            onSelectFile={handleSelectFile}
            isLoading={listQuery.isLoading}
            className="min-h-[120px] flex-1"
          />
        </aside>

        <div className="flex min-w-0 flex-col gap-3 p-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <FileText
                  className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                  aria-hidden="true"
                />
                <h3
                  className="truncate text-xs font-semibold text-foreground"
                  data-testid="group-home-active-file-title"
                >
                  {editorTitle}
                </h3>
                {isDirty && (
                  <span className="text-2xs font-medium text-[var(--status-warning-text)]">
                    {t('groups.charter.dirtyBadge')}
                  </span>
                )}
              </div>
              {serverPath && (
                <p className="mt-0.5 truncate font-mono text-2xs text-muted-foreground">
                  {t('groups.charter.pathLabel', { path: serverPath })}
                </p>
              )}
            </div>

            <div className="flex items-center gap-1.5">
              <Button
                type="button"
                variant="secondary"
                size="xs"
                disabled={!isDirty || saveFile.isPending}
                onClick={handleRevert}
              >
                <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
                {t('groups.charter.revert')}
              </Button>
              <Button
                type="button"
                variant="primary"
                size="xs"
                data-testid="group-home-save-btn"
                disabled={!isDirty || saveFile.isPending}
                onClick={() => void handleSave()}
              >
                <Save className="h-3.5 w-3.5" aria-hidden="true" />
                {saveFile.isPending ? t('groups.charter.saving') : saveLabel}
              </Button>
            </div>
          </div>

          {fileQuery.isLoading ? (
            <p className="py-8 text-center text-xs text-muted-foreground">
              {t('groups.charter.loading')}
            </p>
          ) : fileQuery.isError ? (
            <div
              role="alert"
              className="rounded-md bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
            >
              {fileQuery.error instanceof Error
                ? fileQuery.error.message
                : t('groups.charter.loadError')}
            </div>
          ) : (
            <Textarea
              aria-label={editorTitle}
              data-testid="group-home-editor"
              className="min-h-[260px] font-mono text-xs leading-relaxed"
              value={draft}
              onChange={(event) => {
                setDraft(event.target.value);
                if (savedNotice) setSavedNotice(false);
              }}
              onKeyDown={handleKeyDown}
              placeholder={t('groups.charter.placeholder')}
            />
          )}

          {saveFile.isError && (
            <p role="alert" className="text-xs text-[var(--status-danger-text)]">
              {saveFile.error instanceof Error
                ? saveFile.error.message
                : t('groups.charter.saveError')}
            </p>
          )}

          {savedNotice && !isDirty && (
            <p className="inline-flex items-center gap-1 text-xs text-[var(--status-success-text)]">
              <Check className="h-3.5 w-3.5" aria-hidden="true" />
              {t('groups.charter.saved')}
            </p>
          )}
        </div>
      </section>
    </div>
  );
}
