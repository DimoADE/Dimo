import { useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertTriangle, Check, Send, X } from 'lucide-react';
import type { BotItemRecord, JsonValue } from 'shared/types';
import { Button } from '@/components/ui/button';
import { Textarea } from '@/components/ui/textarea';
import { useResolveNeedsYouMutation } from '../api';

export interface NeedsYouResolutionCardProps {
  item: BotItemRecord;
  onResolved?: (updated: BotItemRecord) => void;
}

interface ParsedNeedsYouPayload {
  question: string | null;
  options: string[];
  kind: 'approval' | 'question';
}

function parseNeedsYouPayload(
  payload: JsonValue | null
): ParsedNeedsYouPayload {
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
    return { question: null, options: [], kind: 'approval' };
  }
  const record = payload as Record<string, JsonValue | undefined>;
  const question =
    typeof record.question === 'string' && record.question.trim()
      ? record.question.trim()
      : null;
  const rawOptions = Array.isArray(record.options) ? record.options : [];
  const options = rawOptions.filter(
    (entry): entry is string => typeof entry === 'string' && entry.trim() !== ''
  );
  const kind =
    record.kind === 'question' || question !== null ? 'question' : 'approval';
  return { question, options, kind };
}

export function NeedsYouResolutionCard({
  item,
  onResolved,
}: NeedsYouResolutionCardProps) {
  const { t } = useTranslation('bots');
  const parsed = parseNeedsYouPayload(item.needsYouPayload);
  const [selectedOption, setSelectedOption] = useState<string>(
    parsed.options[0] ?? ''
  );
  const [note, setNote] = useState('');
  const [errorText, setErrorText] = useState<string | null>(null);

  const resolveMutation = useResolveNeedsYouMutation(item.botId);

  const submitDecision = async (decision: string) => {
    setErrorText(null);
    const trimmedNote = note.trim();
    const responsePayload: JsonValue | null = selectedOption
      ? { selectedOption, note: trimmedNote || null }
      : trimmedNote
        ? { answer: trimmedNote }
        : null;

    try {
      const updated = await resolveMutation.mutateAsync({
        itemId: item.id,
        expectedVersion: item.version,
        decision,
        note: trimmedNote || null,
        responsePayload,
      });
      setNote('');
      onResolved?.(updated);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('items.needsYou.error')
      );
    }
  };

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    const decision =
      parsed.kind === 'question'
        ? selectedOption || 'answered'
        : 'approve';
    void submitDecision(decision);
  };

  return (
    <form
      onSubmit={handleSubmit}
      className="settings-surface rounded-lg border border-[var(--border-subtle)] p-3 space-y-2.5"
      aria-label={t('items.needsYou.resolveAria', { title: item.title })}
    >
      <div className="flex items-start gap-2">
        <AlertTriangle
          className="h-4 w-4 shrink-0 mt-0.5 text-[var(--status-warning-text)]"
          aria-hidden="true"
        />
        <div className="min-w-0 flex-1 space-y-1">
          <div className="text-xs font-medium text-[var(--status-warning-text)]">
            {t('items.needsYou.title')}
          </div>
          {item.needsYouReason && (
            <p className="text-sm text-foreground">{item.needsYouReason}</p>
          )}
          {parsed.question && parsed.question !== item.needsYouReason && (
            <p className="text-xs text-muted-foreground">{parsed.question}</p>
          )}
        </div>
      </div>

      {parsed.options.length > 0 && (
        <div
          className="flex flex-wrap gap-1.5"
          role="radiogroup"
          aria-label={t('items.needsYou.optionsAria')}
        >
          {parsed.options.map((option) => {
            const active = selectedOption === option;
            return (
              <button
                key={option}
                type="button"
                role="radio"
                aria-checked={active}
                onClick={() => setSelectedOption(option)}
                className={
                  active
                    ? 'h-7 px-2.5 rounded-md text-xs font-medium bg-primary text-[var(--primary-control-foreground)]'
                    : 'raised-control h-7 px-2.5 rounded-md text-xs font-medium text-foreground'
                }
              >
                {option}
              </button>
            );
          })}
        </div>
      )}

      <Textarea
        value={note}
        onChange={(event) => setNote(event.target.value)}
        placeholder={
          parsed.kind === 'question'
            ? t('items.needsYou.replyPlaceholder')
            : t('items.needsYou.approvalPlaceholder')
        }
        rows={2}
        className="min-h-[56px] text-xs"
        aria-label={t('items.needsYou.noteAria')}
      />

      {errorText && (
        <p className="text-xs text-[var(--status-danger-text)]" role="alert">
          {errorText}
        </p>
      )}

      <div className="flex flex-wrap items-center justify-end gap-2">
        {parsed.kind === 'approval' ? (
          <>
            <Button
              type="button"
              variant="destructive"
              size="sm"
              disabled={resolveMutation.isPending}
              onClick={() => void submitDecision('reject')}
            >
              <X className="h-3.5 w-3.5" aria-hidden="true" />
              {t('items.needsYou.reject')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={resolveMutation.isPending}
            >
              <Check className="h-3.5 w-3.5" aria-hidden="true" />
              {t('items.needsYou.approve')}
            </Button>
          </>
        ) : (
          <Button
            type="submit"
            variant="primary"
            size="sm"
            disabled={
              resolveMutation.isPending ||
              (!selectedOption && note.trim().length === 0)
            }
          >
            <Send className="h-3.5 w-3.5" aria-hidden="true" />
            {t('items.needsYou.submitReply')}
          </Button>
        )}
      </div>
    </form>
  );
}
