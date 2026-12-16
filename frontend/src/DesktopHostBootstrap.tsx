import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useState, type ReactNode } from 'react';

import { hostClientApi } from '@/lib/api';
import { getDesktopShell, getDesktopWindowLabel } from '@/lib/desktopShell';
import { isHostBoundWindowLabel } from '@/lib/hostBoundWindow';
import {
  BackendTransportProvider,
  RemoteDesktopTransport,
  getLocalDesktopTransport,
  type BackendTransport,
} from '@/lib/transport';
import { BoundHostTransport } from '@/lib/transport/boundHostTransport';
import { isDesktopShell } from '@/utils/platform';
import { getAppRouteMode } from './appRouteMode';
import i18n from '@/i18n';

const HOST_CLIENT_CHANGED = 'host-client-changed';

function shouldBindAppShell(): boolean {
  return (
    isDesktopShell() &&
    getAppRouteMode(window.location.pathname) !== 'desktop-toast'
  );
}

function currentWindowLabel(): string {
  return getDesktopWindowLabel();
}

export function DesktopHostBootstrap({ children }: { children: ReactNode }) {
  const queryClient = useQueryClient();
  const bindShell = shouldBindAppShell();
  const [transport, setTransport] = useState<BackendTransport>(() =>
    getLocalDesktopTransport()
  );
  const [shellKey, setShellKey] = useState('desktop');
  const [waiting, setWaiting] = useState(false);
  const [ready, setReady] = useState(
    () => !bindShell || !isHostBoundWindowLabel(currentWindowLabel())
  );

  useEffect(() => {
    if (!bindShell) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    let stopRecovery: (() => void) | undefined;
    let recovery = 0;
    let retry: ReturnType<typeof setTimeout> | undefined;
    const remoteWindow = isHostBoundWindowLabel(currentWindowLabel());
    let boundOrigin: string | null | undefined = undefined;
    let activeBoundTransport: BoundHostTransport | null = null;
    let applyEpoch = 0;

    const releaseBoundTransport = () => {
      if (activeBoundTransport) {
        activeBoundTransport.detach();
        activeBoundTransport = null;
      }
    };

    const retryBinding = () => {
      setWaiting(true);
      retry = setTimeout(apply, 3000);
    };
    const apply = async () => {
      clearTimeout(retry);
      const epoch = ++applyEpoch;
      try {
        const status = await hostClientApi.status();
        if (cancelled || epoch !== applyEpoch) return;
        const nextOrigin =
          isHostBoundWindowLabel(currentWindowLabel()) &&
          status.connected &&
          status.profile?.origin
            ? status.profile.origin
            : null;
        if (remoteWindow && !nextOrigin) {
          retryBinding();
          return;
        }
        if (nextOrigin === boundOrigin) return;
        const hadPreviousOrigin = boundOrigin !== undefined;
        boundOrigin = nextOrigin;
        releaseBoundTransport();
        if (hadPreviousOrigin || nextOrigin !== null) {
          queryClient.clear();
        }
        if (nextOrigin) {
          const remote = RemoteDesktopTransport.attach({
            profileId: 'active-host-client',
            baseUrl: nextOrigin,
          });
          const nextTransport = new BoundHostTransport(remote);
          activeBoundTransport = nextTransport;
          setTransport(nextTransport);
          setShellKey(`remote:${nextOrigin}:${recovery}`);
        } else {
          setTransport(getLocalDesktopTransport());
          setShellKey('desktop');
        }
      } catch {
        if (!cancelled && epoch === applyEpoch && remoteWindow) {
          retryBinding();
        } else if (!cancelled && epoch === applyEpoch && !boundOrigin) {
          setTransport(getLocalDesktopTransport());
          setShellKey('desktop');
        }
      } finally {
        if (
          !cancelled &&
          epoch === applyEpoch &&
          (!remoteWindow || boundOrigin)
        ) {
          setReady(true);
        }
      }
    };

    if (remoteWindow) {
      void getDesktopShell()
        .events.listen('sidecar-host-restored', () => {
          if (cancelled) return;
          recovery += 1;
          boundOrigin = undefined;
          void apply();
        })
        .then((stop) => {
          if (cancelled) stop();
          else stopRecovery = stop;
        })
        .catch(() => undefined);
    }
    void apply();
    const listenPromise =
      getLocalDesktopTransport().listen?.(HOST_CLIENT_CHANGED, () => {
        void apply();
      }) ??
      getDesktopShell().events.listen(HOST_CLIENT_CHANGED, () => {
        void apply();
      });
    void listenPromise
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);

    return () => {
      cancelled = true;
      applyEpoch += 1;
      clearTimeout(retry);
      stopRecovery?.();
      unlisten?.();
      releaseBoundTransport();
    };
  }, [bindShell, queryClient]);

  if (!bindShell) {
    return children;
  }

  if (!ready) {
    return waiting ? (
      <div role="status">
        {i18n.t('settings:webService.clientDisconnected')}
      </div>
    ) : null;
  }

  return (
    <BackendTransportProvider key={shellKey} transport={transport}>
      {children}
    </BackendTransportProvider>
  );
}
