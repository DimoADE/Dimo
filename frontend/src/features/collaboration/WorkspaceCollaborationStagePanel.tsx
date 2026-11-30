import type { IDockviewPanelProps } from 'dockview-react';
import { GlobalGroupWorkbench } from '@/features/groups';

export interface WorkspaceCollaborationStageParams {
  targetType?: 'direct' | 'group';
  spaceId?: string;
  spaceName?: string;
  threadId?: string;
  conversationId?: string;
  memberId?: string;
  memberNickname?: string;
  workspaceId?: string;
}

export default function WorkspaceCollaborationStagePanel(
  props?: Partial<IDockviewPanelProps<WorkspaceCollaborationStageParams>>
) {
  const initialGroupId =
    typeof props?.params?.spaceId === 'string' ? props.params.spaceId : null;
  return (
    <div
      className="flex h-full min-h-0 w-full flex-col overflow-hidden bg-background"
      data-testid="workspace-collaboration-stage-panel"
    >
      <GlobalGroupWorkbench initialGroupId={initialGroupId} compact />
    </div>
  );
}
