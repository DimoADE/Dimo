import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Flame, Snowflake, Sparkles, Store } from 'lucide-react';
import { Checkbox } from '@/components/ui/checkbox';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import type { ManagedAgentOption } from '@/features/agent-management';
import type { McpAppType } from '@/lib/api';
import { cn } from '@/lib/utils';
import type { JsonValue } from 'shared/types';
import type {
  ConnectorCatalogEntry,
  ConnectorCategoryId,
} from './connectorCatalog';
import {
  ConnectorMarketplace,
  OPEN_CONNECTOR_MARKETPLACE_EVENT,
  type ConnectorMarketplaceOpenEventDetail,
} from './ConnectorMarketplace';

function sanitizeInferredServerId(raw: string): string {
  return raw
    .trim()
    .replace(/^@[^/]+\//, '')
    .replace(/\.[a-z0-9]+$/i, '')
    .replace(/^server-/, '')
    .replace(/[^a-zA-Z0-9_-]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .toLowerCase();
}

function inferServerIdFromUrl(url: URL): string {
  const pathSegments = url.pathname
    .split('/')
    .map((segment) => segment.trim())
    .filter(
      (segment) =>
        segment &&
        !['mcp', 'sse', 'v1', 'v2', 'api', 'stream'].includes(
          segment.toLowerCase()
        )
    );
  if (pathSegments.length > 0) {
    const fromPath = sanitizeInferredServerId(
      pathSegments[pathSegments.length - 1]
    );
    if (fromPath) return fromPath;
  }
  const hostParts = url.hostname
    .split('.')
    .filter(
      (part) =>
        part &&
        ![
          'www',
          'mcp',
          'api',
          'com',
          'org',
          'net',
          'io',
          'ai',
          'dev',
          'sh',
          'app',
        ].includes(part.toLowerCase())
    );
  if (hostParts.length > 0) {
    const fromHost = sanitizeInferredServerId(hostParts[0]);
    if (fromHost) return fromHost;
  }
  return sanitizeInferredServerId(url.hostname) || 'remote-mcp';
}

function inferServerIdFromCommandTokens(
  command: string,
  args: string[]
): string {
  const candidates = [command, ...args];
  for (const token of candidates) {
    const trimmed = token.trim();
    if (!trimmed || trimmed.startsWith('-')) continue;
    if (
      [
        'npx',
        'pnpx',
        'bunx',
        'uvx',
        'node',
        'python',
        'python3',
        'docker',
        'run',
        'exec',
        'deno',
      ].includes(trimmed.toLowerCase())
    ) {
      continue;
    }
    if (trimmed.includes('=') && !trimmed.startsWith('@')) continue;
    const withoutVersion = trimmed.replace(/(.+)@[^/]+$/, '$1');
    const inferred = sanitizeInferredServerId(withoutVersion);
    if (inferred) return inferred;
  }
  return sanitizeInferredServerId(command) || 'custom-mcp';
}

function tokenizeCliCommand(input: string): string[] {
  const tokens: string[] = [];
  const regex = /"([^"\\]*(?:\\.[^"\\]*)*)"|'([^'\\]*(?:\\.[^'\\]*)*)'|(\S+)/g;
  let match: RegExpExecArray | null;
  while ((match = regex.exec(input)) !== null) {
    const value = match[1] ?? match[2] ?? match[3] ?? '';
    tokens.push(value.replace(/\\(["'\\])/g, '$1'));
  }
  return tokens;
}

function normalizeSpecRecord(
  specObj: Record<string, JsonValue>
): Record<string, JsonValue> {
  const next: Record<string, JsonValue> = { ...specObj };
  if (typeof next.type !== 'string' || !next.type.trim()) {
    if (typeof next.url === 'string' && next.url.trim()) {
      try {
        const parsedUrl = new URL(next.url.trim());
        next.type = parsedUrl.pathname.toLowerCase().endsWith('/sse')
          ? 'sse'
          : 'http';
      } catch {
        next.type = 'http';
      }
    } else if (typeof next.command === 'string' && next.command.trim()) {
      next.type = 'stdio';
    }
  }
  return next;
}

export interface ParsedCustomMcpInput {
  serverId?: string;
  spec: Record<string, JsonValue>;
}

/**
 * Smart parser aligned with OpenMausBot Custom MCP Server input formats:
 * 1. Remote HTTP/SSE URL (`https://...` or `http://...`)
 * 2. CLI command (`claude mcp add ...`, `npx ...`, `uvx ...`, `docker run ...`, etc.)
 * 3. JSON (`{ "mcpServers": { "id": { ... } } }`, `"id": { ... }`, or direct spec object)
 */
export function parseCustomMcpInput(
  rawInput: string
): ParsedCustomMcpInput | null {
  const trimmed = rawInput.trim();
  if (!trimmed) return null;

  // 1. Single-line HTTP(S) URL
  if (/^https?:\/\/\S+$/i.test(trimmed)) {
    try {
      const parsedUrl = new URL(trimmed);
      const transport = parsedUrl.pathname.toLowerCase().endsWith('/sse')
        ? 'sse'
        : 'http';
      return {
        serverId: inferServerIdFromUrl(parsedUrl),
        spec: {
          type: transport,
          url: parsedUrl.toString(),
        },
      };
    } catch {
      // Fall through
    }
  }

  // 2. JSON object or `"server-name": { ... }` snippet
  const jsonCandidate =
    !trimmed.startsWith('{') &&
    /^["'][^"']+["']\s*:\s*\{[\s\S]*\}\s*,?$/.test(trimmed)
      ? `{${trimmed.replace(/,\s*$/, '')}}`
      : trimmed;

  if (jsonCandidate.startsWith('{')) {
    try {
      const parsed = JSON.parse(jsonCandidate) as JsonValue;
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        const record = parsed as Record<string, JsonValue>;

        // Case 2a: { "mcpServers": { "my-server": { ... } } } or VS Code { "servers": { "my-server": { ... } } }
        const serversWrapper =
          record.mcpServers &&
          typeof record.mcpServers === 'object' &&
          !Array.isArray(record.mcpServers)
            ? (record.mcpServers as Record<string, JsonValue>)
            : record.servers &&
                typeof record.servers === 'object' &&
                !Array.isArray(record.servers)
              ? (record.servers as Record<string, JsonValue>)
              : null;
        if (serversWrapper) {
          const firstEntry = Object.entries(serversWrapper).find(
            ([, v]) => v && typeof v === 'object' && !Array.isArray(v)
          );
          if (firstEntry) {
            const [entryId, entrySpec] = firstEntry;
            return {
              serverId: entryId.trim() || undefined,
              spec: normalizeSpecRecord(entrySpec as Record<string, JsonValue>),
            };
          }
        }

        // Case 2b: Direct spec object ({ command, args, ... } or { type, url, ... })
        if (
          typeof record.command === 'string' ||
          typeof record.url === 'string' ||
          typeof record.type === 'string'
        ) {
          const normalized = normalizeSpecRecord(record);
          let inferredId: string | undefined;
          if (typeof normalized.url === 'string') {
            try {
              inferredId = inferServerIdFromUrl(new URL(normalized.url));
            } catch {
              // ignore
            }
          } else if (typeof normalized.command === 'string') {
            const args = Array.isArray(normalized.args)
              ? normalized.args.filter(
                  (a): a is string => typeof a === 'string'
                )
              : [];
            inferredId = inferServerIdFromCommandTokens(
              normalized.command,
              args
            );
          }
          return {
            serverId: inferredId,
            spec: normalized,
          };
        }

        // Case 2c: { "my-server": { "command": "...", "args": [...] } }
        const entries = Object.entries(record);
        if (entries.length === 1) {
          const [key, val] = entries[0];
          if (val && typeof val === 'object' && !Array.isArray(val)) {
            const inner = val as Record<string, JsonValue>;
            if (
              typeof inner.command === 'string' ||
              typeof inner.url === 'string' ||
              typeof inner.type === 'string'
            ) {
              return {
                serverId: key.trim() || undefined,
                spec: normalizeSpecRecord(inner),
              };
            }
          }
        }

        return {
          spec: normalizeSpecRecord(record),
        };
      }
      return null;
    } catch {
      return null;
    }
  }

  // 3. CLI command (`claude mcp add ...`, `npx ...`, `uvx ...`, `docker ...`, etc.)
  const normalizedLine = trimmed.replace(/\\\r?\n/g, ' ').trim();
  if (normalizedLine.includes('\n')) return null;

  const tokens = tokenizeCliCommand(normalizedLine);
  if (tokens.length === 0) return null;

  const env: Record<string, string> = {};
  let cursor = 0;

  if (tokens[cursor] === 'env') {
    cursor += 1;
  }
  while (
    cursor < tokens.length &&
    /^[A-Za-z_][A-Za-z0-9_]*=/.test(tokens[cursor])
  ) {
    const eqIdx = tokens[cursor].indexOf('=');
    env[tokens[cursor].slice(0, eqIdx)] = tokens[cursor].slice(eqIdx + 1);
    cursor += 1;
  }

  const remaining = tokens.slice(cursor);
  if (remaining.length === 0) return null;

  // Handle `claude mcp add [options] <name> <commandOrUrl> [args...]`
  if (
    remaining[0] === 'claude' &&
    remaining[1] === 'mcp' &&
    remaining[2] === 'add'
  ) {
    let idx = 3;
    let explicitTransport: 'http' | 'sse' | 'stdio' | undefined;
    const headers: Record<string, string> = {};

    while (idx < remaining.length) {
      const tok = remaining[idx];
      if (tok === '--') {
        idx += 1;
        break;
      }
      if (tok === '--transport' || tok === '-t') {
        const val = remaining[idx + 1]?.toLowerCase();
        if (val === 'http' || val === 'sse' || val === 'stdio') {
          explicitTransport = val;
        }
        idx += 2;
        continue;
      }
      if (tok === '--scope' || tok === '-s') {
        idx += 2;
        continue;
      }
      if (tok === '--env' || tok === '-e') {
        const pair = remaining[idx + 1] ?? '';
        const eqIdx = pair.indexOf('=');
        if (eqIdx > 0) {
          env[pair.slice(0, eqIdx)] = pair.slice(eqIdx + 1);
        }
        idx += 2;
        continue;
      }
      if (tok === '--header' || tok === '-H') {
        const rawHeader = remaining[idx + 1] ?? '';
        const colonIdx = rawHeader.indexOf(':');
        if (colonIdx > 0) {
          headers[rawHeader.slice(0, colonIdx).trim()] = rawHeader
            .slice(colonIdx + 1)
            .trim();
        }
        idx += 2;
        continue;
      }
      if (tok.startsWith('-')) {
        idx += 1;
        continue;
      }
      break;
    }

    const serverName = remaining[idx];
    let targetStart = idx + 1;
    if (remaining[targetStart] === '--') {
      targetStart += 1;
    }
    const targetTokens = remaining.slice(targetStart);
    if (!serverName || targetTokens.length === 0) return null;

    const firstTarget = targetTokens[0];
    if (
      explicitTransport === 'http' ||
      explicitTransport === 'sse' ||
      /^https?:\/\//i.test(firstTarget)
    ) {
      let transport: 'http' | 'sse' =
        explicitTransport === 'sse' ? 'sse' : 'http';
      try {
        const parsedUrl = new URL(firstTarget);
        if (
          !explicitTransport &&
          parsedUrl.pathname.toLowerCase().endsWith('/sse')
        ) {
          transport = 'sse';
        }
      } catch {
        // ignore
      }
      const spec: Record<string, JsonValue> = {
        type: transport,
        url: firstTarget,
      };
      if (Object.keys(headers).length > 0) {
        spec.headers = headers;
      }
      return {
        serverId: sanitizeInferredServerId(serverName) || serverName,
        spec,
      };
    }

    const [cmd, ...cmdArgs] = targetTokens;
    const spec: Record<string, JsonValue> = {
      type: 'stdio',
      command: cmd,
      args: cmdArgs,
    };
    if (Object.keys(env).length > 0) {
      spec.env = env;
    }
    return {
      serverId: sanitizeInferredServerId(serverName) || serverName,
      spec,
    };
  }

  // Handle direct CLI commands (`npx ...`, `uvx ...`, `docker ...`, `node ...`, `python ...`, etc.)
  const [command, ...args] = remaining;
  if (!command) return null;

  const spec: Record<string, JsonValue> = {
    type: 'stdio',
    command,
    args,
  };
  if (Object.keys(env).length > 0) {
    spec.env = env;
  }

  return {
    serverId: inferServerIdFromCommandTokens(command, args),
    spec,
  };
}

export function ConnectorBrandIcon({
  entry,
  size = 'md',
}: {
  entry: ConnectorCatalogEntry;
  size?: 'sm' | 'md' | 'lg';
}) {
  const [imgFailed, setImgFailed] = useState(false);

  const sizeClasses =
    size === 'lg'
      ? 'h-11 w-11 rounded-xl text-base'
      : size === 'sm'
        ? 'h-8 w-8 rounded-lg text-xs'
        : 'h-10 w-10 rounded-xl text-sm';

  if (entry.iconUrl && !imgFailed) {
    return (
      <img
        src={entry.iconUrl}
        alt={entry.name}
        onError={() => setImgFailed(true)}
        className={cn(
          sizeClasses,
          'shrink-0 border border-border/40 bg-background object-contain p-1.5'
        )}
      />
    );
  }

  const glyph = entry.brandGlyph;
  const bgStyle = entry.brandColor
    ? { backgroundColor: entry.brandColor }
    : undefined;

  if (glyph === 'github') {
    return (
      <div
        style={bgStyle}
        className={cn(
          sizeClasses,
          'flex shrink-0 items-center justify-center bg-[#181717] text-white shadow-2xs'
        )}
      >
        <svg
          viewBox="0 0 24 24"
          className="h-5 w-5 fill-current"
          aria-hidden="true"
        >
          <path d="M12 .5C5.65.5.5 5.65.5 12c0 5.09 3.29 9.4 7.86 10.92.58.1.79-.25.79-.56v-2.01c-3.2.7-3.88-1.38-3.88-1.38-.52-1.33-1.28-1.68-1.28-1.68-1.05-.71.08-.7.08-.7 1.16.08 1.77 1.19 1.77 1.19 1.03 1.76 2.7 1.25 3.36.96.1-.75.4-1.25.73-1.54-2.55-.29-5.24-1.28-5.24-5.68 0-1.26.45-2.28 1.18-3.09-.12-.29-.51-1.46.11-3.04 0 0 .97-.31 3.17 1.18a11.05 11.05 0 0 1 5.78 0c2.2-1.49 3.16-1.18 3.16-1.18.63 1.58.24 2.75.12 3.04.74.81 1.18 1.83 1.18 3.09 0 4.41-2.7 5.38-5.26 5.67.41.36.78 1.06.78 2.14v3.17c0 .31.21.67.8.56A11.51 11.51 0 0 0 23.5 12C23.5 5.65 18.35.5 12 .5Z" />
        </svg>
      </div>
    );
  }

  if (glyph === 'supabase') {
    return (
      <div
        style={bgStyle}
        className={cn(
          sizeClasses,
          'flex shrink-0 items-center justify-center bg-[#171717] text-[#3ecf8e] shadow-2xs'
        )}
      >
        <svg
          viewBox="0 0 24 24"
          className="h-5 w-5 fill-current"
          aria-hidden="true"
        >
          <path d="M13.7 21.8c-.5.6-1.5.2-1.5-.6v-7.4h7.5c.9 0 1.4 1 .8 1.7l-6.8 6.3ZM10.3 2.2c.5-.6 1.5-.2 1.5.6v7.4H4.3c-.9 0-1.4-1-.8-1.7l6.8-6.3Z" />
        </svg>
      </div>
    );
  }

  if (glyph === 'firecrawl') {
    return (
      <div
        style={bgStyle}
        className={cn(
          sizeClasses,
          'flex shrink-0 items-center justify-center border border-orange-500/20 bg-orange-500/10 text-orange-500 shadow-2xs'
        )}
      >
        <Flame className="h-5 w-5 fill-current" />
      </div>
    );
  }

  if (glyph === 'snowflake') {
    return (
      <div
        style={bgStyle}
        className={cn(
          sizeClasses,
          'flex shrink-0 items-center justify-center bg-[#0ea5e9] text-white shadow-2xs'
        )}
      >
        <Snowflake className="h-5 w-5" />
      </div>
    );
  }

  if (glyph === 'composio' || glyph === 'aiwyn') {
    return (
      <div
        style={bgStyle}
        className={cn(
          sizeClasses,
          'flex shrink-0 items-center justify-center text-white shadow-2xs'
        )}
      >
        <Sparkles className="h-5 w-5" />
      </div>
    );
  }

  const initials = entry.name
    .replace(/[^a-zA-Z0-9\u4e00-\u9fa5]/g, ' ')
    .trim()
    .split(/\s+/)
    .slice(0, 2)
    .map((part) => part.charAt(0).toUpperCase())
    .join('');

  return (
    <div
      style={bgStyle}
      className={cn(
        sizeClasses,
        'flex shrink-0 items-center justify-center font-semibold shadow-2xs',
        entry.brandColor ? 'text-white' : 'bg-accent text-foreground'
      )}
    >
      {initials || entry.name.charAt(0).toUpperCase() || 'M'}
    </div>
  );
}

export function AgentTargetSelector({
  global,
  apps,
  options,
  disabled,
  onToggleGlobal,
  onToggleApp,
}: {
  global: boolean;
  apps: McpAppType[];
  options: ManagedAgentOption[];
  disabled?: boolean;
  onToggleGlobal: (next: boolean) => void;
  onToggleApp: (app: McpAppType, next: boolean) => void;
}) {
  const { t } = useTranslation('settings');
  return (
    <div className="space-y-2.5">
      <label className="flex cursor-pointer items-center gap-2 rounded-lg border border-border/60 bg-muted/30 px-3 py-2 text-sm">
        <Checkbox
          checked={global}
          disabled={disabled}
          onCheckedChange={(v) => onToggleGlobal(Boolean(v))}
        />
        <span className="font-medium text-foreground">
          {t('mcp.globalToggle')}
        </span>
      </label>
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
        {options.map((app) => {
          const checked = global || apps.includes(app.value);
          return (
            <label
              key={app.value}
              className={cn(
                'flex cursor-pointer items-center gap-2 rounded-lg border px-2.5 py-1.5 text-xs transition-colors',
                checked
                  ? 'border-border bg-muted/50 text-foreground'
                  : 'border-border/40 bg-transparent text-muted-foreground'
              )}
            >
              <Checkbox
                checked={checked}
                disabled={disabled || global}
                onCheckedChange={(v) => onToggleApp(app.value, Boolean(v))}
              />
              <span className="truncate">{app.label}</span>
            </label>
          );
        })}
      </div>
    </div>
  );
}


export function StatusBarConnectorButton() {
  const { t } = useTranslation('settings');
  const [open, setOpen] = useState(false);
  const [initialSearchQuery, setInitialSearchQuery] = useState('');
  const [initialCategory, setInitialCategory] = useState<
    ConnectorCategoryId | 'all'
  >('all');

  useEffect(() => {
    const handleOpenEvent = (event: Event) => {
      const customEvent =
        event as CustomEvent<ConnectorMarketplaceOpenEventDetail>;
      if (customEvent.detail?.searchQuery !== undefined) {
        setInitialSearchQuery(customEvent.detail.searchQuery);
      } else if (customEvent.detail?.connectorId) {
        setInitialSearchQuery(customEvent.detail.connectorId);
      } else {
        setInitialSearchQuery('');
      }
      if (customEvent.detail?.category) {
        setInitialCategory(customEvent.detail.category);
      } else {
        setInitialCategory('all');
      }
      setOpen(true);
    };

    window.addEventListener(OPEN_CONNECTOR_MARKETPLACE_EVENT, handleOpenEvent);
    return () => {
      window.removeEventListener(
        OPEN_CONNECTOR_MARKETPLACE_EVENT,
        handleOpenEvent
      );
    };
  }, []);

  const label = t('mcp.marketplace.statusBarButtonTitle', '连接器市场');

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          className="status-bar__icon-btn inline-flex h-4 w-4 items-center justify-center rounded-sm text-secondary-foreground opacity-80 transition-opacity hover:bg-accent/70 hover:opacity-100"
          title={label}
          aria-label={label}
        >
          <Store className="h-3 w-3" strokeWidth={1.6} aria-hidden="true" />
        </button>
      </PopoverTrigger>
      <PopoverContent
        side="top"
        align="end"
        sideOffset={6}
        className="flex max-h-[min(78vh,640px)] w-[min(740px,calc(100vw-2rem))] flex-col overflow-hidden rounded-2xl border border-border bg-background p-0 shadow-xl backdrop-blur-none"
      >
        <ConnectorMarketplace
          mode="dialog"
          onClose={() => setOpen(false)}
          initialSearchQuery={initialSearchQuery}
          initialCategory={initialCategory}
        />
      </PopoverContent>
    </Popover>
  );
}

