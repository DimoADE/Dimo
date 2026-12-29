import { Loader2 } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';

import { useBackendTransport } from '@/lib/transport';

export type PluginInstallStage =
  | 'preparing'
  | 'downloading'
  | 'inspecting'
  | 'copying'
  | 'registering'
  | 'enabling'
  | 'activating'
  | 'completed';

export interface PluginInstallProgress {
  pluginId?: string | null;
  stage: PluginInstallStage;
  percent: number;
  downloadedBytes?: number | null;
  totalBytes?: number | null;
}

const VALID_STAGES = new Set<string>([
  'preparing',
  'downloading',
  'inspecting',
  'copying',
  'registering',
  'enabling',
  'activating',
  'completed',
]);

function parseProgressPayload(raw: unknown): PluginInstallProgress | null {
  if (!raw || typeof raw !== 'object') return null;
  const record = raw as Record<string, unknown>;
  const stage =
    typeof record.stage === 'string' && VALID_STAGES.has(record.stage)
      ? (record.stage as PluginInstallStage)
      : null;
  if (!stage) return null;
  const percentRaw =
    typeof record.percent === 'number' && Number.isFinite(record.percent)
      ? record.percent
      : 0;
  const percent = Math.max(0, Math.min(100, Math.round(percentRaw)));
  const downloadedBytes =
    typeof record.downloadedBytes === 'number' &&
    Number.isFinite(record.downloadedBytes)
      ? record.downloadedBytes
      : null;
  const totalBytes =
    typeof record.totalBytes === 'number' && Number.isFinite(record.totalBytes)
      ? record.totalBytes
      : null;
  return {
    pluginId: typeof record.pluginId === 'string' ? record.pluginId : null,
    stage,
    percent,
    downloadedBytes,
    totalBytes,
  };
}

export function formatInstallBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function installStageLabel(
  stage: PluginInstallStage,
  t: TFunction<'settings'>
): string {
  switch (stage) {
    case 'preparing':
      return t('plugins.installStagePreparing');
    case 'downloading':
      return t('plugins.installStageDownloading');
    case 'inspecting':
      return t('plugins.installStageInspecting');
    case 'copying':
      return t('plugins.installStageCopying');
    case 'registering':
      return t('plugins.installStageRegistering');
    case 'enabling':
      return t('plugins.installStageEnabling');
    case 'activating':
      return t('plugins.installStageActivating');
    case 'completed':
      return t('plugins.installStageCompleted');
  }
}

export function usePluginInstallProgress(active: boolean) {
  const transport = useBackendTransport();
  const [progress, setProgress] = useState<PluginInstallProgress | null>(null);

  useEffect(() => {
    if (!active) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;

    const handle = transport.listen?.('plugin-install-progress', (payload) => {
      if (disposed) return;
      const parsed = parseProgressPayload(payload);
      if (!parsed) return;
      setProgress((prev) => {
        if (!prev) return parsed;
        const nextPercent = Math.max(prev.percent, parsed.percent);
        return {
          ...parsed,
          percent: nextPercent,
        };
      });
    });

    if (handle) {
      void handle
        .then((stop) => {
          if (disposed) stop();
          else unlisten = stop;
        })
        .catch(() => undefined);
    }

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [active, transport]);

  const begin = useCallback(
    (stage: PluginInstallStage = 'preparing', percent = 10) => {
      setProgress({ stage, percent });
    },
    []
  );

  const advance = useCallback((stage: PluginInstallStage, percent: number) => {
    setProgress((prev) => ({
      pluginId: prev?.pluginId ?? null,
      stage,
      percent: Math.max(prev?.percent ?? 0, percent),
    }));
  }, []);

  const reset = useCallback(() => {
    setProgress(null);
  }, []);

  return { progress, begin, advance, reset };
}

export function PluginInstallProgressBar({
  progress,
}: {
  progress: PluginInstallProgress | null;
}) {
  const { t } = useTranslation('settings');
  const stage: PluginInstallStage = progress?.stage ?? 'preparing';
  const percent = Math.max(
    0,
    Math.min(100, Math.round(progress?.percent ?? 10))
  );
  const label = installStageLabel(stage, t);
  const byteDetail =
    stage === 'downloading' && progress?.downloadedBytes != null
      ? progress.totalBytes != null && progress.totalBytes > 0
        ? `${formatInstallBytes(progress.downloadedBytes)} / ${formatInstallBytes(progress.totalBytes)}`
        : formatInstallBytes(progress.downloadedBytes)
      : null;

  return (
    <div
      className="product-plugin-install-progress"
      role="status"
      aria-live="polite"
    >
      <div className="product-plugin-install-progress-head">
        <span className="product-plugin-install-progress-stage">
          <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
          <span>{label}</span>
        </span>
        <span className="product-plugin-install-progress-percent">
          {percent}%
        </span>
      </div>
      <div
        className="product-plugin-install-progress-track"
        role="progressbar"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
      >
        <div
          className="product-plugin-install-progress-fill"
          style={{ width: `${percent}%` }}
        />
      </div>
      {byteDetail ? (
        <p className="product-plugin-install-progress-meta">{byteDetail}</p>
      ) : null}
    </div>
  );
}
