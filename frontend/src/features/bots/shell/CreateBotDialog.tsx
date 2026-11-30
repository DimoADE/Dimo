import { useEffect, useState, type FormEvent } from 'react';
import { X } from 'lucide-react';
import type { BotRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { useBotTopologyQuery, useCreateBotMutation } from '../api';

export interface CreateBotDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreated?: (bot: BotRecord) => void;
}

function slugifyName(name: string): string {
  return name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 48);
}

export function CreateBotDialog({
  open,
  onOpenChange,
  onCreated,
}: CreateBotDialogProps) {
  const [name, setName] = useState('');
  const [slug, setSlug] = useState('');
  const [slugEdited, setSlugEdited] = useState(false);
  const [defaultAgentId, setDefaultAgentId] = useState('');
  const [defaultModel, setDefaultModel] = useState('');
  const [soulMarkdown, setSoulMarkdown] = useState('');
  const [errorText, setErrorText] = useState<string | null>(null);

  const topologyQuery = useBotTopologyQuery(open);
  const createMutation = useCreateBotMutation();

  const availableAgents = topologyQuery.data?.agents ?? [];

  useEffect(() => {
    if (!open) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        onOpenChange(false);
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [open, onOpenChange]);

  if (!open) {
    return null;
  }

  const resetForm = () => {
    setName('');
    setSlug('');
    setSlugEdited(false);
    setDefaultAgentId('');
    setDefaultModel('');
    setSoulMarkdown('');
    setErrorText(null);
  };

  const handleClose = () => {
    resetForm();
    onOpenChange(false);
  };

  const handleNameChange = (value: string) => {
    setName(value);
    if (!slugEdited) {
      setSlug(slugifyName(value));
    }
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName) {
      setErrorText('Bot name is required.');
      return;
    }

    setErrorText(null);
    try {
      const created = await createMutation.mutateAsync({
        name: trimmedName,
        slug: slug.trim() || null,
        defaultAgentId: defaultAgentId.trim() || null,
        defaultModel: defaultModel.trim() || null,
        soulMarkdown: soulMarkdown.trim() || null,
        memoryMarkdown: null,
      });
      resetForm();
      onCreated?.(created);
      onOpenChange(false);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : 'Failed to create bot.'
      );
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-[var(--surface-control-hover)] p-4"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) {
          handleClose();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="create-bot-dialog-title"
        className="dialog-surface w-full max-w-md rounded-lg border border-[var(--border-subtle)] text-popover-foreground"
      >
        <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-4 py-3">
          <h2
            id="create-bot-dialog-title"
            className="text-sm font-semibold text-foreground"
          >
            New Bot
          </h2>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            isIconOnly
            label="Close new bot dialog"
            onClick={handleClose}
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </Button>
        </div>

        <form onSubmit={(e) => void handleSubmit(e)} className="p-4 space-y-3">
          <div className="space-y-1">
            <Label htmlFor="bot-create-name" className="text-xs font-medium">
              Name
            </Label>
            <Input
              id="bot-create-name"
              value={name}
              onChange={(event) => handleNameChange(event.target.value)}
              placeholder="Release Coordinator"
              autoFocus
            />
          </div>

          <div className="space-y-1">
            <Label htmlFor="bot-create-slug" className="text-xs font-medium">
              Slug
            </Label>
            <Input
              id="bot-create-slug"
              value={slug}
              onChange={(event) => {
                setSlugEdited(true);
                setSlug(event.target.value);
              }}
              placeholder="release-coordinator"
              className="font-mono text-xs"
            />
          </div>

          <div className="grid grid-cols-2 gap-2.5">
            <div className="space-y-1">
              <Label htmlFor="bot-create-agent" className="text-xs font-medium">
                Default Agent
              </Label>
              {availableAgents.length > 0 ? (
                <select
                  id="bot-create-agent"
                  value={defaultAgentId}
                  onChange={(event) => setDefaultAgentId(event.target.value)}
                  className="raised-control h-8 w-full rounded-md px-2.5 text-xs text-foreground"
                >
                  <option value="">Host default</option>
                  {availableAgents.map((agent) => (
                    <option key={agent.agentId} value={agent.agentId}>
                      {agent.displayName}
                    </option>
                  ))}
                </select>
              ) : (
                <Input
                  id="bot-create-agent"
                  value={defaultAgentId}
                  onChange={(event) => setDefaultAgentId(event.target.value)}
                  placeholder="claude-code"
                />
              )}
            </div>

            <div className="space-y-1">
              <Label htmlFor="bot-create-model" className="text-xs font-medium">
                Default Model
              </Label>
              <Input
                id="bot-create-model"
                value={defaultModel}
                onChange={(event) => setDefaultModel(event.target.value)}
                placeholder="sonnet-4"
                className="font-mono text-xs"
              />
            </div>
          </div>

          <div className="space-y-1">
            <Label htmlFor="bot-create-soul" className="text-xs font-medium">
              Initial SOUL.md (optional)
            </Label>
            <Textarea
              id="bot-create-soul"
              value={soulMarkdown}
              onChange={(event) => setSoulMarkdown(event.target.value)}
              placeholder="Define persona, scope boundaries, and hard constraints..."
              rows={3}
              className="text-xs"
            />
          </div>

          {errorText && (
            <p className="text-xs text-[var(--status-danger-text)]" role="alert">
              {errorText}
            </p>
          )}

          <div className="flex items-center justify-end gap-2 pt-1">
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={handleClose}
            >
              Cancel
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={createMutation.isPending}
            >
              Create Bot
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}
