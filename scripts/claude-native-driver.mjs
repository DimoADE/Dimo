#!/usr/bin/env node

import { realpathSync } from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { pathToFileURL } from 'node:url';

import {
  buildClaudeCliArgs,
  createClaudeCliSdkFallback,
  isWindowsBatchScript,
  resolveClaudeCliExecutable,
  spawnClaudeProcess,
  unwrapClaudeCliExecutable,
} from './claude-native-cli.mjs';
import {
  CACHE_TTL_1H_MS,
  CACHE_TTL_5M_MS,
  PromptCacheTtlTracker,
  buildSdkContentBlocks,
  extractMessageUsage,
  extractNormalizedUsage,
  extractRateLimitInfo,
  isOfficialAnthropicSession,
  isPlaceholderSessionId,
  normalizeClaudeContextUsageReport,
  normalizeSdkEvent,
  readBoolean,
  readFiniteNumber,
  readString,
} from './claude-native-events.mjs';
import {
  assembleClaudeModelList,
  discoverClaudeModels,
  readClaudeSettingsEnv,
  resolveLocalClaudeModels,
} from './claude-native-models.mjs';

export {
  CACHE_TTL_1H_MS,
  CACHE_TTL_5M_MS,
  PromptCacheTtlTracker,
  buildClaudeCliArgs,
  buildSdkContentBlocks,
  createClaudeCliSdkFallback,
  extractNormalizedUsage,
  extractRateLimitInfo,
  isOfficialAnthropicSession,
  isPlaceholderSessionId,
  normalizeClaudeContextUsageReport,
  normalizeSdkEvent,
  resolveClaudeCliExecutable,
  unwrapClaudeCliExecutable,
};

export const PROBE_OK = 'claude-native-driver:ok';

const CONTEXT_USAGE_TIMEOUT_MS = 5_000;
const JSONRPC_PARSE_ERROR = -32700;
const JSONRPC_INVALID_REQUEST = -32600;
const JSONRPC_METHOD_NOT_FOUND = -32601;
const JSONRPC_INVALID_PARAMS = -32602;
const JSONRPC_ENGINE_ERROR = -32000;

const normalizeAdditionalDirectories = (raw) =>
  Array.isArray(raw) ? [...new Set(raw.map(readString).filter(Boolean))] : [];
const additionalDirectoriesKey = (dirs) => [...dirs].sort().join('\0');

const VALID_PERMISSION_MODES = new Set([
  'default',
  'acceptEdits',
  'bypassPermissions',
  'plan',
  'dontAsk',
  'auto',
]);
const VALID_EFFORTS = new Set(['low', 'medium', 'high', 'xhigh', 'max']);

export const DIMO_CLI_ALLOWED_TOOLS = [
  'Bash(dimo *)',
  'Bash(dimo.exe *)',
  'Bash(dimo-dev *)',
  'Bash(dimo-dev.exe *)',
];

const ALLOWED_DIMO_CLI_BASENAMES = new Set([
  'dimo',
  'dimo.exe',
  'dimo-dev',
  'dimo-dev.exe',
]);
const UNQUOTED_FORBIDDEN_SHELL_CHARS = new Set([';', '&', '|', '`', '>', '<', '(', ')']);
const DIMO_GLOBAL_BOOL_FLAGS = new Set(['--json', '--pretty', '--help', '-h', '-V']);
const DIMO_GLOBAL_VALUE_FLAGS = new Set([
  '--env',
  '--idempotency-key',
  '--retry-launch',
  '--timeout',
]);

function normalizeCliPathForCompare(raw) {
  const cleaned = readString(raw);
  if (!cleaned) return null;
  const unified = cleaned.replace(/\\/g, '/');
  const isWinPath = process.platform === 'win32' || /^[a-zA-Z]:\//.test(unified);
  return isWinPath ? unified.toLowerCase() : unified;
}

function tokenizeSafeShellCommand(command) {
  if (typeof command !== 'string') return null;
  if (/[\r\n\0]/.test(command)) return null;

  let rest = command.trim();
  if (!rest) return null;

  if (process.platform === 'win32' && /^&\s+/.test(rest)) {
    rest = rest.replace(/^&\s+/, '');
  }

  const tokens = [];
  let current = '';
  let inToken = false;
  let quote = null;

  for (let i = 0; i < rest.length; i += 1) {
    const ch = rest[i];
    const next = rest[i + 1];

    if (quote === null) {
      if (/\s/.test(ch)) {
        if (inToken) {
          tokens.push(current);
          current = '';
          inToken = false;
        }
        continue;
      }
      if (UNQUOTED_FORBIDDEN_SHELL_CHARS.has(ch) || (ch === '$' && next === '(')) {
        return null;
      }
      if (ch === "'" || ch === '"') {
        quote = ch;
        inToken = true;
        continue;
      }
      current += ch;
      inToken = true;
    } else if (quote === "'") {
      if (ch === "'") {
        quote = null;
      } else {
        current += ch;
      }
    } else {
      // Double-quoted strings still expand $(...) and `...` in bash/PowerShell.
      if (ch === '`' || (ch === '$' && next === '(')) {
        return null;
      }
      if (ch === '"') {
        quote = null;
      } else {
        current += ch;
      }
    }
  }

  if (quote !== null) return null;
  if (inToken) tokens.push(current);
  return tokens.length > 0 ? tokens : null;
}

function parseSafeDimoCliCommand(command, dimoCliBin) {
  const tokens = tokenizeSafeShellCommand(command);
  if (!tokens) return null;

  const exeToken = tokens[0];
  if (!exeToken) return null;
  const exeBasename = exeToken.split(/[/\\]/).pop()?.toLowerCase() ?? '';
  const normalizedBin = normalizeCliPathForCompare(dimoCliBin);
  const matchesBasename = ALLOWED_DIMO_CLI_BASENAMES.has(exeBasename);
  const matchesExactBin = Boolean(
    normalizedBin && normalizeCliPathForCompare(exeToken) === normalizedBin
  );
  if (!matchesBasename && !matchesExactBin) return null;

  const args = tokens.slice(1);
  const positionals = [];
  let firstUnknownFlagDepth = Infinity;
  let hasHelpOrVersion = false;
  let afterDoubleDash = false;

  for (let i = 0; i < args.length; i += 1) {
    const tok = args[i];
    if (afterDoubleDash) {
      positionals.push(tok);
      continue;
    }
    if (tok === '--') {
      afterDoubleDash = true;
      continue;
    }
    if (tok === '-h' || tok === '--help' || tok === '-V') {
      hasHelpOrVersion = true;
      continue;
    }
    if (tok === '--version' && positionals.length === 0) {
      hasHelpOrVersion = true;
      continue;
    }
    if (tok.startsWith('--')) {
      const eqIdx = tok.indexOf('=');
      const flagName = eqIdx >= 0 ? tok.slice(0, eqIdx) : tok;
      if (DIMO_GLOBAL_BOOL_FLAGS.has(flagName)) {
        continue;
      }
      if (DIMO_GLOBAL_VALUE_FLAGS.has(flagName)) {
        if (eqIdx < 0) i += 1;
        continue;
      }
      if (eqIdx < 0) {
        firstUnknownFlagDepth = Math.min(firstUnknownFlagDepth, positionals.length);
      }
      continue;
    }
    if (tok.startsWith('-') && tok !== '-') {
      firstUnknownFlagDepth = Math.min(firstUnknownFlagDepth, positionals.length);
      continue;
    }
    positionals.push(tok);
  }

  const p0 = positionals[0]?.toLowerCase() ?? '';
  const p1 = positionals[1]?.toLowerCase() ?? '';
  const p2 = positionals[2]?.toLowerCase() ?? '';

  // Reject `dimo cli install` / `dimo cli uninstall` from silent auto-approval.
  if (p0 === 'cli' && (p1 === 'install' || p1 === 'uninstall')) {
    return null;
  }
  if (firstUnknownFlagDepth < 2) {
    for (let i = 0; i < positionals.length - 1; i += 1) {
      const cur = positionals[i].toLowerCase();
      const nxt = positionals[i + 1].toLowerCase();
      if (cur === 'cli' && (nxt === 'install' || nxt === 'uninstall')) {
        return null;
      }
    }
  }

  return { p0, p1, p2, firstUnknownFlagDepth, hasHelpOrVersion };
}

