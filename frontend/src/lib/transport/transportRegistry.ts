import { getDesktopShell } from '@/lib/desktopShell';
import { hasElectronDesktopRuntime } from '@/lib/desktopShell/electronShellBridge';

import type { BackendTransport } from './backendTransport';
import { getElectronBackendTransport } from './electronTransport';

let configuredTransport: BackendTransport | undefined;
let mountedTransport:
  | {
      token: symbol;
      transport: BackendTransport;
    }
  | undefined;

export const fallbackDesktopTransport: BackendTransport = {
  environment: 'desktop',
  call(command, args) {
    return getDesktopShell().invoke(command, args);
  },
  listen(event, handler) {
    return getDesktopShell().events.listen(event, handler);
  },
  emit(event, payload) {
    return getDesktopShell().events.emit(event, payload);
  },
};

function isRemoteHostWindowLabel(label: string | undefined): boolean {
  return Boolean(
    label && (label.startsWith('host-') || label.startsWith('settings-host-'))
  );
}

export function getLocalDesktopTransport(): BackendTransport {
  if (hasElectronDesktopRuntime()) {
    const desktop = window.dimoDesktop;
    const windowLabel =
      typeof desktop?.getWindowLabel === 'function'
        ? desktop.getWindowLabel()
        : undefined;
    if (isRemoteHostWindowLabel(windowLabel)) {
      return fallbackDesktopTransport;
    }
    const status =
      typeof desktop?.getSidecarStatus === 'function'
        ? desktop.getSidecarStatus()
        : desktop?.sidecarStatus;
    if (desktop?.backend || status === 'starting' || status === 'restarting') {
      return getElectronBackendTransport();
    }
  }
  return fallbackDesktopTransport;
}

export function configureBackendTransport(transport: BackendTransport): void {
  configuredTransport = transport;
}

export function getBackendTransport(): BackendTransport {
  return (
    mountedTransport?.transport ??
    configuredTransport ??
    getLocalDesktopTransport()
  );
}

export function mountBackendTransport(transport: BackendTransport): () => void {
  if (mountedTransport) {
    throw new Error('Only one BackendTransportProvider may be mounted');
  }
  const token = Symbol('backend-transport-provider');
  mountedTransport = { token, transport };
  return () => {
    if (mountedTransport?.token === token) {
      mountedTransport = undefined;
    }
  };
}

/// Stable indirection for exported API singletons. It resolves the selected
/// provider at call time instead of capturing the desktop adapter at import.
export const configuredBackendTransport: BackendTransport = {
  get environment() {
    return getBackendTransport().environment;
  },
  get origin() {
    return getBackendTransport().origin;
  },
  call(command, args, options) {
    const transport = getBackendTransport();
    return options === undefined
      ? transport.call(command, args)
      : transport.call(command, args, options);
  },
  subscribe(request) {
    const transport = getBackendTransport();
    if (!transport.subscribe) {
      throw new Error(
        `Backend transport ${transport.environment} does not support subscriptions`
      );
    }
    return transport.subscribe(request);
  },
  capabilities() {
    const transport = getBackendTransport();
    if (!transport.capabilities) {
      throw new Error(
        `Backend transport ${transport.environment} does not expose capabilities`
      );
    }
    return transport.capabilities();
  },
  getCachedCapabilities() {
    return getBackendTransport().getCachedCapabilities?.() ?? null;
  },
  listen(event, handler) {
    const transport = getBackendTransport();
    if (!transport.listen) {
      throw new Error(
        `Backend transport ${transport.environment} does not support event channels`
      );
    }
    return transport.listen(event, handler);
  },
  emit(event, payload) {
    const transport = getBackendTransport();
    if (!transport.emit) {
      throw new Error(
        `Backend transport ${transport.environment} does not support event emission`
      );
    }
    return transport.emit(event, payload);
  },
  requestJson<T>(
    path: string,
    init?: { method?: string; body?: unknown; timeoutMs?: number }
  ): Promise<T> {
    const transport = getBackendTransport();
    if (!transport.requestJson) {
      throw new Error(
        `Backend transport ${transport.environment} does not support direct REST JSON requests`
      );
    }
    return transport.requestJson<T>(path, init);
  },
  artifactPreviewUrl(lease) {
    const transport = getBackendTransport();
    if (!transport.artifactPreviewUrl) {
      throw new Error(
        `Backend transport ${transport.environment} does not expose a capability-checked Artifact preview URL`
      );
    }
    return transport.artifactPreviewUrl(lease);
  },
};
