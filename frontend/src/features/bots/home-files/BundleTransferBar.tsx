import { useState } from 'react';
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

  const togglePanel = (panel: ActivePanel) => {
    setExportSuccess(null);
    setImportSuccess(null);
    exportMutation.reset();
    importMutation.reset();
    setActivePanel((current) => (current === panel ? null : panel));
  };

  const handleExportSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    const result = await exportMutation.mutateAsync({
      destZipPath: destZipPath.trim() || null,
    });
    setExportSuccess(result);
  };

  const handleImportSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!archivePath.trim()) return;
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
          <Download className="size-3.5" />
          Export Bundle
        </Button>
        <Button
          type="button"
          variant="secondary"
          size="sm"
          onClick={() => togglePanel('import')}
        >
          <Upload className="size-3.5" />
          Import Bundle
        </Button>
      </div>

      {activePanel === 'export' ? (
        <form
          onSubmit={(event) => void handleExportSubmit(event)}
          className="flex w-full max-w-xl flex-col gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-card-strong)] p-3"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-semibold text-foreground">
              Export Secret-Scanned .dimo-bot.zip
            </span>
            <button
              type="button"
              aria-label="Close export panel"
              onClick={() => togglePanel(null)}
              className="rounded-sm p-0.5 text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground"
            >
              <X className="size-3.5" />
            </button>
          </div>
          <div className="flex items-center gap-2">
            <Input
              value={destZipPath}
              onChange={(event) => setDestZipPath(event.target.value)}
              placeholder="Destination path (optional, e.g. ~/exports/bot.dimo-bot.zip)"
              aria-label="Export archive path"
              className="h-8 text-xs font-mono"
            />
            <Button
              type="submit"
              variant="primary"
              size="sm"
              isLoading={exportMutation.isPending}
            >
              Export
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
              <Check className="size-3.5 shrink-0" />
              Exported {exportSuccess.fileCount} files to{' '}
              <span className="font-mono">{exportSuccess.archivePath}</span>
            </p>
          ) : null}
        </form>
      ) : null}

      {activePanel === 'import' ? (
        <form
          onSubmit={(event) => void handleImportSubmit(event)}
          className="flex w-full max-w-xl flex-col gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-card-strong)] p-3"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-semibold text-foreground">
              Import .dimo-bot.zip Bundle
            </span>
            <button
              type="button"
              aria-label="Close import panel"
              onClick={() => togglePanel(null)}
              className="rounded-sm p-0.5 text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground"
            >
              <X className="size-3.5" />
            </button>
          </div>
          <Input
            value={archivePath}
            onChange={(event) => setArchivePath(event.target.value)}
            placeholder="Archive path (e.g. /path/to/assistant.dimo-bot.zip)"
            aria-label="Import archive path"
            className="h-8 text-xs font-mono"
          />
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            <Input
              value={overrideSlug}
              onChange={(event) => setOverrideSlug(event.target.value)}
              placeholder="Override slug (optional)"
              aria-label="Override slug"
              className="h-8 text-xs font-mono"
            />
            <Input
              value={overrideName}
              onChange={(event) => setOverrideName(event.target.value)}
              placeholder="Override display name (optional)"
              aria-label="Override display name"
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
              Import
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
              <Check className="size-3.5 shrink-0" />
              Imported <span className="font-medium">
                {importSuccess.name}
              </span>{' '}
              (<span className="font-mono">{importSuccess.slug}</span>)
            </p>
          ) : null}
        </form>
      ) : null}
    </div>
  );
}
