import { useEffect, useMemo, useState } from 'react';
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';
import { usePluginService, useRegistry } from '@dimoai/plugin-sdk';

import { agentManagementErrorMessage as errorMessage } from '@/features/agent-management';
import {
  getModelCatalogService,
  runtimeModelCatalogRegistry,
  type ModelCatalogProviderService,
} from '@/features/plugins/providers/hostProviderServices';
import {
  hasBuiltinProviderPresets,
  loadBuiltinProviderPresets,
} from '@/features/provider-presets/builtinProviderPresets';
import { usePluginHostContributions } from '@/hooks/usePluginHostContributions';
import { createPluginControlApi } from '@/lib/api/plugins';
import { useBackendTransport } from '@/lib/transport';

import type {
  ProviderCatalogListView,
  ProviderCatalogTemplateView,
} from './providerCatalogTypes';

const BUILTIN_PROVIDER_NAME_KEYS: Record<string, string> = {
  '火山 Agent Plan': 'agents.providerPresetNames.volcengineAgentPlan',
  '火山 Coding Plan': 'agents.providerPresetNames.volcengineCodingPlan',
  千问AI平台: 'agents.providerPresetNames.qwenAiPlatform',
  '千问AI平台 Coding Plan': 'agents.providerPresetNames.qwenAiCodingPlan',
  '千问AI平台 Token Plan': 'agents.providerPresetNames.qwenAiTokenPlan',
  模力方舟: 'agents.providerPresetNames.moark',
};

function localizeBuiltinTemplate(
  template: ProviderCatalogTemplateView,
  t: TFunction<'settings'>
): ProviderCatalogTemplateView {
  const localize = <T>(name: T): T | string => {
    const key =
      typeof name === 'string' ? BUILTIN_PROVIDER_NAME_KEYS[name] : undefined;
    return key ? t(key) : name;
  };
  return {
    ...template,
    name: localize(template.name),
    display_name: localize(template.display_name),
  };
}

/**
 * Built-in presets for the Agent, followed by templates contributed through
 * enabled `provider.model.catalog` plugins.
 */
export function useProviderCatalogList(agentId: string, enabled: boolean) {
  const { t } = useTranslation('settings');
  const transport = useBackendTransport();
  const pluginApi = useMemo(
    () => createPluginControlApi(transport),
    [transport]
  );
  const catalogItems = usePluginHostContributions();
  const runtimeCatalogSources = useRegistry(runtimeModelCatalogRegistry);
  const injectedCatalogService =
    usePluginService<ModelCatalogProviderService>('dimo.model-catalog');
  const contributions = useMemo(
    () =>
      catalogItems.filter(
        (item) =>
          item.kind === 'provider_model_catalog' ||
          item.kind === 'provider_catalog'
      ),
    [catalogItems]
  );
  const catalogGeneration = contributions.reduce(
    (highest, item) => Math.max(highest, item.generation),
    0
  );
  const hasRuntimeSources = useMemo(
    () =>
      runtimeCatalogSources.some(
        (src) => src.agents.length === 0 || src.agents.includes(agentId)
      ),
    [agentId, runtimeCatalogSources]
  );
  const activeService = injectedCatalogService ?? getModelCatalogService();
  const hasPluginCatalogs = contributions.length > 0 || hasRuntimeSources;
  const hasPresetCatalog =
    hasBuiltinProviderPresets(agentId) || hasPluginCatalogs;
  const [loaded, setLoaded] = useState<{
    catalog: ProviderCatalogListView;
    builtinCount: number;
  } | null>(null);
  const [catalogError, setCatalogError] = useState<string | null>(null);

  useEffect(() => {
    if (!enabled || !hasPresetCatalog) {
      setLoaded(null);
      setCatalogError(null);
      return;
    }
    let cancelled = false;
    setCatalogError(null);
    const pluginCatalog: Promise<ProviderCatalogListView | null> =
      hasPluginCatalogs
        ? activeService.listCatalog(agentId, async (id) => {
            if (contributions.length === 0) {
              return {
                agent_id: id,
                generation: catalogGeneration,
                templates: [],
                sources: [],
              };
            }
            return (await pluginApi.providerCatalogList(
              id
            )) as ProviderCatalogListView;
          })
        : Promise.resolve(null);
    void Promise.all([
      loadBuiltinProviderPresets(agentId),
      pluginCatalog.then(
        (view) => ({ view, error: null }),
        (cause: unknown) => ({ view: null, error: cause })
      ),
    ]).then(([builtin, plugin]) => {
      if (cancelled) return;
      const view = plugin.view;
      if (
        typeof view?.generation === 'number' &&
        view.generation < catalogGeneration
      ) {
        return;
      }
      const pluginTemplates: ProviderCatalogTemplateView[] = Array.isArray(
        view?.templates
      )
        ? view.templates
        : [];
      setLoaded({
        catalog: {
          agent_id: agentId,
          generation:
            typeof view?.generation === 'number'
              ? view.generation
              : catalogGeneration,
          templates: [...builtin, ...pluginTemplates],
          sources: Array.isArray(view?.sources) ? view.sources : [],
        },
        builtinCount: builtin.length,
      });
      setCatalogError(
        plugin.error
          ? errorMessage(plugin.error, t('agents.providerCatalogLoadFailed'))
          : null
      );
    });
    return () => {
      cancelled = true;
    };
  }, [
    activeService,
    agentId,
    catalogGeneration,
    contributions.length,
    enabled,
    hasPresetCatalog,
    hasPluginCatalogs,
    pluginApi,
    runtimeCatalogSources,
    t,
  ]);

  // Names from plugins are shown as their author wrote them.
  const catalog = useMemo<ProviderCatalogListView | null>(
    () =>
      loaded && {
        ...loaded.catalog,
        templates: loaded.catalog.templates.map((template, index) =>
          index < loaded.builtinCount
            ? localizeBuiltinTemplate(template, t)
            : template
        ),
      },
    [loaded, t]
  );

  return {
    catalog,
    catalogError,
    catalogGeneration,
    hasPresetCatalog,
  };
}
