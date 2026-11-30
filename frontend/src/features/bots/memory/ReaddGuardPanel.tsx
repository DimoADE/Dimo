import { ShieldCheck } from 'lucide-react';
import type { MemoryReaddGuardEntry } from 'shared/types';

import { EmptyState } from '@/components/ui/empty-state';

import {
  formatExpiryRemaining,
  formatIsoTimestamp,
  READD_GUARD_TTL_DAYS,
} from './memoryMetrics';

export interface ReaddGuardPanelProps {
  entries: MemoryReaddGuardEntry[];
  isLoading: boolean;
}

export function ReaddGuardPanel({ entries, isLoading }: ReaddGuardPanelProps) {
  return (
    <section
      aria-label="14-day Re-Add Guard list"
      className="settings-surface flex flex-col gap-3 rounded-lg p-3.5 text-foreground"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <ShieldCheck className="size-4 text-muted-foreground" />
          <h3 className="text-sm font-semibold text-foreground">
            {READD_GUARD_TTL_DAYS}-Day Re-Add Guard
          </h3>
          <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 font-mono text-[10px] font-medium text-muted-foreground">
            {entries.length}
          </span>
        </div>
        <span className="text-[11px] text-muted-foreground">
          Deleted or archived items blocked from automatic re-insertion
        </span>
      </div>

      {isLoading && entries.length === 0 ? (
        <div className="space-y-1.5">
          <div className="h-8 rounded-sm bg-[var(--surface-control)]" />
          <div className="h-8 rounded-sm bg-[var(--surface-control)]" />
        </div>
      ) : entries.length === 0 ? (
        <EmptyState
          size="compact"
          icon={<ShieldCheck />}
          title="No active re-add guards"
          description="Recently archived or deleted memory fingerprints are tracked here for 14 days."
          className="rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)]"
        />
      ) : (
        <div className="overflow-x-auto rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)]">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="border-b border-[var(--border-subtle)] bg-[var(--surface-topbar)] text-[11px] font-medium text-muted-foreground">
                <th className="px-3 py-2">Excerpt</th>
                <th className="px-3 py-2">Reason</th>
                <th className="px-3 py-2">Fingerprint</th>
                <th className="px-3 py-2">Archived</th>
                <th className="px-3 py-2">Expires</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-[var(--border-subtle)]">
              {entries.map((entry) => (
                <tr
                  key={entry.fingerprint}
                  className="hover:bg-[var(--surface-control-hover)]"
                >
                  <td className="max-w-[260px] px-3 py-2 font-medium text-foreground">
                    <p className="line-clamp-2">{entry.excerpt}</p>
                  </td>
                  <td className="px-3 py-2 text-muted-foreground">
                    {entry.reason}
                  </td>
                  <td className="px-3 py-2 font-mono text-[11px] text-muted-foreground">
                    <span title={entry.fingerprint}>
                      {entry.fingerprint.slice(0, 12)}
                    </span>
                  </td>
                  <td className="whitespace-nowrap px-3 py-2 font-mono text-[11px] text-muted-foreground">
                    {formatIsoTimestamp(entry.archivedAt)}
                  </td>
                  <td className="whitespace-nowrap px-3 py-2">
                    <div className="flex flex-col">
                      <span className="font-mono text-[11px] text-foreground">
                        {formatIsoTimestamp(entry.expiresAt)}
                      </span>
                      <span className="text-[10px] text-muted-foreground">
                        {formatExpiryRemaining(entry.expiresAt)}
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
