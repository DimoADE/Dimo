import type { ChatChannel, ChatChannelPayload } from '@/lib/api';

export type ChatChannelTranslate = (
  key: string,
  options?: Record<string, unknown>
) => string;

export const IM_CHANNEL_KINDS = [
  { value: 'telegram' },
  { value: 'feishu' },
  { value: 'weixin' },
  { value: 'qq' },
] as const;

export const CHANNEL_KINDS = [
  ...IM_CHANNEL_KINDS,
  { value: 'webhook' },
] as const;

/** Channel kinds that accept inbound commands and therefore gate on an allowlist. */
export const INBOUND_CHANNEL_KINDS = new Set([
  'telegram',
  'feishu',
  'qq',
  'weixin',
]);

export interface ChannelSecretMeta {
  label: string;
  placeholder: string;
  optional: boolean;
}

export interface ChannelDraft {
  name: string;
  kind: string;
  enabled: boolean;
  token: string;
  chat_id: string;
  topic_mode: boolean;
  daily_report_enabled: boolean;
  daily_report_time: string;
  app_id: string;
  base_url: string;
  ws_url: string;
  message_type: string;
  target_id: string;
  webhook_url: string;
  authorized_senders: string;
  weixin_mode: string;
}

export function secretMeta(
  kind: string,
  weixinMode: string,
  t: ChatChannelTranslate
): ChannelSecretMeta {
  switch (kind) {
    case 'telegram':
      return {
        label: 'Bot Token',
        placeholder: t('chatChannels.secret.telegramPlaceholder'),
        optional: false,
      };
    case 'feishu':
      return {
        label: 'App Secret',
        placeholder: t('chatChannels.secret.feishuPlaceholder'),
        optional: false,
      };
    case 'weixin':
      return weixinMode === 'ilink'
        ? {
            label: t('chatChannels.secret.weixinIlinkLabel'),
            placeholder: t('chatChannels.secret.weixinIlinkPlaceholder'),
            optional: true,
          }
        : {
            label: 'Webhook Key',
            placeholder: t('chatChannels.secret.weixinPlaceholder'),
            optional: false,
          };
    case 'qq':
      return {
        label: 'Access Token',
        placeholder: t('chatChannels.secret.qqPlaceholder'),
        optional: true,
      };
    default:
      return {
        label: 'Bearer Token',
        placeholder: t('chatChannels.secret.defaultPlaceholder'),
        optional: true,
      };
  }
}

export function kindLabel(kind: string, t: ChatChannelTranslate): string {
  switch (kind) {
    case 'telegram':
      return 'Telegram';
    case 'feishu':
      return t('chatChannels.kinds.feishu');
    case 'weixin':
      return t('chatChannels.kinds.weixin');
    case 'qq':
      return t('chatChannels.kinds.qq');
    case 'webhook':
      return t('chatChannels.kinds.webhook');
    default:
      return kind;
  }
}

export function cfgStr(
  config: Record<string, unknown> | undefined,
  key: string
): string {
  const value = config?.[key];
  return typeof value === 'string' ? value : '';
}

/** Read an `authorized_senders` array back into a newline-joined edit string. */
export function cfgSendersText(
  config: Record<string, unknown> | undefined
): string {
  const value = config?.authorized_senders;
  if (!Array.isArray(value)) return '';
  return value
    .map((item) =>
      typeof item === 'number' ? String(item) : String(item ?? '')
    )
    .filter((item) => item.trim().length > 0)
    .join('\n');
}

/** Parse the allowlist edit box (comma/whitespace/newline separated) into ids. */
export function parseSenders(text: string): string[] {
  return Array.from(
    new Set(
      text
        .split(/[\s,]+/)
        .map((item) => item.trim())
        .filter((item) => item.length > 0)
    )
  );
}