export function isSafeDimoCliBashCommand(command, dimoCliBin) {
  return parseSafeDimoCliCommand(command, dimoCliBin) !== null;
}

export function isReadOnlyDimoCliBashCommand(command, dimoCliBin) {
  const parsed = parseSafeDimoCliCommand(command, dimoCliBin);
  if (!parsed) return false;

  const { p0, p1, p2, firstUnknownFlagDepth, hasHelpOrVersion } = parsed;
  if (!p0) return hasHelpOrVersion && firstUnknownFlagDepth >= 1;
  if (firstUnknownFlagDepth < 1) return false;
  if (p0 === 'help' || p0 === 'skills' || p0 === 'env') return true;

  if (firstUnknownFlagDepth < 2) return false;
  if (p0 === 'item') return p1 === 'list';
  if (p0 === 'worker') return p1 === 'inspect';
  if (p0 === 'session') return p1 === 'list' || p1 === 'read' || p1 === 'info';
  if (p0 === 'project') return p1 === 'list' || p1 === 'read';
  if (p0 === 'worktree') return p1 === 'status';
  if (p0 === 'browser') return p1 === 'tabs' || p1 === 'snapshot' || p1 === 'console';
  if (p0 === 'pulse') return p1 === 'catalog';
  if (p0 === 'workflow') {
    return p1 === 'catalog' || p1 === 'read' || p1 === 'validate' || p1 === 'inspect';
  }
  if (p0 === 'group') return p1 === 'list' || p1 === 'get';
  if (p0 === 'space') return p1 === 'list' || p1 === 'read';
  if (p0 === 'bot') {
    if (p1 === 'list' || p1 === 'get') return true;
    if (firstUnknownFlagDepth < 3) return false;
    if (p1 === 'memory') return p2 === 'read' || p2 === 'search';
    if (p1 === 'automation') return p2 === 'list';
    return false;
  }
  return false;
}

function rpcError(code, message) {
  const err = new Error(message);
  err.rpcCode = code;
  return err;
}

function toPermissionMode(value) {
  return VALID_PERMISSION_MODES.has(value) ? value : undefined;
}

function toEffort(value) {
  if (value === 'extra_high') return 'xhigh';
  return VALID_EFFORTS.has(value) ? value : undefined;
}

function applyClaudeExecutableToSdkOptions(options, rawExecutable, env, { isCliFallback = false } = {}) {
  const cleaned = readString(rawExecutable);
  if (!cleaned) return;
  const resolved =
    unwrapClaudeCliExecutable(cleaned) ??
    resolveClaudeCliExecutable({
      env,
      options: { pathToClaudeCodeExecutable: cleaned },
    }) ??
    cleaned;
  options.pathToClaudeCodeExecutable = resolved;
  const lower = resolved.toLowerCase();
  if (
    !isCliFallback &&
    ((process.platform === 'win32' && isWindowsBatchScript(resolved)) || lower.endsWith('.cjs'))
  ) {
    options.spawnClaudeCodeProcess = (spawnSpec) => spawnClaudeProcess(spawnSpec);
  }
}

export async function resolveClaudeAgentSdk({ env = process.env, cwd } = {}) {
  if (readString(env?.DIMO_FORCE_CLAUDE_CLI_FALLBACK) === '1') {
    return createClaudeCliSdkFallback({ env });
  }

  const candidates = [];
  const explicitSdkPath = readString(env?.DIMO_CLAUDE_SDK_PATH);
  if (explicitSdkPath) candidates.push(explicitSdkPath);

  const managedAgentDir = readString(env?.DIMO_CLAUDE_AGENT_DIR);
  if (managedAgentDir) {
    candidates.push(
      path.join(managedAgentDir, 'node_modules', '@anthropic-ai', 'claude-agent-sdk')
    );
  }

  const home = readString(env?.USERPROFILE ?? env?.HOME) ?? os.homedir();
  const appData = readString(env?.APPDATA) ?? (home ? path.join(home, 'AppData', 'Roaming') : null);
  if (appData) {
    const npmModules = path.join(appData, 'npm', 'node_modules');
    candidates.push(path.join(npmModules, '@anthropic-ai', 'claude-agent-sdk'));
    candidates.push(
      path.join(
        npmModules,
        '@agentclientprotocol',
        'claude-agent-acp',
        'node_modules',
        '@anthropic-ai',
        'claude-agent-sdk'
      )
    );
  }
  if (home) {
    const localModules = path.join(home, '.local', 'lib', 'node_modules');
    candidates.push(path.join(localModules, '@anthropic-ai', 'claude-agent-sdk'));
    candidates.push(
      path.join(
        localModules,
        '@agentclientprotocol',
        'claude-agent-acp',
        'node_modules',
        '@anthropic-ai',
        'claude-agent-sdk'
      )
    );
  }

  const req = createRequire(import.meta.url);
  for (const candidate of candidates) {
    try {
      if (candidate.startsWith('file://')) return await import(candidate);
      return await import(pathToFileURL(req.resolve(candidate)).href);
    } catch {
      try {
        return await import(pathToFileURL(path.resolve(candidate)).href);
      } catch {
        // Continue to next resolution candidate.
      }
    }
  }

  if (cwd) {
    try {
      const cwdReq = createRequire(path.join(cwd, 'package.json'));
      const resolved = cwdReq.resolve('@anthropic-ai/claude-agent-sdk');
      return await import(pathToFileURL(resolved).href);
    } catch {
      // Fall through to standard import or CLI fallback.
    }
  }

  try {
    return await import('@anthropic-ai/claude-agent-sdk');
  } catch {
    return createClaudeCliSdkFallback({ env });
  }
}

class LivePromptStream {
  constructor(initialMessage) {
    this.queue = initialMessage ? [initialMessage] : [];
    this.waiters = [];
    this.closed = false;
  }

  push(message) {
    if (this.closed) return false;
    const waiter = this.waiters.shift();
    if (waiter) waiter({ value: message, done: false });
    else this.queue.push(message);
    return true;
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    while (this.waiters.length > 0) {
      this.waiters.shift()({ value: undefined, done: true });
    }
  }

  [Symbol.asyncIterator]() {
    return {
      next: () => {
        if (this.queue.length > 0) {
          return Promise.resolve({ value: this.queue.shift(), done: false });
        }
        if (this.closed) {
          return Promise.resolve({ value: undefined, done: true });
        }
        return new Promise((resolve) => this.waiters.push(resolve));
      },
      return: () => {
        this.close();
        return Promise.resolve({ value: undefined, done: true });
      },
    };
  }
}

function buildUserMessage(params) {
  return {
    type: 'user',
    parent_tool_use_id: null,
    message: { role: 'user', content: buildSdkContentBlocks(params) },
  };
}

function detectSlashCommand(params) {
  if (Array.isArray(params.images) && params.images.length > 0) return undefined;
  if (Array.isArray(params.blocks) && params.blocks.some((b) => b?.type === 'image')) {
    return undefined;
  }
  const text =
    typeof params.text === 'string'
      ? params.text
      : Array.isArray(params.blocks) &&
          params.blocks.length === 1 &&
          params.blocks[0]?.type === 'text'
        ? String(params.blocks[0].text ?? '')
        : '';
  return /^\s*\/([A-Za-z0-9:_-]+)(?:\s+([\s\S]*))?\s*$/.test(text) ? text.trim() : undefined;
}

