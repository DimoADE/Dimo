import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from 'react';
import { RefreshCw } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { AgentSessionControlsSnapshot, BotRecord } from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import { useWorkspaceStageCreationHost } from '@/components/layout/workspaceStageCreationHost';
import { resolveEffectiveSessionConfig } from '@/components/settings/AgentSessionConfigPicker';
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
import { Textarea } from '@/components/ui/textarea';
import { agentsApi } from '@/features/agents/api';
import { isEnabledInstalledAgent } from '@/features/agents/operationalAgent';
import { normalizeAgentType } from '@/features/agents/sessionControlsQuery';
import { useSelectableAgents } from '@/features/agents/useSelectableAgents';
import {
  MemberBotAvatarPicker,
  type MemberBotAvatarConfig,
} from '@/features/collaboration/MemberBotAvatar';
import { CustomRoleSessionControls } from '@/features/collaboration/MultiAgentSettings';
import '@/features/collaboration/collaboration.css';
import { DISMISS_COLLABORATION_CREATE_OVERLAY_EVENT } from '@/lib/requestCreateSession';
import { getUiLanguage } from '@/lib/uiLanguage';
import { useCreateBotMutation } from '../api';
import {
  randomMemberBotAvatar,
  saveBotAvatar,
  serializeBotAvatarJson,
} from '../api/botAvatarStore';
import { BotOptionSelect, type BotSelectOption } from './BotOptionSelect';

function parseSessionDefaults(raw: Record<string, unknown> | undefined): {
  modeId: string | null;
  values: Record<string, string>;
} {
  if (!raw || typeof raw !== 'object') {
    return { modeId: null, values: {} };
  }
  let modeId: string | null = null;
  const values: Record<string, string> = {};
  for (const [key, value] of Object.entries(raw)) {
    const trimmedKey = key.trim();
    if (!trimmedKey || value === null || value === undefined) continue;
    const serialized =
      typeof value === 'string'
        ? value.trim()
        : typeof value === 'boolean' || typeof value === 'number'
          ? String(value)
          : '';
    if (!serialized) continue;
    if (trimmedKey === 'mode') {
      modeId = serialized;
    } else {
      values[trimmedKey] = serialized;
    }
  }
  return { modeId, values };
}

export interface CreateBotDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreated?: (bot: BotRecord) => void;
  portalContainer?: HTMLElement | null;
}

