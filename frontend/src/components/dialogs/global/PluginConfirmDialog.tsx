import NiceModal, { useModal } from '@ebay/nice-modal-react';
import { AppWindow, Eye, Monitor, ShieldAlert } from 'lucide-react';
import { useState } from 'react';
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
import type {
  ComputerAccessConfirmMetadata,
  PluginConfirmOption,
} from '@/lib/api/plugins';
import { defineModal } from '@/lib/modals';

export type PluginConfirmDecision = {
  approved: boolean;
  choice?: string | null;
};

export type PluginConfirmDialogProps = {
  pluginName: string;
  title: string;
  description: string;
  detail?: string | null;
  reason?: string | null;
  confirmLabel?: string | null;
  cancelLabel?: string | null;
  options?: PluginConfirmOption[];
  metadata?: ComputerAccessConfirmMetadata | Record<string, unknown> | null;
};

function isComputerAccessMetadata(
  value: unknown
): value is ComputerAccessConfirmMetadata {
  return Boolean(
    value &&
      typeof value === 'object' &&
      !Array.isArray(value) &&
      (value as Record<string, unknown>).kind === 'computer_access'
  );
}

const PluginConfirmDialogImpl = NiceModal.create<PluginConfirmDialogProps>(
  ({
    pluginName,
    title,
    description,
    detail,
    reason,
    confirmLabel,
    cancelLabel,
    options,
    metadata,
  }) => {
    const modal = useModal();
    const { t } = useTranslation(['dialogs', 'common']);
    const [decided, setDecided] = useState(false);

    const decide = (approved: boolean, choice?: string | null) => {
      setDecided(true);
      modal.resolve({ approved, choice: choice ?? null });
      modal.hide();
    };

    const computerMeta = isComputerAccessMetadata(metadata) ? metadata : null;
    const actionOptions =
      Array.isArray(options) && options.length > 0 ? options : null;

    return (
      <Dialog
        open={modal.visible}
        onOpenChange={(open) => {
          // Dismissing the dialog is an explicit refusal so the waiting worker resumes immediately.
          if (!open && !decided) decide(false, null);
        }}
      >
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2">
              {computerMeta ? (
                computerMeta.scope === 'screen' ? (
                  <Monitor className="h-4 w-4 text-primary" />
                ) : (
                  <AppWindow className="h-4 w-4 text-primary" />
                )
              ) : (
                <ShieldAlert className="h-4 w-4 text-primary" />
              )}
              {title}
            </DialogTitle>
            <DialogDescription>{description}</DialogDescription>
          </DialogHeader>

          <div className="text-xs text-muted-foreground">
            {t('pluginConfirm.requestedBy', { plugin: pluginName })}
          </div>

          {computerMeta ? (
            <div className="flex items-start gap-3 rounded-lg border border-border bg-muted/30 p-3">
              {computerMeta.thumbnailDataUrl ? (
                <img
                  src={computerMeta.thumbnailDataUrl}
                  alt={
                    computerMeta.windowTitle || computerMeta.appName || title
                  }
                  className="h-20 w-32 shrink-0 rounded-md border border-border/70 bg-background object-cover"
                />
              ) : (
                <div className="flex h-20 w-28 shrink-0 items-center justify-center rounded-md border border-border/70 bg-background/80 text-muted-foreground">
                  {computerMeta.scope === 'screen' ? (
                    <Monitor className="h-6 w-6" />
                  ) : (
                    <AppWindow className="h-6 w-6" />
                  )}
                </div>
              )}
              <div className="min-w-0 flex-1 space-y-1">
                <div className="truncate text-sm font-medium text-foreground">
                  {computerMeta.scope === 'screen'
                    ? t('pluginConfirm.wholeScreen', '整个屏幕')
                    : computerMeta.appName || computerMeta.targetId}
                </div>
                {computerMeta.windowTitle ? (
                  <div className="truncate text-xs text-muted-foreground">
                    {computerMeta.windowTitle}
                  </div>
                ) : null}
                {computerMeta.requestedLevel ? (
                  <div className="flex flex-wrap items-center gap-1.5 pt-1 text-[11px] text-muted-foreground">
                    <span className="inline-flex items-center gap-1 rounded-full bg-muted px-2 py-0.5 text-foreground">
                      <Eye className="h-3 w-3" />
                      {computerMeta.requestedLevel === 'control'
                        ? t('pluginConfirm.levelControl', '可交互控制')
                        : t('pluginConfirm.levelRead', '仅读取')}
                    </span>
                  </div>
                ) : null}
              </div>
            </div>
          ) : detail ? (
            <div className="whitespace-pre-wrap rounded-md border border-border bg-muted/40 p-3 font-mono text-xs text-foreground">
              {detail}
            </div>
          ) : null}

          {reason ? (
            <div className="rounded-md border border-border/60 bg-background/60 p-3 text-xs text-muted-foreground">
              <div className="mb-1 font-medium text-foreground">
                {t('pluginConfirm.reasonLabel')}
              </div>
              <div className="whitespace-pre-wrap break-words">{reason}</div>
            </div>
          ) : null}

          <DialogFooter className="gap-2">
            <Button variant="outline" onClick={() => decide(false, null)}>
              {cancelLabel || t('pluginConfirm.deny')}
            </Button>
            {actionOptions ? (
              actionOptions.map((option) => (
                <Button
                  key={option.id}
                  variant={
                    option.style === 'primary'
                      ? 'default'
                      : option.style === 'danger'
                        ? 'destructive'
                        : 'outline'
                  }
                  onClick={() => decide(true, option.id)}
                >
                  {option.label}
                </Button>
              ))
            ) : (
              <Button onClick={() => decide(true, null)}>
                {confirmLabel || t('pluginConfirm.allow')}
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    );
  }
);

export const PluginConfirmDialog = defineModal<
  PluginConfirmDialogProps,
  PluginConfirmDecision
>(PluginConfirmDialogImpl);
