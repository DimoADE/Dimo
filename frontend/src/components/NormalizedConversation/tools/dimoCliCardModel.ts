import type { ToolUseBlock } from '../messageTurnBlocks';

export type DimoCliDomain =
  | 'worker'
  | 'session'
  | 'task'
  | 'worktree'
  | 'browser'
  | 'bot'
  | 'secret'
  | 'pulse'
  | 'workflow'
  | 'skills'
  | 'item'
  | 'env'
  | 'project'
  | 'space'
  | 'group'
  | 'feedback'
  | 'approval'
  | 'cli'
  | 'open'
  | 'serve'
  | 'host'
  | 'agent'
  | 'file'
  | 'terminal'
  | 'connector'
  | 'google'
  | 'slack'
  | 'linear'
  | 'github'
  | 'plugin'
  | 'x';

export type DimoCliPluginTarget =
  | {
      kind: 'namespace';
      raw: string;
      namespace: string;
    }
  | {
      kind: 'canonical';
      raw: string;
      publisher: string;
      pluginId: string;
    };

export type ParsedDimoCliCall = {
  binary: string;
  domain: DimoCliDomain;
  subcommand: string;
  commandKey: string;
  pluginTarget?: DimoCliPluginTarget;
  positionalArgs: string[];
  flags: Record<string, string | boolean | string[]>;
  jsonMode: boolean;
  rawCommand: string;
};

export type DimoCliEnvelopeMeta = {
  operationId?: string;
  hostId?: string;
  durationMs?: number;
  [key: string]: unknown;
};

export type DimoCliEnvelopeError = {
  code: string;
  message: string;
  retryable?: boolean;
  hint?: string;
  violations?: unknown[];
  [key: string]: unknown;
};

export type DimoCliEnvelope =
  | {
      ok: true;
      data: unknown;
      meta?: DimoCliEnvelopeMeta;
    }
  | {
      ok: false;
      error: DimoCliEnvelopeError;
      meta?: DimoCliEnvelopeMeta;
    };

export type SyntheticHostDelegationCall = {
  name: string;
  input: Record<string, unknown>;
};

const KNOWN_DOMAINS = new Set<DimoCliDomain>([
  'worker',
  'session',
  'task',
  'worktree',
  'browser',
  'bot',
  'secret',
  'pulse',
  'workflow',
  'skills',
  'item',
  'env',
  'project',
  'space',
  'group',
  'feedback',
  'approval',
  'cli',
  'open',
  'serve',
  'host',
  'agent',
  'file',
  'terminal',
  'connector',
  'google',
  'slack',
  'linear',
  'github',
  'plugin',
  'x',
]);

const STANDALONE_DOMAINS = new Set<DimoCliDomain>(['open', 'serve']);

const BOOLEAN_FLAGS = new Set([
  'json',
  'pretty',
  'wait',
  'tail',
  'async',
  'help',
  'h',
  'version',
  'V',
  'force',
  'all',
  'quiet',
  'verbose',
  'dry-run',
  'value-stdin',
  'focus',
  'staged',
  'enter',
  'interrupt',
  'headless',
  'refresh',
  'yes',
  'lan',
  'local',
  'rotate-token',
  'idle',
  'screen',
]);

const GLOBAL_VALUE_FLAGS = new Set([
  'env',
  'idempotency-key',
  'retry-launch',
  'timeout',
]);

const SHELL_TOOL_NAMES = new Set([
  'bash',
  'shell',
  'sh',
  'zsh',
  'powershell',
  'pwsh',
  'cmd',
  'runcommand',
  'executecommand',
  'commandexecution',
  'execcommand',
  'runshellcommand',
  'runterminalcommand',
  'runterminalcmd',
  'bashcommand',
  'shellcommand',
  'terminal',
  'execute',
  'exec',
  'localshellcall',
  'shellcall',
]);

