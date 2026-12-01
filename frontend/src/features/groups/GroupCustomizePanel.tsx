import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Check } from 'lucide-react';
import type { BotRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { BotConnectorsTab } from '@/features/bots/connectors';
import {
  SPACE_TAG_PRESETS,
  getGroupTagConfig,
  saveGroupTag,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import '@/features/collaboration/collaboration.css';
import { cn } from '@/lib/utils';
import { GroupMembersGovernancePanel } from './GroupMembersGovernancePanel';
import {
  useUpdateGlobalGroup,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

export interface GroupCustomizePanelProps {
  detail: GroupSpaceV2Detail;
  availableBots: BotRecord[];
  onDeleted?: (groupId: string) => void;
}

export function GroupCustomizePanel({
  detail,
  availableBots,
  onDeleted,
}: GroupCustomizePanelProps) {
  const { t } = useTranslation('bots');
  useBotAvatarVersion();
  const updateGroup = useUpdateGlobalGroup();

  const [name, setName] = useState(detail.group.name);
  const [tagColorId, setTagColorId] = useState<string>(
    () => getGroupTagConfig(detail.group.id)?.colorId ?? ''
  );
  const [savedNotice, setSavedNotice] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

  useEffect(() => {
    setName(detail.group.name);
    setTagColorId(getGroupTagConfig(detail.group.id)?.colorId ?? '');
    setSavedNotice(false);
    setSaveError(null);
  }, [detail.group.id, detail.group.name]);

  const handleSaveProfile = async (event: React.FormEvent) => {
    event.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      setSaveError(t('groups.createDialog.errorRequired'));
      return;
    }

    setSaveError(null);
    setSavedNotice(false);
    const currentTagId =
      getGroupTagConfig(detail.group.id)?.colorId ?? detail.group.tagHue ?? '';
    const nextTagId = tagColorId || '';
    try {
      if (trimmed !== detail.group.name || nextTagId !== currentTagId) {
        await updateGroup.mutateAsync({
          groupId: detail.group.id,
          ...(trimmed !== detail.group.name ? { name: trimmed } : {}),
          ...(nextTagId !== currentTagId ? { tagHue: nextTagId || null } : {}),
        });
      }
      saveGroupTag(detail.group.id, tagColorId || null);
      setSavedNotice(true);
    } catch (error) {
      setSaveError(
        error instanceof Error ? error.message : t('groups.members.saveError')
      );
    }
  };

  return (
    <div
      className="h-full overflow-y-auto px-4 pb-8 pt-16"
      data-testid="group-customize-panel"
    >
      <div className="mx-auto flex w-full max-w-2xl flex-col gap-4">
        <div className="flex items-center justify-between gap-2">
          <h2 className="text-base font-semibold text-foreground">
            {t('capsule.customize')}
          </h2>
          {savedNotice ? (
            <span className="inline-flex items-center gap-1 text-xs font-medium text-[var(--status-success-text)]">
              <Check className="h-3.5 w-3.5" aria-hidden="true" />
              {t('capsule.customizeSaved')}
            </span>
          ) : null}
        </div>

        <form
          onSubmit={handleSaveProfile}
          className="settings-surface flex flex-col gap-3.5 rounded-lg p-4"
        >
          <h3 className="text-xs font-semibold text-foreground">
            {t('capsule.customizeGroupProfile')}
          </h3>

          <div className="space-y-1.5">
            <Label htmlFor="customize-group-name">
              {t('groups.createDialog.nameLabel')}
            </Label>
            <Input
              id="customize-group-name"
              value={name}
              onChange={(event) => {
                setName(event.target.value);
                setSavedNotice(false);
              }}
              placeholder={t('groups.createDialog.namePlaceholder')}
              className="h-8 px-2.5 text-[13px]"
            />
          </div>

          <div className="space-y-1.5">
            <Label>{t('capsule.customizeGroupTag')}</Label>
            <div className="flex flex-wrap gap-1.5">
              <button
                type="button"
                className={cn(
                  'collaboration-tag-swatch',
                  !tagColorId && 'is-selected'
                )}
                onClick={() => {
                  setTagColorId('');
                  setSavedNotice(false);
                }}
              >
                <span>{t('groups.createDialog.tagNone')}</span>
              </button>
              {SPACE_TAG_PRESETS.map((preset) => {
                const active = tagColorId === preset.id;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    className={cn(
                      'collaboration-tag-swatch',
                      active && 'is-selected'
                    )}
                    onClick={() => {
                      setTagColorId((current) =>
                        current === preset.id ? '' : preset.id
                      );
                      setSavedNotice(false);
                    }}
                  >
                    <span
                      className="collaboration-space-tag-dot"
                      style={{ backgroundColor: `hsl(${preset.hue})` }}
                    />
                    <span>{preset.label}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {saveError ? (
            <p
              role="alert"
              className="text-xs text-[var(--status-danger-text)]"
            >
              {saveError}
            </p>
          ) : null}

          <div className="flex justify-end">
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={updateGroup.isPending || !name.trim()}
            >
              {updateGroup.isPending ? t('common.saving') : t('common.save')}
            </Button>
          </div>
        </form>

        <GroupMembersGovernancePanel
          detail={detail}
          availableBots={availableBots}
          onDeleted={onDeleted}
        />

        <section
          className="flex flex-col gap-2"
          data-testid="group-customize-connectors-section"
        >
          <BotConnectorsTab
            botId={detail.group.id}
            botName={detail.group.name}
            ownerKind="group"
          />
        </section>
      </div>
    </div>
  );
}
