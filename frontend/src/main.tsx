import '@/utils/randomUUID';
import React from 'react';
import ReactDOM from 'react-dom/client';
import { bindExternalStoreHook } from '@dimoai/plugin-sdk';
import App from './App.tsx';
// CSS is now imported by design scope components (LegacyDesignScope, NewDesignScope)

(globalThis as Record<string, unknown>).__DIMO_REACT__ = React;
bindExternalStoreHook(React.useSyncExternalStore);

import {
  QueryClient,
  QueryClientProvider,
  QueryCache,
} from '@tanstack/react-query';
import { isBinaryContentError } from '@/utils/filePreviewKind';
import { isCanceledError } from '@/lib/errors';
import { applyHostPlatformToDocument } from '@/utils/platform';
import { initUiZoom } from '@/lib/uiZoom';
import { initAccentColor } from '@/lib/uiAccent';
import { initMonoFont } from '@/lib/uiFont';
import { initResolvedTheme } from '@/lib/resolvedTheme';
import { initColorThemes } from '@/lib/theme/colorThemeStore';
import { warmDefaultSettingsSurface } from '@/lib/settingsPreload';
import { configApi } from '@/lib/api';
import { getDesktopWindowLabel } from '@/lib/desktopShell';
import { isHostBoundWindowLabel } from '@/lib/hostBoundWindow';
// Initialize the i18n runtime before first render.
import { i18nReady } from '@/i18n';
// Import modal type definitions
import './types/modals';
import { isDesktopShell } from '@/utils/platform';
import { DesktopHostBootstrap } from './DesktopHostBootstrap';
import { getAppRouteMode } from './appRouteMode';

const WebTransportBootstrap = React.lazy(() =>
  import('./WebTransportBootstrap').then((module) => ({
    default: module.WebTransportBootstrap,
  }))
);

export const queryClient = new QueryClient({
  queryCache: new QueryCache({
    onError: (error, query) => {
      if (
        (query.meta as { suppressGlobalError?: boolean } | undefined)
          ?.suppressGlobalError
      ) {
        return;
      }
      const queryRoot =
        Array.isArray(query.queryKey) && query.queryKey.length > 0
          ? query.queryKey[0]
          : null;
      const isFileContentQuery =
        queryRoot === 'fileContent' || queryRoot === 'fileContentHead';
      if (isCanceledError(error)) {
        return;
      }
      if (isFileContentQuery && isBinaryContentError(error)) {
        return;
      }
      console.error('[React Query Error]', {
        queryKey: query.queryKey,
        error: error,
        message: error instanceof Error ? error.message : String(error),
        stack: error instanceof Error ? error.stack : undefined,
      });
    },
  }),
  defaultOptions: {
    queries: {
      staleTime: 1000 * 60 * 5, // 5 minutes
      gcTime: 1000 * 60 * 2, // 2 minutes
      refetchOnWindowFocus: false,
    },
  },
});

applyHostPlatformToDocument();
initUiZoom();
initMonoFont();
initColorThemes();
initResolvedTheme();
initAccentColor();
warmDefaultSettingsSurface();

const UNHANDLED_REJECTION_GUARD = '__DIMO_UNHANDLED_REJECTION_REGISTERED__';
if (
  typeof window !== 'undefined' &&
  !(globalThis as Record<string, unknown>)[UNHANDLED_REJECTION_GUARD]
) {
  (globalThis as Record<string, unknown>)[UNHANDLED_REJECTION_GUARD] = true;
  window.addEventListener('unhandledrejection', (event) => {
    const reason = event.reason;
    if (isCanceledError(reason)) {
      return;
    }
    console.error('[UnhandledRejection]', {
      reason,
      message: reason instanceof Error ? reason.message : String(reason),
      stack: reason instanceof Error ? reason.stack : undefined,
    });
  });
}
if (getAppRouteMode(window.location.pathname) === 'desktop-toast') {
  document.documentElement.classList.add('desktop-toast-shell');
} else if (
  isDesktopShell() &&
  !isHostBoundWindowLabel(getDesktopWindowLabel())
) {
  void queryClient.prefetchQuery({
    queryKey: ['user-system'],
    queryFn: configApi.getConfig,
    staleTime: 5 * 60 * 1000,
  });
}

void i18nReady.finally(() => {
  ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
      <QueryClientProvider client={queryClient}>
        <React.Suspense fallback={null}>
          {isDesktopShell() ? (
            <DesktopHostBootstrap>
              <App />
            </DesktopHostBootstrap>
          ) : (
            <WebTransportBootstrap>
              <App />
            </WebTransportBootstrap>
          )}
        </React.Suspense>
      </QueryClientProvider>
    </React.StrictMode>
  );
});
