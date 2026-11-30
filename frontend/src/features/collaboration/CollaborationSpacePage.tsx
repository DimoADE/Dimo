import { GlobalGroupWorkbench } from '@/features/groups';

export function CollaborationSpacePage(_props: { workspaceId: string | null }) {
  return (
    <div
      className="flex h-full min-h-0 w-full flex-col bg-background"
      data-testid="collaboration-space-page"
    >
      <GlobalGroupWorkbench />
    </div>
  );
}

export function CollaborationDragGhost() {
  return null;
}

export function CollaborationSpaceLayout(
  props: {
    hideSpacesPane?: boolean;
  } = {}
) {
  return (
    <div
      className="flex h-full min-h-0 w-full flex-col bg-background"
      data-testid="collaboration-space-layout"
    >
      <GlobalGroupWorkbench compact={Boolean(props.hideSpacesPane)} />
    </div>
  );
}
