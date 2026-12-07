import { backendCall } from '@/lib/backendTransport';
import { tabIdFromEditorTerminalPanelId } from '@/lib/workspaceTerminalTabs';
import { useTerminalStore } from '@/stores/useTerminalStore';

export const DIFF_PREVIEW_PANEL_ID_PREFIX = 'diff:';
export const MAX_OPEN_DIFF_PREVIEW_PANELS = 5;

export function buildDiffPreviewPanelId(filePath: string): string {
  return `${DIFF_PREVIEW_PANEL_ID_PREFIX}${filePath.replace(/\\/g, '/')}`;
}

// Stable id for image-URL preview panels; URLs (data:/proxy) can be far too
// long to embed in a dockview panel id, so hash them instead.
export function buildImagePreviewPanelId(imageUrl: string): string {
  let hash = 5381;
  for (let i = 0; i < imageUrl.length; i++) {
    hash = ((hash << 5) + hash + imageUrl.charCodeAt(i)) | 0;
  }
  return `image:${(hash >>> 0).toString(36)}`;
}

export function closeRemovedEditorTerminal(panelId: string): void {
  const tabId = tabIdFromEditorTerminalPanelId(panelId);
  if (!tabId) {
    return;
  }

  const store = useTerminalStore.getState();
  for (const [workspaceId, sessions] of Object.entries(
    store.sessionsByWorkspace
  )) {
    const session = sessions.find((item) => item.tabId === tabId);
    if (!session || session.surface !== 'editor') {
      continue;
    }

    if (session.sessionId && !session.readOnly) {
      void backendCall('close_terminal', {
        sessionId: session.sessionId,
      }).catch((error) => {
        console.error('Failed to close terminal session:', error);
      });
    }

    store.removeSession(workspaceId, tabId);
    return;
  }
}
