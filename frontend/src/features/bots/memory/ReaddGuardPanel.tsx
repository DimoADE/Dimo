import { useTranslation } from 'react-i18next';
import { ShieldCheck } from 'lucide-react';
import type { MemoryReaddGuardEntry } from 'shared/types';

import { formatExpiryRemaining, formatIsoTimestamp } from './memoryMetrics';

export interface ReaddGuardPanelProps {
  entries: MemoryReaddGuardEntry[];
  isLoading: boolean;
}

export function ReaddGuardPanel({ entries, isLoading }: ReaddGuardPanelProps) {
  const { t, i18n } = useTranslation('bots');

  if (!isLoading && entries.length === 0) {
    return null;
  }

  return (
    <section
      aria-label={t('memory.readdGuard.title')}
      className="settings-surface flex flex-col overflow-hidden rounded-lg text-foreground"
    >
      <div className="flex items-center gap-2 border-b border-[var(--border-subtle)] px-3.5 py-2.5">
        <ShieldCheck
          className="size-3.5 text-muted-foreground"
          aria-hidden="true"
        />
        <h3 className="text-xs font-semibold text-foreground">
          {t('memory.readdGuard.title')}
        </h3>
        <span className="font-mono text-2xs tabular-nums text-muted-foreground">
          {entries.length}
        </span>
      </div>

      {isLoading && entries.length === 0 ? (
        <div className="space-y-1.5 p-3.5">
          <div className="h-8 rounded-sm bg-[var(--surface-control)]" />
          <div className="h-8 rounded-sm bg-[var(--surface-control)]" />
        </div>
      ) : (
        <div className="overflow-x-auto">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="border-b border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] text-2xs font-medium text-muted-foreground">
                <th className="px-3 py-2">
                  {t('memory.readdGuard.colPattern')}
                </th>
                <th className="px-3 py-2">
                  {t('memory.readdGuard.colReason')}
                </th>
                <th className="px-3 py-2">
                  {t('memory.readdGuard.colFingerprint')}
                </th>
                <th className="px-3 py-2">
                  {t('memory.readdGuard.colArchived')}
                </th>
                <th className="px-3 py-2">
                  {t('memory.readdGuard.colExpires')}
                </th>
              </tr>
            </thead>
            <tbody>
              {entries.map((entry, idx) => (
                <tr
                  key={entry.fingerprint}
                  className={
                    idx > 0
                      ? 'border-t border-[var(--border-subtle)] hover:bg-[var(--surface-control-hover)]'
                      : 'hover:bg-[var(--surface-control-hover)]'
                  }
                >
                  <td className="max-w-[260px] px-3 py-2 font-medium text-foreground">
                    <p className="line-clamp-2">{entry.excerpt}</p>
                  </td>
                  <td className="px-3 py-2 text-muted-foreground">
                    {entry.reason}
                  </td>
                  <td className="px-3 py-2 font-mono text-2xs text-muted-foreground">
                    <span title={entry.fingerprint}>
                      {entry.fingerprint.slice(0, 12)}
                    </span>
                  </td>
                  <td className="whitespace-nowrap px-3 py-2 font-mono text-2xs tabular-nums text-muted-foreground">
                    {formatIsoTimestamp(entry.archivedAt, i18n.language)}
                  </td>
                  <td className="whitespace-nowrap px-3 py-2 tabular-nums">
                    <div className="flex flex-col">
                      <span className="font-mono text-2xs text-foreground">
                        {formatIsoTimestamp(entry.expiresAt, i18n.language)}
                      </span>
                      <span className="text-2xs text-muted-foreground">
                        {formatExpiryRemaining(entry.expiresAt, t)}
                      </span>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
