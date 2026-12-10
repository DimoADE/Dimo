import { useCallback, useEffect, useState } from 'react';
import { AlertTriangle, Loader2, RotateCw } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { hasElectronDesktopRuntime } from '@/lib/desktopShell';
import { getCachedElectronBackendTransport } from '@/lib/transport/electronTransport';

const SIDECAR_EXITED_EVENT = 'sidecar-exited';
const SIDECAR_READY_EVENT = 'sidecar-ready';
const SIDECAR_RESTARTED_EVENT = 'sidecar-restarted';

interface SidecarExitedPayload {
  willRestart?: boolean;
  code?: number | null;
  signal?: string | null;
  exhausted?: boolean;
}

type BannerPhase = 'hidden' | 'exited' | 'restarting';

function readInitialPhase(): BannerPhase {
  if (!hasElectronDesktopRuntime() || typeof window === 'undefined') {
    return 'hidden';
  }
  const desktop = window.dimoDesktop;
  const status =
    typeof desktop?.getSidecarStatus === 'function'
      ? desktop.getSidecarStatus()
      : desktop?.sidecarStatus;
  return status === 'stopped' ? 'exited' : 'hidden';
}

export function SidecarRecoveryBanner() {
  const [phase, setPhase] = useState<BannerPhase>(readInitialPhase);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  useEffect(() => {
    if (!hasElectronDesktopRuntime() || typeof window === 'undefined') {
      return;
    }
    const events = window.dimoDesktop?.events;
    if (!events?.listen) {
      return;
    }

    let disposed = false;
    let sawEvent = false;
    const unlisteners: Array<() => void> = [];

    const register = (event: string, handler: (payload: unknown) => void) =>
      events
        .listen(event, (payload) => {
          if (disposed) {
            return;
          }
          sawEvent = true;
          handler(payload);
        })
        .then((unlisten) => {
          if (disposed) {
            unlisten();
          } else {
            unlisteners.push(unlisten);
          }
        })
        .catch(() => {
          // Ignore listener registration errors outside Electron runtime.
        });

    const handleRecovered = () => {
      setErrorMessage(null);
      setPhase('hidden');
    };

    void Promise.all([
      register(SIDECAR_EXITED_EVENT, (payload) => {
        const info = (payload ?? {}) as SidecarExitedPayload;
        if (info.willRestart === false) {
          setErrorMessage(null);
          setPhase('exited');
        }
      }),
      register(SIDECAR_READY_EVENT, handleRecovered),
      register(SIDECAR_RESTARTED_EVENT, handleRecovered),
    ]).then(() => {
      if (disposed || sawEvent) {
        return;
      }
      const latest = readInitialPhase();
      setPhase((current) => (current === 'restarting' ? current : latest));
    });

    return () => {
      disposed = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, []);

  const handleRestart = useCallback(async () => {
    setPhase('restarting');
    setErrorMessage(null);
    try {
      const transport = getCachedElectronBackendTransport();
      if (transport) {
        await transport.restartSidecar();
      } else if (typeof window.dimoDesktop?.restartSidecar === 'function') {
        await window.dimoDesktop.restartSidecar();
      } else {
        throw new Error('Engine restart is unavailable');
      }
      setPhase('hidden');
    } catch (error) {
      setPhase('exited');
      setErrorMessage(
        error instanceof Error && error.message.trim().length > 0
          ? error.message
          : 'Failed to restart engine'
      );
    }
  }, []);

  if (phase === 'hidden') {
    return null;
  }

  const isRestarting = phase === 'restarting';

  return (
    <div
      role="alert"
      aria-live="assertive"
      data-testid="sidecar-recovery-banner"
      className="fixed bottom-9 left-1/2 z-[19000] flex w-[calc(100%-2rem)] max-w-xl -translate-x-1/2 items-center justify-between gap-3 rounded-lg border border-destructive/40 bg-background px-4 py-2.5 text-xs text-destructive shadow-lg"
    >
      <div className="flex min-w-0 items-center gap-2">
        <AlertTriangle className="size-3.5 shrink-0" aria-hidden="true" />
        <span className="font-medium">Dimo engine stopped.</span>
        {errorMessage ? (
          <span className="truncate text-destructive/80">{errorMessage}</span>
        ) : null}
      </div>
      <Button
        type="button"
        size="sm"
        variant="destructive"
        className="h-7 shrink-0 gap-1.5 px-2.5 text-xs"
        disabled={isRestarting}
        onClick={() => void handleRestart()}
      >
        {isRestarting ? (
          <>
            <Loader2 className="size-3 animate-spin" aria-hidden="true" />
            Restarting…
          </>
        ) : (
          <>
            <RotateCw className="size-3" aria-hidden="true" />
            Restart Engine
          </>
        )}
      </Button>
    </div>
  );
}
