export const HOST_BROWSER_ENGINE = 'host-browser';
export const BUILTIN_BROWSER_PLUGIN_ID = 'builtin.browser';
export const BUILTIN_BROWSER_CONTRIBUTION_ID = 'browser';

export const BUILTIN_BROWSER_CONTRIBUTION = {
  pluginId: BUILTIN_BROWSER_PLUGIN_ID,
  id: BUILTIN_BROWSER_CONTRIBUTION_ID,
  kind: 'app_panel' as const,
  label: 'Browser',
  generation: 1,
  metadata: {
    engine: HOST_BROWSER_ENGINE,
    icon: 'globe',
    multiInstance: true,
  } as Record<string, unknown>,
};

export function isHostBrowserEngine(
  pluginId?: string | null,
  metadata?: Record<string, unknown> | null,
  contributionId?: string | null
): boolean {
  if (metadata?.engine === HOST_BROWSER_ENGINE) {
    return true;
  }
  if (pluginId === BUILTIN_BROWSER_PLUGIN_ID) {
    return true;
  }
  if (
    contributionId === BUILTIN_BROWSER_CONTRIBUTION_ID &&
    typeof pluginId === 'string' &&
    pluginId.endsWith('.browser')
  ) {
    return true;
  }
  return false;
}

export function findHostBrowserContribution<
  T extends { pluginId: string; id: string; metadata?: unknown },
>(items: readonly T[]): T | undefined {
  return items.find((item) =>
    isHostBrowserEngine(
      item.pluginId,
      item.metadata &&
        typeof item.metadata === 'object' &&
        !Array.isArray(item.metadata)
        ? (item.metadata as Record<string, unknown>)
        : null,
      item.id
    )
  );
}

export function resolveHostBrowserContribution<
  T extends {
    pluginId: string;
    id: string;
    label?: string;
    metadata?: unknown;
  },
>(items?: readonly T[]): T | typeof BUILTIN_BROWSER_CONTRIBUTION {
  return (
    (items && findHostBrowserContribution(items)) ||
    BUILTIN_BROWSER_CONTRIBUTION
  );
}