function extractMessageModel(message) {
  if (!message || typeof message !== 'object') return undefined;
  const direct = readString(
    message.served_model ??
      message.servedModel ??
      message.model ??
      message.message?.model ??
      (message.type === 'stream_event'
        ? message.event?.message?.model ?? message.event?.model
        : undefined)
  );
  if (direct) return direct;
  if (message.modelUsage && typeof message.modelUsage === 'object') {
    for (const key of Object.keys(message.modelUsage)) {
      const cleaned = readString(key);
      if (cleaned) return cleaned;
    }
  }
  return undefined;
}

export class ClaudeNativeSidecarServer {
  constructor({
    sendMessage,
    env = process.env,
    sdkLoader = resolveClaudeAgentSdk,
    now = Date.now,
    fetchImpl = globalThis.fetch,
  }) {
    this.sendMessage = sendMessage;
    this.baseEnv = { ...env };
    this.sdkLoader = sdkLoader;
    this.now = now;
    this.fetchImpl = fetchImpl;
    this.sdkPromise = null;
    this.config = {
      workspaceId: null,
      workingDir: process.cwd(),
      model: undefined,
      effort: undefined,
      permissionMode: undefined,
      auth: {},
      env: {},
      configOverrides: {},
      mcpServers: {},
      additionalDirectories: [],
      allowedTools: [],
      cacheTtl: '5m',
    };
    this.officialSession = isOfficialAnthropicSession({ env: this.baseEnv });
    this.cacheTracker = new PromptCacheTtlTracker({
      officialSession: this.officialSession,
      now: this.now,
    });
    this.latestRateLimits = null;
    this.activeTurn = null;
    this.pendingPermissions = new Map();
    this.pendingQuestions = new Map();
    this.pendingSessionState = new Map();
    this.establishedSessions = new Set();
    this.sessionAdditionalDirectories = new Map();
    this.lastAdditionalDirectoriesRefreshed = false;
    this.permissionSeq = 0;
    this.questionSeq = 0;
    this.emittedLiveModels = false;
  }

  emitEvent(event) {
    this.sendMessage({ jsonrpc: '2.0', method: 'engine/event', params: event });
  }

  respondResult(id, result) {
    if (id !== undefined) this.sendMessage({ jsonrpc: '2.0', id, result });
  }

  respondError(id, code, message, data) {
    if (id === undefined) return;
    const error = { code, message, ...(data !== undefined ? { data } : {}) };
    this.sendMessage({ jsonrpc: '2.0', id, error });
  }

  async getSdk() {
    if (!this.sdkPromise) {
      this.sdkPromise = Promise.resolve(
        this.sdkLoader({
          env: { ...this.baseEnv, ...this.config.env },
          cwd: this.config.workingDir,
        })
      ).catch((err) => {
        this.sdkPromise = null;
        throw err;
      });
    }
    return this.sdkPromise;
  }

  effectiveEnv() {
    const merged = {
      ...this.baseEnv,
      ...this.config.env,
      CLAUDE_AGENT_SDK_CLIENT_APP:
        this.config.env.CLAUDE_AGENT_SDK_CLIENT_APP ??
        this.baseEnv.CLAUDE_AGENT_SDK_CLIENT_APP ??
        'dimo/claude-native-driver',
    };
    const apiKey = readString(this.config.auth?.apiKey);
    const oauthToken = readString(this.config.auth?.oauthToken);
    if (
      apiKey &&
      !readString(merged.ANTHROPIC_API_KEY) &&
      !readString(merged.ANTHROPIC_AUTH_TOKEN)
    ) {
      merged.ANTHROPIC_API_KEY = apiKey;
    }
    if (oauthToken) merged.CLAUDE_CODE_OAUTH_TOKEN = oauthToken;
    return merged;
  }

  createHookCallbacks(promptId, getSessionId) {
    const makeHook = (hookName) => async (input, toolUseId) => {
      this.emitEvent({
        kind: 'hook_event',
        sessionId: getSessionId(),
        promptId,
        hookName,
        toolUseId: readString(toolUseId) ?? null,
        payload: input ?? {},
      });
      return { continue: true };
    };
    return {
      SubagentStop: [{ hooks: [makeHook('SubagentStop')] }],
      Notification: [{ hooks: [makeHook('Notification')] }],
    };
  }

  normalizeAskUserQuestions(input) {
    if (!input || typeof input !== 'object') return [];
    if (Array.isArray(input.questions)) return input.questions;
    if (typeof input.questions === 'string') {
      try {
        const parsed = JSON.parse(input.questions);
        if (Array.isArray(parsed)) return parsed;
      } catch {
        // Fall through to single-question fallback.
      }
    }
    const singleQuestion = readString(input.question);
    if (singleQuestion) {
      return [
        {
          question: singleQuestion,
          ...(readString(input.header) ? { header: readString(input.header) } : {}),
          multiSelect: input.multiSelect === true || input.multi_select === true,
          options: Array.isArray(input.options) ? input.options : [],
        },
      ];
    }
    return [];
  }

  createOnElicitationCallback(promptId, getSessionId) {
    return async (req, toolOptions = {}) => {
      if (!req || typeof req !== 'object' || req.mode === 'url') {
        return { action: 'decline' };
      }
      const requestedSchema =
        req.requestedSchema && typeof req.requestedSchema === 'object'
          ? req.requestedSchema
          : null;
      const properties =
        requestedSchema?.properties && typeof requestedSchema.properties === 'object'
          ? requestedSchema.properties
          : null;
      if (!properties || Object.keys(properties).length === 0) {
        return { action: 'decline' };
      }
      const sessionId = getSessionId();
      const abortSignal = toolOptions?.signal;
      const requestId =
        readString(req.elicitationId ?? toolOptions?.requestId) ??
        `elicitation-${++this.questionSeq}`;
      const toolCallId = readString(req.elicitationId ?? toolOptions?.requestId) ?? null;

      return new Promise((resolve) => {
        const onAbort = () => {
          if (!this.pendingQuestions.has(requestId)) return;
          this.pendingQuestions.delete(requestId);
          resolve({ action: 'cancel' });
        };

        if (abortSignal && typeof abortSignal.addEventListener === 'function') {
          if (abortSignal.aborted) {
            resolve({ action: 'cancel' });
            return;
          }
          abortSignal.addEventListener('abort', onAbort, { once: true });
        }

        this.pendingQuestions.set(requestId, {
          requestId,
          promptId,
          sessionId,
          isElicitation: true,
          input: {},
          resolve: (result) => {
            if (abortSignal && typeof abortSignal.removeEventListener === 'function') {
              abortSignal.removeEventListener('abort', onAbort);
            }
            resolve(result);
          },
        });

        this.emitEvent({
          kind: 'question_requested',
          requestId,
          promptId,
          sessionId,
          toolCallId,
          questions: {
            elicitationForm: true,
            message: readString(req.message) ?? 'Agent requested user input',
            requestedSchema,
          },
        });
      });
    };
  }

