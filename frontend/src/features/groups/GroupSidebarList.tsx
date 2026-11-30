import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Plus, Search, Users } from 'lucide-react';
import type { BotRecord, GroupSpaceV2Record } from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Input } from '@/components/ui/input';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  getGroupTagHue,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import { translateGroupGovernanceShort } from '@/features/bots/api/botFormatters';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { CONTACT_AVATAR_PX } from '@/features/collaboration/space/types';
import '@/features/collaboration/collaboration.css';
import { cn } from '@/lib/utils';

export interface GroupSidebarListProps {
  groups: GroupSpaceV2Record[];
  availableBots?: BotRecord[];
  selectedGroupId: string | null;
  isLoading: boolean;
  onSelectGroup: (groupId: string) => void;
  onOpenCreate: () => void;
}

export function GroupSidebarList({
  groups,
  availableBots = [],
  selectedGroupId,
  isLoading,
  onSelectGroup,
  onOpenCreate,
}: GroupSidebarListProps) {
  const { t } = useTranslation('bots');
  useBotAvatarVersion();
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
      className="collaboration-bots-dock settings-sidebar flex h-full w-64 shrink-0 flex-col gap-2.5 rounded-lg p-3"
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

      <div className="collaboration-space-list flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto">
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
            const tagHue = getGroupTagHue(group.id);
            const avatars =
              availableBots.length > 0
                ? availableBots
                    .slice(0, 3)
                    .map((b) => getBotAvatar(b.id, b.name))
                : deriveFallbackGroupAvatars(group.id, group.name);

            return (
              <div key={group.id} className="collaboration-space">
                <div className="collaboration-space-row-outer">
                  <div
                    className={cn(
                      'workspace-session-row collaboration-space-row flex-1 min-w-0',
                      isSelected && 'is-selected'
                    )}
                  >
                    <button
                      type="button"
                      aria-current={isSelected ? 'true' : undefined}
                      onClick={() => onSelectGroup(group.id)}
                      className="workspace-session-row-main collaboration-space-header-main collaboration-contact-row-main"
                    >
                      <GroupAvatar
                        avatars={avatars}
                        tagHue={tagHue}
                        size={CONTACT_AVATAR_PX}
                      />
                      <span className="collaboration-member-title-group">
                        <span className="collaboration-contact-name-line">
                          <span className="workspace-session-title">
                            {group.name}
                          </span>
                        </span>
                        <span className="collaboration-member-subtitle collaboration-member-last-message">
                          {modeLabel}
                        </span>
                      </span>
                    </button>
                  </div>
                </div>
              </div>
            );
          })
        )}
      </div>
    </aside>
  );
}
