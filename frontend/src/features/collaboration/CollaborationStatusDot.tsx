import { Loader2 } from 'lucide-react';
import type { SessionStatusTone } from '@/features/bots/lib/botUiUtils';
import { cn } from '@/lib/utils';

export interface CollaborationStatusDotProps {
  tone: SessionStatusTone;
  title?: string;
  className?: string;
  'data-testid'?: string;
}

/**
 * Bottom-right status indicator for Bot/Group icons and nested session items:
 * shows a spinning circle animation while executing (`inprogress`) and a static
 * status dot for all other states (`inreview`, `done`, `todo`).
 */
export function CollaborationStatusDot({
  tone,
  title,
  className,
  'data-testid': testId,
}: CollaborationStatusDotProps) {
  if (tone === 'inprogress') {
    return (
      <Loader2
        className={cn(
          'workspace-session-status workspace-session-status--inprogress collaboration-status-spinner animate-spin',
          className
        )}
        data-status="inprogress"
        data-testid={testId}
        aria-label={title}
        aria-hidden={title ? undefined : true}
      >
        {title ? <title>{title}</title> : null}
      </Loader2>
    );
  }

  return (
    <span
      className={cn(
        'workspace-session-status',
        `workspace-session-status--${tone}`,
        className
      )}
      data-status={tone}
      data-testid={testId}
      title={title}
      aria-hidden="true"
    />
  );
}
