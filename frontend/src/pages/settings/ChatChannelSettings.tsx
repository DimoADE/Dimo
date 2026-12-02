import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  History,
  KeyRound,
  Loader2,
  Plus,
  Save,
  Search,
  SendHorizontal,
  Trash2,
} from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { toast } from '@/components/ui/toast';

import { TextInput } from '@astryxdesign/core/TextInput';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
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
import { ChatChannelFormDialog } from '@/components/channels/ChatChannelFormDialog';
import {
  channelSummary,
  draftFromChannel,
  emptyChannelDraft,
  kindLabel,
  payloadFromChannel,
  payloadFromDraft,
  type ChannelDraft,
} from '@/components/channels/chatChannelModel';
import { chatChannelApi, type ChatChannel } from '@/lib/api';
import { SETTINGS_CHANGED_EVENT } from '@/lib/frontendPreferences';
import type { ChatChannelMessageLog } from 'shared/types';

type ChatChannelTab = 'channels' | 'commands' | 'events';

const TABS: Array<{
  value: ChatChannelTab;
  labelKey:
    | 'chatChannels.tabChannels'
    | 'chatChannels.tabCommands'
    | 'chatChannels.tabEvents';
}> = [
  { value: 'channels', labelKey: 'chatChannels.tabChannels' },
  { value: 'commands', labelKey: 'chatChannels.tabCommands' },
  { value: 'events', labelKey: 'chatChannels.tabEvents' },
];

const EVENT_OPTIONS = [
  {
    value: 'prompt_started',
    labelKey: 'chatChannels.events.promptStarted',
    descriptionKey: 'chatChannels.events.promptStartedDescription',
  },
  {
    value: 'prompt_finished',
    labelKey: 'chatChannels.events.promptFinished',
    descriptionKey: 'chatChannels.events.promptFinishedDescription',
  },
  {
    value: 'permission_requested',
    labelKey: 'chatChannels.events.permissionRequested',
    descriptionKey: 'chatChannels.events.permissionRequestedDescription',
  },
  {
    value: 'error',
    labelKey: 'chatChannels.events.error',
    descriptionKey: 'chatChannels.events.errorDescription',
  },
  {
    value: 'connection_status_changed',
    labelKey: 'chatChannels.events.connectionStatusChanged',
    descriptionKey: 'chatChannels.events.connectionStatusChangedDescription',
  },
  {
    value: 'question_requested',
    labelKey: 'chatChannels.events.questionRequested',
    descriptionKey: 'chatChannels.events.questionRequestedDescription',
  },
  {
    value: 'turn_cancelled',
    labelKey: 'chatChannels.events.turnCancelled',
    descriptionKey: 'chatChannels.events.turnCancelledDescription',
  },
  {
    value: 'turn_interrupted',
    labelKey: 'chatChannels.events.turnInterrupted',
    descriptionKey: 'chatChannels.events.turnInterruptedDescription',
  },
  {
    value: 'session_created',
    labelKey: 'chatChannels.events.sessionCreated',
    descriptionKey: 'chatChannels.events.sessionCreatedDescription',
  },
] as const;

const COMMAND_CATALOG = [
  { usage: 'folder [n|name]', descriptionKey: 'chatChannels.commands.folder' },
  { usage: 'agent [n|id]', descriptionKey: 'chatChannels.commands.agent' },
  { usage: 'task <text>', descriptionKey: 'chatChannels.commands.task' },
  { usage: 'sessions', descriptionKey: 'chatChannels.commands.sessions' },
  { usage: 'resume [n|id]', descriptionKey: 'chatChannels.commands.resume' },
  { usage: 'cancel', descriptionKey: 'chatChannels.commands.cancel' },
  {
    usage: 'approve [always]',
    descriptionKey: 'chatChannels.commands.approve',
  },
  { usage: 'deny', descriptionKey: 'chatChannels.commands.deny' },
  {
    usage: 'answer [n|text]',
    descriptionKey: 'chatChannels.commands.answer',
  },
  {
    usage: 'search <keyword>',
    descriptionKey: 'chatChannels.commands.search',
  },
  { usage: 'today', descriptionKey: 'chatChannels.commands.today' },
  { usage: 'status', descriptionKey: 'chatChannels.commands.status' },
  { usage: 'help', descriptionKey: 'chatChannels.commands.help' },
] as const;

