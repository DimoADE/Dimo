import { useTranslation } from 'react-i18next';
import type { WhoCanAskPolicy } from 'shared/types';

import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';

import {
  IM_CHANNEL_PLATFORMS,
  WHO_CAN_ASK_POLICY_OPTIONS,
} from './useBotConnectors';

export interface ImChannelWhoCanAskFieldsProps {
  platform: string;
  onPlatformChange: (value: string) => void;
  channelId: string;
  onChannelIdChange: (value: string) => void;
  policy: WhoCanAskPolicy;
  onPolicyChange: (value: WhoCanAskPolicy) => void;
  allowedSendersText: string;
  onAllowedSendersChange: (value: string) => void;
}

export function ImChannelWhoCanAskFields({
  platform,
  onPlatformChange,
  channelId,
  onChannelIdChange,
  policy,
  onPolicyChange,
  allowedSendersText,
  onAllowedSendersChange,
}: ImChannelWhoCanAskFieldsProps) {
  const { t } = useTranslation('bots');
  const showAllowlist =
    policy === 'allowlist' || policy === 'allowlist_with_approval';
  const activePolicy = WHO_CAN_ASK_POLICY_OPTIONS.find(
    (opt) => opt.value === policy
  );

  return (
    <>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="binding-im-platform">
            {t('connectors.dialog.imPlatformLabel')}
          </Label>
          <select
            id="binding-im-platform"
            className="raised-control h-8 w-full rounded-md px-2.5 text-sm text-foreground"
            value={platform}
            onChange={(e) => onPlatformChange(e.target.value)}
          >
            {IM_CHANNEL_PLATFORMS.map((p) => (
              <option key={p.id} value={p.id}>
                {t(p.labelKey as never)}
              </option>
            ))}
          </select>
        </div>
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="binding-endpoint">
            {t('connectors.dialog.imChannelLabel')}
          </Label>
          <Input
            id="binding-endpoint"
            className="font-mono"
            value={channelId}
            onChange={(e) => onChannelIdChange(e.target.value)}
            placeholder={t('connectors.dialog.imChannelPlaceholder')}
          />
        </div>
      </div>

      <div className="settings-surface flex flex-col gap-2.5 rounded-lg p-3">
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="binding-who-can-ask">
            {t('connectors.whoCanAsk.label')}
          </Label>
          <select
            id="binding-who-can-ask"
            className="raised-control h-8 w-full rounded-md px-2.5 text-sm text-foreground"
            value={policy}
            onChange={(e) => onPolicyChange(e.target.value as WhoCanAskPolicy)}
          >
            {WHO_CAN_ASK_POLICY_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {t(opt.labelKey as never)}
              </option>
            ))}
          </select>
          {activePolicy && (
            <p className="text-xs text-muted-foreground">
              {t(activePolicy.descriptionKey as never)}
            </p>
          )}
        </div>

        {showAllowlist && (
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="binding-allowed-senders">
              {t('connectors.whoCanAsk.allowlistInputLabel')}
            </Label>
            <Textarea
              id="binding-allowed-senders"
              className="min-h-[64px] font-mono text-xs"
              value={allowedSendersText}
              onChange={(e) => onAllowedSendersChange(e.target.value)}
              placeholder={t('connectors.whoCanAsk.allowlistPlaceholder')}
            />
          </div>
        )}
      </div>
    </>
  );
}