export function channelSummaryFromConfig(
  kind: string,
  config: Record<string, unknown> | undefined,
  t: ChatChannelTranslate
): string {
  const c = config ?? {};
  switch (kind) {
    case 'telegram':
      return `chat ${cfgStr(c, 'chat_id') || t('chatChannels.summary.notSet')}`;
    case 'feishu':
      return cfgStr(c, 'app_id') || t('chatChannels.summary.noAppId');
    case 'weixin':
      return cfgStr(c, 'mode') === 'ilink'
        ? t('chatChannels.summary.weixinIlink')
        : t('chatChannels.summary.weixinGroupBot');
    case 'qq':
      return `${
        cfgStr(c, 'message_type') === 'private'
          ? t('chatChannels.summary.private')
          : t('chatChannels.summary.group')
      } ${cfgStr(c, 'target_id') || t('chatChannels.summary.notSet')}`;
    default:
      return cfgStr(c, 'webhook_url') || t('chatChannels.summary.noWebhook');
  }
}

export function channelSummary(
  channel: ChatChannel,
  t: ChatChannelTranslate
): string {
  return channelSummaryFromConfig(channel.kind, channel.config, t);
}

export function emptyChannelDraft(): ChannelDraft {
  return {
    name: '',
    kind: 'telegram',
    enabled: true,
    token: '',
    chat_id: '',
    topic_mode: false,
    daily_report_enabled: false,
    daily_report_time: '18:00',
    app_id: '',
    base_url: 'http://127.0.0.1:3000',
    ws_url: '',
    message_type: 'group',
    target_id: '',
    webhook_url: '',
    authorized_senders: '',
    weixin_mode: 'wecom',
  };
}

export function draftFromChannelConfig(input: {
  name: string;
  kind: string;
  enabled: boolean;
  config?: Record<string, unknown>;
}): ChannelDraft {
  const c = input.config ?? {};
  return {
    name: input.name,
    kind: input.kind,
    enabled: input.enabled,
    token: '',
    chat_id: cfgStr(c, 'chat_id'),
    topic_mode: c.topic_mode === true,
    daily_report_enabled: c.daily_report_enabled === true,
    daily_report_time: cfgStr(c, 'daily_report_time') || '18:00',
    app_id: cfgStr(c, 'app_id'),
    base_url: cfgStr(c, 'base_url') || 'http://127.0.0.1:3000',
    ws_url: cfgStr(c, 'ws_url'),
    message_type: cfgStr(c, 'message_type') || 'group',
    target_id: cfgStr(c, 'target_id'),
    webhook_url: cfgStr(c, 'webhook_url'),
    authorized_senders: cfgSendersText(c),
    weixin_mode: cfgStr(c, 'mode') === 'ilink' ? 'ilink' : 'wecom',
  };
}

export function draftFromChannel(channel: ChatChannel): ChannelDraft {
  return draftFromChannelConfig({
    name: channel.name,
    kind: channel.kind,
    enabled: channel.enabled,
    config: channel.config,
  });
}

export function buildChannelConfig(
  draft: ChannelDraft
): Record<string, unknown> {
  const senders = parseSenders(draft.authorized_senders);
  switch (draft.kind) {
    case 'telegram':
      return {
        chat_id: draft.chat_id.trim(),
        topic_mode: draft.topic_mode,
        daily_report_enabled: draft.daily_report_enabled,
        daily_report_time: draft.daily_report_time,
        authorized_senders: senders,
      };
    case 'feishu':
      return {
        app_id: draft.app_id.trim(),
        chat_id: draft.chat_id.trim(),
        authorized_senders: senders,
      };
    case 'weixin':
      return {
        mode: draft.weixin_mode === 'ilink' ? 'ilink' : 'wecom',
        authorized_senders: senders,
      };
    case 'qq':
      return {
        base_url: draft.base_url.trim(),
        ws_url: draft.ws_url.trim(),
        message_type: draft.message_type,
        target_id: draft.target_id.trim(),
        authorized_senders: senders,
      };
    default:
      return { webhook_url: draft.webhook_url.trim() };
  }
}

export function payloadFromDraft(draft: ChannelDraft): ChatChannelPayload {
  return {
    name: draft.name,
    kind: draft.kind,
    enabled: draft.enabled,
    config: buildChannelConfig(draft),
    token: draft.token.trim() ? draft.token.trim() : null,
  };
}

export function payloadFromChannel(
  channel: ChatChannel,
  enabled: boolean
): ChatChannelPayload {
  return {
    name: channel.name,
    kind: channel.kind,
    enabled,
    config: channel.config ?? {},
    token: null,
  };
}
