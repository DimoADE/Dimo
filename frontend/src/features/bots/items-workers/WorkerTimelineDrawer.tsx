import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useQuery } from '@tanstack/react-query';
import { Check, Copy, ExternalLink, Server } from 'lucide-react';
import type { DbConversationDetail } from 'shared/types';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { getConversationWorkspaceId } from '@/features/conversation/conversationTimelineRegistry';
import { useConversationTimeline } from '@/features/conversation/useConversationTimeline';
import { useBackendTransport } from '@/lib/transport';

import { formatLocaleDateTime } from '../api';
import {
  extractMessagesFromConversationDetail,
  extractMessagesFromTimeline,
} from '../chat/useBotChat';

export interface WorkerTimelineDrawerProps {
  conversationId: string | null;
  targetEnvironmentId?: string | null;
  targetProjectId?: string | null;
  onClose: () => void;
  onOpenInWorkspace?: (
    workspaceId: string,
    conversationId: string,
    projectId?: string | null
  ) => void;
}

export function WorkerTimelineDrawer({
  conversationId,
  targetEnvironmentId = null,
  targetProjectId = null,
  onClose,
  onOpenInWorkspace,
}: WorkerTimelineDrawerProps) {
  const { t, i18n } = useTranslation('bots');
  const transport = useBackendTransport();
  const [copied, setCopied] = useState(false);

  const remoteEnvId = targetEnvironmentId?.trim() || null;
  const isRemoteHost = Boolean(
    remoteEnvId && remoteEnvId.toLowerCase() !== 'local'
  );

  const liveTimeline = useConversationTimeline(conversationId, {
    active: Boolean(conversationId) && !isRemoteHost,
  });

  const detailQuery = useQuery({
    queryKey: ['bot_v2', 'worker_timeline_detail', conversationId],
    enabled: Boolean(conversationId) && !isRemoteHost,
    retry: false,
    queryFn: async () => {
      const result = await transport.call('conversation_detail', {
        conversationId,
      });
      return (result ?? null) as DbConversationDetail | null;
    },
  });

  const messages = useMemo(() => {
    if (isRemoteHost) return [];
    const fromLive = extractMessagesFromTimeline(liveTimeline.timeline);
    if (fromLive.length > 0) return fromLive;
    return extractMessagesFromConversationDetail(detailQuery.data);
  }, [detailQuery.data, isRemoteHost, liveTimeline.timeline]);
  const workspaceId = isRemoteHost
    ? null
    : (getConversationWorkspaceId(conversationId) ??
      detailQuery.data?.summary?.workspace_id ??
      null);
  const uri = conversationId
    ? isRemoteHost && remoteEnvId
      ? `dimo://conversation/${conversationId}?env=${encodeURIComponent(remoteEnvId)}`
      : `dimo://conversation/${conversationId}`
    : '';

  const handleCopyUri = async () => {
    if (!uri) return;
    try {
      await navigator.clipboard?.writeText(uri);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      // Clipboard unavailable in restricted test environments.
    }
  };

  return (
    <Dialog
      open={Boolean(conversationId)}
      onOpenChange={(open) => !open && onClose()}
    >
      <DialogContent
        data-testid="worker-timeline-drawer"
        className="sm:max-w-[680px] max-h-[80vh] flex flex-col"
      >
        <DialogHeader>
          <DialogTitle>{t('workers.timelineDrawer.title')}</DialogTitle>
          <DialogDescription className="flex flex-wrap items-center gap-2">
            <span className="font-mono text-xs">
              {t('workers.timelineDrawer.subtitle', {
                id: conversationId ?? '',
              })}
            </span>
            {isRemoteHost && remoteEnvId && (
              <span
                data-testid="worker-timeline-remote-host"
                className="inline-flex items-center gap-1 rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-xs font-mono text-foreground"
              >
                <Server className="h-3 w-3" aria-hidden="true" />
                {t('workers.timelineDrawer.remoteHostBadge', {
                  host: remoteEnvId,
                })}
              </span>
            )}
            <Button
              type="button"
              variant="ghost"
              size="xs"
              onClick={() => void handleCopyUri()}
            >
              {copied ? (
                <Check className="h-3 w-3" aria-hidden="true" />
              ) : (
                <Copy className="h-3 w-3" aria-hidden="true" />
              )}
              {copied
                ? t('workers.timelineDrawer.copied')
                : t('workers.timelineDrawer.copyLink')}
            </Button>
            {!isRemoteHost &&
              workspaceId &&
              conversationId &&
              onOpenInWorkspace && (
                <Button
                  type="button"
                  variant="secondary"
                  size="xs"
                  data-testid="worker-timeline-open-workspace"
                  onClick={() =>
                    onOpenInWorkspace(
                      workspaceId,
                      conversationId,
                      targetProjectId
                    )
                  }
                >
                  <ExternalLink className="h-3 w-3" aria-hidden="true" />
                  {t('workers.timelineDrawer.openInWorkspace')}
                </Button>
              )}
          </DialogDescription>
        </DialogHeader>

        <div className="flex-1 overflow-y-auto space-y-2.5 pr-1">
          {isRemoteHost && remoteEnvId ? (
            <div
              data-testid="worker-timeline-remote-hint"
              className="rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-panel)] p-4 text-xs text-muted-foreground"
            >
              {t('workers.timelineDrawer.remoteHostHint', {
                host: remoteEnvId,
              })}
            </div>
          ) : detailQuery.isLoading && messages.length === 0 ? (
            <p className="text-xs text-muted-foreground py-4">
              {t('workers.timelineDrawer.loading')}
            </p>
          ) : detailQuery.isError && messages.length === 0 ? (
            <p
              className="text-xs text-[var(--status-danger-text)] py-2"
              role="alert"
            >
              {t('workers.timelineDrawer.loadError')}
            </p>
          ) : messages.length === 0 ? (
            <p className="text-xs text-muted-foreground py-4">
              {t('workers.timelineDrawer.empty')}
            </p>
          ) : (
            messages.map((msg) => (
              <div
                key={msg.id}
                className="rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-panel)] p-3 space-y-1"
              >
                <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
                  <span className="font-medium text-foreground">
                    {msg.role === 'user'
                      ? t('workers.timelineDrawer.turnUser')
                      : t('workers.timelineDrawer.turnAssistant')}
                  </span>
                  {msg.createdAt && (
                    <span>
                      {formatLocaleDateTime(msg.createdAt, i18n.language)}
                    </span>
                  )}
                </div>
                <div className="whitespace-pre-wrap break-words text-sm text-foreground">
                  {msg.content}
                </div>
              </div>
            ))
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