const OPAQUE_TOOL_ID =
  /^(?:call_[A-Za-z0-9]{6,}|fc_[A-Za-z0-9]{6,}|tool[-_][A-Za-z0-9]{6,}|toolu_[A-Za-z0-9]{6,}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})(?::\d+)?$/i;

const COMMAND_KEYS = [
  'command',
  'cmd',
  'script',
  'shell_command',
  'commandLine',
  'command_line',
  'CommandLine',
] as const;

const OUTPUT_WRAPPER_KEYS = [
  'stdout',
  'aggregatedOutput',
  'aggregated_output',
  'output',
  'combinedOutput',
  'formatted_output',
  'text',
  'result',
  'value',
] as const;

const DIMO_BINARY_BASENAME = /^dimo(?:-dev)?(?:\.exe)?$/i;
const DIMO_CLI_BIN_ENV_VAR =
  /^(?:\$\{?DIMO_CLI_BIN\}?|%DIMO_CLI_BIN%|\$env:DIMO_CLI_BIN)$/i;
const SHELL_WRAPPER_BASENAME =
  /^(?:bash|sh|zsh|dash|powershell|pwsh|cmd)(?:\.exe)?$/i;
const ENV_ASSIGNMENT = /^[A-Za-z_][A-Za-z0-9_]*=/;

type ShellToken = {
  value: string;
  quoted: boolean;
};

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return Boolean(value && typeof value === 'object' && !Array.isArray(value));
}

function canonicalName(name: string): string {
  return name.replace(/[\s._-]/g, '').toLowerCase();
}

function basenameOf(executable: string): string {
  const parts = executable.split(/[\\/]/);
  return parts[parts.length - 1] ?? executable;
}

function isDimoBinaryToken(token: string): boolean {
  const trimmed = token.trim();
  if (!trimmed) return false;
  if (DIMO_CLI_BIN_ENV_VAR.test(trimmed)) return true;
  return DIMO_BINARY_BASENAME.test(basenameOf(trimmed));
}

/**
 * Split a shell command string into pipeline/chained segments of tokens while
 * respecting POSIX quotes and Windows backslash paths.
 */
function tokenizeShellSegments(command: string): ShellToken[][] {
  const segments: ShellToken[][] = [];
  let currentSegment: ShellToken[] = [];
  let current = '';
  let hasToken = false;
  let wasQuoted = false;
  let quote: '"' | "'" | null = null;

  const flushToken = () => {
    if (hasToken || current.length > 0) {
      currentSegment.push({ value: current, quoted: wasQuoted });
      current = '';
      hasToken = false;
      wasQuoted = false;
    }
  };

  const flushSegment = () => {
    flushToken();
    if (currentSegment.length > 0) {
      segments.push(currentSegment);
      currentSegment = [];
    }
  };

  for (let i = 0; i < command.length; i += 1) {
    const ch = command[i];
    const next = command[i + 1];

    if (quote === "'") {
      if (ch === "'") {
        quote = null;
      } else {
        current += ch;
      }
      continue;
    }

    if (quote === '"') {
      if (ch === '"') {
        quote = null;
      } else if (ch === '\\' && (next === '"' || next === '\\')) {
        current += next;
        i += 1;
      } else {
        current += ch;
      }
      continue;
    }

    if (ch === "'" || ch === '"') {
      quote = ch;
      hasToken = true;
      wasQuoted = true;
      continue;
    }

    if (ch === '\n' || ch === '\r' || ch === ';') {
      flushSegment();
      continue;
    }

    if (ch === '&' && next === '&') {
      flushSegment();
      i += 1;
      continue;
    }

    if (ch === '|') {
      flushSegment();
      if (next === '|') i += 1;
      continue;
    }

    if (ch === ' ' || ch === '\t') {
      flushToken();
      continue;
    }

    // Preserve Windows path backslashes (e.g. C:\Users\dev\dimo.exe) while
    // still honoring escaped whitespace or quotes in POSIX shells.
    if (ch === '\\' && (next === ' ' || next === '"' || next === "'")) {
      current += next;
      hasToken = true;
      i += 1;
      continue;
    }

    current += ch;
    hasToken = true;
  }

  flushSegment();
  return segments;
}

