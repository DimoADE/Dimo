import { GlobalBotsWorkbench } from '@/features/bots/shell';

export default function WorkspaceBotsDockPanel() {
  return (
    <div
      className="flex h-full min-h-0 w-full flex-col overflow-hidden bg-background"
      data-testid="workspace-bots-dock-panel"
    >
      <GlobalBotsWorkbench compact />
    </div>
  );
}
