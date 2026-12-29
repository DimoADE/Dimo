import {
  Check,
  Eye,
  EyeOff,
  FileKey2,
  KeyRound,
  Lock,
  ShieldCheck,
  X,
} from 'lucide-react';
import { type FormEvent, useEffect, useId, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  declineSecretRequest,
  listPendingSecretRequests,
  submitSecretRequest,
  type DeliveredSecretField,
  type PendingSecretRequest,
  type SecretDeliveryMode,
  type SecretFieldSpec,
  type SecretRequestSpec,
  type SecretResolutionSummary,
} from '@/lib/api/secrets';
import { cn } from '@/lib/utils';
import type { ToolResultBlock, ToolUseBlock } from '../messageTurnBlocks';

const REQUEST_SECRET_TOOL_NAME = /^(?:.*(?:__|\/|:|\.))?request_secret$/i;
const PENDING_POLL_MS = 2_000;

export function isRequestSecretToolName(toolName: string): boolean {
  const trimmed = toolName.trim();
  if (!trimmed) return false;
  return REQUEST_SECRET_TOOL_NAME.test(trimmed);
}

export function isRequestSecretTool(
  use: ToolUseBlock | null | undefined
): boolean {
  if (!use) return false;
  return isRequestSecretToolName(use.tool_name);
}

function parseJsonObject(
  raw: string | null | undefined
): Record<string, unknown> | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed.startsWith('{')) return null;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (
      typeof parsed === 'object' &&
      parsed !== null &&
      !Array.isArray(parsed)
    ) {
      return parsed as Record<string, unknown>;
    }
    return null;
  } catch {
    return null;
  }
}

function parseDeliveryMode(value: unknown): SecretDeliveryMode {
  return value === 'file' ? 'file' : 'secret_ref';
}

function parseSpecFromToolUse(
  use: ToolUseBlock | null | undefined
): SecretRequestSpec | null {
  const obj = parseJsonObject(use?.input_preview);
  if (!obj) return null;
  const title =
    typeof obj.title === 'string' && obj.title.trim() ? obj.title.trim() : '';
  const reason =
    typeof obj.reason === 'string' && obj.reason.trim()
      ? obj.reason.trim()
      : null;
  const rawFields = Array.isArray(obj.fields) ? obj.fields : [];
  const fields: SecretFieldSpec[] = [];
  for (const raw of rawFields) {
    if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) continue;
    const rec = raw as Record<string, unknown>;
    const id = typeof rec.id === 'string' ? rec.id.trim() : '';
    const label = typeof rec.label === 'string' ? rec.label.trim() : '';
    if (!id || !label) continue;
    fields.push({
      id,
      label,
      description:
        typeof rec.description === 'string' && rec.description.trim()
          ? rec.description.trim()
          : null,
      required: typeof rec.required === 'boolean' ? rec.required : true,
      placeholder:
        typeof rec.placeholder === 'string' && rec.placeholder.trim()
          ? rec.placeholder.trim()
          : null,
      delivery: parseDeliveryMode(rec.delivery),
    });
  }
  if (!title && fields.length === 0) return null;
  return {
    title,
    reason,
    fields,
  };
}

type HistoricalResolution =
  | { kind: 'submitted'; fields: DeliveredSecretField[] }
  | { kind: 'declined' }
  | { kind: 'expired' }
  | null;

function parseDeliveredFields(raw: unknown): DeliveredSecretField[] | null {
  if (!Array.isArray(raw)) return null;
  const parsed: DeliveredSecretField[] = [];
  for (const item of raw) {
    if (typeof item !== 'object' || item === null || Array.isArray(item))
      continue;
    const rec = item as Record<string, unknown>;
    const fieldId =
      typeof rec.field_id === 'string' && rec.field_id.trim()
        ? rec.field_id.trim()
        : '';
    if (!fieldId) continue;
    if (rec.delivery === 'secret_ref') {
      parsed.push({
        delivery: 'secret_ref',
        field_id: fieldId,
        secret_ref: typeof rec.secret_ref === 'string' ? rec.secret_ref : '',
        expires_at: typeof rec.expires_at === 'string' ? rec.expires_at : '',
      });
    } else if (rec.delivery === 'file') {
      parsed.push({
        delivery: 'file',
        field_id: fieldId,
        file_path: typeof rec.file_path === 'string' ? rec.file_path : '',
        trailing_newline: Boolean(rec.trailing_newline),
        expires_at: typeof rec.expires_at === 'string' ? rec.expires_at : '',
      });
    } else if (rec.delivery === 'omitted') {
      parsed.push({
        delivery: 'omitted',
        field_id: fieldId,
      });
    }
  }
  return parsed;
}