function stripRedirectionTokens(tokens: ShellToken[]): ShellToken[] {
  const result: ShellToken[] = [];
  for (let i = 0; i < tokens.length; i += 1) {
    const token = tokens[i];
    if (!token.quoted) {
      if (/^(?:\d?>&?\d?|\d?>>|<)$/.test(token.value)) {
        if (!/&\d$/.test(token.value)) {
          i += 1;
        }
        continue;
      }
      if (/^\d?>>?\S+/.test(token.value)) {
        continue;
      }
    }
    result.push(token);
  }
  return result;
}

function unwrapShellWrapperCommand(tokens: ShellToken[]): string | null {
  if (tokens.length < 2) return null;
  const base = basenameOf(tokens[0].value);
  if (!SHELL_WRAPPER_BASENAME.test(base)) return null;

  for (let i = 1; i < tokens.length - 1; i += 1) {
    const flag = tokens[i].value.toLowerCase();
    if (
      flag === '-c' ||
      flag === '-lc' ||
      flag === '-ic' ||
      flag === '-cl' ||
      flag === '/c' ||
      flag === '-command'
    ) {
      return tokens
        .slice(i + 1)
        .map((t) => t.value)
        .join(' ');
    }
  }
  return null;
}

function addFlag(
  flags: Record<string, string | boolean | string[]>,
  key: string,
  value: string | boolean
) {
  const existing = flags[key];
  if (existing === undefined) {
    flags[key] = value;
    return;
  }
  if (typeof value === 'string') {
    if (typeof existing === 'string') {
      flags[key] = [existing, value];
      return;
    }
    if (Array.isArray(existing)) {
      flags[key] = [...existing, value];
      return;
    }
  }
  flags[key] = value;
}

const PLUGIN_NAMESPACE_PATTERN = /^[a-z][a-z0-9-]{1,63}$/;
const PLUGIN_ID_SEGMENT_PATTERN = /^[a-z0-9][a-z0-9._-]*$/;

function parsePluginTarget(raw: string): DimoCliPluginTarget | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (trimmed.includes('/')) {
    const parts = trimmed.split('/');
    if (parts.length !== 2) return null;
    const publisher = parts[0].toLowerCase();
    const pluginId = parts[1].toLowerCase();
    if (
      !PLUGIN_ID_SEGMENT_PATTERN.test(publisher) ||
      !PLUGIN_ID_SEGMENT_PATTERN.test(pluginId)
    ) {
      return null;
    }
    return {
      kind: 'canonical',
      raw: `${publisher}/${pluginId}`,
      publisher,
      pluginId,
    };
  }
  const namespace = trimmed.toLowerCase();
  if (!PLUGIN_NAMESPACE_PATTERN.test(namespace)) {
    return null;
  }
  return {
    kind: 'namespace',
    raw: namespace,
    namespace,
  };
}