  createCanUseToolCallback(promptId, getSessionId, { getPermissionMode, dimoCliBin } = {}) {
    return async (toolName, input, toolOptions = {}) => {
      const sessionId = getSessionId();
      const abortSignal = toolOptions?.signal;

      if (typeof toolName === 'string' && toolName.toLowerCase() === 'bash') {
        const resolvedDimoCliBin = readString(dimoCliBin ?? this.effectiveEnv().DIMO_CLI_BIN);
        if (resolvedDimoCliBin) {
          const currentPermissionMode =
            typeof getPermissionMode === 'function'
              ? getPermissionMode()
              : this.activeTurn?.permissionMode ?? this.config.permissionMode;
          const allowed =
            currentPermissionMode === 'plan'
              ? isReadOnlyDimoCliBashCommand(input?.command, resolvedDimoCliBin)
              : isSafeDimoCliBashCommand(input?.command, resolvedDimoCliBin);
          if (allowed) {
            return { behavior: 'allow', updatedInput: input };
          }
        }
      }

      if (toolName === 'AskUserQuestion') {
        const requestId =
          readString(toolOptions?.toolUseID ?? toolOptions?.requestId) ??
          `question-${++this.questionSeq}`;
        const toolCallId = readString(toolOptions?.toolUseID) ?? null;

        return new Promise((resolve) => {
          const onAbort = () => {
            if (!this.pendingQuestions.has(requestId)) return;
            this.pendingQuestions.delete(requestId);
            resolve({ behavior: 'deny', message: 'User question aborted' });
          };

          if (abortSignal && typeof abortSignal.addEventListener === 'function') {
            if (abortSignal.aborted) {
              resolve({ behavior: 'deny', message: 'User question aborted' });
              return;
            }
            abortSignal.addEventListener('abort', onAbort, { once: true });
          }

          this.pendingQuestions.set(requestId, {
            requestId,
            promptId,
            sessionId,
            isElicitation: false,
            input: input && typeof input === 'object' ? input : {},
            resolve: (result) => {
              if (abortSignal && typeof abortSignal.removeEventListener === 'function') {
                abortSignal.removeEventListener('abort', onAbort);
              }
              resolve(result);
            },
          });

          this.emitEvent({
            kind: 'question_requested',
            requestId,
            promptId,
            sessionId,
            toolCallId,
            questions: this.normalizeAskUserQuestions(input),
          });
        });
      }

      const permissionId =
        readString(toolOptions?.toolUseID ?? toolOptions?.permissionId) ??
        `perm-${++this.permissionSeq}`;

      return new Promise((resolve) => {
        const onAbort = () => {
          if (!this.pendingPermissions.has(permissionId)) return;
          this.pendingPermissions.delete(permissionId);
          resolve({ behavior: 'deny', message: 'Tool permission request aborted' });
        };

        if (abortSignal && typeof abortSignal.addEventListener === 'function') {
          if (abortSignal.aborted) {
            resolve({ behavior: 'deny', message: 'Tool permission request aborted' });
            return;
          }
          abortSignal.addEventListener('abort', onAbort, { once: true });
        }

        const suggestions = Array.isArray(toolOptions?.suggestions)
          ? toolOptions.suggestions
          : null;

        this.pendingPermissions.set(permissionId, {
          permissionId,
          promptId,
          sessionId,
          toolName,
          input,
          suggestions,
          resolve: (decisionResult) => {
            if (abortSignal && typeof abortSignal.removeEventListener === 'function') {
              abortSignal.removeEventListener('abort', onAbort);
            }
            resolve(decisionResult);
          },
        });

        this.emitEvent({
          kind: 'permission_requested',
          permissionId,
          promptId,
          sessionId,
          toolName,
          input: input ?? {},
          suggestions,
          blockedPath: readString(toolOptions?.blockedPath) ?? null,
          decisionReason: readString(toolOptions?.decisionReason) ?? null,
        });
      });
    };
  }

  buildQueryOptions(params, promptId, abortController, getSessionId, { isCliFallback = false } = {}) {
    const rawParamSessionId = readString(params.sessionId);
    const rawParamResume = typeof params.resume === 'string' ? readString(params.resume) : undefined;
    const cleanSessionId =
      rawParamSessionId && !isPlaceholderSessionId(rawParamSessionId)
        ? rawParamSessionId
        : undefined;
    const cleanResume =
      rawParamResume && !isPlaceholderSessionId(rawParamResume) ? rawParamResume : undefined;

    const targetSessionKey = cleanSessionId ?? cleanResume ?? 'default';
    const staged = this.pendingSessionState.get(targetSessionKey);
    if (staged) this.pendingSessionState.delete(targetSessionKey);

    const env = this.effectiveEnv();
    const permissionMode = toPermissionMode(
      readString(params.permissionMode) ?? this.config.permissionMode
    );
    const dimoCliBin = readString(env.DIMO_CLI_BIN);
    const getPermissionMode = () =>
      this.activeTurn?.permissionMode ?? permissionMode ?? this.config.permissionMode;

    const options = {
      cwd: readString(params.cwd ?? params.workingDir) ?? this.config.workingDir,
      env,
      abortController,
      enableFileCheckpointing: true,
      includePartialMessages: true,
      includeHookEvents: true,
      canUseTool: this.createCanUseToolCallback(promptId, getSessionId, {
        getPermissionMode,
        dimoCliBin,
      }),
      onElicitation: this.createOnElicitationCallback(promptId, getSessionId),
      hooks: this.createHookCallbacks(promptId, getSessionId),
    };

    const explicitClaudeExecutable = readString(
      params.pathToClaudeCodeExecutable ?? env.CLAUDE_CODE_EXECUTABLE ?? env.DIMO_CLAUDE_PATH
    );
    if (explicitClaudeExecutable) {
      applyClaudeExecutableToSdkOptions(options, explicitClaudeExecutable, env, { isCliFallback });
    }

    const model = readString(params.model) ?? this.config.model;
    if (model) options.model = model;

    const effort = toEffort(readString(params.effort) ?? this.config.effort);
    if (effort) options.effort = effort;

    if (permissionMode) {
      options.permissionMode = permissionMode;
      if (permissionMode === 'bypassPermissions') {
        options.allowDangerouslySkipPermissions = true;
      }
    }

    const existingAllowedTools = Array.isArray(params.allowedTools)
      ? params.allowedTools.map(readString).filter(Boolean)
      : Array.isArray(this.config.allowedTools)
        ? this.config.allowedTools.map(readString).filter(Boolean)
        : [];
    if (dimoCliBin && permissionMode !== 'plan') {
      options.allowedTools = [...new Set([...existingAllowedTools, ...DIMO_CLI_ALLOWED_TOOLS])];
    } else if (existingAllowedTools.length > 0) {
      options.allowedTools = [...new Set(existingAllowedTools)];
    }

    const mcpServers =
      params.mcpServers && typeof params.mcpServers === 'object' && !Array.isArray(params.mcpServers)
        ? params.mcpServers
        : this.config.mcpServers;
    if (mcpServers && Object.keys(mcpServers).length > 0) {
      options.mcpServers = mcpServers;
    }

    const hasExplicitDirs = Array.isArray(params.additionalDirectories);
    const effectiveDirs = normalizeAdditionalDirectories(
      hasExplicitDirs ? params.additionalDirectories : this.config.additionalDirectories
    );
    if (hasExplicitDirs) this.config.additionalDirectories = effectiveDirs;
    if (effectiveDirs.length > 0) options.additionalDirectories = effectiveDirs;
    const dirsKey = additionalDirectoriesKey(effectiveDirs);
    const prevDirsKey = this.sessionAdditionalDirectories.get(targetSessionKey);
    this.lastAdditionalDirectoriesRefreshed = prevDirsKey !== undefined && prevDirsKey !== dirsKey;
    this.sessionAdditionalDirectories.set(targetSessionKey, dirsKey);

    const forkSession = readBoolean(params.forkSession) ?? staged?.forkSession;
    const stagedResume =
      staged?.resume && !isPlaceholderSessionId(staged.resume) ? staged.resume : undefined;
    const stagedSessionId =
      staged?.sessionId && !isPlaceholderSessionId(staged.sessionId)
        ? staged.sessionId
        : undefined;

    let resume;
    if (cleanResume) {
      resume = cleanResume;
    } else if (stagedResume) {
      resume = stagedResume;
    } else if (!forkSession && cleanSessionId) {
      if (params.resume === true || this.establishedSessions.has(cleanSessionId)) {
        resume = cleanSessionId;
      }
    }

    const sessionId = stagedSessionId ?? (forkSession ? cleanSessionId : undefined);
    const resumeSessionAt =
      readString(params.resumeSessionAt) ?? staged?.resumeSessionAt;

    if (resume) options.resume = resume;
    if (forkSession !== undefined) options.forkSession = forkSession;
    if (sessionId && (!resume || forkSession)) options.sessionId = sessionId;
    if (resumeSessionAt) options.resumeSessionAt = resumeSessionAt;

    const maxTurns = readFiniteNumber(params.maxTurns);
    if (maxTurns !== undefined && maxTurns > 0) options.maxTurns = maxTurns;

    return options;
  }

