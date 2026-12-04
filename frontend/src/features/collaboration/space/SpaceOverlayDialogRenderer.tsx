import type { Dispatch, SetStateAction } from 'react';
import type { TFunction } from 'i18next';
import { X } from 'lucide-react';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { NativeSurfaceOcclusionHold } from '@/contexts/WorkspaceOverlayContext';
import i18n from '@/i18n';
import { cn } from '@/lib/utils';
import {
  MemberBotAvatar,
  MemberBotAvatarPicker,
  type MemberBotAvatarConfig,
} from '../MemberBotAvatar';
import { MemberSessionConfigControls } from '../MemberSessionConfigControls';
import {
  COPY,
  SPACE_TAG_PRESETS,
  displayName,
  surfaceErrorCopy,
  type SpaceMember,
} from '../spaceModel';
import {
  CollaborationOptionSelect,
  type CollaborationSelectOption,
} from './CollaborationSpaceChrome';
import type {
  ConversationOption,
  DraftSpaceMemberMeta,
  MemberSourceOption,
  RoleOption,
} from './types';

export interface SpaceOverlayRendererContext {
  t: TFunction;
  hasActiveOverlay: boolean;
  closeAllOverlays: () => void;
  createOpen: boolean;
  spaceName: string;
  setSpaceName: Dispatch<SetStateAction<string>>;
  spaceTagColorId: string;
  setSpaceTagColorId: Dispatch<SetStateAction<string>>;
  selectedSpaceMemberConvIds: Set<string>;
  draftMemberMetaByConvId: Record<string, DraftSpaceMemberMeta>;
  conversationById: Map<string, ConversationOption>;
  memberNicknameByConversationId: Map<string, string>;
  getMemberAvatar: (
    conversationId: string | undefined,
    name: string
  ) => MemberBotAvatarConfig;
  removeDraftSpaceMember: (convId: string) => void;
  createGroupBots: SpaceMember[];
  addDraftSpaceMember: (member: SpaceMember) => void;
  createError: string;
  setCreateError: Dispatch<SetStateAction<string>>;
  createSpace: () => Promise<void>;
  createMemberOpen: boolean;
  newMemberName: string;
  setNewMemberName: Dispatch<SetStateAction<string>>;
  newMemberAvatar: MemberBotAvatarConfig;
  setNewMemberAvatar: Dispatch<SetStateAction<MemberBotAvatarConfig>>;
  newMemberSource: MemberSourceOption;
  setNewMemberSource: Dispatch<SetStateAction<MemberSourceOption>>;
  newMemberRoleId: string;
  setNewMemberRoleId: Dispatch<SetStateAction<string>>;
  newMemberSessionId: string;
  setNewMemberSessionId: Dispatch<SetStateAction<string>>;
  newMemberAgentId: string;
  setNewMemberAgentId: Dispatch<SetStateAction<string>>;
  newMemberModeId: string;
  setNewMemberModeId: Dispatch<SetStateAction<string>>;
  newMemberConfigValues: Record<string, string>;
  setNewMemberConfigValues: Dispatch<SetStateAction<Record<string, string>>>;
  newMemberPersonaPrompt: string;
  setNewMemberPersonaPrompt: Dispatch<SetStateAction<string>>;
  createMemberError: string;
  setCreateMemberError: Dispatch<SetStateAction<string>>;
  createNewMember: () => Promise<void>;
  roles: RoleOption[];
  memberSourceOptions: readonly CollaborationSelectOption<MemberSourceOption>[];
  roleSelectOptions: readonly CollaborationSelectOption[];
  chooseConversationLabel: string;
  conversationSelectOptions: readonly CollaborationSelectOption[];
  agentSelectOptions: readonly CollaborationSelectOption[];
}