function parseDimoSegment(
  rawTokens: ShellToken[],
  rawCommand: string,
  depth: number
): ParsedDimoCliCall | null {
  const cleaned = stripRedirectionTokens(rawTokens);
  if (cleaned.length === 0) return null;

  let startIndex = 0;
  // PowerShell call operator `& "C:\path\dimo.exe" ...`
  if (
    !cleaned[startIndex].quoted &&
    cleaned[startIndex].value === '&' &&
    cleaned.length > 1
  ) {
    startIndex += 1;
  }

  // Leading env assignments: `DIMO_HOST_URL=... dimo ...`
  while (
    startIndex < cleaned.length &&
    !cleaned[startIndex].quoted &&
    ENV_ASSIGNMENT.test(cleaned[startIndex].value)
  ) {
    startIndex += 1;
  }

  const tokens = cleaned.slice(startIndex);
  if (tokens.length === 0) return null;

  // Unwrap `bash -lc "dimo ..."` / `powershell -Command "dimo ..."`
  if (depth < 3) {
    const wrapped = unwrapShellWrapperCommand(tokens);
    if (wrapped) {
      const inner = parseDimoCliCommandInternal(wrapped, depth + 1);
      if (inner) {
        return { ...inner, rawCommand };
      }
    }
  }

  const binary = tokens[0].value;
  if (!isDimoBinaryToken(binary)) return null;

  const flags: Record<string, string | boolean | string[]> = {};
  const positionalArgs: string[] = [];
  let domain: DimoCliDomain | null = null;
  let pluginTarget: DimoCliPluginTarget | null = null;
  let subcommand: string | null = null;
  let afterDoubleDash = false;

  for (let i = 1; i < tokens.length; i += 1) {
    const token = tokens[i];
    const value = token.value;

    if (afterDoubleDash) {
      positionalArgs.push(value);
      continue;
    }

    if (!token.quoted && value === '--') {
      afterDoubleDash = true;
      continue;
    }

    if (!token.quoted && value.startsWith('--') && value.length > 2) {
      const eqIndex = value.indexOf('=');
      if (eqIndex > 2) {
        const flagName = value.slice(2, eqIndex);
        const flagVal = value.slice(eqIndex + 1);
        addFlag(flags, flagName, flagVal);
        continue;
      }
      const flagName = value.slice(2);
      if (BOOLEAN_FLAGS.has(flagName)) {
        addFlag(flags, flagName, true);
        continue;
      }
      const nextToken = tokens[i + 1];
      const inCommandScope =
        domain !== null && (domain !== 'x' || pluginTarget !== null);
      const expectsValueBeforeCommand =
        !inCommandScope && GLOBAL_VALUE_FLAGS.has(flagName);
      const nextIsValue =
        nextToken !== undefined &&
        (nextToken.quoted ||
          nextToken.value === '-' ||
          !nextToken.value.startsWith('-'));
      if (nextIsValue && (inCommandScope || expectsValueBeforeCommand)) {
        addFlag(flags, flagName, nextToken.value);
        i += 1;
      } else {
        addFlag(flags, flagName, true);
      }
      continue;
    }

    if (
      !token.quoted &&
      value.startsWith('-') &&
      value.length > 1 &&
      value !== '-'
    ) {
      const eqIndex = value.indexOf('=');
      if (eqIndex > 1) {
        const flagName = value.slice(1, eqIndex);
        addFlag(flags, flagName, value.slice(eqIndex + 1));
        continue;
      }
      const flagName = value.slice(1);
      if (BOOLEAN_FLAGS.has(flagName)) {
        addFlag(flags, flagName, true);
        continue;
      }
      const nextToken = tokens[i + 1];
      const inCommandScope =
        domain !== null && (domain !== 'x' || pluginTarget !== null);
      const nextIsValue =
        nextToken !== undefined &&
        (nextToken.quoted ||
          nextToken.value === '-' ||
          !nextToken.value.startsWith('-'));
      if (nextIsValue && inCommandScope) {
        addFlag(flags, flagName, nextToken.value);
        i += 1;
      } else {
        addFlag(flags, flagName, true);
      }
      continue;
    }

    if (domain === null) {
      const lower = value.toLowerCase() as DimoCliDomain;
      if (!KNOWN_DOMAINS.has(lower)) {
        return null;
      }
      domain = lower;
      continue;
    }

    if (domain === 'x' && pluginTarget === null) {
      const parsedTarget = parsePluginTarget(value);
      if (!parsedTarget) {
        return null;
      }
      pluginTarget = parsedTarget;
      continue;
    }

    if (!STANDALONE_DOMAINS.has(domain) && subcommand === null) {
      subcommand = value.toLowerCase();
      continue;
    }

    positionalArgs.push(value);
  }

  if (!domain) return null;

  if (domain === 'x') {
    if (!pluginTarget || !subcommand) return null;
    return {
      binary,
      domain,
      subcommand,
      commandKey: `x ${pluginTarget.raw} ${subcommand}`,
      pluginTarget,
      positionalArgs,
      flags,
      jsonMode: flags.json === true,
      rawCommand,
    };
  }

  if (STANDALONE_DOMAINS.has(domain)) {
    return {
      binary,
      domain,
      subcommand: '',
      commandKey: domain,
      positionalArgs,
      flags,
      jsonMode: flags.json === true,
      rawCommand,
    };
  }

  if (!subcommand) return null;

  return {
    binary,
    domain,
    subcommand,
    commandKey: `${domain} ${subcommand}`,
    positionalArgs,
    flags,
    jsonMode: flags.json === true,
    rawCommand,
  };
}

