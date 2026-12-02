import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { KeyRound, Plus } from 'lucide-react';
import type { BotRecord } from 'shared/types';

import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';
import { Button } from '@/components/ui/button';

export interface BotCompactSwitcherProps {
  bots: BotRecord[];
  selectedBotId: string | null;
  onSelectBot: (bot: BotRecord) => void;
  onOpenCreate: () => void;
}

export function BotCompactSwitcher({
  bots,
  selectedBotId,
  onSelectBot,
  onOpenCreate,
}: BotCompactSwitcherProps) {
  const { t } = useTranslation('bots');
  const botOptions = useMemo<AstryxSelectOption[]>(
    () =>
      bots.map((bot) => ({
        value: bot.id,
        label: `${bot.name} (@${bot.slug})`,
      })),
    [bots]
  );

  return (
    <div className="flex items-center justify-between gap-2">
      <div className="flex min-w-0 flex-1 items-center gap-2 text-xs text-muted-foreground">
        <span className="shrink-0">{t('shell.compactSwitcherLabel')}</span>
        <AstryxSelect
          size="compact"
          ariaLabel={t('sidebar.switchBot')}
          value={selectedBotId ?? ''}
          placeholder={t('sidebar.noBots')}
          disabled={bots.length === 0}
          options={botOptions}
          className="min-w-0 flex-1"
          onChange={(nextId) => {
            const next = bots.find((bot) => bot.id === nextId);
            if (next) onSelectBot(next);
          }}
        />
      </div>
      <Button
        type="button"
        variant="secondary"
        size="xs"
        onClick={onOpenCreate}
      >
        <Plus className="h-3 w-3" aria-hidden="true" />
        {t('sidebar.newBotShort')}
      </Button>
    </div>
  );
}

export interface BotMigrationBannerProps {
  botCount: number;
  accountCount: number;
  isResolving: boolean;
  error: string | null;
  onSkip: () => void;
  onReview: () => void;
}

export function BotMigrationBanner({
  botCount,
  accountCount,
  isResolving,
  error,
  onSkip,
  onReview,
}: BotMigrationBannerProps) {
  const { t } = useTranslation('bots');
  return (
    <div className="settings-surface flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] px-3.5 py-2.5 text-xs">
      <div className="flex items-center gap-2 text-foreground">
        <KeyRound
          className="h-4 w-4 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
        <span>
          {t('shell.migrationBannerBody', { botCount, accountCount })}
        </span>
      </div>
      <div className="flex items-center gap-2">
        <Button
          type="button"
          variant="secondary"
          size="xs"
          disabled={isResolving}
          onClick={onSkip}
        >
          {t('shell.migrationBannerSkip')}
        </Button>
        <Button type="button" variant="primary" size="xs" onClick={onReview}>
          {t('shell.migrationBannerAction')}
        </Button>
      </div>
      {error && (
        <p
          className="w-full text-xs text-[var(--status-danger-text)]"
          role="alert"
        >
          {error}
        </p>
      )}
    </div>
  );
}
