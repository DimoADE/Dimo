import type { JsonValue } from 'shared/types';
import {
  OPAQUE_TOOL_ID,
  asRecord,
  canonicalName,
  extractOutputParts,
  firstString,
  nestedRecord,
  type ResolvedToolStatusKind,
} from './messageTurnTool';

export type McpToolMeta = {
  isAntigravityMcp: boolean;
  server: string | null;
  tool: string | null;
  prompt: string | null;
};

const DIMO_SEMANTIC_MCP_PATTERN =
  /^(?:tool_search|worktree_(?:status|switch)|request_secret|thread_(?:launch|transfer)|(?:workflow|pulse)_[a-z0-9_]+)$/i;
const SECRET_SAFE_KEY_PATTERN =
  /^(?:title|label|prompt|message|description|reason|name|key|secret_?name|env_?var|scope|status|provided|declined|cancell?ed|stored|redacted|placeholder|required|fields|error|type)$/i;
const SECRET_VALUE_KEY_PATTERN =
  /(?:^|[_-])(?:secret|token|password|passwd|passphrase|credential|credentials|plaintext|value|answer|api_?key|private_?key)(?:$|[_-])|^(?:secret|raw|default)value$/i;
const WORKTREE_STRATEGY_LABELS: Record<string, string> = {
  new_worktree: 'new worktree',
  existing_worktree: 'existing worktree',
  root: 'project root',
};
const SECRET_TITLE_KEYS =
  'title label prompt secret_name secretName name key env_var envVar'.split(
    ' '
  );
const WORKFLOW_TARGET_KEYS =
  'path sourcePath name runId definitionId definitionVersionId stepId debugStepId'.split(
    ' '
  );
const PROXY_TARGET_KEYS = 'name tool tool_name toolName'.split(' ');

export function isDimoSemanticMcpTool(toolName: string): boolean {
  return DIMO_SEMANTIC_MCP_PATTERN.test(toolName.trim());
}

function parseMcpQualifiedName(
  raw: string
): { server: string; tool: string } | null {
  const t = raw.trim();
  if (!t || /[\s\r\n]/.test(t)) return null;
  if (t.startsWith('@')) {
    const slash = t.indexOf('/');
    return slash > 1 && slash < t.length - 1
      ? { server: t.slice(1, slash), tool: t.slice(slash + 1) }
      : null;
  }
  const normalized = /^mcp__/i.test(t) ? t.slice(5) : t;
  const sep = normalized.indexOf('__');
  return sep > 0 && sep < normalized.length - 2
    ? { server: normalized.slice(0, sep), tool: normalized.slice(sep + 2) }
    : null;
}

export function sanitizeSecretText(text: string, isError: boolean): string {
  const t = text.trim();
  if (t.startsWith('{') || t.startsWith('[')) {
    try {
      return JSON.stringify(sanitizeRequestSecretData(JSON.parse(t), isError));
    } catch {
      /* fall through */
    }
  }
  return isError ? text : '[REDACTED]';
}

export function sanitizeRequestSecretData(
  value: unknown,
  isError = false,
  depth = 0
): JsonValue {
  if (depth > 5 || value == null) return null;
  if (typeof value !== 'object') return value as JsonValue;
  if (Array.isArray(value)) {
    return value.map((item) =>
      sanitizeRequestSecretData(item, isError, depth + 1)
    );
  }
  const out: Record<string, JsonValue> = {};
  for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
    const lower = k.toLowerCase();
    if (lower === 'text' && typeof v === 'string') {
      out[k] = sanitizeSecretText(v, isError);
    } else if (
      (lower === 'secrets' || lower === 'values') &&
      v &&
      typeof v === 'object' &&
      !Array.isArray(v)
    ) {
      out[k] = Object.fromEntries(
        Object.keys(v).map((sk) => [sk, '[REDACTED]'])
      );
    } else if (
      !SECRET_SAFE_KEY_PATTERN.test(k) &&
      SECRET_VALUE_KEY_PATTERN.test(k)
    ) {
      out[k] = '[REDACTED]';
    } else {
      out[k] = sanitizeRequestSecretData(v, isError, depth + 1);
    }
  }
  return out;
}

