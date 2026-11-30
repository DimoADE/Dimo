import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Check, Download, Upload, X } from 'lucide-react';
import type { BotRecord } from 'shared/types';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';

import {
  type BotBundleExportResult,
  useExportBotBundle,
  useImportBotBundle,
} from './useBotHomeFiles';

export interface BundleTransferBarProps {
  botId: string;
  botSlug?: string;
  onImportedBot?: (bot: BotRecord) => void;
}

type ActivePanel = 'export' | 'import' | null;

export function BundleTransferBar({
  botId,
  botSlug,
  onImportedBot,
}: BundleTransferBarProps) {
  const { t } = useTranslation('bots');
  const [activePanel, setActivePanel] = useState<ActivePanel>(null);
  const [destZipPath, setDestZipPath] = useState(
    botSlug ? `${botSlug}.dimo-bot.zip` : ''
  );
  const [archivePath, setArchivePath] = useState('');
  const [overrideSlug, setOverrideSlug] = useState('');
  const [overrideName, setOverrideName] = useState('');
  const [exportSuccess, setExportSuccess] =
    useState<BotBundleExportResult | null>(null);
  const [importSuccess, setImportSuccess] = useState<BotRecord | null>(null);

  const exportMutation = useExportBotBundle(botId);
  const importMutation = useImportBotBundle(botId);

  useEffect(() => {
    setDestZipPath(botSlug ? `${botSlug}.dimo-bot.zip` : '');
    setArchivePath('');
    setOverrideSlug('');
    setOverrideName('');
    setExportSuccess(null);
    setImportSuccess(null);
    setActivePanel(null);
  }, [botId, botSlug]);

  const togglePanel = (panel: ActivePanel) => {
    setExportSuccess(null);
    setImportSuccess(null);
    exportMutation.reset();
    importMutation.reset();
    setActivePanel((current) => (current === panel ? null : panel));
  };

  const handleExportSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    try {
      const result = await exportMutation.mutateAsync({
        destZipPath: destZipPath.trim() || null,
      });
      setExportSuccess(result);
    } catch {
      // Mutation error state renders inline alert.
    }
  };

  const handleImportSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!archivePath.trim()) return;
    try {
      const imported = await importMutation.mutateAsync({
        archivePath: archivePath.trim(),
        overrideSlug: overrideSlug.trim() || null,
        overrideName: overrideName.trim() || null,
      });
      setImportSuccess(imported);
      setArchivePath('');
      setOverrideSlug('');
      setOverrideName('');
      onImportedBot?.(imported);
    } catch {
      // Mutation error state renders inline alert.
    }
  };

  return (
    <div className="flex flex-col items-end gap-2">
      <div className="flex items-center gap-1.5">
        <Button
          type="button"
          variant="secondary"
          size="sm"
          onClick={() => togglePanel('export')}
        >
          <Download className="size-3.5" aria-hidden="true" />
          {t('homeFiles.bundle.exportTrigger')}
        </Button>
        <Button
          type="button"
          variant="secondary"
          size="sm"
          onClick={() => togglePanel('import')}
        >
          <Upload className="size-3.5" aria-hidden="true" />
          {t('homeFiles.bundle.importTrigger')}
        </Button>
      </div>

      {activePanel === 'export' ? (
        <form
          onSubmit={(event) => void handleExportSubmit(event)}
          className="flex w-full max-w-xl flex-col gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-panel)] p-3"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-semibold text-foreground">
              {t('homeFiles.bundle.exportTitle')}
            </span>
            <button
              type="button"
              aria-label={t('homeFiles.bundle.closeExport')}
              onClick={() => togglePanel(null)}
              className="rounded-sm p-0.5 text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground"
            >
              <X className="size-3.5" aria-hidden="true" />
            </button>
          </div>
          <div className="flex items-center gap-2">
            <Input
              value={destZipPath}
              onChange={(event) => setDestZipPath(event.target.value)}
              placeholder={t('homeFiles.bundle.exportPlaceholder')}
              aria-label={t('homeFiles.bundle.exportLabel')}
              className="h-8 text-xs font-mono"
            />
            <Button
              type="submit"
              variant="primary"
              size="sm"
              isLoading={exportMutation.isPending}
            >
              {exportMutation.isPending
                ? t('homeFiles.bundle.exporting')
                : t('homeFiles.bundle.exportButton')}
            </Button>
          </div>
          {exportMutation.error ? (
            <p
              role="alert"
              className="text-xs text-[var(--status-danger-text)]"
            >
              {exportMutation.error.message}
            </p>
          ) : null}
          {exportSuccess ? (
            <p className="inline-flex items-center gap-1.5 text-xs text-[var(--status-success-text)]">
              <Check className="size-3.5 shrink-0" aria-hidden="true" />
              <span>
                {t('homeFiles.bundle.exportSuccessFiles', {
                  count: exportSuccess.fileCount,
                  path: exportSuccess.archivePath,
                })}
              </span>
            </p>
          ) : null}
        </form>
      ) : null}

      {activePanel === 'import' ? (
        <form
          onSubmit={(event) => void handleImportSubmit(event)}
          className="flex w-full max-w-xl flex-col gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-panel)] p-3"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-semibold text-foreground">
              {t('homeFiles.bundle.importTitle')}
            </span>
            <button
              type="button"
              aria-label={t('homeFiles.bundle.closeImport')}
              onClick={() => togglePanel(null)}
              className="rounded-sm p-0.5 text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground"
            >
              <X className="size-3.5" aria-hidden="true" />
            </button>
          </div>
          <Input
            value={archivePath}
            onChange={(event) => setArchivePath(event.target.value)}
            placeholder={t('homeFiles.bundle.importPlaceholder')}
            aria-label={t('homeFiles.bundle.importLabel')}
            className="h-8 text-xs font-mono"
          />
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            <Input
              value={overrideSlug}
              onChange={(event) => setOverrideSlug(event.target.value)}
              placeholder={t('homeFiles.bundle.overrideSlugPlaceholder')}
              aria-label={t('homeFiles.bundle.overrideSlugAria')}
              className="h-8 text-xs font-mono"
            />
            <Input
              value={overrideName}
              onChange={(event) => setOverrideName(event.target.value)}
              placeholder={t('homeFiles.bundle.overrideNamePlaceholder')}
              aria-label={t('homeFiles.bundle.overrideNameAria')}
              className="h-8 text-xs"
            />
          </div>
          <div className="flex items-center justify-end gap-2">
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={!archivePath.trim()}
              isLoading={importMutation.isPending}
            >
              {importMutation.isPending
                ? t('homeFiles.bundle.importing')
                : t('homeFiles.bundle.importButton')}
            </Button>
          </div>
          {importMutation.error ? (
            <p
              role="alert"
              className="text-xs text-[var(--status-danger-text)]"
            >
              {importMutation.error.message}
            </p>
          ) : null}
          {importSuccess ? (
            <p className="inline-flex items-center gap-1.5 text-xs text-[var(--status-success-text)]">
              <Check className="size-3.5 shrink-0" aria-hidden="true" />
              <span>
                {t('homeFiles.bundle.importSuccessDetail', {
                  name: importSuccess.name,
                  slug: importSuccess.slug,
                })}
              </span>
            </p>
          ) : null}
        </form>
      ) : null}
    </div>
  );
}
