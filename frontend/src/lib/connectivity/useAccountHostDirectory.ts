import { useCallback, useEffect, useRef, useState } from 'react';
import { subscribeAccountToken } from '@/features/model-router/account';
import {
  fetchAccountDirectoryHosts,
  type AccountDirectoryFetchResult,
  type AccountDirectoryHost,
} from './accountHostDirectory';
import {
  normalizeRemoteOrigin,
  type ReachabilityEndpoint,
} from './happyEyeballs';
import { isRelayOrigin } from './webE2ee';

export type HostRouteBadge = 'lan' | 'direct' | 'relay';
export type ActiveHostRouteKind = HostRouteBadge | 'ssh';

export interface AccountDirectoryHostEntry extends AccountDirectoryHost {
  routeBadges: HostRouteBadge[];
}

export type AccountHostDirectoryStatus =
  | 'idle'
  | 'loading'
  | 'ok'
  | 'signed_out'
  | 'unsupported'
  | 'error';

export interface UseAccountHostDirectoryOptions {
  enabled?: boolean;
  refreshSignal?: number | string | boolean;
}

export interface UseAccountHostDirectoryResult {
  status: AccountHostDirectoryStatus;
  hosts: AccountDirectoryHostEntry[];
  errorMessage: string | null;
  unsupportedReason: string | null;
  isLoading: boolean;
  refresh: () => Promise<AccountDirectoryFetchResult>;
}

const ROUTE_BADGE_ORDER: HostRouteBadge[] = ['lan', 'direct', 'relay'];

function isLanOrigin(origin: string): boolean {
  const lower = origin.trim().toLowerCase();
  return (
    /^https?:\/\/(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|169\.254\.)/i.test(
      lower
    ) || /\.local(?::|\/|$)/i.test(lower)
  );
}

export function classifyEndpointRoute(
  endpoint: ReachabilityEndpoint
): HostRouteBadge {
  const kind = endpoint.kind?.trim().toLowerCase();
  const origin = endpoint.origin.trim();
  if (
    kind === 'official_relay' ||
    kind === 'custom_relay' ||
    kind === 'relay' ||
    isRelayOrigin(origin)
  ) {
    return 'relay';
  }
  if (kind === 'lan' || isLanOrigin(origin)) {
    return 'lan';
  }
  return 'direct';
}

export function extractHostRouteBadges(
  endpoints: ReachabilityEndpoint[]
): HostRouteBadge[] {
  const found = new Set<HostRouteBadge>();
  for (const endpoint of endpoints) {
    if (!endpoint.origin?.trim()) continue;
    found.add(classifyEndpointRoute(endpoint));
  }
  return ROUTE_BADGE_ORDER.filter((badge) => found.has(badge));
}

export function inferActiveHostRouteKind(input: {
  origin?: string | null;
  lastGoodOrigin?: string | null;
  provisionKind?: string | null;
  endpoints?: ReachabilityEndpoint[];
}): ActiveHostRouteKind {
  if (input.provisionKind?.trim().toLowerCase() === 'ssh') {
    return 'ssh';
  }
  const activeOrigin = (input.lastGoodOrigin || input.origin || '').trim();
  if (!activeOrigin) {
    return 'direct';
  }
  const normalizedActive = normalizeRemoteOrigin(activeOrigin);
  const matchedEndpoint = input.endpoints?.find(
    (ep) => normalizeRemoteOrigin(ep.origin) === normalizedActive
  );
  if (matchedEndpoint) {
    return classifyEndpointRoute(matchedEndpoint);
  }
  return classifyEndpointRoute({ origin: normalizedActive });
}

function attachRouteBadges(
  hosts: AccountDirectoryHost[]
): AccountDirectoryHostEntry[] {
  return hosts.map((host) => ({
    ...host,
    routeBadges: extractHostRouteBadges(host.endpoints),
  }));
}

export function useAccountHostDirectory(
  options: UseAccountHostDirectoryOptions = {}
): UseAccountHostDirectoryResult {
  const { enabled = true, refreshSignal } = options;
  const [status, setStatus] = useState<AccountHostDirectoryStatus>(
    enabled ? 'loading' : 'idle'
  );
  const [hosts, setHosts] = useState<AccountDirectoryHostEntry[]>([]);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [unsupportedReason, setUnsupportedReason] = useState<string | null>(
    null
  );
  const [isLoading, setIsLoading] = useState<boolean>(enabled);
  const seqRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const refresh =
    useCallback(async (): Promise<AccountDirectoryFetchResult> => {
      const seq = ++seqRef.current;
      setIsLoading(true);
      setStatus((current) => (current === 'ok' ? 'ok' : 'loading'));

      const result = await fetchAccountDirectoryHosts();
      if (!mountedRef.current || seq !== seqRef.current) {
        return result;
      }

      if (result.status === 'ok') {
        setStatus('ok');
        setHosts(attachRouteBadges(result.hosts));
        setErrorMessage(null);
        setUnsupportedReason(null);
      } else if (result.status === 'signed_out') {
        setStatus('signed_out');
        setHosts([]);
        setErrorMessage(null);
        setUnsupportedReason(null);
      } else if (result.status === 'unsupported') {
        setStatus('unsupported');
        setHosts([]);
        setErrorMessage(null);
        setUnsupportedReason(result.reason ?? null);
      } else {
        setStatus('error');
        setHosts([]);
        setErrorMessage(result.message);
        setUnsupportedReason(null);
      }
      setIsLoading(false);
      return result;
    }, []);

  useEffect(() => {
    if (!enabled) {
      seqRef.current += 1;
      setIsLoading(false);
      return;
    }
    void refresh();
  }, [enabled, refresh, refreshSignal]);

  useEffect(() => {
    if (!enabled) return;
    return subscribeAccountToken(() => {
      void refresh();
    });
  }, [enabled, refresh]);

  return {
    status,
    hosts,
    errorMessage,
    unsupportedReason,
    isLoading,
    refresh,
  };
}
