import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Check, FolderOpen, X } from 'lucide-react';
import type { BotRecord } from 'shared/types';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { pickHostFile, pickHostSavePath } from '@/lib/hostFs';

import {
  type BotBundleExportResult,
  useExportBotBundle,
  useImportBotBundle,
} from './useBotHomeFiles';

export type BundleTransferPanel = 'export' | 'import';

export interface BundleTransferBarProps {
  botId: string;
  botSlug?: string;
  activePanel: BundleTransferPanel | null;
  onClose: () => void;
  onImportedBot?: (bot: BotRecord) => void;
}

export function BundleTransferBar({
  botId,
  botSlug,
  activePanel,
  onClose,
  onImportedBot,
}: BundleTransferBarProps) {
  const { t } = useTranslation('bots');
  const [destZipPath, setDestZipPath] = useState(
    botSlug ? `${botSlug}.dimo-bot.zip` : ''
  );
  const [archivePath, setArchivePath] = useState('');
  const [overrideSlug, setOverrideSlug] = useState('');
  const [overrideName, setOverrideName] = useState('');
  const [isPickingPath, setIsPickingPath] = useState(false);
  const [pickerError, setPickerError] = useState<string | null>(null);
  const [exportSuccess, setExportSuccess] =
    useState<BotBundleExportResult | null>(null);
  const [importSuccess, setImportSuccess] = useState<BotRecord | null>(null);

  const exportMutation = useExportBotBundle(botId);
  const importMutation = useImportBotBundle(botId);
  const resetExport = exportMutation.reset;
  const resetImport = importMutation.reset;

  useEffect(() => {
    setDestZipPath(botSlug ? `${botSlug}.dimo-bot.zip` : '');
    setArchivePath('');
    setOverrideSlug('');
    setOverrideName('');
    setPickerError(null);
    setExportSuccess(null);
    setImportSuccess(null);
    resetExport();
    resetImport();
  }, [botId, botSlug, resetExport, resetImport]);

  useEffect(() => {
    setPickerError(null);
    setExportSuccess(null);
    setImportSuccess(null);
    resetExport();
    resetImport();
  }, [activePanel, resetExport, resetImport]);

  const handleExportSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    setPickerError(null);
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
    setPickerError(null);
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

  const handleChooseExportPath = async () => {
    if (isPickingPath) return;
    setPickerError(null);
    setIsPickingPath(true);
    try {
      const defaultName =
        destZipPath.trim().replaceAll('\\', '/').split('/').pop() ||
        (botSlug ? `${botSlug}.dimo-bot.zip` : 'bot.dimo-bot.zip');
      const selected = await pickHostSavePath({
        title: t('homeFiles.bundle.exportTitle'),
        defaultName,
        extensions: ['zip'],
      });
      if (selected && selected.trim()) {
        setDestZipPath(selected.trim());
      }
    } catch (error) {
      setPickerError(
        error instanceof Error ? error.message : t('homeFiles.bundle.error')
      );
    } finally {
      setIsPickingPath(false);
    }
  };

  const handleChooseImportFile = async () => {
    if (isPickingPath) return;
    setPickerError(null);
    setIsPickingPath(true);
    try {
      const selected = await pickHostFile({
        title: t('homeFiles.bundle.chooseFileAria'),
        extensions: ['zip'],
        value: archivePath,
      });
      if (selected && selected.trim()) {
        setArchivePath(selected.trim());
      }
    } catch (error) {
      setPickerError(
        error instanceof Error ? error.message : t('homeFiles.bundle.error')
      );
    } finally {
      setIsPickingPath(false);
    }
  };

  if (activePanel === 'export') {
    const exportErrorMessage = exportMutation.error?.message ?? pickerError;
    return (
      <form
        onSubmit={(event) => void handleExportSubmit(event)}
        className="flex w-full flex-col gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-panel)] p-3"
      >
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs font-semibold text-foreground">
            {t('homeFiles.bundle.exportTitle')}
          </span>
          <button
            type="button"
            aria-label={t('homeFiles.bundle.closeExport')}
            onClick={onClose}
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
            className="h-8 flex-1 font-mono text-xs"
          />
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={isPickingPath || exportMutation.isPending}
            data-testid="bundle-export-choose-path"
            onClick={() => void handleChooseExportPath()}
          >
            <FolderOpen className="size-3.5" aria-hidden="true" />
            {t('homeFiles.bundle.chooseFile')}
          </Button>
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
        {exportErrorMessage ? (
          <p
            role="alert"
            className="text-xs text-[var(--status-danger-text)]"
          >
            {exportErrorMessage}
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
    );
  }

  if (activePanel === 'import') {
    const importErrorMessage = importMutation.error?.message ?? pickerError;
    return (
      <form
        onSubmit={(event) => void handleImportSubmit(event)}
        className="flex w-full flex-col gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-panel)] p-3"
      >
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs font-semibold text-foreground">
            {t('homeFiles.bundle.importTitle')}
          </span>
          <button
            type="button"
            aria-label={t('homeFiles.bundle.closeImport')}
            onClick={onClose}
            className="rounded-sm p-0.5 text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground"
          >
            <X className="size-3.5" aria-hidden="true" />
          </button>
        </div>
        <div className="flex items-center gap-2">
          <Input
            value={archivePath}
            onChange={(event) => setArchivePath(event.target.value)}
            placeholder={t('homeFiles.bundle.importPlaceholder')}
            aria-label={t('homeFiles.bundle.importLabel')}
            className="h-8 flex-1 font-mono text-xs"
          />
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={isPickingPath || importMutation.isPending}
            data-testid="bundle-import-choose-file"
            onClick={() => void handleChooseImportFile()}
          >
            <FolderOpen className="size-3.5" aria-hidden="true" />
            {t('homeFiles.bundle.chooseFile')}
          </Button>
        </div>
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
          <Input
            value={overrideSlug}
            onChange={(event) => setOverrideSlug(event.target.value)}
            placeholder={t('homeFiles.bundle.overrideSlugPlaceholder')}
            aria-label={t('homeFiles.bundle.overrideSlugAria')}
            className="h-8 font-mono text-xs"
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
        {importErrorMessage ? (
          <p
            role="alert"
            className="text-xs text-[var(--status-danger-text)]"
          >
            {importErrorMessage}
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
    );
  }

  return null;
}
