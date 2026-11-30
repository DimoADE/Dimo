import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Plus, Search, Users } from 'lucide-react';
import type { GroupSpaceV2Record } from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Input } from '@/components/ui/input';
import {
  translateGroupGovernanceShort,
  translateGroupStatus,
} from '@/features/bots/api/botFormatters';

export interface GroupSidebarListProps {
  groups: GroupSpaceV2Record[];
  selectedGroupId: string | null;
  isLoading: boolean;
  onSelectGroup: (groupId: string) => void;
  onOpenCreate: () => void;
}

export function GroupSidebarList({
  groups,
  selectedGroupId,
  isLoading,
  onSelectGroup,
  onOpenCreate,
}: GroupSidebarListProps) {
  const { t } = useTranslation('bots');
  const [query, setQuery] = useState('');

  const filteredGroups = useMemo(() => {
    const trimmed = query.trim().toLowerCase();
    if (!trimmed) return groups;
    return groups.filter(
      (g) =>
        g.name.toLowerCase().includes(trimmed) ||
        g.slug.toLowerCase().includes(trimmed)
    );
  }, [groups, query]);

  return (
    <aside
      aria-label={t('groups.sidebarAria')}
      className="settings-sidebar flex h-full w-64 shrink-0 flex-col gap-2.5 rounded-lg p-3"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <Users className="h-4 w-4 text-muted-foreground" />
          <h2 className="text-sm font-semibold text-foreground">
            {t('groups.title')}
          </h2>
          <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs font-medium text-muted-foreground">
            {groups.length}
          </span>
        </div>
        <Button
          variant="secondary"
          size="xs"
          aria-label={t('groups.newGroup')}
          onClick={onOpenCreate}
        >
          <Plus className="h-3.5 w-3.5" />
          {t('groups.newGroupShort')}
        </Button>
      </div>

      {groups.length > 0 && (
        <div className="relative">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            aria-label={t('groups.filterAria')}
            className="pl-8 text-xs"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t('groups.filterPlaceholder')}
          />
        </div>
      )}

      <div className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto">
        {isLoading ? (
          <p className="py-6 text-center text-xs text-muted-foreground">
            {t('groups.loading')}
          </p>
        ) : filteredGroups.length === 0 ? (
          <EmptyState
            size="compact"
            icon={<Users />}
            title={
              groups.length === 0
                ? t('groups.emptyTitle')
                : t('groups.noMatchTitle')
            }
            description={
              groups.length === 0
                ? t('groups.emptyHint')
                : t('groups.noMatchHint')
            }
            action={
              groups.length === 0 ? (
                <Button variant="primary" size="xs" onClick={onOpenCreate}>
                  {t('groups.createFirst')}
                </Button>
              ) : undefined
            }
          />
        ) : (
          filteredGroups.map((group) => {
            const isSelected = group.id === selectedGroupId;
            const modeLabel = translateGroupGovernanceShort(
              t,
              group.governanceMode
            );
            return (
              <button
                key={group.id}
                type="button"
                aria-current={isSelected ? 'true' : undefined}
                onClick={() => onSelectGroup(group.id)}
                className={`flex min-h-9 w-full items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] ${
                  isSelected
                    ? 'bg-primary text-[var(--primary-control-foreground)]'
                    : 'text-foreground hover:bg-[var(--surface-control-hover)]'
                }`}
              >
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm font-medium leading-tight">
                    {group.name}
                  </div>
                  <div
                    className={`truncate text-2xs ${
                      isSelected
                        ? 'text-[var(--primary-control-foreground)] opacity-80'
                        : 'text-muted-foreground'
                    }`}
                  >
                    {modeLabel} · /{group.slug}
                  </div>
                </div>
                {group.status !== 'active' && (
                  <span
                    className={`shrink-0 text-2xs font-medium ${
                      isSelected
                        ? 'text-[var(--primary-control-foreground)] opacity-90'
                        : 'text-muted-foreground'
                    }`}
                  >
                    {translateGroupStatus(t, group.status)}
                  </span>
                )}
              </button>
            );
          })
        )}
      </div>
    </aside>
  );
}
