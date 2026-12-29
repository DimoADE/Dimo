import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';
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
import { normalizeRelativePath } from './homeFileMeta';
import { useSaveBotHomeFile } from './useBotHomeFiles';

export interface NewHomeFileDialogProps {
  botId: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreated?: (relativePath: string) => void;
  onSaveFile?: (input: {
    relativePath: string;
    content: string;
  }) => Promise<{ relativePath: string }>;
  isSaving?: boolean;
}

type FileTemplate = 'topic' | 'skill' | 'custom';

const TEMPLATE_DEFAULTS: Record<
  FileTemplate,
  { path: string; content: string }
> = {
  topic: {
    path: 'memory/topics/new-topic.md',
    content: '# Topic\n\n',
  },
  skill: {
    path: 'skills/new-skill.md',
    content: '# Skill\n\n',
  },
  custom: {
    path: '',
    content: '',
  },
};

export function NewHomeFileDialog({
  botId,
  open,
  onOpenChange,
  onCreated,
  onSaveFile,
  isSaving = false,
}: NewHomeFileDialogProps) {
  const { t } = useTranslation('bots');
  const [template, setTemplate] = useState<FileTemplate>('topic');
  const [relativePath, setRelativePath] = useState(
    TEMPLATE_DEFAULTS.topic.path
  );
  const [content, setContent] = useState(TEMPLATE_DEFAULTS.topic.content);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [submittingCustom, setSubmittingCustom] = useState(false);

  const saveMutation = useSaveBotHomeFile(botId);
  const pending = saveMutation.isPending || isSaving || submittingCustom;

  const templateOptions = useMemo<AstryxSelectOption[]>(
    () => [
      { value: 'topic', label: t('homeFiles.newFileDialog.templateTopic') },
      { value: 'skill', label: t('homeFiles.newFileDialog.templateSkill') },
      { value: 'custom', label: t('homeFiles.newFileDialog.templateCustom') },
    ],
    [t]
  );

  useEffect(() => {
    if (open) {
      setTemplate('topic');
      setRelativePath(TEMPLATE_DEFAULTS.topic.path);
      setContent(TEMPLATE_DEFAULTS.topic.content);
      setErrorText(null);
      setSubmittingCustom(false);
    }
  }, [botId, open]);

  const handleTemplateChange = (next: FileTemplate) => {
    setTemplate(next);
    setRelativePath(TEMPLATE_DEFAULTS[next].path);
    setContent(TEMPLATE_DEFAULTS[next].content);
    setErrorText(null);
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    const normalized = normalizeRelativePath(relativePath.trim());
    if (!normalized) {
      setErrorText(t('homeFiles.newFileDialog.errorRequired'));
      return;
    }
    if (normalized.split('/').some((segment) => segment === '..')) {
      setErrorText(t('homeFiles.newFileDialog.errorInvalidPath'));
      return;
    }

    setErrorText(null);
    if (onSaveFile) {
      setSubmittingCustom(true);
    }
    try {
      const saved = onSaveFile
        ? await onSaveFile({ relativePath: normalized, content })
        : await saveMutation.mutateAsync({
            relativePath: normalized,
            content,
          });
      onCreated?.(saved.relativePath);
      onOpenChange(false);
    } catch (error) {
      setErrorText(
        error instanceof Error
          ? error.message
          : t('homeFiles.newFileDialog.errorFallback')
      );
    } finally {
      setSubmittingCustom(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{t('homeFiles.newFileDialog.title')}</DialogTitle>
          <DialogDescription>
            {t('homeFiles.newFileDialog.description')}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-3">
          <div className="space-y-1">
            <Label htmlFor="home-file-template" className="text-xs font-medium">
              {t('homeFiles.newFileDialog.templateLabel')}
            </Label>
            <AstryxSelect
              id="home-file-template"
              ariaLabel={t('homeFiles.newFileDialog.templateLabel')}
              value={template}
              options={templateOptions}
              onChange={(next) => handleTemplateChange(next as FileTemplate)}
            />
          </div>

          <div className="space-y-1">
            <Label htmlFor="home-file-path" className="text-xs font-medium">
              {t('homeFiles.newFileDialog.pathLabel')}
            </Label>
            <Input
              id="home-file-path"
              value={relativePath}
              onChange={(event) => setRelativePath(event.target.value)}
              placeholder={t('homeFiles.newFileDialog.pathPlaceholder')}
              className="font-mono text-xs"
              autoFocus
            />
          </div>

          <div className="space-y-1">
            <Label htmlFor="home-file-content" className="text-xs font-medium">
              {t('homeFiles.newFileDialog.contentLabel')}
            </Label>
            <Textarea
              id="home-file-content"
              value={content}
              onChange={(event) => setContent(event.target.value)}
              placeholder={t('homeFiles.newFileDialog.contentPlaceholder')}
              rows={5}
              className="font-mono text-xs"
            />
          </div>

          {errorText && (
            <p
              className="text-xs text-[var(--status-danger-text)]"
              role="alert"
            >
              {errorText}
            </p>
          )}

          <DialogFooter>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => onOpenChange(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={pending}
            >
              {pending
                ? t('homeFiles.newFileDialog.submitting')
                : t('homeFiles.newFileDialog.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
