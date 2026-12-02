import { Loader2, Save, SendHorizontal } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { TextInput } from '@astryxdesign/core/TextInput';

import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';

import {
  CHANNEL_KINDS,
  IM_CHANNEL_KINDS,
  INBOUND_CHANNEL_KINDS,
  kindLabel,
  secretMeta,
  type ChannelDraft,
} from './chatChannelModel';

export interface ChatChannelFormDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  isEditing: boolean;
  hasToken: boolean;
  draft: ChannelDraft;
  onChangeDraft: (patch: Partial<ChannelDraft>) => void;
  onSubmit: () => void | Promise<void>;
  saving?: boolean;
  includeWebhook?: boolean;
  description?: string;
  onRemoveToken?: () => void | Promise<void>;
  onOpenWeixinQr?: () => void;
  canTestChannel?: boolean;
  testing?: boolean;
  onTestChannel?: () => void | Promise<void>;
  errorMessage?: string | null;
}

export function ChatChannelFormDialog({
  open,
  onOpenChange,
  isEditing,
  hasToken,
  draft,
  onChangeDraft,
  onSubmit,
  saving = false,
  includeWebhook = true,
  description,
  onRemoveToken,
  onOpenWeixinQr,
  canTestChannel = false,
  testing = false,
  onTestChannel,
  errorMessage,
}: ChatChannelFormDialogProps) {
  const { t } = useTranslation(['settings', 'common']);
  const secret = secretMeta(draft.kind, draft.weixin_mode, t);
  const availableKinds = includeWebhook ? CHANNEL_KINDS : IM_CHANNEL_KINDS;

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      role="dialog"
      aria-modal="true"
      aria-labelledby="chat-channel-dialog-title"
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle id="chat-channel-dialog-title">
            {isEditing
              ? t('chatChannels.editChannel')
              : t('chatChannels.newChannel')}
          </DialogTitle>
          <DialogDescription>
            {description ?? t('chatChannels.dialogDescription')}
          </DialogDescription>
        </DialogHeader>

        <div className="grid grid-cols-[minmax(0,1fr)_180px] gap-3">
          <div className="space-y-1.5">
            <Label className="text-xs">{t('chatChannels.nameLabel')}</Label>
            <TextInput
              label={t('chatChannels.nameLabel')}
              isLabelHidden
              value={draft.name}
              onChange={(value) => onChangeDraft({ name: value })}
              placeholder={t('chatChannels.namePlaceholder')}
              width="100%"
              className="[&_input]:text-sm"
            />
          </div>
          <div className="space-y-1.5">
            <Label className="text-xs">{t('chatChannels.typeLabel')}</Label>
            <Select
              value={draft.kind}
              onValueChange={(value) => onChangeDraft({ kind: value })}
            >
              <SelectTrigger aria-label={t('chatChannels.typeLabel')}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {availableKinds.map((kind) => (
                  <SelectItem key={kind.value} value={kind.value}>
                    {kindLabel(kind.value, t)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        </div>

        {draft.kind === 'telegram' ? (
          <div className="space-y-1.5">
            <Label className="text-xs">Chat ID</Label>
            <TextInput
              label="Chat ID"
              isLabelHidden
              value={draft.chat_id}
              onChange={(value) => onChangeDraft({ chat_id: value })}
              placeholder={t('chatChannels.telegramChatPlaceholder')}
              width="100%"
              className="[&_input]:text-sm"
            />
            <div className="flex items-center justify-between pt-1">
              <Label className="text-xs">
                {t('chatChannels.topicModeLabel')}
              </Label>
              <Switch
                className="settings-switch"
                checked={draft.topic_mode}
                onCheckedChange={(checked: boolean) =>
                  onChangeDraft({ topic_mode: checked })
                }
              />
            </div>
            <div className="flex items-center justify-between">
              <Label className="text-xs">
                {t('chatChannels.dailyReportLabel')}
              </Label>
              <Switch
                className="settings-switch"
                checked={draft.daily_report_enabled}
                onCheckedChange={(checked: boolean) =>
                  onChangeDraft({ daily_report_enabled: checked })
                }
              />
            </div>
            {draft.daily_report_enabled ? (
              <Input
                type="time"
                value={draft.daily_report_time}
                onChange={(event) =>
                  onChangeDraft({ daily_report_time: event.target.value })
                }
              />
            ) : null}
          </div>
        ) : null}

        {draft.kind === 'feishu' ? (
          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1.5">
              <Label className="text-xs">App ID</Label>
              <TextInput
                label="App ID"
                isLabelHidden
                value={draft.app_id}
                onChange={(value) => onChangeDraft({ app_id: value })}
                placeholder="cli_xxxxxxxx"
                width="100%"
                className="[&_input]:text-sm"
              />
            </div>
            <div className="space-y-1.5">
              <Label className="text-xs">
                {t('chatChannels.feishuChatLabel')}
              </Label>
              <TextInput
                label={t('chatChannels.feishuChatLabel')}
                isLabelHidden
                value={draft.chat_id}
                onChange={(value) => onChangeDraft({ chat_id: value })}
                placeholder="oc_xxxxxxxx"
                width="100%"
                className="[&_input]:text-sm"
              />
            </div>
          </div>
        ) : null}

        {draft.kind === 'qq' ? (
          <div className="space-y-3">
            <div className="space-y-1.5">
              <Label className="text-xs">
                {t('chatChannels.qqHttpLabel')}
              </Label>
              <TextInput
                label={t('chatChannels.qqHttpLabel')}
                isLabelHidden
                value={draft.base_url}
                onChange={(value) => onChangeDraft({ base_url: value })}
                placeholder="http://127.0.0.1:3000"
                width="100%"
                className="[&_input]:text-sm"
              />
            </div>
            <div className="space-y-1.5">
              <Label className="text-xs">{t('chatChannels.qqWsLabel')}</Label>
              <TextInput
                label={t('chatChannels.qqWsLabel')}
                isLabelHidden
                value={draft.ws_url}
                onChange={(value) => onChangeDraft({ ws_url: value })}
                placeholder={t('chatChannels.qqWsPlaceholder')}
                width="100%"
                className="[&_input]:text-sm"
              />
            </div>
            <div className="grid grid-cols-[160px_minmax(0,1fr)] gap-3">
              <div className="space-y-1.5">
                <Label className="text-xs">
                  {t('chatChannels.messageTypeLabel')}
                </Label>
                <Select
                  value={draft.message_type}
                  onValueChange={(value) =>
                    onChangeDraft({ message_type: value })
                  }
                >
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="group">
                      {t('chatChannels.messageTypeGroup')}
                    </SelectItem>
                    <SelectItem value="private">
                      {t('chatChannels.messageTypePrivate')}
                    </SelectItem>
                  </SelectContent>
                </Select>
              </div>
              <div className="space-y-1.5">
                <Label className="text-xs">
                  {draft.message_type === 'private'
                    ? t('chatChannels.qqTargetPrivate')
                    : t('chatChannels.qqTargetGroup')}
                </Label>
                <TextInput
                  label={
                    draft.message_type === 'private'
                      ? t('chatChannels.qqTargetPrivate')
                      : t('chatChannels.qqTargetGroup')
                  }
                  isLabelHidden
                  value={draft.target_id}
                  onChange={(value) => onChangeDraft({ target_id: value })}
                  placeholder={t('chatChannels.qqTargetPlaceholder')}
                  width="100%"
                  className="[&_input]:text-sm"
                />
              </div>
            </div>
          </div>
        ) : null}

        {draft.kind === 'weixin' ? (
          <div className="space-y-1.5">
            <Label className="text-xs">
              {t('chatChannels.weixinModeLabel')}
            </Label>
            <Select
              value={draft.weixin_mode}
              onValueChange={(value) => onChangeDraft({ weixin_mode: value })}
            >
              <SelectTrigger>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="wecom">
                  {t('chatChannels.weixinModeWecom')}
                </SelectItem>
                <SelectItem value="ilink">
                  {t('chatChannels.weixinModeIlink')}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>
        ) : null}

        {includeWebhook && draft.kind === 'webhook' ? (
          <div className="space-y-1.5">
            <Label className="text-xs">Webhook URL</Label>
            <TextInput
              label="Webhook URL"
              isLabelHidden
              value={draft.webhook_url}
              onChange={(value) => onChangeDraft({ webhook_url: value })}
              placeholder="https://example.com/webhook"
              width="100%"
              className="[&_input]:text-sm"
            />
          </div>
        ) : null}

        {INBOUND_CHANNEL_KINDS.has(draft.kind) &&
        !(draft.kind === 'weixin' && draft.weixin_mode !== 'ilink') ? (
          <div className="space-y-1.5">
            <Label htmlFor="channel-allowlist" className="text-xs">
              {t('chatChannels.allowlistLabel')}
              <span className="ml-1 text-muted-foreground">
                {t('chatChannels.allowlistSafety')}
              </span>
            </Label>
            <Textarea
              id="channel-allowlist"
              value={draft.authorized_senders}
              onChange={(event) =>
                onChangeDraft({ authorized_senders: event.target.value })
              }
              placeholder={t('chatChannels.allowlistPlaceholder')}
              rows={2}
            />
            <p className="text-xs text-muted-foreground">
              {t('chatChannels.allowlistHint')}
            </p>
          </div>
        ) : null}

        <div className="space-y-1.5">
          <Label htmlFor="channel-secret" className="text-xs">
            {secret.label}
            {secret.optional ? (
              <span className="ml-1 text-muted-foreground">
                {t('chatChannels.optional')}
              </span>
            ) : null}
          </Label>
          <div className="flex gap-2">
            <TextInput
              label={secret.label}
              isLabelHidden
              type="password"
              value={draft.token}
              onChange={(value) => onChangeDraft({ token: value })}
              placeholder={
                hasToken
                  ? t('chatChannels.secretSavedPlaceholder')
                  : secret.placeholder
              }
              width="100%"
              className="[&_input]:text-sm"
            />
            {hasToken && onRemoveToken ? (
              <Button
                variant="outline"
                size="sm"
                className="h-8 shrink-0 text-xs"
                onClick={() => void onRemoveToken()}
              >
                {t('chatChannels.removeSecret')}
              </Button>
            ) : null}
          </div>
          {draft.kind === 'weixin' &&
          draft.weixin_mode === 'ilink' &&
          isEditing &&
          onOpenWeixinQr ? (
            <Button
              variant="outline"
              size="sm"
              className="h-8 text-xs"
              onClick={onOpenWeixinQr}
            >
              {t('chatChannels.weixinScan')}
            </Button>
          ) : null}
          {draft.kind === 'weixin' ? (
            <p className="text-xs text-muted-foreground">
              {draft.weixin_mode === 'ilink'
                ? t('chatChannels.weixinIlinkHint')
                : t('chatChannels.weixinHint')}
            </p>
          ) : null}
        </div>

        <div className="flex items-center justify-between gap-4">
          <div>
            <Label htmlFor="channel-enabled" className="text-xs">
              {t('chatChannels.enableLabel')}
            </Label>
            <p className="settings-row__description">
              {t('chatChannels.enableDescription')}
            </p>
          </div>
          <Switch
            id="channel-enabled"
            className="settings-switch"
            checked={draft.enabled}
            onCheckedChange={(checked: boolean) =>
              onChangeDraft({ enabled: checked })
            }
          />
        </div>

        {errorMessage ? (
          <p
            role="alert"
            className="text-xs text-[var(--status-danger-text)]"
          >
            {errorMessage}
          </p>
        ) : null}

        {isEditing && onTestChannel ? (
          <Button
            variant="outline"
            size="sm"
            className="h-8 w-full text-xs"
            onClick={() => void onTestChannel()}
            disabled={testing || !canTestChannel}
          >
            {testing ? (
              <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" />
            ) : (
              <SendHorizontal className="mr-1 h-3.5 w-3.5" />
            )}
            {t('chatChannels.testSend')}
          </Button>
        ) : null}

        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-8 text-xs"
            onClick={() => onOpenChange(false)}
          >
            {t('common:cancel')}
          </Button>
          <Button
            type="submit"
            size="sm"
            className="h-8 text-xs"
            onClick={() => void onSubmit()}
            disabled={saving}
          >
            {saving ? (
              <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" />
            ) : (
              <Save className="mr-1 h-3.5 w-3.5" />
            )}
            {isEditing ? t('common:save') : t('common:create')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
