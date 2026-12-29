import { useMemo, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import type {
  BotConnectorOffer,
  BotConnectorOfferRecord,
  BotItemRecord,
  BotRecord,
  ConnectorBindingKind,
  GoogleSetupSnapshot,
  GroupInteractiveCardsSnapshot,
} from 'shared/types';

import {
  decideConnectorOffer,
  startGoogleSetup,
} from '@/features/bots/api/botV2Api';
import { getBotAvatar } from '@/features/bots/api/botAvatarStore';
import { WakeFailureBanner } from '@/features/bots/chat/BotInlineNeedsYouCards';
import { ConnectorOfferCard } from '@/features/bots/chat/ConnectorOfferCard';
import { ConnectorServiceOfferCard } from '@/features/bots/chat/ConnectorServiceOfferCard';
import { GoogleSetupFlowCards } from '@/features/bots/chat/GoogleSetupFlowCards';
import { GuidedConnectorSetupCard } from '@/features/bots/chat/GuidedConnectorSetupCard';
import {
  SafeMcpOfferCard,
  extractOfferSuggestedConfig,
  needsSafeMcpConfig,
  resolveGuidedOfferProvider,
} from '@/features/bots/chat/SafeMcpOfferCard';
import { NeedsYouResolutionCard } from '@/features/bots/items-workers/NeedsYouResolutionCard';
import {
  getBotNameColor,
  MemberBotAvatar,
} from '@/features/collaboration/MemberBotAvatar';
import { useBackendTransport } from '@/lib/transport';

import { globalGroupsQueryKeys } from './useGlobalGroups';

export interface GroupWakeFailureNotice {
  id: string;
  botId: string;
  eventKind: string;
  reason: string;
  retryable: boolean;
}

export interface GroupInlineInteractiveCardsProps {
  groupId: string;
  snapshot: GroupInteractiveCardsSnapshot | undefined;
  botsById: ReadonlyMap<string, BotRecord>;
  avatarVersion: number;
  wakeFailures?: GroupWakeFailureNotice[];
  onDismissWakeFailure?: (id: string) => void;
  onRetryWakeFailure?: (failure: GroupWakeFailureNotice) => void;
}

type ChronologicalCardEntry =
  | {
      kind: 'offer';
      key: string;
      botId: string;
      createdAt: string;
      record: BotConnectorOfferRecord;
    }
  | {
      kind: 'google_setup';
      key: string;
      botId: string;
      createdAt: string;
      snapshot: GoogleSetupSnapshot;
    }
  | {
      kind: 'needs_you';
      key: string;
      botId: string;
      createdAt: string;
      item: BotItemRecord;
    };

function toConnectorOffer(record: BotConnectorOfferRecord): BotConnectorOffer {
  const cfg =
    record.suggestedConfig &&
    typeof record.suggestedConfig === 'object' &&
    !Array.isArray(record.suggestedConfig)
      ? (record.suggestedConfig as Record<string, unknown>)
      : null;
  const provider =
    record.provider?.trim() ||
    (typeof cfg?.provider === 'string' && cfg.provider.trim()) ||
    record.name ||
    record.connectorKind;
  return {
    offerId: record.offerId,
    botId: record.botId,
    provider,
    connectorKind: (record.connectorKind ??
      'mcp_server') as ConnectorBindingKind,
    suggestedBindingId:
      record.suggestedBindingId?.trim() || record.name || record.offerId,
    reason: record.summary,
    suggestedAccountId: record.suggestedAccountId ?? null,
    suggestedAllowedTools: record.suggestedAllowedTools ?? [],
    inheritableByWorkers: Boolean(record.inheritableByWorkers),
    origin: record.origin ?? null,
  };
}

function GroupCardBotAttribution({
  botId,
  botName,
  avatarVersion,
  subtitle,
}: {
  botId: string;
  botName: string;
  avatarVersion: number;
  subtitle?: string | null;
}) {
  const avatar = getBotAvatar(botId, botName, avatarVersion);
  const nameColor = getBotNameColor(avatar);
  return (
    <div
      className="flex items-center gap-1.5 px-1 text-xs"
      data-testid={`group-card-attribution-${botId}`}
    >
      <MemberBotAvatar
        config={avatar}
        animated={false}
        className="h-4 w-4 shrink-0"
      />
      <span className="font-medium" style={{ color: nameColor }}>
        {botName}
      </span>
      {subtitle ? (
        <span className="truncate text-muted-foreground">· {subtitle}</span>
      ) : null}
    </div>
  );
}

export function GroupInlineInteractiveCards({
  groupId,
  snapshot,
  botsById,
  avatarVersion,
  wakeFailures = [],
  onDismissWakeFailure,
  onRetryWakeFailure,
}: GroupInlineInteractiveCardsProps) {
  const { t } = useTranslation('bots');
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  const [startingOfferId, setStartingOfferId] = useState<string | null>(null);
  const [dismissingOfferId, setDismissingOfferId] = useState<string | null>(
    null
  );
  const [expandedGuidedOfferIds, setExpandedGuidedOfferIds] = useState<
    Set<string>
  >(() => new Set());
  const [cardError, setCardError] = useState<string | null>(null);

  const googleSetupByBotId = useMemo(() => {
    const map = new Map<string, GoogleSetupSnapshot>();
    for (const snap of snapshot?.googleSetupSnapshots ?? []) {
      map.set(snap.botId, snap);
    }
    return map;
  }, [snapshot?.googleSetupSnapshots]);

  const orderedCards = useMemo<ChronologicalCardEntry[]>(() => {
    const entries: ChronologicalCardEntry[] = [];
    // Deduplicate pending guided wizard offers per (botId, provider) so only the latest renders.
    const rawOffers = snapshot?.offers ?? [];
    const latestGuidedByBotProvider = new Map<string, string>();
    for (const offer of rawOffers) {
      const cfg = extractOfferSuggestedConfig(offer);
      const guided = resolveGuidedOfferProvider(
        offer.connectorKind,
        offer.provider ?? offer.suggestedBindingId ?? offer.name,
        cfg
      );
      if (guided) {
        latestGuidedByBotProvider.set(
          `${offer.botId}:${guided}`,
          offer.offerId
        );
      }
    }
    for (const offer of rawOffers) {
      const cfg = extractOfferSuggestedConfig(offer);
      const guided = resolveGuidedOfferProvider(
        offer.connectorKind,
        offer.provider ?? offer.suggestedBindingId ?? offer.name,
        cfg
      );
      if (
        guided &&
        latestGuidedByBotProvider.get(`${offer.botId}:${guided}`) !==
          offer.offerId
      ) {
        continue;
      }
      entries.push({
        kind: 'offer',
        key: `offer:${offer.offerId}`,
        botId: offer.botId,
        createdAt: offer.createdAt,
        record: offer,
      });
    }
    for (const snap of snapshot?.googleSetupSnapshots ?? []) {
      if (!snap.run || snap.run.state === 'cancelled') continue;
      entries.push({
        kind: 'google_setup',
        key: `google-setup:${snap.botId}:${snap.run.id}`,
        botId: snap.botId,
        createdAt: snap.run.createdAt,
        snapshot: snap,
      });
    }
    for (const item of snapshot?.needsYouItems ?? []) {
      if (item.status !== 'needs_you') continue;
      entries.push({
        kind: 'needs_you',
        key: `needs-you:${item.id}`,
        botId: item.botId,
        createdAt: item.createdAt,
        item,
      });
    }
    return entries.sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  }, [snapshot]);

  if (orderedCards.length === 0 && wakeFailures.length === 0) {
    return null;
  }

  const invalidateGroupCards = () => {
    void queryClient.invalidateQueries({
      queryKey: globalGroupsQueryKeys.interactiveCards(groupId),
    });
    void queryClient.invalidateQueries({
      queryKey: globalGroupsQueryKeys.items(groupId),
    });
  };

  const handleStartGoogleFromOffer = async (
    record: BotConnectorOfferRecord
  ) => {
    setCardError(null);
    setStartingOfferId(record.offerId);
    try {
      await startGoogleSetup(transport, {
        botId: record.botId,
        offerId: record.offerId,
        origin: record.origin ?? {
          kind: 'group_chat',
          botId: record.botId,
          groupId,
        },
      });
      invalidateGroupCards();
    } catch (err) {
      setCardError(
        err instanceof Error
          ? err.message
          : t('chat.guidedConnector.startError', {
              defaultValue: 'Failed to start connector setup',
            })
      );
    } finally {
      setStartingOfferId(null);
    }
  };

  const handleDismissOffer = async (botId: string, offerId: string) => {
    setCardError(null);
    setDismissingOfferId(offerId);
    try {
      await decideConnectorOffer(transport, {
        botId,
        offerId,
        decision: 'dismiss',
      });
      invalidateGroupCards();
    } catch (err) {
      setCardError(err instanceof Error ? err.message : String(err));
    } finally {
      setDismissingOfferId(null);
    }
  };

  return (
    <div
      className="flex flex-col gap-3 py-2"
      data-testid="group-inline-interactive-cards"
    >
      {cardError ? (
        <div
          role="alert"
          className="rounded-lg border border-[var(--status-danger-border)] bg-[hsl(var(--destructive)/0.08)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {cardError}
        </div>
      ) : null}

      {wakeFailures.map((failure) => {
        const botName = botsById.get(failure.botId)?.name ?? failure.botId;
        return (
          <WakeFailureBanner
            key={failure.id}
            botName={botName}
            failure={failure}
            testId={`group-wake-failure-${failure.botId}`}
            onDismiss={onDismissWakeFailure}
            onRetry={
              onRetryWakeFailure ? () => onRetryWakeFailure(failure) : undefined
            }
          />
        );
      })}

      {orderedCards.map((entry) => {
        const botName = botsById.get(entry.botId)?.name ?? entry.botId;

        if (entry.kind === 'offer') {
          const record = entry.record;
          const offer = toConnectorOffer(record);
          const suggestedConfig = extractOfferSuggestedConfig(record);
          const guidedProviderId = resolveGuidedOfferProvider(
            record.connectorKind,
            record.provider ?? record.suggestedBindingId ?? record.name,
            suggestedConfig
          );
          const isGoogleOffer = guidedProviderId === 'google';
          const googleSnap = googleSetupByBotId.get(record.botId);
          const activeGoogleRun =
            googleSnap?.run && googleSnap.run.state !== 'cancelled'
              ? googleSnap.run
              : null;
          const isGoogleStarted = Boolean(
            activeGoogleRun &&
              (!activeGoogleRun.offerId ||
                activeGoogleRun.offerId === record.offerId)
          );
          const isOtherExpanded =
            guidedProviderId !== null &&
            !isGoogleOffer &&
            expandedGuidedOfferIds.has(record.offerId);

          return (
            <div
              key={entry.key}
              className="flex flex-col gap-1.5"
              data-testid={`group-inline-offer-${record.offerId}`}
            >
              <GroupCardBotAttribution
                botId={record.botId}
                botName={botName}
                avatarVersion={avatarVersion}
                subtitle={t('chat.serviceOffer.eyebrow', {
                  defaultValue: 'Connect service',
                })}
              />
              {isGoogleOffer ? (
                <ConnectorServiceOfferCard
                  offer={offer}
                  providerId="google"
                  connectedLabel={googleSnap?.botConnectedEmail ?? null}
                  started={isGoogleStarted}
                  busy={
                    startingOfferId === record.offerId ||
                    dismissingOfferId === record.offerId
                  }
                  onConnect={() => void handleStartGoogleFromOffer(record)}
                  onDismiss={(offerId) =>
                    void handleDismissOffer(record.botId, offerId)
                  }
                />
              ) : guidedProviderId && !isOtherExpanded ? (
                <ConnectorServiceOfferCard
                  offer={offer}
                  providerId={guidedProviderId}
                  busy={dismissingOfferId === record.offerId}
                  onConnect={() => {
                    setExpandedGuidedOfferIds((prev) => {
                      const next = new Set(prev);
                      next.add(record.offerId);
                      return next;
                    });
                  }}
                  onDismiss={(offerId) =>
                    void handleDismissOffer(record.botId, offerId)
                  }
                />
              ) : guidedProviderId ? (
                <GuidedConnectorSetupCard
                  offer={offer}
                  providerId={guidedProviderId}
                  botName={botName}
                  suggestedConfig={suggestedConfig}
                  onConnected={() => invalidateGroupCards()}
                  onDismiss={(offerId) =>
                    void handleDismissOffer(record.botId, offerId)
                  }
                />
              ) : needsSafeMcpConfig(record.connectorKind, suggestedConfig) ? (
                <SafeMcpOfferCard
                  offer={offer}
                  suggestedConfig={suggestedConfig}
                  onAccepted={() => invalidateGroupCards()}
                  onDismiss={(offerId) =>
                    void handleDismissOffer(record.botId, offerId)
                  }
                />
              ) : (
                <ConnectorOfferCard
                  offer={offer}
                  onAccepted={() => invalidateGroupCards()}
                  onDismiss={(offerId: string) =>
                    void handleDismissOffer(record.botId, offerId)
                  }
                />
              )}
            </div>
          );
        }

        if (entry.kind === 'google_setup') {
          return (
            <div
              key={entry.key}
              className="flex flex-col gap-1.5"
              data-testid={`group-inline-google-setup-${entry.botId}`}
            >
              <GroupCardBotAttribution
                botId={entry.botId}
                botName={botName}
                avatarVersion={avatarVersion}
                subtitle="Google"
              />
              <GoogleSetupFlowCards
                snapshot={entry.snapshot}
                botName={botName}
                onSnapshotChange={() => invalidateGroupCards()}
              />
            </div>
          );
        }

        return (
          <div
            key={entry.key}
            className="flex flex-col gap-1.5"
            data-testid={`group-inline-needs-you-${entry.item.id}`}
          >
            <GroupCardBotAttribution
              botId={entry.botId}
              botName={botName}
              avatarVersion={avatarVersion}
              subtitle={entry.item.title}
            />
            <NeedsYouResolutionCard
              item={entry.item}
              onResolved={() => invalidateGroupCards()}
            />
          </div>
        );
      })}
    </div>
  );
}
