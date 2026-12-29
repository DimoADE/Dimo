import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  Check,
  ChevronDown,
  Eye,
  EyeOff,
  Loader2,
  Terminal,
  X,
} from 'lucide-react';
import { TextInput } from '@astryxdesign/core/TextInput';

import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
import { toast } from '@/components/ui/toast';
import {
  hostClientApi,
  type SshHistoryRecord,
  type SshProvisionJob,
  type SshTargetInput,
} from '@/lib/api';
import { getErrorMessage } from '@/lib/modals';
import { getLocalDesktopTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';

import {
  SSH_STEP_IDS,
  classifySshError,
  formatElapsed,
  formatHistoryWhen,
  historyIdentity,
  historyTitle,
  jobProgress,
  jobStepState,
} from './sshHostModel';

export interface SshHostConnectPanelProps {
  prefill?: Partial<SshTargetInput> | null;
  onConnected?: (info: { profileId: string; origin: string }) => void;
  className?: string;
}

interface FormState {
  name: string;
  host: string;
  port: string;
  user: string;
  password: string;
  jump: string;
  dataDir: string;
  rememberPassword: boolean;
}

const EMPTY_FORM: FormState = {
  name: '',
  host: '',
  port: '22',
  user: '',
  password: '',
  jump: '',
  dataDir: '',
  rememberPassword: true,
};

function parsePort(raw: string): number {
  const parsed = Number.parseInt(raw.trim(), 10);
  if (Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
    return parsed;
  }
  return 22;
}

function toTargetInput(form: FormState): SshTargetInput {
  return {
    name: form.name.trim(),
    host: form.host.trim(),
    port: parsePort(form.port),
    user: form.user.trim(),
    password: form.password,
    jump: form.jump.trim(),
    dataDir: form.dataDir.trim(),
    rememberPassword: form.rememberPassword,
  };
}

function formFromHistory(entry: SshHistoryRecord): FormState {
  return {
    name: entry.name || '',
    host: entry.host || '',
    port: String(entry.port && entry.port > 0 ? entry.port : 22),
    user: entry.user || '',
    password: entry.password || '',
    jump: entry.jump || '',
    dataDir: '',
    rememberPassword: true,
  };
}

export function SshHostConnectPanel({
  prefill,
  onConnected,
  className,
}: SshHostConnectPanelProps) {
  const { t } = useTranslation('settings');
  const [form, setForm] = useState<FormState>(EMPTY_FORM);
  const [showPassword, setShowPassword] = useState(false);
  const [loading, setLoading] = useState(true);
  const [testing, setTesting] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [statusMessage, setStatusMessage] = useState<{
    tone: 'ok' | 'error';
    text: string;
  } | null>(null);
  const [history, setHistory] = useState<SshHistoryRecord[]>([]);
  const [editingIndex, setEditingIndex] = useState<number | null>(null);
  const [historyDraft, setHistoryDraft] = useState<FormState>(EMPTY_FORM);
  const [historyShowPassword, setHistoryShowPassword] = useState(false);
  const [historyBusy, setHistoryBusy] = useState<'test' | 'save' | null>(null);
  const [job, setJob] = useState<SshProvisionJob | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const logViewportRef = useRef<HTMLPreElement | null>(null);
  const completedJobIdRef = useRef<string | null>(null);
  const activeJobIdRef = useRef<string | null>(null);

  const friendlyError = useCallback(
    (raw: unknown, step?: string | null) => {
      const text = typeof raw === 'string' ? raw : getErrorMessage(raw);
      const kind = classifySshError(text, step);
      return t(`webService.ssh.error.${kind}`);
    },
    [t]
  );

  const reloadStore = useCallback(async (applySettings: boolean) => {
    const loaded = await hostClientApi.sshLoad();
    setHistory(loaded.history ?? []);
    if (applySettings && loaded.settings) {
      setForm((prev) => {
        if (prev.host.trim() || prev.user.trim()) return prev;
        return {
          name: loaded.settings.name || '',
          host: loaded.settings.host || '',
          port: String(loaded.settings.port > 0 ? loaded.settings.port : 22),
          user: loaded.settings.user || '',
          password: '',
          jump: loaded.settings.jump || '',
          dataDir: loaded.settings.dataDir || '',
          rememberPassword: loaded.settings.rememberPassword ?? true,
        };
      });
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        await reloadStore(!prefill);
      } catch {
        // Ignore initial load failures when running outside desktop shell.
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [prefill, reloadStore]);

  useEffect(() => {
    if (!prefill) return;
    setForm((prev) => ({
      ...prev,
      name: prefill.name ?? prev.name,
      host: prefill.host ?? prev.host,
      port: prefill.port && prefill.port > 0 ? String(prefill.port) : prev.port,
      user: prefill.user ?? prev.user,
      password: prefill.password ?? '',
      jump: prefill.jump ?? prev.jump,
      dataDir: prefill.dataDir ?? prev.dataDir,
    }));
  }, [prefill]);

  const handleJobUpdate = useCallback(
    (incoming: SshProvisionJob) => {
      if (
        !incoming?.id ||
        (activeJobIdRef.current && incoming.id !== activeJobIdRef.current)
      ) {
        return;
      }
      setJob(incoming);
      if (incoming.status === 'running') {
        return;
      }
      setCancelling(false);
      if (
        incoming.status === 'completed' &&
        completedJobIdRef.current !== incoming.id
      ) {
        completedJobIdRef.current = incoming.id;
        setStatusMessage({
          tone: 'ok',
          text: t('webService.ssh.connected'),
        });
        void reloadStore(false).catch(() => undefined);
        const profileId = incoming.profileId?.trim() || '';
        const origin = incoming.origin?.trim() || '';
        if (profileId && origin) {
          void hostClientApi
            .connect({ profile_id: profileId, origin })
            .catch(() => undefined)
            .finally(() => {
              onConnected?.({ profileId, origin });
            });
        } else if (profileId || origin) {
          onConnected?.({ profileId, origin });
        }
      } else if (incoming.status === 'failed') {
        setStatusMessage({
          tone: 'error',
          text: friendlyError(incoming.error, incoming.step),
        });
        void reloadStore(false).catch(() => undefined);
      } else if (incoming.status === 'cancelled') {
        setStatusMessage({
          tone: 'error',
          text: t('webService.ssh.cancelled'),
        });
      }
    },
    [friendlyError, onConnected, reloadStore, t]
  );

  useEffect(() => {
    let cancelled = false;
    let stop: (() => void) | undefined;
    try {
      const transport = getLocalDesktopTransport();
      const listenPromise = transport.listen?.<SshProvisionJob>(
        'host-client-ssh-job',
        (payload) => {
          if (!cancelled && payload) {
            handleJobUpdate(payload);
          }
        }
      );
      if (listenPromise) {
        void listenPromise
          .then((unlisten) => {
            if (cancelled) {
              unlisten();
              return;
            }
            stop = unlisten;
          })
          .catch(() => undefined);
      }
    } catch {
      // Desktop transport may be unavailable in isolated tests.
    }
    return () => {
      cancelled = true;
      stop?.();
    };
  }, [handleJobUpdate]);

  const running = job?.status === 'running';

  useEffect(() => {
    if (!running || !job?.id) return;
    const jobId = job.id;
    const tick = window.setInterval(() => setNowMs(Date.now()), 500);
    const poll = window.setInterval(() => {
      void hostClientApi
        .sshProvisionStatus(jobId)
        .then((snapshot) => {
          if (snapshot && snapshot.status !== 'unknown') {
            handleJobUpdate(snapshot);
          }
        })
        .catch(() => undefined);
    }, 1500);
    return () => {
      window.clearInterval(tick);
      window.clearInterval(poll);
    };
  }, [handleJobUpdate, job?.id, running]);

  useEffect(() => {
    const el = logViewportRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [job?.log?.length]);

  const handleTest = async () => {
    const target = toTargetInput(form);
    if (!target.host || !target.user) {
      setStatusMessage({
        tone: 'error',
        text: t('webService.ssh.requiredFields'),
      });
      return;
    }
    setTesting(true);
    setStatusMessage(null);
    try {
      const result = await hostClientApi.sshTest(target);
      setStatusMessage({
        tone: 'ok',
        text: t('webService.ssh.testOk', { os: result.os, arch: result.arch }),
      });
    } catch (error) {
      setStatusMessage({
        tone: 'error',
        text: friendlyError(error, 'login'),
      });
    } finally {
      setTesting(false);
    }
  };

  const handleConnect = async (event?: React.FormEvent) => {
    event?.preventDefault();
    const target = toTargetInput(form);
    if (!target.host || !target.user) {
      setStatusMessage({
        tone: 'error',
        text: t('webService.ssh.requiredFields'),
      });
      return;
    }
    setStatusMessage(null);
    completedJobIdRef.current = null;
    try {
      const started = await hostClientApi.sshProvisionStart(target);
      activeJobIdRef.current = started.jobId;
      setNowMs(Date.now());
      handleJobUpdate(started.job);
    } catch (error) {
      setStatusMessage({
        tone: 'error',
        text: friendlyError(error, 'login'),
      });
    }
  };

  const handleCancel = async () => {
    if (!job?.id || !running) return;
    setCancelling(true);
    try {
      await hostClientApi.sshProvisionCancel(job.id);
    } catch {
      setCancelling(false);
    }
  };

  const toggleHistoryEdit = (index: number) => {
    if (editingIndex === index) {
      setEditingIndex(null);
      return;
    }
    const entry = history[index];
    if (!entry) return;
    setEditingIndex(index);
    setHistoryDraft(formFromHistory(entry));
    setHistoryShowPassword(false);
  };

  const applyHistoryToForm = (entry: SshHistoryRecord) => {
    setForm(formFromHistory(entry));
    setStatusMessage(null);
  };

  const handleHistoryTest = async () => {
    const target = toTargetInput(historyDraft);
    if (!target.host || !target.user) {
      toast.error(t('webService.ssh.requiredFields'));
      return;
    }
    setHistoryBusy('test');
    try {
      const res = await hostClientApi.sshTest(target);
      toast.success(t('webService.ssh.testOk', { os: res.os, arch: res.arch }));
    } catch (error) {
      toast.error(friendlyError(error, 'login'));
    } finally {
      setHistoryBusy(null);
    }
  };

  const handleHistorySave = async (index: number) => {
    const entry = history[index];
    if (!entry) return;
    const target = toTargetInput(historyDraft);
    if (!target.host || !target.user) {
      toast.error(t('webService.ssh.requiredFields'));
      return;
    }
    setHistoryBusy('save');
    try {
      const saved = await hostClientApi.sshHistorySave({
        index,
        name: target.name,
        host: target.host,
        port: target.port,
        user: target.user,
        password: target.password,
        jump: target.jump,
        dataDir: target.dataDir,
        profileId: entry.profileId,
        origin: entry.origin,
      });
      setHistory(saved.history ?? []);
      setEditingIndex(null);
      toast.success(t('webService.ssh.saved'));
    } catch (error) {
      toast.error(friendlyError(error));
    } finally {
      setHistoryBusy(null);
    }
  };

  if (loading) {
    return (
      <div className="flex min-h-[160px] items-center justify-center">
        <Loader2 className="h-4 w-4 animate-spin text-muted-foreground" />
      </div>
    );
  }

  const progress = jobProgress(job);
  const elapsedMs = job
    ? Math.max(0, (running ? nowMs : job.updatedAt) - job.startedAt)
    : 0;
  const activeStepId = (job?.step as (typeof SSH_STEP_IDS)[number]) || 'login';

  return (
    <div
      data-testid="ssh-host-connect-panel"
      className={cn('flex min-w-0 flex-col gap-4', className)}
    >
      <form
        onSubmit={(e) => void handleConnect(e)}
        className="flex flex-col gap-3"
      >
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-12">
          <div className="sm:col-span-5">
            <Label htmlFor="ssh-name" className="text-xs">
              {t('webService.ssh.name')}
            </Label>
            <TextInput
              id="ssh-name"
              label={t('webService.ssh.name')}
              isLabelHidden
              value={form.name}
              onChange={(value) =>
                setForm((prev) => ({ ...prev, name: value }))
              }
              placeholder={t('webService.ssh.namePlaceholder')}
              isDisabled={running}
              width="100%"
              className="mt-1"
            />
          </div>
          <div className="sm:col-span-5">
            <Label htmlFor="ssh-host" className="text-xs">
              {t('webService.ssh.host')}
            </Label>
            <TextInput
              id="ssh-host"
              label={t('webService.ssh.host')}
              isLabelHidden
              value={form.host}
              onChange={(value) =>
                setForm((prev) => ({ ...prev, host: value }))
              }
              placeholder={t('webService.ssh.hostPlaceholder')}
              isDisabled={running}
              width="100%"
              className="mt-1 [&_input]:font-mono"
            />
          </div>
          <div className="sm:col-span-2">
            <Label htmlFor="ssh-port" className="text-xs">
              {t('webService.ssh.port')}
            </Label>
            <TextInput
              id="ssh-port"
              label={t('webService.ssh.port')}
              isLabelHidden
              value={form.port}
              onChange={(value) =>
                setForm((prev) => ({ ...prev, port: value }))
              }
              placeholder="22"
              isDisabled={running}
              width="100%"
              className="mt-1 [&_input]:font-mono"
            />
          </div>
        </div>

        <div className="grid grid-cols-1 gap-3 sm:grid-cols-12">
          <div className="sm:col-span-4">
            <Label htmlFor="ssh-user" className="text-xs">
              {t('webService.ssh.user')}
            </Label>
            <TextInput
              id="ssh-user"
              label={t('webService.ssh.user')}
              isLabelHidden
              value={form.user}
              onChange={(value) =>
                setForm((prev) => ({ ...prev, user: value }))
              }
              placeholder={t('webService.ssh.userPlaceholder')}
              isDisabled={running}
              width="100%"
              className="mt-1 [&_input]:font-mono"
            />
          </div>
          <div className="sm:col-span-4">
            <Label htmlFor="ssh-password" className="text-xs">
              {t('webService.ssh.password')}
            </Label>
            <div className="relative mt-1">
              <TextInput
                id="ssh-password"
                label={t('webService.ssh.password')}
                isLabelHidden
                type={showPassword ? 'text' : 'password'}
                value={form.password}
                onChange={(value) =>
                  setForm((prev) => ({ ...prev, password: value }))
                }
                placeholder={t('webService.ssh.passwordPlaceholder')}
                isDisabled={running}
                width="100%"
                className="[&_input]:pr-8"
              />
              <button
                type="button"
                aria-label={
                  showPassword
                    ? t('webService.ssh.hidePassword')
                    : t('webService.ssh.showPassword')
                }
                onClick={() => setShowPassword((prev) => !prev)}
                className="absolute right-2 top-1/2 -translate-y-1/2 text-muted-foreground hover:text-foreground"
              >
                {showPassword ? (
                  <EyeOff className="h-3.5 w-3.5" />
                ) : (
                  <Eye className="h-3.5 w-3.5" />
                )}
              </button>
            </div>
          </div>
          <div className="sm:col-span-4">
            <Label htmlFor="ssh-jump" className="text-xs">
              {t('webService.ssh.jump')}
            </Label>
            <TextInput
              id="ssh-jump"
              label={t('webService.ssh.jump')}
              isLabelHidden
              value={form.jump}
              onChange={(value) =>
                setForm((prev) => ({ ...prev, jump: value }))
              }
              placeholder={t('webService.ssh.jumpPlaceholder')}
              isDisabled={running}
              width="100%"
              className="mt-1 [&_input]:font-mono"
            />
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
          <label
            htmlFor="ssh-remember-password"
            className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground"
          >
            <Switch
              id="ssh-remember-password"
              checked={form.rememberPassword}
              disabled={running}
              onCheckedChange={(checked: boolean) =>
                setForm((prev) => ({ ...prev, rememberPassword: checked }))
              }
            />
            <span>{t('webService.ssh.rememberPassword')}</span>
          </label>

          <div className="flex items-center gap-2">
            {running ? (
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="h-8"
                onClick={() => void handleCancel()}
                disabled={cancelling}
              >
                <X className="mr-1 h-3.5 w-3.5" />
                {cancelling
                  ? t('webService.ssh.cancelling')
                  : t('webService.ssh.cancel')}
              </Button>
            ) : (
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="h-8"
                onClick={() => void handleTest()}
                disabled={testing}
              >
                {testing ? (
                  <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" />
                ) : null}
                {testing
                  ? t('webService.ssh.testing')
                  : t('webService.ssh.test')}
              </Button>
            )}
            <Button
              type="submit"
              size="sm"
              className="h-8"
              data-testid="ssh-connect-submit"
              disabled={running || testing}
            >
              {running ? (
                <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" />
              ) : (
                <Terminal className="mr-1 h-3.5 w-3.5" />
              )}
              {running
                ? t('webService.ssh.connecting')
                : t('webService.ssh.connect')}
            </Button>
          </div>
        </div>
      </form>

      {statusMessage ? (
        <div
          role="status"
          data-testid="ssh-status-banner"
          className={cn(
            'rounded-md border px-3 py-2 text-xs',
            statusMessage.tone === 'ok'
              ? 'border-success/30 bg-success/10 text-success'
              : 'border-destructive/30 bg-destructive/10 text-destructive'
          )}
        >
          {statusMessage.text}
        </div>
      ) : null}

      {job ? (
        <div
          data-testid="ssh-provision-progress"
          className="flex flex-col gap-2.5 rounded-lg border border-border bg-muted/30 p-3"
        >
          <div className="flex items-center justify-between gap-2 text-xs">
            <span className="font-medium text-foreground">
              {t(`webService.ssh.stage.${activeStepId}`)}
            </span>
            <div className="flex items-center gap-3 font-mono text-muted-foreground tabular-nums">
              <span>
                {t('webService.ssh.elapsed', {
                  time: formatElapsed(elapsedMs),
                })}
              </span>
              <span>{t('webService.ssh.progress', { percent: progress })}</span>
            </div>
          </div>

          <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
            <div
              className={cn(
                'h-full rounded-full transition-all duration-200',
                job.status === 'failed'
                  ? 'bg-destructive'
                  : job.status === 'completed'
                    ? 'bg-success'
                    : 'bg-primary'
              )}
              style={{ width: `${progress}%` }}
            />
          </div>

          <div className="flex flex-wrap gap-1.5">
            {SSH_STEP_IDS.map((stepId) => {
              const state = jobStepState(job, stepId);
              return (
                <span
                  key={stepId}
                  className={cn(
                    'inline-flex items-center gap-1 rounded px-2 py-0.5 text-[11px] font-medium',
                    state === 'done' || state === 'skipped'
                      ? 'bg-success/15 text-success'
                      : state === 'running'
                        ? 'bg-primary/15 text-primary'
                        : state === 'failed'
                          ? 'bg-destructive/15 text-destructive'
                          : 'bg-muted text-muted-foreground'
                  )}
                >
                  {state === 'done' || state === 'skipped' ? (
                    <Check className="h-3 w-3" />
                  ) : state === 'running' ? (
                    <Loader2 className="h-3 w-3 animate-spin" />
                  ) : null}
                  {t(`webService.ssh.step.${stepId}`)}
                </span>
              );
            })}
          </div>

          {job.log.length > 0 ? (
            <pre
              ref={logViewportRef}
              aria-label={t('webService.ssh.logs')}
              className="max-h-36 overflow-y-auto rounded-md border border-border/70 bg-background/80 p-2 font-mono text-[11px] leading-relaxed text-muted-foreground"
            >
              {job.log.map((entry, idx) => (
                <div
                  key={`${entry.t}-${idx}`}
                  className={cn(
                    entry.stream === 'stderr' && 'text-destructive'
                  )}
                >
                  {entry.text}
                </div>
              ))}
            </pre>
          ) : null}
        </div>
      ) : null}

      {history.length > 0 ? (
        <div className="flex flex-col gap-2">
          <div className="text-xs font-medium text-muted-foreground">
            {t('webService.ssh.history')}
          </div>
          <div className="divide-y divide-border/60 overflow-hidden rounded-lg border border-border bg-background/50">
            {history.map((entry, index) => {
              const isEditing = editingIndex === index;
              return (
                <div
                  key={`${entry.user}@${entry.host}:${entry.port}:${entry.jump}:${index}`}
                  className="flex flex-col"
                >
                  <div className="flex min-h-10 items-center justify-between gap-2 px-3 py-2">
                    <button
                      type="button"
                      onClick={() => applyHistoryToForm(entry)}
                      className="flex min-w-0 flex-1 flex-col text-left"
                    >
                      <span className="truncate text-xs font-medium text-foreground">
                        {historyTitle(entry)}
                      </span>
                      <span className="truncate font-mono text-[11px] text-muted-foreground">
                        {historyIdentity(entry)}
                        {entry.at ? ` · ${formatHistoryWhen(entry.at)}` : ''}
                      </span>
                    </button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      className="h-7 px-2 text-xs"
                      aria-expanded={isEditing}
                      onClick={() => toggleHistoryEdit(index)}
                    >
                      {isEditing
                        ? t('webService.ssh.historyClose')
                        : t('webService.ssh.historyEdit')}
                      <ChevronDown
                        className={cn(
                          'ml-1 h-3.5 w-3.5 transition-transform duration-150',
                          isEditing && 'rotate-180'
                        )}
                      />
                    </Button>
                  </div>

                  {isEditing ? (
                    <div className="flex flex-col gap-2.5 border-t border-border/60 bg-muted/20 px-3 py-2.5">
                      <div className="grid grid-cols-1 gap-2 sm:grid-cols-12">
                        <div className="sm:col-span-5">
                          <Label className="text-xs">
                            {t('webService.ssh.name')}
                          </Label>
                          <TextInput
                            label={t('webService.ssh.name')}
                            isLabelHidden
                            value={historyDraft.name}
                            onChange={(value) =>
                              setHistoryDraft((prev) => ({
                                ...prev,
                                name: value,
                              }))
                            }
                            width="100%"
                            className="mt-1"
                          />
                        </div>
                        <div className="sm:col-span-5">
                          <Label className="text-xs">
                            {t('webService.ssh.host')}
                          </Label>
                          <TextInput
                            label={t('webService.ssh.host')}
                            isLabelHidden
                            value={historyDraft.host}
                            onChange={(value) =>
                              setHistoryDraft((prev) => ({
                                ...prev,
                                host: value,
                              }))
                            }
                            width="100%"
                            className="mt-1 [&_input]:font-mono"
                          />
                        </div>
                        <div className="sm:col-span-2">
                          <Label className="text-xs">
                            {t('webService.ssh.port')}
                          </Label>
                          <TextInput
                            label={t('webService.ssh.port')}
                            isLabelHidden
                            value={historyDraft.port}
                            onChange={(value) =>
                              setHistoryDraft((prev) => ({
                                ...prev,
                                port: value,
                              }))
                            }
                            width="100%"
                            className="mt-1 [&_input]:font-mono"
                          />
                        </div>
                      </div>

                      <div className="grid grid-cols-1 gap-2 sm:grid-cols-12">
                        <div className="sm:col-span-4">
                          <Label className="text-xs">
                            {t('webService.ssh.user')}
                          </Label>
                          <TextInput
                            label={t('webService.ssh.user')}
                            isLabelHidden
                            value={historyDraft.user}
                            onChange={(value) =>
                              setHistoryDraft((prev) => ({
                                ...prev,
                                user: value,
                              }))
                            }
                            width="100%"
                            className="mt-1 [&_input]:font-mono"
                          />
                        </div>
                        <div className="sm:col-span-4">
                          <Label className="text-xs">
                            {t('webService.ssh.password')}
                          </Label>
                          <div className="relative mt-1">
                            <TextInput
                              label={t('webService.ssh.password')}
                              isLabelHidden
                              type={historyShowPassword ? 'text' : 'password'}
                              value={historyDraft.password}
                              onChange={(value) =>
                                setHistoryDraft((prev) => ({
                                  ...prev,
                                  password: value,
                                }))
                              }
                              width="100%"
                              className="[&_input]:pr-8"
                            />
                            <button
                              type="button"
                              aria-label={
                                historyShowPassword
                                  ? t('webService.ssh.hidePassword')
                                  : t('webService.ssh.showPassword')
                              }
                              onClick={() =>
                                setHistoryShowPassword((prev) => !prev)
                              }
                              className="absolute right-2 top-1/2 -translate-y-1/2 text-muted-foreground hover:text-foreground"
                            >
                              {historyShowPassword ? (
                                <EyeOff className="h-3.5 w-3.5" />
                              ) : (
                                <Eye className="h-3.5 w-3.5" />
                              )}
                            </button>
                          </div>
                        </div>
                        <div className="sm:col-span-4">
                          <Label className="text-xs">
                            {t('webService.ssh.jump')}
                          </Label>
                          <TextInput
                            label={t('webService.ssh.jump')}
                            isLabelHidden
                            value={historyDraft.jump}
                            onChange={(value) =>
                              setHistoryDraft((prev) => ({
                                ...prev,
                                jump: value,
                              }))
                            }
                            width="100%"
                            className="mt-1 [&_input]:font-mono"
                          />
                        </div>
                      </div>

                      <div className="flex justify-end gap-2 pt-1">
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          className="h-7 px-2.5 text-xs"
                          disabled={historyBusy !== null}
                          onClick={() => void handleHistoryTest()}
                        >
                          {historyBusy === 'test'
                            ? t('webService.ssh.testing')
                            : t('webService.ssh.test')}
                        </Button>
                        <Button
                          type="button"
                          size="sm"
                          className="h-7 px-2.5 text-xs"
                          disabled={historyBusy !== null}
                          onClick={() => void handleHistorySave(index)}
                        >
                          {historyBusy === 'save'
                            ? t('webService.ssh.saving')
                            : t('webService.ssh.save')}
                        </Button>
                      </div>
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>
        </div>
      ) : null}
    </div>
  );
}
