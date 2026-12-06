import {
  ComposerTabDock,
  type ComposerTabDockProps,
} from '@/components/tasks/follow-up/ComposerTabDock';

export function CollaborationQueueDock({
  targets = [],
  isPrivateChat,
  ...props
}: ComposerTabDockProps & {
  targets?: readonly { conversationId: string; label: string }[];
  isPrivateChat: boolean;
}) {
  if (isPrivateChat) return <ComposerTabDock {...props} />;
  return (
    <>
      <ComposerTabDock
        {...props}
        queuedMessages={[]}
        delayedMessages={(props.delayedMessages ?? []).filter(
          (m) => !m.payload
        )}
        onEditQueuedMessage={undefined}
      />
      {targets.map((target) => {
        const queuedMessages = (props.queuedMessages ?? []).filter(
          (m) => m.session_id === target.conversationId
        );
        const delayedMessages = (props.delayedMessages ?? []).filter(
          (m) => m.payload && m.session_id === target.conversationId
        );
        if (!queuedMessages.length && !delayedMessages.length) return null;
        return (
          <div key={target.conversationId} className="min-w-0">
            <div
              className="truncate px-3 py-1 text-xs text-muted-foreground"
              title={target.label}
            >
              {target.label}
            </div>
            <ComposerTabDock
              {...props}
              dismissalScope={`${props.dismissalScope}:${target.conversationId}`}
              notices={[]}
              queuedMessages={queuedMessages}
              delayedMessages={delayedMessages}
            />
          </div>
        );
      })}
    </>
  );
}
