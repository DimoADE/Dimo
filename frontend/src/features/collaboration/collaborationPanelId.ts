import { PANEL_IDS } from '@/stores/useLayoutStore';

const BOT_PANEL_PREFIX = `${PANEL_IDS.COLLABORATION_SPACE}:bot:`;
const GROUP_PANEL_PREFIX = `${PANEL_IDS.COLLABORATION_SPACE}:group:`;

export function botCollaborationPanelId(botId: string): string {
  return `${BOT_PANEL_PREFIX}${botId}`;
}

export function groupCollaborationPanelId(groupId: string): string {
  return `${GROUP_PANEL_PREFIX}${groupId}`;
}

export type ParsedCollaborationPanelTarget =
  | { targetType: 'bot'; botId: string }
  | { targetType: 'group'; groupId: string };

export function parseCollaborationPanelId(
  panelId: string | null | undefined
): ParsedCollaborationPanelTarget | null {
  if (!panelId) return null;
  if (panelId.startsWith(BOT_PANEL_PREFIX)) {
    const botId = panelId.slice(BOT_PANEL_PREFIX.length).trim();
    return botId ? { targetType: 'bot', botId } : null;
  }
  if (panelId.startsWith(GROUP_PANEL_PREFIX)) {
    const groupId = panelId.slice(GROUP_PANEL_PREFIX.length).trim();
    return groupId ? { targetType: 'group', groupId } : null;
  }
  return null;
}