  async handleInitialize(params = {}) {
    const envEntries =
      params.env && typeof params.env === 'object' && !Array.isArray(params.env)
        ? Object.fromEntries(
            Object.entries(params.env).filter(([, val]) => typeof val === 'string')
          )
        : {};

    this.sdkPromise = null;
    this.pendingSessionState.clear();
    this.establishedSessions.clear();
    this.sessionAdditionalDirectories.clear();
    this.lastAdditionalDirectoriesRefreshed = false;
    this.latestRateLimits = null;
    this.config = {
      workspaceId: readString(params.workspaceId) ?? null,
      workingDir: readString(params.workingDir ?? params.cwd) ?? this.config.workingDir,
      model: readString(params.model),
      effort: readString(params.effort),
      permissionMode: readString(params.permissionMode),
      auth: params.auth && typeof params.auth === 'object' ? params.auth : {},
      env: envEntries,
      configOverrides:
        params.configOverrides && typeof params.configOverrides === 'object'
          ? params.configOverrides
          : {},
      mcpServers:
        params.mcpServers &&
        typeof params.mcpServers === 'object' &&
        !Array.isArray(params.mcpServers)
          ? params.mcpServers
          : {},
      additionalDirectories: normalizeAdditionalDirectories(params.additionalDirectories),
      allowedTools: Array.isArray(params.allowedTools)
        ? [...new Set(params.allowedTools.map(readString).filter(Boolean))]
        : [],
      cacheTtl: params.cacheTtl === '1h' ? '1h' : '5m',
    };

    const effective = this.effectiveEnv();
    const settingsEnv = await readClaudeSettingsEnv(effective);
    const mergedEnv = { ...settingsEnv, ...effective };

    this.officialSession = isOfficialAnthropicSession({
      env: mergedEnv,
      auth: this.config.auth,
      configOverrides: this.config.configOverrides,
    });
    this.cacheTracker = new PromptCacheTtlTracker({
      officialSession: this.officialSession,
      now: this.now,
    });
    this.cacheTracker.defaultTier = this.config.cacheTtl;
    this.cacheTracker.setOfficialSession(this.officialSession);

    const sdk = await this.getSdk();
    if (typeof sdk?.query !== 'function') {
      throw new Error('Resolved Claude runtime does not export query()');
    }

    this.emittedLiveModels = false;
    const skipModelProbe = readBoolean(params.skipModelProbe) === true;
    const models = skipModelProbe
      ? await resolveLocalClaudeModels({
          env: effective,
          configuredModel: this.config.model,
        })
      : await discoverClaudeModels({
          sdk,
          env: effective,
          workingDir: this.config.workingDir,
          configuredModel: this.config.model,
          auth: this.config.auth,
          configOverrides: this.config.configOverrides,
          fetchImpl: this.fetchImpl,
          applyExecutableToOptions: applyClaudeExecutableToSdkOptions,
        });

    return {
      protocolVersion: '1.0',
      engineId: 'claude-native',
      officialAnthropicSession: this.officialSession,
      transport: sdk.isCliFallback ? 'cli-fallback' : 'agent-sdk',
      models,
      modelsProbeSkipped: skipModelProbe,
      capabilities: {
        steering: true,
        forkSession: true,
        revertSession: true,
        permissions: true,
        questions: true,
        rateLimits: true,
        promptCacheTtl: this.officialSession,
        subagents: true,
        hooks: true,
      },
    };
  }

  async handleModelsList(params = {}) {
    const sdk = await this.getSdk();
    if (typeof sdk?.query !== 'function') {
      throw new Error('Resolved Claude runtime does not export query()');
    }
    const effective = this.effectiveEnv();
    const models = await discoverClaudeModels({
      sdk,
      env: effective,
      workingDir: readString(params.workingDir ?? params.cwd) ?? this.config.workingDir,
      configuredModel: readString(params.model) ?? this.config.model,
      auth: this.config.auth,
      configOverrides: this.config.configOverrides,
      fetchImpl: this.fetchImpl,
      applyExecutableToOptions: applyClaudeExecutableToSdkOptions,
    });
    return { models };
  }

  async emitLiveSupportedModels(queryHandle, options) {
    if (this.emittedLiveModels || typeof queryHandle?.supportedModels !== 'function') {
      return;
    }
    this.emittedLiveModels = true;
    try {
      const list = await queryHandle.supportedModels();
      if (!Array.isArray(list) || list.length === 0) {
        this.emittedLiveModels = false;
        return;
      }
      const env = options?.env ?? this.effectiveEnv();
      const settingsEnv = await readClaudeSettingsEnv(env);
      const effectiveEnv = { ...settingsEnv, ...env };
      const models = assembleClaudeModelList({
        gatewayItems: [],
        sdkItems: list,
        effectiveEnv,
        configuredModel: readString(options?.model) ?? this.config.model,
      });
      if (models.length > 0) {
        this.sendMessage({
          jsonrpc: '2.0',
          method: 'models/updated',
          params: { models },
        });
      }
    } catch {
      this.emittedLiveModels = false;
    }
  }

  async fetchAndEmitContextUsage(queryHandle, { sessionId, promptId, fallbackModel } = {}) {
    if (typeof queryHandle?.getContextUsage !== 'function') return;
    let timer = null;
    try {
      const raw = await Promise.race([
        queryHandle.getContextUsage({ detail: 'summary' }),
        new Promise((resolve) => {
          timer = setTimeout(() => resolve(null), CONTEXT_USAGE_TIMEOUT_MS);
        }),
      ]);
      const report = normalizeClaudeContextUsageReport(raw, fallbackModel);
      if (report) {
        this.emitEvent({
          kind: 'usage_updated',
          sessionId,
          promptId,
          usage: report,
        });
      }
    } catch {
      // Older Claude SDKs or closed sessions may not support getContextUsage; keep the step estimate.
    } finally {
      if (timer !== null) clearTimeout(timer);
    }
  }

