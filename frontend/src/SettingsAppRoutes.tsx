import { lazy, useEffect, type ComponentType } from 'react';
import { Navigate, Route, Routes, useNavigate } from 'react-router-dom';

import { MainLegacyScope } from '@/app/MainLegacyScope';
import { revealDesktopWindowAfterPaint } from '@/lib/revealDesktopWindow';
import {
  loadAccountSettings,
  loadAgentSettings,
  loadAppearanceSettings,
  loadBotsSettings,
  loadBrowserSettings,
  loadChatChannelSettings,
  loadEditorSettings,
  loadGeneralSettings,
  loadInstructionsSettings,
  loadLogsSettings,
  loadMcpSettings,
  loadPluginDetailPage,
  loadPluginSettingsPage,
  loadPluginsPage,
  loadProjectDetailSettings,
  loadProjectsSettings,
  loadShortcutSettings,
  loadSkillsSettings,
  loadSystemSettings,
  loadVersionControlSettings,
  loadWebServiceSettings,
} from '@/lib/settingsPreload';
import { SettingsLayout } from '@/pages/settings/SettingsLayout';

function lazyNamed<
  T extends Record<Name, ComponentType>,
  Name extends keyof T & string,
>(load: () => Promise<T>, name: Name) {
  return lazy(() => load().then((mod) => ({ default: mod[name] })));
}

const PluginSettingsPage = lazyNamed(
  loadPluginSettingsPage,
  'PluginSettingsPage'
);
const PluginsPage = lazyNamed(loadPluginsPage, 'PluginsPage');
const PluginDetailPage = lazyNamed(loadPluginDetailPage, 'PluginDetailPage');
const MarketplacePluginDetailPage = lazyNamed(
  loadPluginDetailPage,
  'MarketplacePluginDetailPage'
);
const AccountSettings = lazyNamed(loadAccountSettings, 'AccountSettings');
const AgentSettings = lazyNamed(loadAgentSettings, 'AgentSettings');
const AppearanceSettings = lazyNamed(
  loadAppearanceSettings,
  'AppearanceSettings'
);
const BotsSettings = lazyNamed(loadBotsSettings, 'BotsSettings');
const BrowserSettings = lazyNamed(loadBrowserSettings, 'BrowserSettings');
const ChatChannelSettings = lazyNamed(
  loadChatChannelSettings,
  'ChatChannelSettings'
);
const EditorSettings = lazyNamed(loadEditorSettings, 'EditorSettings');
const GeneralSettings = lazyNamed(loadGeneralSettings, 'GeneralSettings');
const InstructionsSettings = lazyNamed(
  loadInstructionsSettings,
  'InstructionsSettings'
);
const LogsSettings = lazyNamed(loadLogsSettings, 'LogsSettings');
const McpSettings = lazyNamed(loadMcpSettings, 'McpSettings');
const ProjectsSettings = lazyNamed(loadProjectsSettings, 'ProjectsSettings');
const ProjectDetailSettings = lazyNamed(
  loadProjectDetailSettings,
  'ProjectDetailSettings'
);
const ShortcutSettings = lazyNamed(loadShortcutSettings, 'ShortcutSettings');
const SkillsSettings = lazyNamed(loadSkillsSettings, 'SkillsSettings');
const SystemSettings = lazyNamed(loadSystemSettings, 'SystemSettings');
const VersionControlSettings = lazyNamed(
  loadVersionControlSettings,
  'VersionControlSettings'
);
const WebServiceSettings = lazyNamed(
  loadWebServiceSettings,
  'WebServiceSettings'
);

export function SettingsAppRoutes() {
  const navigate = useNavigate();

  useEffect(() => revealDesktopWindowAfterPaint(), []);

  useEffect(() => {
    const handleNavigate = (event: Event) => {
      if (!(event instanceof CustomEvent)) return;
      const target =
        typeof event.detail?.path === 'string' ? event.detail.path.trim() : '';
      if (!target.startsWith('/settings') && !target.startsWith('/plugins')) {
        return;
      }
      event.preventDefault();
      navigate(target, { replace: true });
    };
    window.addEventListener('dimo:settings-navigate', handleNavigate);
    return () =>
      window.removeEventListener('dimo:settings-navigate', handleNavigate);
  }, [navigate]);

  return (
    <Routes>
      <Route
        element={
          <MainLegacyScope>
            <SettingsLayout />
          </MainLegacyScope>
        }
      >
        <Route path="/settings/*">
          <Route index element={<Navigate to="general" replace />} />
          <Route path="account" element={<AccountSettings />} />
          <Route
            path="subscription"
            element={<Navigate to="/settings/account" replace />}
          />
          <Route
            path="usage"
            element={<Navigate to="/settings/account" replace />}
          />
          <Route path="agents" element={<AgentSettings />} />
          <Route path="bots" element={<BotsSettings />} />
          <Route path="appearance" element={<AppearanceSettings />} />
          <Route path="general" element={<GeneralSettings />} />
          <Route path="mcp" element={<McpSettings />} />
          <Route path="skills" element={<SkillsSettings />} />
          <Route path="instructions" element={<InstructionsSettings />} />
          <Route path="shortcuts" element={<ShortcutSettings />} />
          <Route path="editor" element={<EditorSettings />} />
          <Route path="version-control" element={<VersionControlSettings />} />
          <Route path="projects" element={<ProjectsSettings />} />
          <Route
            path="projects/:projectId"
            element={<ProjectDetailSettings />}
          />
          <Route
            path="projects/:projectId/:section"
            element={<ProjectDetailSettings />}
          />
          <Route
            path="worktrees"
            element={<Navigate to="/settings/projects" replace />}
          />
          <Route path="browser" element={<BrowserSettings />} />
          <Route path="chat-channels" element={<ChatChannelSettings />} />
          <Route path="plugins" element={<Navigate to="/plugins" replace />} />
          <Route path="web-service" element={<WebServiceSettings />} />
          <Route
            path="remote-client"
            element={
              <Navigate to="/settings/web-service?role=client" replace />
            }
          />
          <Route
            path="devices"
            element={<Navigate to="/settings/web-service" replace />}
          />
          <Route path="logs" element={<LogsSettings />} />
          <Route path="system" element={<SystemSettings />} />
          <Route
            path="plugin/:pluginId/:pageId"
            element={<PluginSettingsPage />}
          />
        </Route>
        <Route path="/plugins" element={<PluginsPage />} />
        <Route
          path="/plugins/marketplace/:owner/:pluginName"
          element={<MarketplacePluginDetailPage />}
        />
        <Route path="/plugins/:pluginId" element={<PluginDetailPage />} />
      </Route>
    </Routes>
  );
}