export function CreateBotDialog({
  open,
  onOpenChange,
  onCreated,
  portalContainer,
}: CreateBotDialogProps) {
  const { t, i18n } = useTranslation('bots');
  const optionalUserSystem = useOptionalUserSystem();
  const stageCreationHost = useWorkspaceStageCreationHost();
  const resolvedPortalContainer =
    portalContainer !== undefined ? portalContainer : stageCreationHost;

  const [name, setName] = useState('');
  const [avatar, setAvatar] = useState<MemberBotAvatarConfig>(() =>
    randomMemberBotAvatar()
  );
  const [selectedAgentId, setSelectedAgentId] = useState('');
  const [sessionModeId, setSessionModeId] = useState('');
  const [sessionConfigValues, setSessionConfigValues] = useState<
    Record<string, string>
  >({});
  const [sessionCatalog, setSessionCatalog] =
    useState<AgentSessionControlsSnapshot | null>(null);
  const [sessionCatalogReloadToken, setSessionCatalogReloadToken] = useState(0);
  const [soulMarkdown, setSoulMarkdown] = useState('');
  const [errorText, setErrorText] = useState<string | null>(null);

  const hasManualAgentSelectionRef = useRef(false);
  const userEditedModeRef = useRef(false);
  const userEditedConfigKeysRef = useRef<Set<string>>(new Set());

  const selectableAgents = useSelectableAgents(open);
  const createMutation = useCreateBotMutation();

  const enabledAgents = useMemo(
    () => selectableAgents.filter(isEnabledInstalledAgent),
    [selectableAgents]
  );

  const resolvedDefaultAgentId = useMemo(() => {
    const rawExecutor =
      optionalUserSystem?.config?.executor_profile?.executor?.trim() ?? '';
    if (rawExecutor) {
      const normalized = normalizeAgentType(rawExecutor);
      const matched = enabledAgents.find(
        (agent) =>
          agent.agentId === rawExecutor ||
          normalizeAgentType(agent.agentId) === normalized
      );
      if (matched) return matched.agentId;
    }
    const runnable = enabledAgents.find((agent) => agent.runnable);
    if (runnable) return runnable.agentId;
    if (enabledAgents[0]) return enabledAgents[0].agentId;
    return rawExecutor ? normalizeAgentType(rawExecutor) : '';
  }, [enabledAgents, optionalUserSystem?.config?.executor_profile?.executor]);

  const agentSelectOptions = useMemo<BotSelectOption[]>(
    () =>
      enabledAgents.map((agent) => ({
        value: agent.agentId,
        label: agent.displayName,
        icon: (
          <AgentIcon
            agent={agent.agentId}
            iconLight={agent.iconLight}
            iconDark={agent.iconDark}
            iconSvg={agent.iconSvg}
            className="h-3.5 w-3.5 shrink-0"
          />
        ),
      })),
    [enabledAgents]
  );

  useEffect(() => {
    if (!open) return;
    hasManualAgentSelectionRef.current = false;
    userEditedModeRef.current = false;
    userEditedConfigKeysRef.current = new Set();
    setName('');
    setAvatar(randomMemberBotAvatar());
    setSelectedAgentId('');
    setSessionModeId('');
    setSessionConfigValues({});
    setSessionCatalog(null);
    setSoulMarkdown('');
    setErrorText(null);
  }, [open]);

  useEffect(() => {
    if (
      !open ||
      hasManualAgentSelectionRef.current ||
      !resolvedDefaultAgentId ||
      selectedAgentId === resolvedDefaultAgentId
    ) {
      return;
    }
    const sameNormalizedAgent =
      Boolean(selectedAgentId) &&
      normalizeAgentType(selectedAgentId) ===
        normalizeAgentType(resolvedDefaultAgentId);
    setSelectedAgentId(resolvedDefaultAgentId);
    if (!sameNormalizedAgent) {
      userEditedModeRef.current = false;
      userEditedConfigKeysRef.current = new Set();
      setSessionModeId('');
      setSessionConfigValues({});
      setSessionCatalog(null);
    }
  }, [open, resolvedDefaultAgentId, selectedAgentId]);

  const normalizedSelectedAgentId = normalizeAgentType(selectedAgentId);

  useEffect(() => {
    if (!open || !normalizedSelectedAgentId) {
      return;
    }
    let active = true;
    void agentsApi
      .sessionDefaults(normalizedSelectedAgentId)
      .then((defaults) => {
        if (!active) return;
        const parsed = parseSessionDefaults(defaults?.values);
        if (parsed.modeId && !userEditedModeRef.current) {
          setSessionModeId((prev) => (prev ? prev : parsed.modeId!));
        }
        const entries = Object.entries(parsed.values);
        if (entries.length > 0) {
          setSessionConfigValues((prev) => {
            let changed = false;
            const next = { ...prev };
            for (const [key, value] of entries) {
              if (userEditedConfigKeysRef.current.has(key)) continue;
              if (next[key] !== value) {
                next[key] = value;
                changed = true;
              }
            }
            return changed ? next : prev;
          });
        }
      })
      .catch(() => {
        // Non-fatal: catalog defaults remain active when saved defaults are unavailable.
      });
    return () => {
      active = false;
    };
  }, [normalizedSelectedAgentId, open]);

  useEffect(() => {
    if (!open || !resolvedPortalContainer || typeof window === 'undefined') {
      return;
    }
    const handleDismiss = () => onOpenChange(false);
    window.addEventListener(
      DISMISS_COLLABORATION_CREATE_OVERLAY_EVENT,
      handleDismiss
    );
    return () =>
      window.removeEventListener(
        DISMISS_COLLABORATION_CREATE_OVERLAY_EVENT,
        handleDismiss
      );
  }, [onOpenChange, open, resolvedPortalContainer]);

  const handleAgentChange = useCallback((nextAgentId: string) => {
    hasManualAgentSelectionRef.current = true;
    userEditedModeRef.current = false;
    userEditedConfigKeysRef.current = new Set();
    setSelectedAgentId(nextAgentId);
    setSessionModeId('');
    setSessionConfigValues({});
    setSessionCatalog(null);
  }, []);

  const handleOpenChange = (nextOpen: boolean) => {
    onOpenChange(nextOpen);
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName) {
      setErrorText(t('createDialog.errorRequired'));
      return;
    }

    const trimmedAgent = selectedAgentId.trim();
    const effectiveSession = trimmedAgent
      ? resolveEffectiveSessionConfig(
          sessionCatalog,
          sessionModeId || null,
          sessionConfigValues
        )
      : { modeId: null, configValues: {} };
    const effectiveModel = trimmedAgent
      ? effectiveSession.configValues.model?.trim() || null
      : null;
    const nonEmptySessionConfig = trimmedAgent
      ? Object.fromEntries(
          Object.entries(effectiveSession.configValues)
            .map(([key, value]) => [key.trim(), value.trim()] as const)
            .filter(([key, value]) => key !== '' && value !== '')
        )
      : {};
    const preferredLanguage =
      i18n.resolvedLanguage ?? i18n.language ?? getUiLanguage();

    setErrorText(null);
    try {
      const created = await createMutation.mutateAsync({
        name: trimmedName,
        slug: null,
        defaultAgentId: trimmedAgent || null,
        defaultModel: effectiveModel,
        avatarJson: serializeBotAvatarJson(avatar),
        soulMarkdown: soulMarkdown.trim() || null,
        memoryMarkdown: null,
        initialSessionMode: effectiveSession.modeId?.trim() || null,
        initialSessionConfig:
          Object.keys(nonEmptySessionConfig).length > 0
            ? nonEmptySessionConfig
            : null,
        preferredLanguage,
      });
      saveBotAvatar(created.id, avatar);
      onCreated?.(created);
      onOpenChange(false);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('createDialog.errorFallback')
      );
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={handleOpenChange}
      portalContainer={resolvedPortalContainer}
      className="max-w-[480px]"
    >
      <DialogHeader>
        <DialogTitle className="text-[14px] font-semibold">
          {t('createDialog.title')}
        </DialogTitle>
        <DialogDescription>{t('createDialog.description')}</DialogDescription>
      </DialogHeader>

      <DialogContent>
        <form
          onSubmit={(e) => void handleSubmit(e)}
          className="flex flex-col gap-3.5"
        >
          <div className="space-y-1.5">
            <Label htmlFor="bot-create-name">
              {t('createDialog.nameLabel')}
            </Label>
            <Input
              id="bot-create-name"
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder={t('createDialog.namePlaceholder')}
              className="h-8 px-2.5 text-[13px]"
              autoFocus
            />
          </div>

          <MemberBotAvatarPicker value={avatar} onChange={setAvatar} />

          <div className="space-y-1.5">
            <Label htmlFor="bot-create-agent">
              {t('createDialog.agentLabel')}
            </Label>
            {agentSelectOptions.length > 0 ? (
              <BotOptionSelect
                id="bot-create-agent"
                ariaLabel={t('createDialog.agentLabel')}
                value={selectedAgentId}
                placeholder={t('createDialog.agentPlaceholder')}
                options={agentSelectOptions}
                onChange={handleAgentChange}
              />
            ) : (
              <Input
                id="bot-create-agent"
                value={selectedAgentId}
                onChange={(event) => handleAgentChange(event.target.value)}
                placeholder={t('createDialog.agentPlaceholder')}
                className="h-8 px-2.5 text-[13px]"
              />
            )}
            {selectedAgentId.trim() ? (
              <div
                className="flex items-center justify-between gap-2 pt-0.5"
                data-testid="create-bot-session-config"
              >
                <div className="min-w-0 flex-1">
                  <CustomRoleSessionControls
                    key={normalizedSelectedAgentId}
                    agentId={selectedAgentId}
                    modeId={sessionModeId}
                    values={sessionConfigValues}
                    presentation="summary"
                    dropdownSide="bottom"
                    onModeId={(nextMode) => {
                      userEditedModeRef.current = true;
                      setSessionModeId(nextMode);
                    }}
                    onValues={(nextValues) => {
                      for (const key of Object.keys(nextValues)) {
                        if (nextValues[key] !== sessionConfigValues[key]) {
                          userEditedConfigKeysRef.current.add(key);
                        }
                      }
                      for (const key of Object.keys(sessionConfigValues)) {
                        if (!(key in nextValues)) {
                          userEditedConfigKeysRef.current.add(key);
                        }
                      }
                      setSessionConfigValues(nextValues);
                    }}
                    onCatalogChange={setSessionCatalog}
                    reloadToken={sessionCatalogReloadToken}
                  />
                </div>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  className="h-6 w-6 shrink-0"
                  aria-label={t('capsule.customizeRefreshSessionConfig')}
                  onClick={() =>
                    setSessionCatalogReloadToken((count) => count + 1)
                  }
                >
                  <RefreshCw className="h-3 w-3" aria-hidden="true" />
                </Button>
              </div>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="bot-create-soul">
              {t('createDialog.soulLabel')}
            </Label>
            <Textarea
              id="bot-create-soul"
              value={soulMarkdown}
              onChange={(event) => setSoulMarkdown(event.target.value)}
              placeholder={t('createDialog.soulPlaceholder')}
              className="min-h-[64px] px-2.5 py-1.5 text-[13px]"
            />
          </div>

          {errorText && (
            <p className="collaboration-error px-0" role="alert">
              {errorText}
            </p>
          )}

          <DialogFooter className="mt-1">
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => handleOpenChange(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              data-dialog-primary="true"
              disabled={!name.trim() || createMutation.isPending}
            >
              {createMutation.isPending
                ? t('createDialog.submitting')
                : t('createDialog.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