  async handlePromptSend(params = {}) {
    const promptId = readString(params.promptId);
    if (!promptId) throw rpcError(JSONRPC_INVALID_PARAMS, 'Missing required parameter: promptId');
    if (this.activeTurn) {
      throw rpcError(JSONRPC_ENGINE_ERROR, `Turn ${this.activeTurn.promptId} is already running`);
    }

    const sdk = await this.getSdk();
    if (typeof sdk?.query !== 'function') {
      throw new Error('Resolved Claude Agent SDK does not export query()');
    }

    const rawCandidateSid = readString(
      typeof params.resume === 'string' ? params.resume : params.sessionId
    );
    let currentSessionId =
      rawCandidateSid && !isPlaceholderSessionId(rawCandidateSid) ? rawCandidateSid : null;

    const abortController = new AbortController();
    const slashCommand = detectSlashCommand(params);
    const liveStream = slashCommand ? null : new LivePromptStream(buildUserMessage(params));
    const options = this.buildQueryOptions(
      params,
      promptId,
      abortController,
      () => currentSessionId,
      { isCliFallback: Boolean(sdk.isCliFallback) }
    );
    const appliedDirsKey = additionalDirectoriesKey(options.additionalDirectories ?? []);
    const additionalDirectoriesRefreshed = this.lastAdditionalDirectoriesRefreshed;

    const requestSentAtMs = this.cacheTracker.markRequestSent(this.now());
    const requestedCacheTtl =
      params.cacheTtl === '1h' ? '1h' : params.cacheTtl === '5m' ? '5m' : this.config.cacheTtl;

    let queryHandle;
    try {
      queryHandle = sdk.query({ prompt: slashCommand ?? liveStream, options });
    } catch (error) {
      if (
        !options.pathToClaudeCodeExecutable &&
        error instanceof Error &&
        /Native CLI binary .* not found/i.test(error.message)
      ) {
        const fallbackExe = resolveClaudeCliExecutable({ env: options.env, options });
        if (!fallbackExe) throw error;
        applyClaudeExecutableToSdkOptions(options, fallbackExe, options.env, {
          isCliFallback: Boolean(sdk.isCliFallback),
        });
        queryHandle = sdk.query({ prompt: slashCommand ?? liveStream, options });
      } else {
        throw error;
      }
    }
    const subagentRegistry = new Map();
    const streamMessageIds = new Map();

    const turnState = {
      promptId,
      get sessionId() {
        return currentSessionId;
      },
      permissionMode: options.permissionMode,
      abortController,
      liveStream,
      queryHandle,
      interrupted: false,
      requestSentAtMs,
      requestedCacheTtl,
      completionPromise: null,
    };
    this.activeTurn = turnState;
    this.emitEvent({ kind: 'turn_started', promptId, sessionId: currentSessionId });
    void this.emitLiveSupportedModels(queryHandle, options);

    turnState.completionPromise = (async () => {
      let servedModel = null;
      let terminalEvent = null;
      try {
        for await (const message of queryHandle) {
          const msgSessionId = readString(message?.session_id ?? message?.sessionId);
          if (msgSessionId && !isPlaceholderSessionId(msgSessionId)) {
            currentSessionId = msgSessionId;
            this.establishedSessions.add(msgSessionId);
            this.sessionAdditionalDirectories.set(msgSessionId, appliedDirsKey);
          }

          const observedModel = extractMessageModel(message);
          if (observedModel) servedModel = observedModel;

          const usage = extractMessageUsage(message);
          if (usage) {
            const cacheStatus = this.cacheTracker.observeUsage(usage, {
              requestSentAtMs: turnState.requestSentAtMs,
              cacheTtl: turnState.requestedCacheTtl,
            });
            if (cacheStatus) {
              this.emitEvent({
                kind: 'cache_status_updated',
                sessionId: currentSessionId,
                promptId,
                cacheStatus,
              });
            }
          }

          const normalized = normalizeSdkEvent(message, {
            promptId,
            fallbackSessionId: currentSessionId,
            fallbackModel: servedModel ?? options.model ?? null,
            subagentRegistry,
            streamMessageIds,
          });
          for (const event of normalized) {
            if (event.kind === 'rate_limits_updated') this.latestRateLimits = event.rateLimits;
            if (event.kind === 'turn_completed') {
              if (!terminalEvent) {
                const resolvedServedModel =
                  readString(event.served_model ?? event.servedModel) ?? servedModel ?? null;
                terminalEvent = { ...event, served_model: resolvedServedModel };
              }
            } else if (event.kind === 'turn_error') {
              if (!terminalEvent) {
                terminalEvent = event;
              }
            } else {
              this.emitEvent(event);
            }
          }

          if (message?.type === 'result') {
            if (!turnState.interrupted) {
              await this.fetchAndEmitContextUsage(queryHandle, {
                sessionId: currentSessionId,
                promptId,
                fallbackModel: servedModel ?? options.model ?? null,
              });
            }
            liveStream?.close();
          }
        }
        if (!terminalEvent && !turnState.interrupted) {
          terminalEvent = {
            kind: 'turn_error',
            sessionId: currentSessionId,
            promptId,
            message: 'Claude query stream ended without a terminal result event',
          };
        }
      } catch (error) {
        if (!turnState.interrupted && !terminalEvent) {
          terminalEvent = {
            kind: 'turn_error',
            sessionId: currentSessionId,
            promptId,
            message: error instanceof Error ? error.message : String(error),
          };
        }
      } finally {
        liveStream?.close();
        if (this.activeTurn === turnState) this.activeTurn = null;
        if (terminalEvent && !turnState.interrupted) this.emitEvent(terminalEvent);
      }
    })();

    if (params.waitForCompletion === true) {
      await turnState.completionPromise;
    }

    return {
      accepted: true,
      promptId,
      sessionId: currentSessionId,
      ...(additionalDirectoriesRefreshed ? { additionalDirectoriesRefreshed: true } : {}),
    };
  }

  async handlePromptSteer(params = {}) {
    const turn = this.activeTurn;
    const expectedPromptId = readString(params.expectedPromptId ?? params.promptId);
    if (!turn || (expectedPromptId && turn.promptId !== expectedPromptId)) {
      return {
        status: 'rejected',
        code: 'no_running_turn',
        message: 'No matching in-flight turn is active',
      };
    }

    const userMessage = buildUserMessage(params);
    turn.requestSentAtMs = this.cacheTracker.markRequestSent(this.now());

    if (typeof turn.queryHandle?.steer === 'function') {
      await turn.queryHandle.steer(userMessage);
    } else if (turn.liveStream && turn.liveStream.push(userMessage)) {
      // Pushed directly into open AsyncIterable prompt stream.
    } else if (typeof turn.queryHandle?.streamInput === 'function') {
      await turn.queryHandle.streamInput(
        (async function* () {
          yield userMessage;
        })()
      );
    } else {
      return {
        status: 'rejected',
        code: 'steering_unavailable',
        message: 'Active turn was started with a non-streamable slash command',
      };
    }

    this.emitEvent({ kind: 'prompt_steered', promptId: turn.promptId, sessionId: turn.sessionId });
    return {
      status: 'accepted',
      deliveryMode: 'native',
      promptId: turn.promptId,
      sessionId: turn.sessionId,
    };
  }

  async handlePromptInterrupt(params = {}) {
    const turn = this.activeTurn;
    if (!turn) return { interrupted: false, reason: 'no_running_turn' };

    turn.interrupted = true;
    turn.liveStream?.close();
    turn.abortController.abort();

    for (const [permissionId, pending] of this.pendingPermissions.entries()) {
      if (pending.promptId === turn.promptId) {
        this.pendingPermissions.delete(permissionId);
        pending.resolve({ behavior: 'deny', message: 'Turn interrupted', interrupt: true });
      }
    }
    for (const [requestId, pending] of this.pendingQuestions.entries()) {
      if (pending.promptId === turn.promptId) {
        this.pendingQuestions.delete(requestId);
        pending.resolve({ behavior: 'deny', message: 'Turn interrupted', interrupt: true });
      }
    }

    try {
      if (typeof turn.queryHandle?.interrupt === 'function') {
        await turn.queryHandle.interrupt();
      } else if (typeof turn.queryHandle?.close === 'function') {
        turn.queryHandle.close();
      }
    } catch {
      // Aborting turn.abortController immediately closes @anthropic-ai/claude-agent-sdk's
      // ProcessTransport, which causes queryHandle.interrupt() to reject with "Operation aborted".
    }

    await turn.completionPromise?.catch(() => undefined);

    this.emitEvent({
      kind: 'turn_interrupted',
      promptId: turn.promptId,
      sessionId: turn.sessionId,
      reason: readString(params.reason) ?? 'user_interrupted',
    });

    return { interrupted: true, promptId: turn.promptId, sessionId: turn.sessionId };
  }

