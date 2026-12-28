import { desktopShellCall } from '@/lib/desktopShell';

export type DesktopToastPayload = {
  projectId: string;
  workspaceId: string;
  sessionId: string;
  title: string;
  description: string;
  kind: 'success' | 'error';
  durationMs?: number;
  targetKind?: 'session' | 'bot' | 'group' | null;
  botId?: string | null;
  botName?: string | null;
  groupId?: string | null;
  groupName?: string | null;
};

export async function showDesktopToast(
  payload: DesktopToastPayload
): Promise<void> {
  await desktopShellCall('show_desktop_toast', { payload });
}
