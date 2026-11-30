import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Check, FileText, RotateCcw, Save } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Textarea } from '@/components/ui/textarea';

import { useGroupCharter, useSaveGroupCharter } from './useGlobalGroups';

export interface GroupCharterPanelProps {
  groupId: string;
}

export function GroupCharterPanel({ groupId }: GroupCharterPanelProps) {
  const { t } = useTranslation('bots');
  const charterQuery = useGroupCharter(groupId);
  const saveCharter = useSaveGroupCharter();

  const [draft, setDraft] = useState('');
  const [savedNotice, setSavedNotice] = useState(false);

  const serverContent = charterQuery.data?.content ?? '';
  const serverPath = charterQuery.data?.path ?? '';

  useEffect(() => {
    setDraft(serverContent);
    setSavedNotice(false);
  }, [groupId, serverContent]);

  const isDirty = draft !== serverContent;

  const handleSave = useCallback(async () => {
    if (!isDirty || saveCharter.isPending) return;
    setSavedNotice(false);
    try {
      await saveCharter.mutateAsync({ groupId, content: draft });
      setSavedNotice(true);
    } catch {
      // Error surfaced via saveCharter.error below
    }
  }, [draft, groupId, isDirty, saveCharter]);

  const handleRevert = useCallback(() => {
    setDraft(serverContent);
    setSavedNotice(false);
    saveCharter.reset();
  }, [saveCharter, serverContent]);

  const handleKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
      event.preventDefault();
      void handleSave();
    }
  };

  return (
    <section
      aria-label={t('groups.charter.title')}
      className="settings-surface flex flex-col gap-3 rounded-lg p-4"
      data-testid="group-charter-panel"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <FileText className="h-4 w-4 text-muted-foreground" />
            <h3 className="text-sm font-semibold text-foreground">
              {t('groups.charter.title')}
            </h3>
            {isDirty && (
              <span className="text-2xs font-medium text-[var(--status-warning-text)]">
                {t('groups.charter.dirtyBadge')}
              </span>
            )}
          </div>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {t('groups.charter.subtitle')}
          </p>
          {serverPath && (
            <p className="mt-1 truncate font-mono text-2xs text-muted-foreground">
              {t('groups.charter.pathLabel', { path: serverPath })}
            </p>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          <Button
            type="button"
            variant="secondary"
            size="xs"
            disabled={!isDirty || saveCharter.isPending}
            onClick={handleRevert}
          >
            <RotateCcw className="h-3.5 w-3.5" />
            {t('groups.charter.revert')}
          </Button>
          <Button
            type="button"
            variant="primary"
            size="xs"
            disabled={!isDirty || saveCharter.isPending}
            onClick={() => void handleSave()}
          >
            <Save className="h-3.5 w-3.5" />
            {saveCharter.isPending
              ? t('groups.charter.saving')
              : t('groups.charter.save')}
          </Button>
        </div>
      </div>

      {charterQuery.isLoading ? (
        <p className="py-8 text-center text-xs text-muted-foreground">
          {t('groups.charter.loading')}
        </p>
      ) : charterQuery.isError ? (
        <div
          role="alert"
          className="rounded-md bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {charterQuery.error instanceof Error
            ? charterQuery.error.message
            : t('groups.charter.loadError')}
        </div>
      ) : (
        <Textarea
          aria-label={t('groups.charter.title')}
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

      {saveCharter.isError && (
        <p role="alert" className="text-xs text-[var(--status-danger-text)]">
          {saveCharter.error instanceof Error
            ? saveCharter.error.message
            : t('groups.charter.saveError')}
        </p>
      )}

      {savedNotice && !isDirty && (
        <p className="inline-flex items-center gap-1 text-xs text-[var(--status-success-text)]">
          <Check className="h-3.5 w-3.5" />
          {t('groups.charter.saved')}
        </p>
      )}
    </section>
  );
}
