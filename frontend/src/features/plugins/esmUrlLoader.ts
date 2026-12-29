const LOOPBACK_HOSTS = new Set(['127.0.0.1', 'localhost', '::1', '[::1]']);
const PLUGIN_ARTIFACT_PREFIX = '/api/v1/plugin-artifacts/';

const RELATIVE_STATIC_IMPORT_RE =
  /(\b(?:import|export)\b[^'"\n;]*?\bfrom\s*)(['"])(\.\.?\/[^'"]+)\2/g;
const RELATIVE_SIDE_EFFECT_IMPORT_RE = /(\bimport\s*)(['"])(\.\.?\/[^'"]+)\2/g;
const RELATIVE_DYNAMIC_IMPORT_RE =
  /(\bimport\s*\(\s*)(['"])(\.\.?\/[^'"]+)\2(\s*\))/g;

function resolveUrlBase(): string {
  return typeof window !== 'undefined' && window.location?.href
    ? window.location.href
    : 'http://localhost/';
}

export function isLoopbackOrLocalEsmUrl(entryUrl: string): boolean {
  try {
    const parsed = new URL(entryUrl, resolveUrlBase());
    if (parsed.protocol === 'blob:') {
      return true;
    }
    if (
      (parsed.protocol === 'dimo-app:' || parsed.protocol === 'dimo-asset:') &&
      parsed.hostname === 'localhost'
    ) {
      return true;
    }
    return (
      (parsed.protocol === 'http:' || parsed.protocol === 'https:') &&
      LOOPBACK_HOSTS.has(parsed.hostname.toLowerCase())
    );
  } catch {
    return false;
  }
}

export function isPluginArtifactEsmUrl(entryUrl: string): boolean {
  if (!isLoopbackOrLocalEsmUrl(entryUrl)) {
    return false;
  }
  try {
    const parsed = new URL(entryUrl, resolveUrlBase());
    return parsed.pathname.startsWith(PLUGIN_ARTIFACT_PREFIX);
  } catch {
    return false;
  }
}

export function rewriteRelativeEsmSpecifiers(
  code: string,
  baseUrl: string
): string {
  const resolveRelative = (specifier: string): string => {
    try {
      return new URL(specifier, baseUrl).toString();
    } catch {
      return specifier;
    }
  };
  return code
    .replace(
      RELATIVE_STATIC_IMPORT_RE,
      (_m, prefix: string, quote: string, spec: string) =>
        `${prefix}${quote}${resolveRelative(spec)}${quote}`
    )
    .replace(
      RELATIVE_SIDE_EFFECT_IMPORT_RE,
      (_m, prefix: string, quote: string, spec: string) =>
        `${prefix}${quote}${resolveRelative(spec)}${quote}`
    )
    .replace(
      RELATIVE_DYNAMIC_IMPORT_RE,
      (_m, prefix: string, quote: string, spec: string, suffix: string) =>
        `${prefix}${quote}${resolveRelative(spec)}${quote}${suffix}`
    );
}

export interface LoadEsmUrlOptions {
  rewriteBareImports: (code: string) => string;
  registerBlobUrl?: (blobUrl: string) => void;
  revokeBlobUrl?: (blobUrl: string) => void;
  importModule?: (url: string) => Promise<unknown>;
  fetchImpl?: typeof fetch;
  createBlobUrl?: (code: string) => string;
}

export async function loadEsmUrlModule(
  entryUrl: string,
  options: LoadEsmUrlOptions
): Promise<unknown> {
  const importModule =
    options.importModule ??
    ((url: string) => import(/* @vite-ignore */ url) as Promise<unknown>);
  const createBlobUrl =
    options.createBlobUrl ??
    (typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function'
      ? (code: string) =>
          URL.createObjectURL(new Blob([code], { type: 'text/javascript' }))
      : undefined);
  const revokeBlobUrl =
    options.revokeBlobUrl ??
    (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function'
      ? (url: string) => URL.revokeObjectURL(url)
      : undefined);

  const importViaBlob = async (rawCode: string): Promise<unknown> => {
    if (!createBlobUrl) {
      throw new Error('Blob URL creation is unavailable in this runtime');
    }
    const rewritten = rewriteRelativeEsmSpecifiers(
      options.rewriteBareImports(rawCode),
      entryUrl
    );
    const blobUrl = createBlobUrl(rewritten);
    options.registerBlobUrl?.(blobUrl);
    try {
      return await importModule(blobUrl);
    } finally {
      revokeBlobUrl?.(blobUrl);
    }
  };

  // In Electron Desktop, `/api/v1/plugin-artifacts/` requires a bearer token
  // held exclusively inside the isolated Preload closure. Fetch via
  // `hostRpc.fetchPluginArtifact` directly so modules load without 401s or
  // exposing `DIMO_DESKTOP_TOKEN` to `window`.
  const windowLabel =
    typeof window !== 'undefined' &&
    typeof window.dimoDesktop?.getWindowLabel === 'function'
      ? window.dimoDesktop.getWindowLabel()
      : undefined;
  const isRemoteHostWindow = Boolean(
    windowLabel &&
      (windowLabel.startsWith('host-') ||
        windowLabel.startsWith('settings-host-'))
  );
  const fetchPluginArtifact =
    !options.fetchImpl &&
    !isRemoteHostWindow &&
    typeof window !== 'undefined' &&
    typeof window.dimoDesktop?.hostRpc?.fetchPluginArtifact === 'function'
      ? window.dimoDesktop.hostRpc.fetchPluginArtifact
      : undefined;
  if (
    fetchPluginArtifact &&
    createBlobUrl &&
    isPluginArtifactEsmUrl(entryUrl)
  ) {
    const artifact = await fetchPluginArtifact(entryUrl);
    if (!artifact.ok) {
      throw new Error(
        `Failed to fetch plugin artifact "${entryUrl}": ${artifact.message}`
      );
    }
    return importViaBlob(artifact.text);
  }

  try {
    return await importModule(entryUrl);
  } catch (directError) {
    const fetchImpl =
      options.fetchImpl ??
      (typeof fetch === 'function' ? fetch.bind(globalThis) : undefined);

    if (!fetchImpl || !createBlobUrl || !isLoopbackOrLocalEsmUrl(entryUrl)) {
      throw directError;
    }

    const response = await fetchImpl(entryUrl);
    if (!response.ok) {
      throw directError;
    }
    const rawCode = await response.text();
    return importViaBlob(rawCode);
  }
}