function parseHistoricalResult(
  result: ToolResultBlock | null | undefined
): HistoricalResolution {
  if (!result) return null;
  const obj = parseJsonObject(result.output_preview);
  if (obj) {
    const status =
      typeof obj.status === 'string' ? obj.status.toLowerCase() : '';
    if (status === 'declined' || obj.declined === true) {
      return { kind: 'declined' };
    }
    if (status === 'expired' || obj.expired === true) {
      return { kind: 'expired' };
    }
    const fields = parseDeliveredFields(obj.fields);
    if (fields) {
      return { kind: 'submitted', fields };
    }
  }
  const lower = (result.output_preview ?? '').toLowerCase();
  if (lower.includes('declined')) {
    return { kind: 'declined' };
  }
  if (lower.includes('expired')) {
    return { kind: 'expired' };
  }
  if (result.is_error) {
    return { kind: 'declined' };
  }
  return { kind: 'submitted', fields: [] };
}

function matchPendingRequest(
  pending: PendingSecretRequest[],
  spec: SecretRequestSpec | null
): PendingSecretRequest | null {
  if (pending.length === 0) return null;
  if (!spec) return pending[0] ?? null;
  const expectedIds = spec.fields.map((field) => field.id).join(',');
  const exact = pending.find(
    (item) =>
      item.spec.title === spec.title &&
      item.spec.fields.map((field) => field.id).join(',') === expectedIds
  );
  if (exact) return exact;
  const byTitle = pending.find((item) => item.spec.title === spec.title);
  if (byTitle) return byTitle;
  return pending.length === 1 ? (pending[0] ?? null) : null;
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export interface SecretRequestCardProps {
  use?: ToolUseBlock | null;
  result?: ToolResultBlock | null;
  conversationId?: string | null;
  pendingRequest?: PendingSecretRequest | null;
  onResolved?: (summary: SecretResolutionSummary) => void;
  onDeclined?: () => void;
}

export function SecretRequestCard({
  use = null,
  result = null,
  conversationId = null,
  pendingRequest = null,
  onResolved,
  onDeclined,
}: SecretRequestCardProps) {
  const { t } = useTranslation('conversation');
  const formId = useId();
  const parsedToolSpec = useMemo(() => parseSpecFromToolUse(use), [use]);
  const historical = useMemo(() => parseHistoricalResult(result), [result]);

  const [fetchedPending, setFetchedPending] =
    useState<PendingSecretRequest | null>(null);
  const [values, setValues] = useState<Record<string, string>>({});
  const [revealed, setRevealed] = useState<Record<string, boolean>>({});
  const [submitting, setSubmitting] = useState(false);
  const [declining, setDeclining] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [submittedSummary, setSubmittedSummary] =
    useState<SecretResolutionSummary | null>(null);
  const [declinedLocally, setDeclinedLocally] = useState(false);

  const isResolved =
    submittedSummary !== null || declinedLocally || historical !== null;
  const shouldFetchPending =
    !pendingRequest && !isResolved && Boolean(conversationId);

  useEffect(() => {
    if (!shouldFetchPending || !conversationId) {
      return undefined;
    }
    let active = true;
    const poll = async () => {
      try {
        const list = await listPendingSecretRequests(conversationId);
        if (!active) return;
        setFetchedPending(matchPendingRequest(list, parsedToolSpec));
      } catch {
        // Keep current state quietly; retry on next poll tick.
      }
    };
    void poll();
    const timer = window.setInterval(() => {
      void poll();
    }, PENDING_POLL_MS);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [conversationId, parsedToolSpec, shouldFetchPending]);

  const activePending = pendingRequest ?? fetchedPending;
  const spec = activePending?.spec ?? parsedToolSpec;
  const title = spec?.title || t('secretRequest.title');
  const fields = useMemo(() => spec?.fields ?? [], [spec]);

  const fieldLabelById = useMemo(() => {
    const map = new Map<string, string>();
    for (const field of fields) {
      map.set(field.id, field.label);
    }
    return map;
  }, [fields]);

  const resolvedDeliveredFields: DeliveredSecretField[] | null =
    submittedSummary?.fields ??
    (historical?.kind === 'submitted' ? historical.fields : null);
  const isDeclined = declinedLocally || historical?.kind === 'declined';
  const isExpired =
    !isDeclined && !resolvedDeliveredFields && historical?.kind === 'expired';
  const status: 'pending' | 'submitted' | 'declined' | 'expired' =
    resolvedDeliveredFields !== null
      ? 'submitted'
      : isDeclined
        ? 'declined'
        : isExpired
          ? 'expired'
          : 'pending';

  const hasMissingRequired = fields.some(
    (field) => field.required && (values[field.id] ?? '').length === 0
  );
  const busy = submitting || declining;

  if (!spec && status === 'pending') {
    return null;
  }

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!activePending || busy || hasMissingRequired) {
      return;
    }
    const payload: Record<string, string> = {};
    for (const field of fields) {
      const rawValue = values[field.id];
      if (typeof rawValue === 'string' && rawValue.length > 0) {
        payload[field.id] = rawValue;
      }
    }
    setError(null);
    setSubmitting(true);
    setValues({});
    setRevealed({});
    try {
      const summary = await submitSecretRequest(
        activePending.request_id,
        payload
      );
      setSubmittedSummary(summary);
      setFetchedPending(null);
      onResolved?.(summary);
    } catch (cause) {
      setError(
        t('secretRequest.submitFailed', { message: errorMessage(cause) })
      );
    } finally {
      setSubmitting(false);
    }
  };

  const handleDecline = async () => {
    if (!activePending || busy) {
      return;
    }
    setError(null);
    setDeclining(true);
    setValues({});
    setRevealed({});
    try {
      await declineSecretRequest(activePending.request_id);
      setDeclinedLocally(true);
      setFetchedPending(null);
      onDeclined?.();
    } catch (cause) {
      setError(
        t('secretRequest.declineFailed', { message: errorMessage(cause) })
      );
    } finally {
      setDeclining(false);
    }
  };

  return (
    <div
      role="group"
      aria-label={title}
      data-testid="secret-request-card"
      data-status={status}
      className="ask-question-tool-card rounded-lg border border-border bg-card text-sm text-card-foreground"
    >
      <div className="ask-question-tool-header">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <Lock
            className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <span
            data-testid="secret-request-title"
            title={title}
            className="ask-question-tool-title min-w-0 flex-1 truncate font-medium text-foreground"
          >
            {title}
          </span>
        </div>
        <div className="ask-question-tool-badges">
          {status === 'submitted' ? (
            <span
              data-testid="secret-request-status"
              className="ask-question-status-pill is-answered"
            >
              <span className="ask-question-status-dot" aria-hidden="true">
                <Check className="h-2.5 w-2.5" strokeWidth={3} />
              </span>
              <span>{t('secretRequest.status.submitted')}</span>
            </span>
          ) : status === 'declined' ? (
            <span
              data-testid="secret-request-status"
              className="ask-question-status-pill is-declined"
            >
              <X className="h-2.5 w-2.5" strokeWidth={2.5} aria-hidden="true" />
              <span>{t('secretRequest.status.declined')}</span>
            </span>
          ) : status === 'expired' ? (
            <span
              data-testid="secret-request-status"
              className="ask-question-status-pill is-declined"
            >
              <span>{t('secretRequest.status.expired')}</span>
            </span>
          ) : null}
        </div>
      </div>

      {status === 'submitted' ? (
        <div
          data-testid="secret-request-summary"
          className="space-y-1.5 border-t border-border px-3 py-2.5"
        >
          {resolvedDeliveredFields && resolvedDeliveredFields.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {resolvedDeliveredFields.map((delivered) => (
                <span
                  key={delivered.field_id}
                  data-testid={`secret-delivery-badge-${delivered.field_id}`}
                  data-delivery={delivered.delivery}
                  className={cn(
                    'inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-xs',
                    delivered.delivery === 'omitted'
                      ? 'border-border bg-muted/40 text-muted-foreground'
                      : 'border-border bg-[var(--surface-control)] text-foreground'
                  )}
                >
                  {delivered.delivery === 'file' ? (
                    <FileKey2
                      className="h-3 w-3 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  ) : (
                    <KeyRound
                      className="h-3 w-3 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  )}
                  <span className="font-medium">
                    {fieldLabelById.get(delivered.field_id) ??
                      delivered.field_id}
                  </span>
                  <span className="rounded bg-background/80 px-1 py-0.2 font-mono text-[10px] text-muted-foreground">
                    {t(`secretRequest.delivery.${delivered.delivery}`)}
                  </span>
                </span>
              ))}
            </div>
          ) : null}
        </div>
      ) : status === 'declined' || status === 'expired' ? null : (
        <form
          onSubmit={(event) => void handleSubmit(event)}
          className="space-y-3 border-t border-border px-3 py-3"
        >
          {spec?.reason ? (
            <p className="text-xs leading-relaxed text-muted-foreground">
              {spec.reason}
            </p>
          ) : null}

          <div className="flex items-center gap-1.5 rounded-md bg-[var(--surface-control)] px-2.5 py-1.5 text-xs text-muted-foreground">
            <ShieldCheck
              className="h-3.5 w-3.5 shrink-0 text-[hsl(var(--success))]"
              aria-hidden="true"
            />
            <span>{t('secretRequest.securityNotice')}</span>
          </div>

          <div className="space-y-2.5">
            {fields.map((field) => {
              const inputId = `${formId}-${field.id}`;
              const isRevealed = Boolean(revealed[field.id]);
              return (
                <div key={field.id} className="space-y-1">
                  <div className="flex items-center justify-between gap-2">
                    <label
                      htmlFor={inputId}
                      className="flex min-w-0 items-center gap-1.5 text-xs font-medium text-foreground"
                    >
                      <span className="truncate">{field.label}</span>
                      {field.required ? (
                        <span
                          aria-label={t('secretRequest.required')}
                          className="text-destructive"
                        >
                          *
                        </span>
                      ) : (
                        <span className="rounded-full border border-border px-1.5 py-0.2 text-[10px] font-normal text-muted-foreground">
                          {t('secretRequest.optional')}
                        </span>
                      )}
                    </label>
                    <span
                      data-testid={`secret-field-delivery-${field.id}`}
                      className="inline-flex shrink-0 items-center gap-1 rounded-full border border-border bg-[var(--surface-control)] px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground"
                    >
                      {field.delivery === 'file' ? (
                        <FileKey2 className="h-2.5 w-2.5" aria-hidden="true" />
                      ) : (
                        <KeyRound className="h-2.5 w-2.5" aria-hidden="true" />
                      )}
                      {t(`secretRequest.delivery.${field.delivery}`)}
                    </span>
                  </div>
                  {field.description ? (
                    <p className="text-[11px] text-muted-foreground">
                      {field.description}
                    </p>
                  ) : null}
                  <div className="flex h-8 items-center rounded-md border border-border bg-[var(--surface-raised-control)] px-2.5 focus-within:ring-2 focus-within:ring-[var(--focus-ring)]">
                    <input
                      id={inputId}
                      name={field.id}
                      type={isRevealed ? 'text' : 'password'}
                      autoComplete="off"
                      spellCheck={false}
                      disabled={busy || !activePending}
                      placeholder={field.placeholder ?? undefined}
                      value={values[field.id] ?? ''}
                      onChange={(event) => {
                        const nextValue = event.target.value;
                        setValues((current) => ({
                          ...current,
                          [field.id]: nextValue,
                        }));
                      }}
                      className="h-full min-w-0 flex-1 border-0 bg-transparent text-xs text-foreground shadow-none outline-none placeholder:text-muted-foreground/60"
                    />
                    <button
                      type="button"
                      disabled={busy || !activePending}
                      aria-label={
                        isRevealed
                          ? t('secretRequest.hideValue', { label: field.label })
                          : t('secretRequest.showValue', { label: field.label })
                      }
                      onClick={() =>
                        setRevealed((current) => ({
                          ...current,
                          [field.id]: !current[field.id],
                        }))
                      }
                      className="ml-1.5 inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:text-foreground disabled:opacity-50"
                    >
                      {isRevealed ? (
                        <EyeOff className="h-3.5 w-3.5" aria-hidden="true" />
                      ) : (
                        <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                      )}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>

          {error ? (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          ) : null}

          {!activePending ? (
            <p className="text-xs text-muted-foreground">
              {t('secretRequest.waitingForRequest')}
            </p>
          ) : (
            <div className="flex items-center justify-end gap-2 pt-0.5">
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleDecline()}
                className="raised-control inline-flex h-8 items-center justify-center rounded-md px-3 text-xs font-medium text-foreground transition-colors disabled:opacity-50"
              >
                {declining
                  ? t('secretRequest.declining')
                  : t('secretRequest.decline')}
              </button>
              <button
                type="submit"
                disabled={busy || hasMissingRequired}
                className="inline-flex h-8 items-center justify-center rounded-md bg-primary px-3.5 text-xs font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:opacity-50"
              >
                {submitting
                  ? t('secretRequest.submitting')
                  : t('secretRequest.submit')}
              </button>
            </div>
          )}
        </form>
      )}
    </div>
  );
}