function parseDimoCliCommandInternal(
  command: string,
  depth: number
): ParsedDimoCliCall | null {
  const trimmed = command.trim();
  if (!trimmed) return null;
  const segments = tokenizeShellSegments(trimmed);
  for (const segment of segments) {
    const parsed = parseDimoSegment(segment, trimmed, depth);
    if (parsed) return parsed;
  }
  return null;
}

/**
 * Parse a shell command string into a structured `ParsedDimoCliCall` if it
 * invokes the bundled `dimo` / `dimo.exe` / `dimo-dev` CLI.
 */
export function parseDimoCliCommand(command: string): ParsedDimoCliCall | null {
  return parseDimoCliCommandInternal(command, 0);
}

function coerceEnvelope(value: unknown): DimoCliEnvelope | null {
  if (!isPlainObject(value)) return null;
  if (typeof value.ok !== 'boolean') return null;

  const meta = isPlainObject(value.meta)
    ? (value.meta as DimoCliEnvelopeMeta)
    : undefined;

  if (value.ok === true) {
    if (!('data' in value)) return null;
    return {
      ok: true,
      data: value.data,
      ...(meta ? { meta } : {}),
    };
  }

  const errorObj = value.error;
  if (
    !isPlainObject(errorObj) ||
    typeof errorObj.code !== 'string' ||
    typeof errorObj.message !== 'string'
  ) {
    return null;
  }

  return {
    ok: false,
    error: errorObj as DimoCliEnvelopeError,
    ...(meta ? { meta } : {}),
  };
}

const ANSI_ESCAPE = new RegExp(
  `${String.fromCharCode(27)}\\[[0-9;]*[A-Za-z]`,
  'g'
);

