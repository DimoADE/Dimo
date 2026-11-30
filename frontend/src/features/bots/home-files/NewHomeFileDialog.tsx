import { useEffect, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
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
}

type FileTemplate = 'topic' | 'skill' | 'custom';

const TEMPLATE_DEFAULTS: Record<FileTemplate, { path: string; content: string }> = {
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
}: NewHomeFileDialogProps) {
  const { t } = useTranslation('bots');
  const [template, setTemplate] = useState<FileTemplate>('topic');
  const [relativePath, setRelativePath] = useState(
    TEMPLATE_DEFAULTS.topic.path
  );
  const [content, setContent] = useState(TEMPLATE_DEFAULTS.topic.content);
  const [errorText, setErrorText] = useState<string | null>(null);

  const saveMutation = useSaveBotHomeFile(botId);

  useEffect(() => {
    if (open) {
      setTemplate('topic');
      setRelativePath(TEMPLATE_DEFAULTS.topic.path);
      setContent(TEMPLATE_DEFAULTS.topic.content);
      setErrorText(null);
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
    try {
      const saved = await saveMutation.mutateAsync({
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
            <Label
              htmlFor="home-file-template"
              className="text-xs font-medium"
            >
              {t('homeFiles.newFileDialog.templateLabel')}
            </Label>
            <select
              id="home-file-template"
              value={template}
              onChange={(event) =>
                handleTemplateChange(event.target.value as FileTemplate)
              }
              className="raised-control h-8 w-full rounded-md px-2.5 text-xs text-foreground"
            >
              <option value="topic">
                {t('homeFiles.newFileDialog.templateTopic')}
              </option>
              <option value="skill">
                {t('homeFiles.newFileDialog.templateSkill')}
              </option>
              <option value="custom">
                {t('homeFiles.newFileDialog.templateCustom')}
              </option>
            </select>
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
            <p className="text-xs text-[var(--status-danger-text)]" role="alert">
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
              disabled={saveMutation.isPending}
            >
              {saveMutation.isPending
                ? t('homeFiles.newFileDialog.submitting')
                : t('homeFiles.newFileDialog.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