export function summarizeDimoMcpTool(
  toolName: string,
  parsed: unknown,
  resultValue: unknown
): { detail: string; summary: string } | null {
  const key = toolName.trim().toLowerCase();
  if (!isDimoSemanticMcpTool(key)) return null;
  const args = asRecord(parsed);
  const rawRes = asRecord(resultValue);
  const resText = extractOutputParts(resultValue)[0]?.trim();
  const res =
    Object.keys(rawRes).length > 0 &&
    !('content' in rawRes && Object.keys(rawRes).length === 1)
      ? rawRes
      : resText?.startsWith('{')
        ? asRecord(safeJsonParse(resText))
        : rawRes;
  const join = (...parts: (string | null | undefined)[]) =>
    parts.filter(Boolean).join(' · ');
  const fmt = (verb: string, detail: string) => ({
    detail,
    summary: detail ? `${verb}: ${detail}` : verb,
  });

  if (key === 'tool_search') {
    const q = firstString(args, 'query', 'q', 'pattern', 'keywords');
    const scope = firstString(args, 'category', 'server', 'namespace');
    const detail = q && scope ? `${q} (${scope})` : (q ?? scope ?? 'all tools');
    return {
      detail,
      summary: q ? `Search tools: ${detail}` : `Search tools (${detail})`,
    };
  }
  if (key === 'worktree_status') {
    const detail = join(
      firstString(res, 'mode', 'workspace_mode', 'strategy'),
      firstString(res, 'branch', 'current_branch')
    );
    return {
      detail: detail || 'current workspace',
      summary: detail
        ? `Worktree status: ${detail}`
        : 'Inspect worktree status',
    };
  }
  if (key === 'worktree_switch') {
    const strat = firstString(args, 'strategy');
    const stratLabel = (strat && WORKTREE_STRATEGY_LABELS[strat]) ?? strat;
    const target =
      firstString(args, 'branch', 'title', 'worktree_path', 'workspace_id') ??
      firstString(res, 'branch', 'target_branch');
    return fmt('Switch worktree', join(stratLabel, target));
  }
  if (key === 'request_secret') {
    const title = firstString(args, ...SECRET_TITLE_KEYS);
    return {
      detail: title ?? 'secret credential',
      summary: title ? `Request secret: ${title}` : 'Request secret',
    };
  }
  if (key === 'thread_launch') {
    const detail =
      join(
        firstString(args, 'title'),
        firstString(nestedRecord(args, 'target'), 'agent_id', 'agentId'),
        firstString(nestedRecord(args, 'workspace_strategy'), 'branch')
      ) || (args.scratch === true ? 'scratch' : '');
    return fmt('Launch thread', detail);
  }
  if (key === 'thread_transfer') {
    const action = firstString(args, 'action');
    return fmt(
      'Transfer thread',
      join(
        action === 'merge_back' ? 'merge back' : action,
        firstString(args, 'title')
      )
    );
  }
  if (key.startsWith('workflow_')) {
    const verb = `Workflow ${key.slice(9).replace(/_/g, ' ')}`;
    const target =
      firstString(args, ...WORKFLOW_TARGET_KEYS) ??
      firstString(nestedRecord(args, 'definition'), 'name', 'id');
    const ops = Array.isArray(args.operations) ? args.operations.length : 0;
    return fmt(
      verb,
      target && ops
        ? `${target} (${ops} ops)`
        : target || (ops ? `${ops} ops` : '')
    );
  }
  const verb = `Pulse ${key.slice(6).replace(/_/g, ' ')}`;
  const detail =
    firstString(args, 'event_type', 'name', 'thread_key', 'category') ??
    firstString(nestedRecord(args, 'spec'), 'name') ??
    firstString(nestedRecord(args, 'temporal'), 'kind') ??
    '';
  return fmt(verb, detail);
}