  async handleSessionFork(params = {}) {
    const sourceSessionId = readString(params.sessionId ?? params.sourceSessionId);
    if (!sourceSessionId || isPlaceholderSessionId(sourceSessionId)) {
      throw rpcError(JSONRPC_INVALID_PARAMS, 'Missing required parameter: sessionId');
    }

    const hasExplicitCheckpoint =
      ('resumeSessionAt' in params &&
        params.resumeSessionAt !== null &&
        params.resumeSessionAt !== undefined) ||
      ('checkpointId' in params &&
        params.checkpointId !== null &&
        params.checkpointId !== undefined);
    const resumeSessionAt = readString(params.resumeSessionAt ?? params.checkpointId);
    if (hasExplicitCheckpoint && !resumeSessionAt) {
      throw rpcError(
        JSONRPC_INVALID_PARAMS,
        'Invalid empty checkpoint anchor for session/fork'
      );
    }

    const targetSessionId =
      readString(params.newSessionId) ?? `${sourceSessionId}-fork-${Date.now()}`;

    this.pendingSessionState.set(targetSessionId, {
      forkSession: true,
      resume: sourceSessionId,
      sessionId: targetSessionId,
      ...(resumeSessionAt ? { resumeSessionAt } : {}),
    });

    const sdk = await this.getSdk().catch(() => null);
    if (typeof sdk?.forkSession === 'function') {
      await sdk.forkSession({
        sessionId: sourceSessionId,
        newSessionId: targetSessionId,
        resumeSessionAt: resumeSessionAt ?? undefined,
      });
    }

    this.emitEvent({
      kind: 'session_forked',
      sourceSessionId,
      sessionId: targetSessionId,
      resumeSessionAt: resumeSessionAt ?? null,
    });
    return {
      forked: true,
      sourceSessionId,
      sessionId: targetSessionId,
      resumeSessionAt: resumeSessionAt ?? null,
    };
  }

  async handleSessionRevert(params = {}) {
    const sessionId = readString(params.sessionId);
    const resumeSessionAt = readString(
      params.resumeSessionAt ?? params.checkpointId ?? params.messageUuid
    );
    if (!sessionId || isPlaceholderSessionId(sessionId) || !resumeSessionAt) {
      throw rpcError(
        JSONRPC_INVALID_PARAMS,
        'Missing required parameters: sessionId and resumeSessionAt'
      );
    }

    if (this.activeTurn && this.activeTurn.sessionId === sessionId) {
      await this.handlePromptInterrupt({ reason: 'session_revert' });
    }

    const existing = this.pendingSessionState.get(sessionId) ?? {};
    this.pendingSessionState.set(sessionId, {
      ...existing,
      resume: existing.resume ?? sessionId,
      resumeSessionAt,
    });

    const sdk = await this.getSdk().catch(() => null);
    if (typeof sdk?.revertSession === 'function') {
      await sdk.revertSession({ sessionId, resumeSessionAt });
    }

    this.emitEvent({ kind: 'session_reverted', sessionId, resumeSessionAt });
    return { reverted: true, sessionId, resumeSessionAt };
  }

  async handlePermissionRespond(params = {}) {
    const permissionId = readString(params.permissionId);
    if (!permissionId) {
      throw rpcError(JSONRPC_INVALID_PARAMS, 'Missing required parameter: permissionId');
    }

    const pending = this.pendingPermissions.get(permissionId);
    if (!pending) return { resolved: false, permissionId, code: 'unknown_permission' };

    this.pendingPermissions.delete(permissionId);
    const decision = readString(params.behavior ?? params.decision ?? params.optionId);
    const allowed =
      params.approved === true ||
      decision === 'allow' ||
      decision === 'allow_once' ||
      decision === 'allow_always' ||
      decision === 'accept' ||
      decision === 'acceptForSession';
    const persistSessionRule = decision === 'allow_always' || decision === 'acceptForSession';

    if (allowed) {
      pending.resolve({
        behavior: 'allow',
        updatedInput:
          params.updatedInput && typeof params.updatedInput === 'object'
            ? params.updatedInput
            : pending.input,
        ...(persistSessionRule &&
        Array.isArray(pending.suggestions) &&
        pending.suggestions.length > 0
          ? { updatedPermissions: pending.suggestions }
          : {}),
      });
    } else {
      pending.resolve({
        behavior: 'deny',
        message: readString(params.message) ?? 'Permission denied by user',
        ...(params.interrupt === true ? { interrupt: true } : {}),
      });
    }

    const behavior = allowed ? 'allow' : 'deny';
    this.emitEvent({
      kind: 'permission_resolved',
      permissionId,
      promptId: pending.promptId,
      sessionId: pending.sessionId,
      behavior,
    });
    return { resolved: true, permissionId, behavior };
  }

  async handleQuestionRespond(params = {}) {
    const requestId = readString(params.requestId ?? params.questionId);
    if (!requestId) {
      throw rpcError(JSONRPC_INVALID_PARAMS, 'Missing required parameter: requestId');
    }

    const pending = this.pendingQuestions.get(requestId);
    if (!pending) return { resolved: false, requestId, code: 'unknown_question' };

    this.pendingQuestions.delete(requestId);
    if (params.cancelled === true) {
      if (pending.isElicitation) {
        pending.resolve({ action: 'decline' });
      } else {
        pending.resolve({
          behavior: 'deny',
          message: readString(params.message) ?? 'User cancelled question',
        });
      }
      return { resolved: true, requestId, cancelled: true };
    }

    const answers =
      params.answers && typeof params.answers === 'object' && !Array.isArray(params.answers)
        ? params.answers
        : {};
    if (pending.isElicitation) {
      pending.resolve({
        action: 'accept',
        content: answers,
      });
    } else {
      pending.resolve({
        behavior: 'allow',
        updatedInput: {
          ...pending.input,
          answers,
        },
      });
    }
    return { resolved: true, requestId, cancelled: false };
  }

  async handleSessionSetMode(params = {}) {
    const permissionMode = toPermissionMode(readString(params.permissionMode ?? params.mode));
    if (!permissionMode) {
      throw rpcError(JSONRPC_INVALID_PARAMS, 'Missing or invalid parameter: permissionMode');
    }
    this.config.permissionMode = permissionMode;
    if (this.activeTurn) {
      this.activeTurn.permissionMode = permissionMode;
    }
    let appliedImmediately = false;
    const queryHandle = this.activeTurn?.queryHandle;
    if (queryHandle && typeof queryHandle.setPermissionMode === 'function') {
      await queryHandle.setPermissionMode(permissionMode);
      appliedImmediately = true;
    }
    return { ok: true, permissionMode, appliedImmediately };
  }

