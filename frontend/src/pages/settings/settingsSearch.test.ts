import { describe, expect, it, vi } from 'vitest';

import { SETTINGS_SEARCH_ENTRIES } from './settingsSearchCatalog';
import {
  applySettingsSearchHighlight,
  findSettingsHighlightTarget,
  matchSettingsSearch,
} from './settingsSearchQuery';

const entries = [
  {
    id: 'appearance.theme.label',
    path: '/settings/appearance',
    labelKey: 'appearance.theme.label',
    groupKey: 'appearance',
    label: 'App theme',
    group: 'Appearance',
  },
  {
    id: 'general.defaultTerminal',
    path: '/settings/general',
    labelKey: 'general.defaultTerminal',
    groupKey: 'general',
    label: 'Default terminal',
    group: 'General',
  },
];

describe('matchSettingsSearch', () => {
  it('filters settings by label or group', () => {
    expect(
      matchSettingsSearch(entries, 'theme').map((entry) => entry.id)
    ).toEqual(['appearance.theme.label']);
    expect(
      matchSettingsSearch(entries, 'general').map((entry) => entry.id)
    ).toEqual(['general.defaultTerminal']);
    expect(matchSettingsSearch(entries, '  ')).toEqual([]);
  });
});

describe('SETTINGS_SEARCH_ENTRIES', () => {
  it('indexes message send mode settings under /settings/general', () => {
    const byId = new Map(SETTINGS_SEARCH_ENTRIES.map((e) => [e.id, e]));
    expect(byId.get('general.messageSendMode')?.path).toBe('/settings/general');
    expect(byId.get('general.collaborationMessageSendMode')?.path).toBe(
      '/settings/general'
    );
  });

  it('indexes Bots settings under /settings/bots rather than general', () => {
    const byId = new Map(SETTINGS_SEARCH_ENTRIES.map((e) => [e.id, e]));
    expect(byId.get('general.multiAgentTitle')).toBeUndefined();
    expect(byId.get('general.multiAgentHideBotSessions')).toBeUndefined();
    for (const key of [
      'nav.bots',
      'bots.switchesTitle',
      'bots.enabledLabel',
      'bots.hideBotSessionsLabel',
      'bots.toolCallDisplayLabel',
      'bots.templatesTitle',
      'bots.connectionsTitle',
    ]) {
      expect(byId.get(key)?.path).toBe('/settings/bots');
    }
  });

  it('indexes worktree and cleanup settings under /settings/projects rather than version-control', () => {
    const byId = new Map(SETTINGS_SEARCH_ENTRIES.map((e) => [e.id, e]));
    for (const key of [
      'projects.globalProjectTitle',
      'projects.worktreeDirLabel',
      'projects.autoCleanupTitle',
      'projects.protectionTitle',
      'projects.protectUncommittedTitle',
      'worktrees.keepUnmergedBranch',
      'worktrees.createCommand',
      'worktrees.cleanupThreshold',
    ]) {
      expect(byId.get(key)?.path).toBe('/settings/projects');
    }
  });
});

describe('settings search highlight', () => {
  it('finds the setting label and applies a yellow flash class', () => {
    HTMLElement.prototype.scrollIntoView = vi.fn();
    const root = document.createElement('div');
    root.innerHTML = `
      <section>
        <h3>Terminal</h3>
        <label>Default terminal</label>
      </section>
    `;
    const label = findSettingsHighlightTarget(root, 'Default terminal');
    expect(label?.tagName).toBe('LABEL');
    const flashed = applySettingsSearchHighlight(root, 'Default terminal');
    expect(flashed).toBe(label);
    expect(flashed).toHaveClass('settings-search-flash');
  });
});