function safeJsonParse(raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

export function unwrapDeferredToolCallProxy(
  parsed: unknown,
  resolvedToolName: string,
  mcpMeta: McpToolMeta
) {
  if (
    (canonicalName(mcpMeta.tool ?? '') !== 'toolcall' &&
      canonicalName(resolvedToolName) !== 'toolcall') ||
    !parsed ||
    typeof parsed !== 'object' ||
    Array.isArray(parsed)
  ) {
    return null;
  }
  const record = parsed as Record<string, unknown>;
  const rawTarget = firstString(record, ...PROXY_TARGET_KEYS);
  if (!rawTarget) return null;
  const qualified = parseMcpQualifiedName(rawTarget.trim());
  const targetTool = (qualified?.tool ?? rawTarget.trim()).trim();
  if (!targetTool || canonicalName(targetTool) === 'toolcall') return null;
  const rawArgs =
    'arguments' in record
      ? record.arguments
      : 'input' in record
        ? record.input
        : undefined;
  const innerArgs =
    rawArgs == null
      ? {}
      : typeof rawArgs === 'string'
        ? safeJsonParse(rawArgs)
        : rawArgs;
  if (!innerArgs || typeof innerArgs !== 'object' || Array.isArray(innerArgs)) {
    return null;
  }
  return {
    toolName: targetTool,
    server: mcpMeta.server ?? qualified?.server ?? null,
    arguments: innerArgs as Record<string, unknown>,
    proxyTool: 'tool_call' as const,
  };
}

export function extractMcpToolMeta(
  meta: JsonValue | null | undefined,
  toolName?: string,
  rawParsedInput?: unknown
): McpToolMeta {
  const metaRecord = asRecord(meta);
  const mcpRecord = asRecord(metaRecord.mcp);
  const airMcpRecord = asRecord(
    asRecord(asRecord(metaRecord.jetbrains).air).mcp
  );
  const rawInputRecord = asRecord(rawParsedInput);
  const isMcpWireName = canonicalName(toolName ?? '') === 'mcptoolcall';
  const inputServer = firstString(
    rawInputRecord,
    'server',
    'server_name',
    'serverName'
  );
  const inputTool = firstString(
    rawInputRecord,
    'tool',
    'toolName',
    ...(inputServer || isMcpWireName ? ['tool_name'] : [])
  );
  const qualified = parseMcpQualifiedName(toolName ?? '');
  const server =
    firstString(mcpRecord, 'server', 'server_name', 'serverName') ??
    firstString(airMcpRecord, 'server', 'server_name', 'serverName') ??
    (isMcpWireName || (inputServer && inputTool) ? inputServer : null) ??
    qualified?.server ??
    null;
  const tool =
    firstString(mcpRecord, 'tool', 'tool_name', 'toolName') ??
    firstString(airMcpRecord, 'tool', 'tool_name', 'toolName') ??
    (isMcpWireName || (inputServer && inputTool) ? inputTool : null) ??
    qualified?.tool ??
    null;
  const prompt = firstString(
    metaRecord,
    'prompt',
    'description',
    'toolSummary',
    'toolAction'
  );
  const isAntigravityMcp =
    metaRecord.is_mcp_tool_call === true ||
    (firstString(mcpRecord, 'tool') != null &&
      firstString(mcpRecord, 'server') != null);
  return { isAntigravityMcp, server, tool, prompt };
}

export function isAntigravityMcpActionSummary(
  mcpMeta: McpToolMeta,
  statusKind: ResolvedToolStatusKind,
  output: string | null
): boolean {
  if (
    !mcpMeta.isAntigravityMcp ||
    statusKind === 'failed' ||
    statusKind === 'denied' ||
    statusKind === 'timed_out' ||
    !output
  ) {
    return false;
  }
  const trimmed = output.trim();
  if (!trimmed) return false;
  if (mcpMeta.prompt) {
    return trimmed === mcpMeta.prompt.trim();
  }
  // Antigravity's live StepUpdate.mcp_tool stream puts the model's toolSummary
  // into step.content and emits it as rawOutput on completion without setting
  // _meta.prompt.
  return (
    !/[\r\n]/.test(trimmed) &&
    !trimmed.startsWith('{') &&
    !trimmed.startsWith('[')
  );
}

export function resolveMcpToolName(
  toolName: string,
  mcpMeta: McpToolMeta
): string {
  const trimmed = toolName.trim();
  const qualified = parseMcpQualifiedName(trimmed);
  if (mcpMeta.tool) {
    if (
      !trimmed ||
      OPAQUE_TOOL_ID.test(trimmed) ||
      canonicalName(trimmed) === 'mcptoolcall' ||
      qualified?.tool === mcpMeta.tool ||
      (mcpMeta.server &&
        (trimmed === `${mcpMeta.server}_${mcpMeta.tool}` ||
          trimmed === `${mcpMeta.server}__${mcpMeta.tool}` ||
          trimmed === `mcp__${mcpMeta.server}__${mcpMeta.tool}` ||
          trimmed === `@${mcpMeta.server}/${mcpMeta.tool}` ||
          trimmed === `${mcpMeta.server}/${mcpMeta.tool}` ||
          trimmed === `${mcpMeta.server}:${mcpMeta.tool}`))
    ) {
      return mcpMeta.tool;
    }
  }
  if (qualified?.tool) {
    return qualified.tool;
  }
  return toolName;
}