  async handleSessionReset() {
    if (this.activeTurn) {
      await this.handlePromptInterrupt({ reason: 'session_reset' });
    }
    for (const [permissionId, pending] of this.pendingPermissions.entries()) {
      this.pendingPermissions.delete(permissionId);
      pending.resolve({
        behavior: 'deny',
        message: 'Session reset before pool reuse',
        interrupt: true,
      });
    }
    for (const [requestId, pending] of this.pendingQuestions.entries()) {
      this.pendingQuestions.delete(requestId);
      if (pending.isElicitation) {
        pending.resolve({ action: 'cancel' });
      } else {
        pending.resolve({
          behavior: 'deny',
          message: 'Session reset before pool reuse',
          interrupt: true,
        });
      }
    }
    this.pendingSessionState.clear();
    this.establishedSessions.clear();
    this.sessionAdditionalDirectories.clear();
    this.lastAdditionalDirectoriesRefreshed = false;
    this.config.permissionMode = undefined;
    this.config.model = undefined;
    this.config.effort = undefined;
    this.config.workspaceId = null;
    this.config.additionalDirectories = [];
    this.latestRateLimits = null;
    this.emittedLiveModels = false;
    this.cacheTracker = new PromptCacheTtlTracker({
      officialSession: this.officialSession,
      now: this.now,
    });
    return { ok: true, reset: true };
  }

  async handleStatusGet() {
    return {
      officialAnthropicSession: this.officialSession,
      cacheStatus: this.cacheTracker.getPublicStatus('status', this.now()),
      rateLimits: this.latestRateLimits,
    };
  }

  async handleShutdown() {
    if (this.activeTurn) {
      await this.handlePromptInterrupt({ reason: 'shutdown' });
    }
    for (const [permissionId, pending] of this.pendingPermissions.entries()) {
      this.pendingPermissions.delete(permissionId);
      pending.resolve({ behavior: 'deny', message: 'Driver shutting down', interrupt: true });
    }
    for (const [requestId, pending] of this.pendingQuestions.entries()) {
      this.pendingQuestions.delete(requestId);
      if (pending.isElicitation) {
        pending.resolve({ action: 'cancel' });
      } else {
        pending.resolve({ behavior: 'deny', message: 'Driver shutting down', interrupt: true });
      }
    }
    return { ok: true };
  }

  async handleRpcMessage(rawLine) {
    const trimmed = typeof rawLine === 'string' ? rawLine.trim() : '';
    if (!trimmed) return null;

    let payload;
    try {
      payload = JSON.parse(trimmed);
    } catch (error) {
      this.respondError(
        null,
        JSONRPC_PARSE_ERROR,
        error instanceof Error ? error.message : 'Invalid JSON'
      );
      return null;
    }

    if (!payload || typeof payload !== 'object' || payload.jsonrpc !== '2.0') {
      this.respondError(
        payload?.id ?? null,
        JSONRPC_INVALID_REQUEST,
        'Expected JSON-RPC 2.0 envelope'
      );
      return null;
    }

    const { id, method, params } = payload;
    if (typeof method !== 'string') {
      this.respondError(id ?? null, JSONRPC_INVALID_REQUEST, 'Missing JSON-RPC method');
      return null;
    }

    try {
      let result;
      switch (method) {
        case 'initialize':
          result = await this.handleInitialize(params);
          break;
        case 'models/list':
          result = await this.handleModelsList(params);
          break;
        case 'prompt/send':
          result = await this.handlePromptSend(params);
          break;
        case 'prompt/steer':
          result = await this.handlePromptSteer(params);
          break;
        case 'prompt/interrupt':
          result = await this.handlePromptInterrupt(params);
          break;
        case 'session/fork':
          result = await this.handleSessionFork(params);
          break;
        case 'session/revert':
          result = await this.handleSessionRevert(params);
          break;
        case 'session/set_mode':
          result = await this.handleSessionSetMode(params);
          break;
        case 'session/reset':
          result = await this.handleSessionReset(params);
          break;
        case 'permission/respond':
          result = await this.handlePermissionRespond(params);
          break;
        case 'question/respond':
          result = await this.handleQuestionRespond(params);
          break;
        case 'status/get':
          result = await this.handleStatusGet();
          break;
        case 'shutdown':
          result = await this.handleShutdown();
          break;
        default:
          this.respondError(id, JSONRPC_METHOD_NOT_FOUND, `Unsupported method: ${method}`);
          return null;
      }
      this.respondResult(id, result);
      return result;
    } catch (error) {
      this.respondError(
        id,
        error?.rpcCode ?? JSONRPC_ENGINE_ERROR,
        error instanceof Error ? error.message : String(error)
      );
      return null;
    }
  }
}

const IN_TURN_CONCURRENT_METHODS = new Set([
  'prompt/steer',
  'prompt/interrupt',
  'session/set_mode',
  'permission/respond',
  'question/respond',
  'status/get',
]);

export function startClaudeNativeDriverStdioServer({
  stdin = process.stdin,
  stdout = process.stdout,
  env = process.env,
  sdkLoader = resolveClaudeAgentSdk,
  now = Date.now,
  fetchImpl = globalThis.fetch,
  onExit = stdin === process.stdin ? (code) => process.exit(code) : null,
} = {}) {
  const server = new ClaudeNativeSidecarServer({
    env,
    sdkLoader,
    now,
    fetchImpl,
    sendMessage: (frame) => stdout.write(`${JSON.stringify(frame)}\n`),
  });

  let rpcQueue = Promise.resolve();
  let closing = false;
  const rl = readline.createInterface({ input: stdin, crlfDelay: Infinity });

  rl.on('line', (line) => {
    if (closing) return;
    let method = null;
    try {
      method = JSON.parse(line)?.method ?? null;
    } catch {
      // Let handleRpcMessage emit JSONRPC_PARSE_ERROR in order.
    }
    if (method && IN_TURN_CONCURRENT_METHODS.has(method) && server.activeTurn) {
      void server.handleRpcMessage(line);
      return;
    }
    rpcQueue = rpcQueue
      .then(() => {
        if (closing) return;
        return server.handleRpcMessage(line);
      })
      .catch(() => undefined);
  });

  rl.on('close', () => {
    if (closing) return;
    closing = true;
    let exited = false;
    let flushFailsafe = null;
    const invokeExit = (code) => {
      if (exited) return;
      exited = true;
      if (failsafe) clearTimeout(failsafe);
      if (flushFailsafe) clearTimeout(flushFailsafe);
      if (typeof onExit === 'function') onExit(code);
    };
    const failsafe =
      typeof onExit === 'function' ? setTimeout(() => invokeExit(0), 1500) : null;
    if (failsafe && typeof failsafe.unref === 'function') {
      failsafe.unref();
    }
    const immediateAbort = server.activeTurn
      ? Promise.resolve()
          .then(() => server.handleShutdown())
          .catch(() => undefined)
      : Promise.resolve();
    rpcQueue = rpcQueue
      .catch(() => undefined)
      .then(() => immediateAbort)
      .then(() => server.handleShutdown())
      .catch(() => undefined)
      .finally(() => {
        if (typeof onExit !== 'function' || exited) {
          if (failsafe) clearTimeout(failsafe);
          return;
        }
        if (
          typeof stdout?.write === 'function' &&
          !stdout.writableEnded &&
          !stdout.destroyed
        ) {
          flushFailsafe = setTimeout(() => invokeExit(0), 250);
          if (typeof flushFailsafe.unref === 'function') {
            flushFailsafe.unref();
          }
          try {
            stdout.write('', () => invokeExit(0));
            return;
          } catch {
            // Fall through to immediate exit if stdout is already closed/broken.
          }
        }
        invokeExit(0);
      });
  });

  return { server, readline: rl };
}

function isDirectEntry() {
  if (!process.argv[1]) return false;
  const entry = pathToFileURL(path.resolve(process.argv[1])).href;
  if (entry === import.meta.url) return true;
  try {
    return pathToFileURL(realpathSync.native(process.argv[1])).href === import.meta.url;
  } catch {
    return false;
  }
}

if (isDirectEntry()) {
  if (process.argv.includes('--probe')) {
    process.stdout.write(`${PROBE_OK}\n`);
    process.exit(0);
  }
  startClaudeNativeDriverStdioServer();
}