function findBalancedJsonEnd(text: string, startIndex: number): number {
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = startIndex; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === '\\') {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
    } else if (ch === '{') {
      depth += 1;
    } else if (ch === '}') {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function parseEnvelopeFromText(
  text: string,
  depth: number
): DimoCliEnvelope | null {
  if (depth > 4) return null;
  const cleaned = text.replace(ANSI_ESCAPE, '').trim();
  if (!cleaned) return null;

  try {
    const parsed: unknown = JSON.parse(cleaned);
    const direct = coerceEnvelope(parsed);
    if (direct) return direct;

    if (isPlainObject(parsed)) {
      for (const key of OUTPUT_WRAPPER_KEYS) {
        const inner = parsed[key];
        if (typeof inner === 'string') {
          const unwrapped = parseEnvelopeFromText(inner, depth + 1);
          if (unwrapped) return unwrapped;
        } else {
          const directInner = coerceEnvelope(inner);
          if (directInner) return directInner;
        }
      }
    }
    return null;
  } catch {
    // Fall through to scanning embedded JSON objects.
  }

  // Handle shell stdout with leading warning lines and/or trailing footer text.
  for (
    let idx = cleaned.lastIndexOf('{');
    idx >= 0;
    idx = cleaned.lastIndexOf('{', idx - 1)
  ) {
    const endIdx = findBalancedJsonEnd(cleaned, idx);
    if (endIdx < 0) continue;
    const candidate = cleaned.slice(idx, endIdx + 1);
    if (!candidate.includes('"ok"')) continue;
    try {
      const parsed: unknown = JSON.parse(candidate);
      const envelope = coerceEnvelope(parsed);
      if (envelope) return envelope;
    } catch {
      // Keep scanning earlier '{' offsets.
    }
  }

  return null;
}

/**
 * Safely parse a `dimo --json` stdout envelope (`{ ok: true, data }` or
 * `{ ok: false, error: { code, message } }`), including shell wrapper JSON.
 */
export function parseDimoCliEnvelope(
  outputText: string | null | undefined
): DimoCliEnvelope | null {
  if (!outputText) return null;
  return parseEnvelopeFromText(outputText, 0);
}

function parseInputObject(use: ToolUseBlock): Record<string, unknown> | null {
  if (!use.input_preview) return null;
  try {
    let parsed: unknown = JSON.parse(use.input_preview);
    if (
      isPlainObject(parsed) &&
      Object.keys(parsed).length === 1 &&
      typeof parsed.preview === 'string'
    ) {
      try {
        parsed = JSON.parse(parsed.preview);
      } catch {
        return null;
      }
    }
    return isPlainObject(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

function readCommandFromRecord(record: Record<string, unknown>): string | null {
  for (const key of COMMAND_KEYS) {
    const value = record[key];
    if (typeof value === 'string' && value.trim()) {
      return value;
    }
    if (Array.isArray(value) && value.length > 0) {
      const parts = value.filter(
        (item): item is string => typeof item === 'string'
      );
      if (parts.length > 0) {
        return parts
          .map((part) =>
            /[\s"'|&;<>]/.test(part) ? JSON.stringify(part) : part
          )
          .join(' ');
      }
    }
  }
  return null;
}

function extractCommandField(use: ToolUseBlock): string | null {
  const input = parseInputObject(use);
  if (!input) return null;

  const direct = readCommandFromRecord(input);
  if (direct) return direct;

  if (isPlainObject(input.arguments)) {
    const fromArgs = readCommandFromRecord(input.arguments);
    if (fromArgs) return fromArgs;
  }

  if (isPlainObject(input.input)) {
    const fromInput = readCommandFromRecord(input.input);
    if (fromInput) return fromInput;
  }

  return null;
}

function extractShellCommand(use: ToolUseBlock): string | null {
  const canonical = canonicalName(use.tool_name);
  const isShellTool =
    SHELL_TOOL_NAMES.has(canonical) ||
    use.kind === 'execute' ||
    OPAQUE_TOOL_ID.test(use.tool_name);
  if (!isShellTool) return null;

  return extractCommandField(use);
}

/**
 * Inspect a `ToolUseBlock` and parse it if it is a shell/command invocation of
 * the Dimo CLI.
 */
export function extractDimoCliToolCall(
  use: ToolUseBlock
): ParsedDimoCliCall | null {
  const command = extractShellCommand(use);
  if (command) {
    return parseDimoCliCommand(command);
  }
  // Fallback for ACP adapters that rewrite shell `ToolCall.title` to human
  // prose with `kind: "other"`: inspect structured command fields strictly
  // through `parseDimoCliCommand` (which requires an explicit `dimo` binary +
  // known domain/subcommand, preventing false positives).
  const isAcpRewrittenShellTitle =
    use.kind === 'other' ||
    (use.kind == null && /\s/.test(use.tool_name.trim()));
  if (!isAcpRewrittenShellTitle) return null;
  const candidate = extractCommandField(use);
  if (!candidate) return null;
  return parseDimoCliCommand(candidate);
}

function flagString(
  flags: ParsedDimoCliCall['flags'],
  ...keys: string[]
): string | null {
  for (const key of keys) {
    const val = flags[key];
    if (typeof val === 'string' && val.trim()) return val;
    if (Array.isArray(val) && val.length > 0 && val[0].trim()) return val[0];
  }
  return null;
}

/**
 * Map Dimo CLI delegation/worker shell calls onto synthetic host delegation
 * tool envelopes so existing delegation & lifecycle card rendering works
 * identically across MCP and CLI-first sessions.
 */
export function mapDimoCliToSyntheticDelegation(
  use: ToolUseBlock
): SyntheticHostDelegationCall | null {
  const parsed = extractDimoCliToolCall(use);
  if (!parsed) return null;

  const { domain, subcommand, flags, positionalArgs } = parsed;

  const isWorktreeCreateDelegation =
    domain === 'worktree' &&
    subcommand === 'create' &&
    Boolean(
      flagString(flags, 'agent', 'a') && flagString(flags, 'prompt', 'p')
    );

  if (
    (domain === 'task' && subcommand === 'delegate') ||
    (domain === 'worker' &&
      (subcommand === 'dispatch' || subcommand === 'batch-dispatch')) ||
    (domain === 'session' &&
      (subcommand === 'launch' || subcommand === 'create')) ||
    isWorktreeCreateDelegation
  ) {
    const agent = flagString(flags, 'agent', 'a');
    const model = flagString(flags, 'model', 'm');
    const prompt =
      flagString(flags, 'prompt', 'p', 'title') ??
      (domain === 'worker' && subcommand === 'batch-dispatch'
        ? (flagString(flags, 'file', 'batch-file') ?? 'Batch worker dispatch')
        : null);
    const project = flagString(flags, 'project');
    const worktree = flagString(flags, 'worktree');
    const env = flagString(flags, 'env');
    const item = flagString(flags, 'item');
    const role = flagString(flags, 'role');
    const branch = flagString(flags, 'branch');
    const baseRef = flagString(flags, 'base-ref');
    const wake = flagString(flags, 'wake');
    const batchFile = flagString(flags, 'batch-file', 'file');

    const input: Record<string, unknown> = {};
    if (agent) {
      input.target = {
        agent_id: agent,
        ...(model ? { model } : {}),
      };
      input.agent_id = agent;
      input.agent_type = agent;
    }
    if (model) input.model = model;
    if (prompt) {
      input.task = prompt;
      input.prompt = prompt;
    }
    if (project) input.project_id = project;
    if (worktree) input.worktree = worktree;
    if (env) input.env = env;
    if (item) input.item_id = item;
    if (role) input.role = role;
    if (branch) input.branch = branch;
    if (baseRef) input.base_ref = baseRef;
    if (wake) input.wake = wake;
    if (batchFile) input.batch_file = batchFile;

    return {
      name:
        domain === 'worker' && subcommand === 'batch-dispatch'
          ? 'worker_batch_dispatch'
          : domain === 'worker' && subcommand === 'dispatch'
            ? 'worker_dispatch'
            : 'delegate_task',
      input,
    };
  }

  if (
    (domain === 'task' && subcommand === 'status') ||
    (domain === 'worker' && subcommand === 'inspect')
  ) {
    const id =
      positionalArgs[0] ??
      flagString(flags, 'task', 'task-id', 'run-id', 'worker', 'worker-run-id');
    const input: Record<string, unknown> = {};
    if (id) {
      input.task_id = id;
      input.run_id = id;
      if (domain === 'worker') {
        input.worker_run_id = id;
      }
    }
    if (flags.wait === true) {
      input.wait = true;
    }
    return {
      name: 'task_status',
      input,
    };
  }

  if (
    (domain === 'task' && subcommand === 'cancel') ||
    (domain === 'worker' && subcommand === 'cancel')
  ) {
    const id =
      positionalArgs[0] ??
      flagString(flags, 'task', 'task-id', 'run-id', 'worker', 'worker-run-id');
    const reason = flagString(flags, 'reason');
    const input: Record<string, unknown> = {};
    if (id) {
      input.task_id = id;
      input.run_id = id;
      if (domain === 'worker') {
        input.worker_run_id = id;
      }
    }
    if (reason) input.reason = reason;
    return {
      name: 'task_cancel',
      input,
    };
  }

  return null;
}