const WEBHOOK_PAYLOAD_EXAMPLES = [
  {
    event: 'prompt_started',
    labelKey: 'chatChannels.events.promptStarted',
    value: `{
  "event": "prompt_started",
  "body": "🚀 Turn started\\nThe agent started a turn.",
  "source": "dimo"
}`,
  },
  {
    event: 'prompt_finished',
    labelKey: 'chatChannels.events.promptFinished',
    value: `{
  "event": "prompt_finished",
  "body": "✅ Turn complete\\nThe agent finished this turn.",
  "source": "dimo"
}`,
  },
  {
    event: 'permission_requested',
    labelKey: 'chatChannels.events.permissionRequested',
    value: `{
  "event": "permission_requested",
  "body": "🔐 Permission request\\nThe agent is waiting for approval.",
  "source": "dimo"
}`,
  },
  {
    event: 'error',
    labelKey: 'chatChannels.events.error',
    value: `{
  "event": "error",
  "body": "❌ Agent error\\nThe agent reported an error.",
  "source": "dimo"
}`,
  },
] as const;

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function ChatChannelSettings() {
  const { t } = useTranslation(['settings', 'common']);
  const [tab, setTab] = useState<ChatChannelTab>('channels');

  const [channels, setChannels] = useState<ChatChannel[]>([]);
  const [statuses, setStatuses] = useState<Record<string, string>>({});
  const [search, setSearch] = useState('');
  const [loading, setLoading] = useState(false);

  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingChannel, setEditingChannel] = useState<ChatChannel | null>(
    null
  );
  const [draft, setDraft] = useState<ChannelDraft>(() => emptyChannelDraft());
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [logChannelId, setLogChannelId] = useState<string | null>(null);
  const [logs, setLogs] = useState<ChatChannelMessageLog[]>([]);

  const toggleLogs = useCallback(
    async (channelId: string) => {
      if (logChannelIdRef.current === channelId) {
        setLogChannelId(null);
        return;
      }
      try {
        setLogs(await chatChannelApi.messageLogs(channelId, 15));
        setLogChannelId(channelId);
      } catch (error) {
        toast.error(t('chatChannels.loadLogsFailed', { error: String(error) }));
      }
    },
    [t]
  );
  const logChannelIdRef = useRef(logChannelId);
  logChannelIdRef.current = logChannelId;

  const [eventFilter, setEventFilter] = useState<string[]>([]);
  const [savedEventFilter, setSavedEventFilter] = useState<string[]>([]);
  const [prefix, setPrefix] = useState('/dimo');
  const [savedPrefix, setSavedPrefix] = useState('/dimo');
  const [includePromptText, setIncludePromptText] = useState(false);
  const [savingPrefix, setSavingPrefix] = useState(false);
  const [webhooks, setWebhooks] = useState<
    Array<{ url: string; enabled: boolean }>
  >([]);
  const [webhookDraft, setWebhookDraft] = useState('');
  const [messageLanguage, setMessageLanguage] = useState('en');
  const [weixinQrOpen, setWeixinQrOpen] = useState(false);
  const [weixinQrImage, setWeixinQrImage] = useState<string | null>(null);
  const [weixinQrId, setWeixinQrId] = useState<string | null>(null);
  const [weixinQrStatus, setWeixinQrStatus] = useState('idle');

  const visibleChannels = useMemo(() => {
    const query = search.trim().toLowerCase();
    if (!query) return channels;
    return channels.filter((channel) =>
      channel.name.toLowerCase().includes(query)
    );
  }, [channels, search]);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const [
        channelList,
        channelStatuses,
        filter,
        commandPrefix,
        promptText,
        hooks,
        language,
      ] = await Promise.all([
        chatChannelApi.list(),
        chatChannelApi.statuses().catch(() => []),
        chatChannelApi.getEventFilter(),
        chatChannelApi.getCommandPrefix(),
        chatChannelApi.getIncludePromptText(),
        chatChannelApi.getWebhooks().catch(() => []),
        chatChannelApi.getLanguage().catch(() => 'en'),
      ]);
      setChannels(channelList);
      setStatuses(
        Object.fromEntries(
          channelStatuses.map((item) => [item.channel_id, item.status])
        )
      );
      setEventFilter(filter.enabled_events);
      setSavedEventFilter(filter.enabled_events);
      setPrefix(commandPrefix.prefix);
      setSavedPrefix(commandPrefix.prefix);
      setIncludePromptText(promptText);
      setWebhooks(hooks);
      setMessageLanguage(language);
    } catch (error) {
      toast.error(t('chatChannels.loadFailed'), {
        description: errorMessage(error),
      });
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    const timer = window.setInterval(() => {
      void chatChannelApi
        .statuses()
        .then((channelStatuses) => {
          setStatuses(
            Object.fromEntries(
              channelStatuses.map((item) => [item.channel_id, item.status])
            )
          );
        })
        .catch(() => undefined);
    }, 2500);
    return () => window.clearInterval(timer);
  }, []);

  useEffect(() => {
    if (
      !weixinQrOpen ||
      !weixinQrId ||
      !editingChannel ||
      weixinQrStatus !== 'waiting'
    ) {
      return;
    }
    const timer = window.setInterval(() => {
      void chatChannelApi
        .weixinCheckQrcode(editingChannel.id, weixinQrId)
        .then((result) => {
          if (result.status === 'confirmed') {
            setWeixinQrStatus('confirmed');
            setWeixinQrOpen(false);
            void refresh();
          } else if (result.status === 'expired') {
            setWeixinQrStatus('expired');
          }
        })
        .catch(() => undefined);
    }, 2000);
    return () => window.clearInterval(timer);
  }, [editingChannel, refresh, weixinQrId, weixinQrOpen, weixinQrStatus]);

  useEffect(() => {
    const reloadFromJson = () => {
      const notificationDraftDirty =
        JSON.stringify(eventFilter) !== JSON.stringify(savedEventFilter) ||
        prefix !== savedPrefix;
      if (!dialogOpen && !notificationDraftDirty) void refresh();
    };
    window.addEventListener(SETTINGS_CHANGED_EVENT, reloadFromJson);
    return () =>
      window.removeEventListener(SETTINGS_CHANGED_EVENT, reloadFromJson);
  }, [dialogOpen, eventFilter, prefix, refresh, savedEventFilter, savedPrefix]);

  const openCreate = () => {
    setEditingChannel(null);
    setDraft(emptyChannelDraft());
    setDialogOpen(true);
  };

  const openEdit = (channel: ChatChannel) => {
    setEditingChannel(channel);
    setDraft(draftFromChannel(channel));
    setDialogOpen(true);
  };

  const saveChannel = async () => {
    if (!draft.name.trim()) {
      toast.error(t('chatChannels.nameRequired'));
      return;
    }
    setSaving(true);
    try {
      const payload = payloadFromDraft(draft);
      const channel = editingChannel
        ? await chatChannelApi.update(editingChannel.id, payload)
        : await chatChannelApi.create(payload);
      await refresh();
      toast.success(
        editingChannel
          ? t('chatChannels.channelSaved')
          : t('chatChannels.channelCreated')
      );
      if (editingChannel) {
        setEditingChannel(channel);
        setDraft(draftFromChannel(channel));
      } else {
        setDialogOpen(false);
      }
    } catch (error) {
      toast.error(t('chatChannels.saveFailed'), {
        description: errorMessage(error),
      });
    } finally {
      setSaving(false);
    }
  };

  const toggleEnabled = async (channel: ChatChannel, enabled: boolean) => {
    setChannels((previous) =>
      previous.map((item) =>
        item.id === channel.id ? { ...item, enabled } : item
      )
    );
    try {
      await chatChannelApi.update(
        channel.id,
        payloadFromChannel(channel, enabled)
      );
    } catch (error) {
      setChannels((previous) =>
        previous.map((item) =>
          item.id === channel.id ? { ...item, enabled: !enabled } : item
        )
      );
      toast.error(t('chatChannels.statusUpdateFailed'), {
        description: errorMessage(error),
      });
    }
  };

  const deleteChannel = (channel: ChatChannel) => {
    const toastId = toast.warning(
      t('chatChannels.deleteConfirm', { name: channel.name }),
      {
        duration: 8000,
        action: {
          label: t('common:delete'),
          onClick: async () => {
            toast.dismiss(toastId);
            try {
              await chatChannelApi.delete(channel.id);
              if (editingChannel?.id === channel.id) {
                setDialogOpen(false);
              }
              await refresh();
              toast.success(t('chatChannels.channelDeleted'));
            } catch (error) {
              toast.error(t('chatChannels.deleteFailed'), {
                description: errorMessage(error),
              });
            }
          },
        },
        cancel: {
          label: t('common:cancel'),
          onClick: () => toast.dismiss(toastId),
        },
      }
    );
  };

  const removeToken = async () => {
    if (!editingChannel) return;
    try {
      await chatChannelApi.deleteToken(editingChannel.id);
      const updated = { ...editingChannel, has_token: false };
      setChannels((previous) =>
        previous.map((channel) =>
          channel.id === editingChannel.id ? updated : channel
        )
      );
      setEditingChannel(updated);
      toast.success(t('chatChannels.secretRemoved'));
    } catch (error) {
      toast.error(t('chatChannels.secretRemoveFailed'), {
        description: errorMessage(error),
      });
    }
  };

  const testChannel = async () => {
    if (!editingChannel) return;
    setTesting(true);
    try {
      const result = await chatChannelApi.test(editingChannel.id);
      toast[result.ok ? 'success' : 'error'](result.message);
    } catch (error) {
      toast.error(t('chatChannels.testFailed'), {
        description: errorMessage(error),
      });
    } finally {
      setTesting(false);
    }
  };

  const persistEventFilter = async (next: string[]) => {
    const previous = eventFilter;
    setEventFilter(next);
    try {
      const saved = await chatChannelApi.setEventFilter({
        enabled_events: next,
      });
      setEventFilter(saved.enabled_events);
      setSavedEventFilter(saved.enabled_events);
    } catch (error) {
      setEventFilter(previous);
      toast.error(t('chatChannels.eventFilterSaveFailed'), {
        description: errorMessage(error),
      });
    }
  };

  const toggleEvent = (eventName: string, checked: boolean) => {
    const next = checked
      ? [...new Set([...eventFilter, eventName])]
      : eventFilter.filter((item) => item !== eventName);
    void persistEventFilter(next);
  };

  const savePrefix = async () => {
    setSavingPrefix(true);
    try {
      const saved = await chatChannelApi.setCommandPrefix({ prefix });
      setPrefix(saved.prefix);
      setSavedPrefix(saved.prefix);
      toast.success(t('chatChannels.prefixSaved'));
    } catch (error) {
      toast.error(t('chatChannels.prefixSaveFailed'), {
        description: errorMessage(error),
      });
    } finally {
      setSavingPrefix(false);
    }
  };

  const togglePromptText = async (enabled: boolean) => {
    setIncludePromptText(enabled);
    try {
      await chatChannelApi.setIncludePromptText(enabled);
    } catch (error) {
      setIncludePromptText(!enabled);
      toast.error(t('chatChannels.settingSaveFailed'), {
        description: errorMessage(error),
      });
    }
  };

  const persistWebhooks = async (
    next: Array<{ url: string; enabled: boolean }>
  ) => {
    const previous = webhooks;
    setWebhooks(next);
    try {
      const saved = await chatChannelApi.setWebhooks(next);
      setWebhooks(saved);
    } catch (error) {
      setWebhooks(previous);
      toast.error(t('chatChannels.settingSaveFailed'), {
        description: errorMessage(error),
      });
    }
  };

  const addWebhook = () => {
    const url = webhookDraft.trim();
    if (!url.startsWith('http://') && !url.startsWith('https://')) {
      toast.error(t('chatChannels.webhookUrlInvalid'));
      return;
    }
    setWebhookDraft('');
    void persistWebhooks([...webhooks, { url, enabled: true }]);
  };

  const updateDraft = (patch: Partial<ChannelDraft>) =>
    setDraft((previous) => ({ ...previous, ...patch }));

  const focusTab = (next: ChatChannelTab) => {
    setTab(next);
    window.requestAnimationFrame(() => {
      document
        .querySelector<HTMLButtonElement>(`[data-chat-channel-tab="${next}"]`)
        ?.focus();
    });
  };

  return (
    <div className="settings-content">
      <div className="chat-channel-heading">
        <div className="chat-channel-heading__copy">
          <h2>
            <SendHorizontal aria-hidden="true" />
            <span>{t('chatChannels.title')}</span>
          </h2>
          <p>{t('chatChannels.description')}</p>
        </div>
        <div className="chat-channel-heading__actions">
          <div
            className="chat-channel-tabs"
            role="tablist"
            aria-label={t('chatChannels.tabsAria')}
            onKeyDown={(event) => {
              const index = TABS.findIndex((item) => item.value === tab);
              let next = index;
              if (event.key === 'ArrowRight') next = (index + 1) % TABS.length;
              else if (event.key === 'ArrowLeft') {
                next = (index - 1 + TABS.length) % TABS.length;
              } else if (event.key === 'Home') next = 0;
              else if (event.key === 'End') next = TABS.length - 1;
              else return;
              event.preventDefault();
              focusTab(TABS[next].value);
            }}
          >
            {TABS.map((item) => {
              const active = tab === item.value;
              return (
                <button
                  key={item.value}
                  type="button"
                  role="tab"
                  data-chat-channel-tab={item.value}
                  aria-selected={active}
                  tabIndex={active ? 0 : -1}
                  className={active ? 'is-active' : undefined}
                  onClick={() => setTab(item.value)}
                >
                  {t(item.labelKey)}
                </button>
              );
            })}
          </div>
          {tab === 'channels' && channels.length > 0 ? (
            <Button size="sm" className="h-8 text-xs" onClick={openCreate}>
              <Plus className="mr-1 h-3.5 w-3.5" />
              {t('chatChannels.newChannel')}
            </Button>
          ) : null}
        </div>
      </div>

      {tab === 'channels' ? (
        <div
          role="tabpanel"
          className="settings-card overflow-hidden rounded-lg border"
        >
          {loading ? (
            <div className="flex items-center justify-center py-16">
              <Loader2 className="h-5 w-5 animate-spin text-muted-foreground" />
            </div>
          ) : channels.length === 0 ? (
            <div className="chat-channel-empty">
              <SendHorizontal className="h-10 w-10 text-muted-foreground/50" />
              <p className="text-sm font-medium">
                {t('chatChannels.emptyTitle')}
              </p>
              <p className="max-w-sm text-xs text-muted-foreground">
                {t('chatChannels.emptyHint')}
              </p>
              <Button
                size="sm"
                className="mt-2 h-8 text-xs"
                onClick={openCreate}
              >
                <Plus className="mr-1 h-3.5 w-3.5" />
                {t('chatChannels.newChannel')}
              </Button>
            </div>
          ) : (
            <div className="space-y-2 p-3">
              {channels.length > 4 ? (
                <div className="settings-list-search relative">
                  <Search
                    aria-hidden="true"
                    className="pointer-events-none absolute left-2.5 top-1/2 z-10 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"
                  />
                  <Input
                    value={search}
                    onChange={(event) => setSearch(event.target.value)}
                    placeholder={t('chatChannels.searchPlaceholder')}
                    className="pl-8"
                  />
                </div>
              ) : null}

              <div className="space-y-1">
                {visibleChannels.length === 0 ? (
                  <div className="settings-empty-state py-4 text-center">
                    {t('chatChannels.noMatch')}
                  </div>
                ) : (
                  visibleChannels.map((channel) => (
                    <div key={channel.id}>
                      <div className="group flex items-center gap-3 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--surface-control-hover)]">
                        <button
                          type="button"
                          onClick={() => openEdit(channel)}
                          className="min-w-0 flex-1 text-left"
                        >
                          <div className="flex items-center gap-2">
                            <span className="truncate text-sm font-medium">
                              {channel.name}
                            </span>
                            <span className="settings-status-pill-neutral shrink-0 px-1.5 py-0.5 text-[10px] font-medium">
                              {kindLabel(channel.kind, t)}
                            </span>
                            <span
                              className={`inline-block h-2 w-2 shrink-0 rounded-full ${
                                statuses[channel.id] === 'connected'
                                  ? 'bg-success'
                                  : statuses[channel.id] === 'connecting'
                                    ? 'bg-warning'
                                    : statuses[channel.id] === 'error'
                                      ? 'bg-destructive'
                                      : 'bg-muted-foreground/40'
                              }`}
                              title={statuses[channel.id] ?? 'disconnected'}
                            />
                            {channel.has_token ? (
                              <span className="inline-flex shrink-0 items-center gap-1 text-[10px] text-muted-foreground">
                                <KeyRound className="h-3 w-3" />
                                {t('chatChannels.secretBadge')}
                              </span>
                            ) : null}
                          </div>
                          <div className="mt-0.5 truncate text-xs text-muted-foreground">
                            {channelSummary(channel, t)}
                          </div>
                        </button>

                        <Button
                          variant="ghost"
                          size="sm"
                          className="h-8 shrink-0 px-2 text-xs text-muted-foreground opacity-0 transition-opacity hover:text-foreground focus-visible:opacity-100 group-hover:opacity-100"
                          onClick={() =>
                            void (async () => {
                              try {
                                if (statuses[channel.id] === 'connected') {
                                  await chatChannelApi.disconnect(channel.id);
                                } else {
                                  await chatChannelApi.connect(channel.id);
                                }
                                const channelStatuses =
                                  await chatChannelApi.statuses();
                                setStatuses(
                                  Object.fromEntries(
                                    channelStatuses.map((item) => [
                                      item.channel_id,
                                      item.status,
                                    ])
                                  )
                                );
                              } catch (error) {
                                toast.error(
                                  t('chatChannels.statusUpdateFailed'),
                                  { description: errorMessage(error) }
                                );
                              }
                            })()
                          }
                        >
                          {statuses[channel.id] === 'connected'
                            ? t('chatChannels.disconnect')
                            : t('chatChannels.connect')}
                        </Button>
                        <Switch
                          className="settings-switch shrink-0"
                          checked={channel.enabled}
                          onCheckedChange={(checked: boolean) =>
                            void toggleEnabled(channel, checked)
                          }
                          aria-label={
                            channel.enabled
                              ? t('chatChannels.disableChannel')
                              : t('chatChannels.enableChannel')
                          }
                        />
                        <Button
                          variant="ghost"
                          size="sm"
                          className="h-8 w-8 shrink-0 p-0 text-muted-foreground opacity-0 transition-opacity hover:text-foreground focus-visible:opacity-100 group-hover:opacity-100"
                          onClick={() => void toggleLogs(channel.id)}
                          title={t('chatChannels.deliveryLogs')}
                          aria-label={t('chatChannels.deliveryLogs')}
                        >
                          <History className="h-3.5 w-3.5" />
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          className="h-8 w-8 shrink-0 p-0 text-muted-foreground opacity-0 transition-opacity hover:text-destructive focus-visible:opacity-100 group-hover:opacity-100"
                          onClick={() => deleteChannel(channel)}
                          title={t('chatChannels.deleteChannel')}
                          aria-label={t('chatChannels.deleteChannel')}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </Button>
                      </div>
                      {logChannelId === channel.id ? (
                        <div className="mb-1 ml-2.5 space-y-1 border-l border-border pl-2.5">
                          {logs.length === 0 ? (
                            <p className="py-1 text-xs text-muted-foreground">
                              {t('chatChannels.noLogs')}
                            </p>
                          ) : (
                            logs.map((log) => (
                              <div
                                key={log.id}
                                className="flex items-center justify-between gap-2 text-xs text-muted-foreground"
                              >
                                <span className="truncate">
                                  {log.direction === 'inbound' ? '⬇' : '⬆'}{' '}
                                  {log.event ?? '—'}
                                </span>
                                <span
                                  className={
                                    log.status === 'failed' ||
                                    log.status === 'rejected'
                                      ? 'shrink-0 text-destructive'
                                      : 'shrink-0'
                                  }
                                >
                                  {log.status}
                                  {log.detail
                                    ? t('chatChannels.logDetail', {
                                        detail: log.detail,
                                      })
                                    : ''}
                                </span>
                              </div>
                            ))
                          )}
                        </div>
                      ) : null}
                    </div>
                  ))
                )}
              </div>
            </div>
          )}
        </div>
      ) : null}

      {tab === 'commands' ? (
        <div role="tabpanel" className="space-y-3">
          <div className="settings-card overflow-hidden rounded-lg border">
            <div className="flex items-end justify-between gap-3 px-4 py-3">
              <div className="min-w-0 flex-1 space-y-1.5">
                <Label className="text-sm">
                  {t('chatChannels.prefixLabel')}
                </Label>
                <TextInput
                  label={t('chatChannels.prefixLabel')}
                  isLabelHidden
                  value={prefix}
                  onChange={setPrefix}
                  placeholder="/dimo"
                  width="100%"
                  className="[&_input]:text-sm"
                />
              </div>
              <Button
                size="sm"
                className="h-8 shrink-0 text-xs"
                onClick={() => void savePrefix()}
                disabled={savingPrefix}
              >
                {savingPrefix ? (
                  <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Save className="mr-1 h-3.5 w-3.5" />
                )}
                {t('common:save')}
              </Button>
            </div>
            <div className="flex items-center justify-between gap-4 border-t border-[var(--border-subtle)] px-4 py-3">
              <Label className="text-sm">
                {t('chatChannels.messageLanguage')}
              </Label>
              <Select
                value={messageLanguage}
                onValueChange={(value) => {
                  setMessageLanguage(value);
                  void chatChannelApi.setLanguage(value);
                }}
              >
                <SelectTrigger className="h-8 w-36 text-sm">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="en">English</SelectItem>
                  <SelectItem value="zh-CN">简体中文</SelectItem>
                </SelectContent>
              </Select>
            </div>
          </div>

          <div className="settings-card overflow-hidden rounded-lg border">
            {COMMAND_CATALOG.map((command) => (
              <div key={command.usage} className="chat-channel-command">
                <div className="min-w-0">
                  <code className="chat-channel-command-usage">
                    {prefix.endsWith('/') ? prefix : `${prefix || '/'} `}
                    {command.usage}
                  </code>
                  <p className="chat-channel-command-copy">
                    {t(command.descriptionKey)}
                  </p>
                </div>
              </div>
            ))}
          </div>
        </div>
      ) : null}

      {tab === 'events' ? (
        <div role="tabpanel" className="space-y-3">
          <div className="settings-card overflow-hidden rounded-lg border">
            {EVENT_OPTIONS.map((event) => {
              const checked = eventFilter.includes(event.value);
              return (
                <div key={event.value} className="chat-channel-event">
                  <div className="min-w-0">
                    <Label
                      htmlFor={`chat-event-${event.value}`}
                      className="cursor-pointer text-sm font-medium"
                    >
                      {t(event.labelKey)}
                    </Label>
                    <p className="mt-1 text-xs text-muted-foreground">
                      {t(event.descriptionKey)}
                    </p>
                  </div>
                  <Switch
                    id={`chat-event-${event.value}`}
                    className="settings-switch shrink-0"
                    checked={checked}
                    onCheckedChange={(value: boolean) =>
                      toggleEvent(event.value, value)
                    }
                    aria-label={t(event.labelKey)}
                  />
                </div>
              );
            })}
            <div className="chat-channel-event border-t border-[var(--border-subtle)]">
              <div className="min-w-0">
                <Label
                  htmlFor="chat-include-prompt"
                  className="cursor-pointer text-sm font-medium"
                >
                  {t('chatChannels.includePromptLabel')}
                </Label>
                <p className="mt-1 text-xs text-muted-foreground">
                  {t('chatChannels.includePromptDescription')}
                </p>
              </div>
              <Switch
                id="chat-include-prompt"
                className="settings-switch shrink-0"
                checked={includePromptText}
                onCheckedChange={(checked: boolean) =>
                  void togglePromptText(checked)
                }
                aria-label={t('chatChannels.includePromptLabel')}
              />
            </div>
          </div>

          <div className="settings-card overflow-hidden rounded-lg border">
            <div className="px-4 py-3">
              <h3 className="text-sm font-semibold">
                {t('chatChannels.webhooksTitle')}
              </h3>
              <p className="mt-1 text-xs text-muted-foreground">
                {t('chatChannels.webhooksDescription')}
              </p>
            </div>
            {webhooks.map((hook, index) => (
              <div
                key={`${hook.url}-${index}`}
                className="chat-channel-webhook"
              >
                <div className="flex min-w-0 flex-1 items-center gap-3">
                  <Switch
                    className="settings-switch"
                    checked={hook.enabled}
                    onCheckedChange={(checked: boolean) => {
                      void persistWebhooks(
                        webhooks.map((item, itemIndex) =>
                          itemIndex === index
                            ? { ...item, enabled: checked }
                            : item
                        )
                      );
                    }}
                    aria-label={hook.url}
                  />
                  <span className="min-w-0 flex-1 truncate font-mono text-xs">
                    {hook.url}
                  </span>
                </div>
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-7 shrink-0 px-2 text-xs"
                  onClick={() => {
                    void persistWebhooks(
                      webhooks.filter((_, itemIndex) => itemIndex !== index)
                    );
                  }}
                >
                  {t('common:delete')}
                </Button>
              </div>
            ))}
            <div className="flex gap-2 border-t border-[var(--border-subtle)] px-4 py-3">
              <TextInput
                label={t('chatChannels.addWebhook')}
                isLabelHidden
                value={webhookDraft}
                onChange={setWebhookDraft}
                placeholder="https://example.com/hooks/dimo"
                width="100%"
                className="[&_input]:text-sm"
              />
              <Button
                size="sm"
                className="h-8 shrink-0 text-xs"
                onClick={addWebhook}
              >
                {t('chatChannels.addWebhook')}
              </Button>
            </div>
            <div className="px-4 pb-2 pt-3">
              <p className="text-sm font-medium">
                {t('chatChannels.webhookPayloadTitle')}
              </p>
            </div>
            <div className="chat-channel-payload-list">
              {WEBHOOK_PAYLOAD_EXAMPLES.map((example) => (
                <figure
                  key={example.event}
                  className="chat-channel-payload-card"
                >
                  <figcaption>{t(example.labelKey)}</figcaption>
                  <pre>
                    <code>{example.value}</code>
                  </pre>
                </figure>
              ))}
            </div>
          </div>
        </div>
      ) : null}

      <Dialog
        open={weixinQrOpen}
        onOpenChange={setWeixinQrOpen}
        role="dialog"
        aria-modal="true"
        aria-labelledby="weixin-qr-title"
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle id="weixin-qr-title">
              {t('chatChannels.weixinScanTitle')}
            </DialogTitle>
          </DialogHeader>
          <div className="flex flex-col items-center gap-3 py-2">
            {weixinQrImage ? (
              <img src={weixinQrImage} width={220} height={220} alt="" />
            ) : (
              <Loader2 className="h-6 w-6 animate-spin text-muted-foreground" />
            )}
            <p className="text-xs text-muted-foreground">{weixinQrStatus}</p>
          </div>
        </DialogContent>
      </Dialog>

      <ChatChannelFormDialog
        open={dialogOpen}
        onOpenChange={setDialogOpen}
        isEditing={Boolean(editingChannel)}
        hasToken={Boolean(editingChannel?.has_token)}
        draft={draft}
        onChangeDraft={updateDraft}
        onSubmit={saveChannel}
        saving={saving}
        includeWebhook
        onRemoveToken={removeToken}
        canTestChannel={Boolean(editingChannel?.enabled)}
        testing={testing}
        onTestChannel={testChannel}
        onOpenWeixinQr={() => {
          setWeixinQrOpen(true);
          void (async () => {
            setWeixinQrStatus('loading');
            try {
              const qr = await chatChannelApi.weixinGetQrcode();
              setWeixinQrId(qr.qrcode_id);
              if (qr.qrcode_img_content.startsWith('data:')) {
                setWeixinQrImage(qr.qrcode_img_content);
              } else {
                const QRCode = (await import('qrcode')).default;
                setWeixinQrImage(
                  await QRCode.toDataURL(
                    qr.qrcode_url || qr.qrcode_img_content || qr.qrcode_id,
                    { margin: 1, width: 220 }
                  )
                );
              }
              setWeixinQrStatus('waiting');
            } catch {
              setWeixinQrStatus('error');
            }
          })();
        }}
      />
    </div>
  );
}