export function createSpaceOverlayRenderer(ctx: SpaceOverlayRendererContext) {
  const {
    t,
    hasActiveOverlay,
    closeAllOverlays,
    createOpen,
    spaceName,
    setSpaceName,
    spaceTagColorId,
    setSpaceTagColorId,
    selectedSpaceMemberConvIds,
    draftMemberMetaByConvId,
    conversationById,
    memberNicknameByConversationId,
    getMemberAvatar,
    removeDraftSpaceMember,
    createGroupBots,
    addDraftSpaceMember,
    createError,
    setCreateError,
    createSpace,
    createMemberOpen,
    newMemberName,
    setNewMemberName,
    newMemberAvatar,
    setNewMemberAvatar,
    newMemberSource,
    setNewMemberSource,
    newMemberRoleId,
    setNewMemberRoleId,
    newMemberSessionId,
    setNewMemberSessionId,
    newMemberAgentId,
    setNewMemberAgentId,
    newMemberModeId,
    setNewMemberModeId,
    newMemberConfigValues,
    setNewMemberConfigValues,
    newMemberPersonaPrompt,
    setNewMemberPersonaPrompt,
    createMemberError,
    setCreateMemberError,
    createNewMember,
    roles,
    memberSourceOptions,
    roleSelectOptions,
    chooseConversationLabel,
    conversationSelectOptions,
    agentSelectOptions,
  } = ctx;

  const renderMessageAreaOverlay = (
    surface: 'thread' | 'canvas' | 'stage' = 'thread'
  ) => {
    if (!hasActiveOverlay) return null;

    const overlayTitle = createOpen
      ? t('collaborationSpace.newSpace', COPY.newSpace)
      : COPY.newMemberButton;

    return (
      <div
        className={
          surface === 'canvas'
            ? 'collaboration-thread-overlay is-canvas-panel pointer-events-auto relative flex max-h-full w-[440px] max-w-full items-center'
            : surface === 'stage'
              ? 'collaboration-thread-overlay is-stage-modal pointer-events-auto absolute inset-0 z-30 flex items-center justify-center p-6'
              : 'collaboration-thread-overlay pointer-events-auto absolute inset-0 z-30 flex items-center justify-center p-6'
        }
        onMouseDown={(event) => {
          if (event.target === event.currentTarget) {
            closeAllOverlays();
          }
        }}
      >
        <NativeSurfaceOcclusionHold />
        <div
          role="dialog"
          aria-modal="true"
          aria-label={overlayTitle}
          className="dialog-surface relative flex max-h-full w-full max-w-[440px] flex-col overflow-y-auto rounded-xl border border-border/70 p-4 shadow-xl"
        >
          <div className="mb-3 flex items-center justify-between gap-2">
            <h3 className="text-[14px] font-semibold text-foreground">
              {overlayTitle}
            </h3>
            <Button
              type="button"
              variant="icon"
              size="icon"
              className="collaboration-expand h-7 w-7"
              aria-label={t('tabCreation.close', '关闭')}
              onClick={closeAllOverlays}
            >
              <X className="h-4 w-4" aria-hidden="true" />
            </Button>
          </div>

          {createOpen ? (
            <form
              className="flex flex-col gap-3.5"
              onSubmit={(event) => {
                event.preventDefault();
                void createSpace().catch((cause: unknown) =>
                  setCreateError(surfaceErrorCopy(cause))
                );
              }}
            >
              <div className="space-y-1.5">
                <Label>
                  {t('collaborationSpace.spaceName', COPY.spaceName)}
                </Label>
                <Input
                  aria-label={t('collaborationSpace.spaceName', COPY.spaceName)}
                  value={spaceName}
                  onChange={(event) => setSpaceName(event.target.value)}
                  placeholder={t(
                    'collaborationSpace.spaceName',
                    COPY.spaceName
                  )}
                  className="h-8 px-2.5 text-[13px]"
                  autoFocus
                />
              </div>

              <div className="space-y-1.5">
                <Label>{COPY.spaceTagLabel}</Label>
                <div className="flex flex-wrap gap-1.5">
                  <button
                    type="button"
                    className={cn(
                      'collaboration-tag-swatch',
                      !spaceTagColorId && 'is-selected'
                    )}
                    onClick={() => setSpaceTagColorId('')}
                  >
                    <span>{COPY.spaceTagNone}</span>
                  </button>
                  {SPACE_TAG_PRESETS.map((preset) => {
                    const active = spaceTagColorId === preset.id;
                    return (
                      <button
                        key={preset.id}
                        type="button"
                        className={cn(
                          'collaboration-tag-swatch',
                          active && 'is-selected'
                        )}
                        onClick={() =>
                          setSpaceTagColorId((current) =>
                            current === preset.id ? '' : preset.id
                          )
                        }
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

              <div className="space-y-1.5">
                <Label>{COPY.spaceMembersLabel}</Label>
                {selectedSpaceMemberConvIds.size > 0 ? (
                  <div
                    className="collaboration-member-chips"
                    data-testid="collaboration-space-members-list"
                  >
                    {[...selectedSpaceMemberConvIds].map((convId) => {
                      const draftMeta = draftMemberMetaByConvId[convId];
                      const conv = conversationById.get(convId);
                      const memberName =
                        draftMeta?.nickname ||
                        memberNicknameByConversationId.get(convId) ||
                        conv?.title ||
                        convId;
                      return (
                        <span
                          key={convId}
                          className="collaboration-member-chip"
                          data-testid={`collaboration-space-member-chip-${convId}`}
                        >
                          <MemberBotAvatar
                            config={getMemberAvatar(convId, memberName)}
                            className="h-3.5 w-3.5 shrink-0"
                          />
                          <span>{memberName}</span>
                          <button
                            type="button"
                            className="collaboration-member-chip-remove"
                            aria-label={i18n.t(
                              'panels:ui.collabPage.removeBotMembername',
                              { memberName: memberName }
                            )}
                            onClick={() => removeDraftSpaceMember(convId)}
                          >
                            <X className="h-3 w-3" aria-hidden="true" />
                          </button>
                        </span>
                      );
                    })}
                  </div>
                ) : null}
                <div
                  className="collaboration-create-member-list"
                  data-testid="collaboration-create-bot-list"
                >
                  {createGroupBots.length === 0 ? (
                    <p className="collaboration-picker-empty">
                      {COPY.noMemberSessions}
                    </p>
                  ) : (
                    createGroupBots.map((member) => {
                      const conversationId = String(
                        member.conversation_id ?? ''
                      ).trim();
                      const name = displayName(member);
                      return (
                        <button
                          key={conversationId || member.member_id || name}
                          type="button"
                          className="collaboration-create-bot-row"
                          aria-label={name}
                          onClick={() => addDraftSpaceMember(member)}
                        >
                          <MemberBotAvatar
                            config={getMemberAvatar(conversationId, name)}
                            className="h-7 w-7 shrink-0"
                          />
                          <span className="collaboration-create-bot-name">
                            {name}
                          </span>
                        </button>
                      );
                    })
                  )}
                </div>
              </div>

              {createError ? (
                <p className="collaboration-error">{createError}</p>
              ) : null}
              <div className="flex justify-end gap-2 pt-1">
                <Button
                  type="submit"
                  variant="primary"
                  data-dialog-primary="true"
                  disabled={selectedSpaceMemberConvIds.size === 0}
                >
                  {t('collaborationSpace.newSpace', COPY.newSpace)}
                </Button>
              </div>
            </form>
          ) : null}

          {createMemberOpen ? (
            <form
              className="flex flex-col gap-3.5"
              onSubmit={(event) => {
                event.preventDefault();
                void createNewMember().catch((cause: unknown) =>
                  setCreateMemberError(surfaceErrorCopy(cause))
                );
              }}
            >
              <div className="space-y-1.5">
                <Label>{COPY.memberNameLabel}</Label>
                <Input
                  aria-label={COPY.memberNameLabel}
                  value={newMemberName}
                  onChange={(event) => setNewMemberName(event.target.value)}
                  placeholder={COPY.memberNameLabel}
                  className="h-8 px-2.5 text-[13px]"
                  autoFocus
                />
              </div>

              <MemberBotAvatarPicker
                value={newMemberAvatar}
                onChange={setNewMemberAvatar}
              />

              <div className="flex items-center justify-between gap-3">
                <Label className="shrink-0">{COPY.memberSourceLabel}</Label>
                <SegmentedControl
                  label={COPY.memberSourceLabel}
                  size="sm"
                  layout="hug"
                  className="collaboration-compact-segmented"
                  value={newMemberSource}
                  onChange={(nextValue) => {
                    const nextSource = nextValue as MemberSourceOption;
                    setNewMemberSource(nextSource);
                    if (nextSource === 'role') {
                      const targetRoleId =
                        newMemberRoleId || roles[0]?.id || '';
                      if (targetRoleId && targetRoleId !== newMemberRoleId) {
                        setNewMemberRoleId(targetRoleId);
                      }
                      setNewMemberPersonaPrompt(
                        roles.find((role) => role.id === targetRoleId)
                          ?.persona_prompt ?? ''
                      );
                    } else if (newMemberSource === 'role') {
                      setNewMemberPersonaPrompt('');
                    }
                  }}
                >
                  {memberSourceOptions.map((option) => (
                    <SegmentedControlItem
                      key={option.value}
                      value={option.value}
                      label={option.label}
                      icon={option.icon}
                    />
                  ))}
                </SegmentedControl>
              </div>

              {newMemberSource === 'role' ? (
                <div className="space-y-1.5">
                  <Label>{COPY.chooseRole}</Label>
                  <CollaborationOptionSelect
                    ariaLabel={COPY.chooseRole}
                    value={newMemberRoleId}
                    placeholder={COPY.chooseRole}
                    options={roleSelectOptions}
                    onChange={(nextRoleId) => {
                      setNewMemberRoleId(nextRoleId);
                      setNewMemberPersonaPrompt(
                        roles.find((role) => role.id === nextRoleId)
                          ?.persona_prompt ?? ''
                      );
                    }}
                  />
                </div>
              ) : newMemberSource === 'session' ? (
                <div className="space-y-1.5">
                  <Label>{chooseConversationLabel}</Label>
                  <CollaborationOptionSelect
                    ariaLabel={chooseConversationLabel}
                    value={newMemberSessionId}
                    placeholder={chooseConversationLabel}
                    options={conversationSelectOptions}
                    onChange={setNewMemberSessionId}
                  />
                </div>
              ) : (
                <div className="space-y-3">
                  <div className="space-y-1.5">
                    <Label>{COPY.chooseAgent}</Label>
                    <CollaborationOptionSelect
                      ariaLabel={COPY.chooseAgent}
                      value={newMemberAgentId}
                      placeholder={COPY.chooseAgent}
                      options={agentSelectOptions}
                      onChange={(nextAgentId) => {
                        setNewMemberAgentId(nextAgentId);
                        setNewMemberModeId('');
                        setNewMemberConfigValues({});
                      }}
                    />
                  </div>

                  {newMemberAgentId ? (
                    <MemberSessionConfigControls
                      agentId={newMemberAgentId}
                      modeId={newMemberModeId}
                      values={newMemberConfigValues}
                      onModeId={setNewMemberModeId}
                      onValues={setNewMemberConfigValues}
                    />
                  ) : null}
                </div>
              )}

              <div className="space-y-1.5">
                <Label>{COPY.personaPromptLabel}</Label>
                <Textarea
                  aria-label={COPY.personaPromptLabel}
                  placeholder={COPY.personaPromptPlaceholder}
                  value={newMemberPersonaPrompt}
                  onChange={(event) =>
                    setNewMemberPersonaPrompt(event.target.value)
                  }
                  className="min-h-[64px] px-2.5 py-1.5 text-[13px]"
                />
              </div>

              {createMemberError ? (
                <p className="collaboration-error">{createMemberError}</p>
              ) : null}
              <div className="flex justify-end gap-2 pt-1">
                <Button
                  type="submit"
                  variant="primary"
                  data-dialog-primary="true"
                  disabled={
                    !newMemberName.trim() ||
                    (newMemberSource === 'role'
                      ? !newMemberRoleId
                      : newMemberSource === 'session'
                        ? !newMemberSessionId
                        : !newMemberAgentId)
                  }
                >
                  {COPY.newMemberButton}
                </Button>
              </div>
            </form>
          ) : null}
        </div>
      </div>
    );
  };

  return { renderMessageAreaOverlay };
}
