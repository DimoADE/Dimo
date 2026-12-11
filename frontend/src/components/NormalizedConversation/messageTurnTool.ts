import type {
  ActionType,
  FileChange,
  JsonValue,
  NormalizedEntry,
  ToolResult,
  ToolStatus,
} from 'shared/types';
import type { ToolResultBlock, ToolUseBlock } from './messageTurnBlocks';
import i18n from '@/i18n';
import { safeDecodeURIComponent } from '@/lib/safeDecode';
import {
  normalizeToolDiff,
  parseApplyPatch,
  replacementDiff,
} from './tools/toolEditDiff';
import type { FileEditPreview } from './tools/toolEditDiff';

export type ToolDisplayEntry = NormalizedEntry & {
  fileEdits?: FileEditPreview[];
  toolResult?: ToolResult | null;
  toolArguments?: JsonValue | null;
  toolUseId?: string | null;
  toolMeta?: JsonValue | null;
};

/**
 * Adapts a unified-timeline tool block (the normalized `ContentBlock`
 * tool_use + paired tool_result) into a `NormalizedEntry` adapter, so the
 * timeline can reuse Dimo's existing rich tool cards (file/search/command/
 * generic) via `DisplayConversationEntry`.
 *
 * The backend projects a tool call's `tool_name` as `title ?? kind ?? call_id`
 * (see `conversation_projection.rs`). Agents that don't carry a title/kind —
 * notably OpenAI/Codex function calls — therefore arrive with `tool_name` set
 * to an opaque `call_…` id. We recover the real action from the parsed tool
 * input (command / path / pattern / url) regardless of the name, so a shell
 * call renders as a "终端" card instead of a raw id. Dimo-authored.
 */

/** Opaque tool identifiers that carry no display meaning on their own. */
const OPAQUE_TOOL_ID =
  /^(?:call_[A-Za-z0-9]{6,}|fc_[A-Za-z0-9]{6,}|tool[-_][A-Za-z0-9]{6,}|toolu_[A-Za-z0-9]{6,}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})(?::\d+)?$/i;

/**
 * Agents sometimes record the real tool only as `arguments.variant` and leave
 * the call title as a placeholder (`tool`, `use_tool`). Those names are not
 * labels; the variant is.
 */
const PLACEHOLDER_TOOL_NAMES = new Set(['tool', 'usetool', 'function', 'call']);

function unwrapMcpArguments(parsed: unknown, toolName?: string): unknown {
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    return parsed;
  }
  const record = parsed as Record<string, unknown>;
  const isCodexMcpEnvelope =
    canonicalName(toolName ?? '') === 'mcptoolcall' ||
    record.type === 'mcpToolCall' ||
    (typeof record.server === 'string' &&
      record.server.trim().length > 0 &&
      typeof record.tool === 'string' &&
      record.tool.trim().length > 0 &&
      ('arguments' in record || 'input' in record));
  if (isCodexMcpEnvelope) {
    const rawArgs = record.arguments ?? record.input;
    if (typeof rawArgs === 'string') {
      try {
        const innerParsed: unknown = JSON.parse(rawArgs);
        if (
          innerParsed &&
          typeof innerParsed === 'object' &&
          !Array.isArray(innerParsed)
        ) {
          return innerParsed;
        }
      } catch {
        return rawArgs;
      }
    }
    if (rawArgs && typeof rawArgs === 'object' && !Array.isArray(rawArgs)) {
      return rawArgs;
    }
    if (rawArgs == null) {
      return {};
    }
  }
  const inner = record.arguments;
  if (!inner || typeof inner !== 'object' || Array.isArray(inner)) {
    return parsed;
  }
  const innerRecord = inner as Record<string, unknown>;
  const outerKeys = Object.keys(record).filter((key) => key !== 'arguments');
  const innerKeys = Object.keys(innerRecord);
  const isDuplicateArg = (key: string) =>
    key in record &&
    (record[key] === innerRecord[key] ||
      JSON.stringify(record[key]) === JSON.stringify(innerRecord[key]));
  if (
    outerKeys.length === 0 ||
    (outerKeys.length === innerKeys.length &&
      innerKeys.every(isDuplicateArg)) ||
    (outerKeys.length > 0 &&
      outerKeys.length + 1 === innerKeys.length &&
      'arguments' in innerRecord &&
      outerKeys.every(isDuplicateArg))
  ) {
    return innerRecord;
  }
  return parsed;
}

function parseRawInput(use: ToolUseBlock): unknown {
  if (!use.input_preview) return null;
  try {
    const parsed: unknown = JSON.parse(use.input_preview);
    // Events persisted before the bridge fix wrapped the real (already
    // JSON-serialized) input as `{ preview: "..." }` — unwrap so historical
    // conversations keep rendering their true arguments.
    if (
      parsed &&
      typeof parsed === 'object' &&
      !Array.isArray(parsed) &&
      Object.keys(parsed).length === 1 &&
      typeof (parsed as Record<string, unknown>).preview === 'string'
    ) {
      const inner = (parsed as Record<string, string>).preview;
      try {
        return JSON.parse(inner);
      } catch {
        return inner;
      }
    }
    return parsed;
  } catch {
    return use.input_preview;
  }
}

/**
 * Tool outputs arrive as the agent's rawOutput serialized to JSON — surface the
 * human-readable text (stdout/stderr/output) instead of an escaped JSON blob.
 */
const OUTPUT_TEXT_KEYS =
  'stdout stderr aggregatedOutput aggregated_output output combinedOutput formatted_output text FileContent file_content fileContent content result value'.split(
    ' '
  );

function extractOutputParts(value: unknown, depth = 0): string[] {
  if (depth > 5 || value == null) return [];
  if (typeof value === 'string') return value.length > 0 ? [value] : [];
  if (Array.isArray(value)) {
    return value.flatMap((item) => extractOutputParts(item, depth + 1));
  }
  if (typeof value !== 'object') return [];

  const record = value as Record<string, unknown>;
  if ('stdout' in record || 'stderr' in record) {
    return ['stdout', 'stderr'].flatMap((key) =>
      extractOutputParts(record[key], depth + 1)
    );
  }
  for (const key of OUTPUT_TEXT_KEYS) {
    const parts = extractOutputParts(record[key], depth + 1);
    if (parts.length > 0) return parts;
  }
  const errorObj = asRecord(record.error);
  const errorMsg = firstString(errorObj, 'message');
  if (errorMsg) return [errorMsg];
  return [];
}

function isSilentCommandEnvelope(value: unknown): boolean {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  return (
    record.type === 'commandExecution' ||
    'aggregatedOutput' in record ||
    'aggregated_output' in record ||
    'stdout' in record ||
    'stderr' in record ||
    'exitCode' in record ||
    'exit_code' in record
  );
}

function extractOutputText(
  preview: string | null,
  result: ToolResult | null
): string | null {
  if (!preview) return preview;
  if (typeof result?.value === 'string') return result.value;
  const parts = extractOutputParts(result?.value);
  if (parts.length > 0) return parts.join('\n');
  if (isSilentCommandEnvelope(result?.value)) return null;
  return preview;
}

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

const FILE_PATH_KEYS =
  'file_path target_file targetFile path move_path movePath filename file abs_path filepath filePath absolute_path absolutePath AbsolutePath TargetFile'.split(
    ' '
  );

const LINE_NUMBER_PREFIX = /^(?: {0,3}(\d+)(?:→|[|:]\s?|\t))/;

export { safeDecodeURIComponent };

function firstPath(obj: Record<string, unknown>): string | null {
  const path = firstString(obj, ...FILE_PATH_KEYS);
  if (path) return path;
  const uri = firstString(obj, 'uri');
  if (uri?.startsWith('file://')) {
    return safeDecodeURIComponent(uri.slice('file://'.length));
  }
  return null;
}

function firstUrl(obj: Record<string, unknown>): string | null {
  const url = firstString(obj, 'url', 'href');
  if (url) return url;
  const uri = firstString(obj, 'uri');
  return uri && /^https?:\/\//i.test(uri) ? uri : null;
}

function nestedRecord(
  obj: Record<string, unknown>,
  key: string
): Record<string, unknown> {
  return asRecord(obj[key]);
}

function firstStringDeep(
  obj: Record<string, unknown>,
  ...keys: string[]
): string | null {
  return (
    firstString(obj, ...keys) ??
    firstString(nestedRecord(obj, 'action'), ...keys) ??
    firstString(nestedRecord(obj, 'input'), ...keys)
  );
}

/** Turn `12→code` / `12: code` dumps into the raw snippet plus its first file line. */
export function stripNumberedFileLines(content: string): {
  content: string;
  startLine?: number;
} {
  const lines = content.split(/\r?\n/);
  if (lines.length === 0) return { content };

  const parsed = lines.map((line) => {
    const match = line.match(LINE_NUMBER_PREFIX);
    return match
      ? { line: Number(match[1]), text: line.slice(match[0].length) }
      : null;
  });
  const numbered = parsed.filter(
    (item): item is { line: number; text: string } => item != null
  );
  if (numbered.length === 0 || numbered.length < lines.length * 0.7) {
    return { content };
  }

  return {
    content: parsed
      .map((item, index) => (item ? item.text : lines[index]))
      .join('\n'),
    startLine: numbered[0].line,
  };
}

function firstString(
  obj: Record<string, unknown>,
  ...keys: string[]
): string | null {
  for (const key of keys) {
    const value = obj[key];
    if (typeof value === 'string' && value.trim().length > 0) return value;
  }
  return null;
}

function firstNonNegativeInteger(
  obj: Record<string, unknown>,
  ...keys: string[]
): number | null {
  for (const key of keys) {
    const value = obj[key];
    const numberValue =
      typeof value === 'number'
        ? value
        : typeof value === 'string' && value.trim() !== ''
          ? Number(value)
          : Number.NaN;
    if (Number.isInteger(numberValue) && numberValue >= 0) return numberValue;
  }
  return null;
}

const LINE_START_KEYS = 'line_start start_line startLine StartLine line'.split(
  ' '
);
const LINE_END_KEYS = 'line_end end_line endLine EndLine'.split(' ');
const COMMAND_KEYS =
  'command cmd script shell_command commandLine command_line CommandLine'.split(
    ' '
  );

function readRange(obj: Record<string, unknown>): {
  line_start?: number;
  line_end?: number;
} {
  const explicitStart = firstNonNegativeInteger(obj, ...LINE_START_KEYS);
  const explicitEnd = firstNonNegativeInteger(obj, ...LINE_END_KEYS);
  const offset = firstNonNegativeInteger(obj, 'offset');
  const limit = firstNonNegativeInteger(
    obj,
    'limit',
    'line_count',
    'lineCount'
  );
  // Agent Read tools treat offset as the first file line (1-based). A 0
  // offset still means the start of the file.
  const lineStart =
    explicitStart ?? (offset != null ? Math.max(offset, 1) : null);
  const lineEnd =
    explicitEnd ??
    (lineStart != null && limit != null && limit > 0
      ? lineStart + limit - 1
      : null);

  return {
    ...(lineStart != null ? { line_start: lineStart } : {}),
    ...(lineEnd != null ? { line_end: lineEnd } : {}),
  };
}

/** Shell input arrives as a string or an argv array (OpenAI/Codex shell calls). */
function firstCommand(obj: Record<string, unknown>): string | null {
  for (const key of COMMAND_KEYS) {
    const value = obj[key];
    if (typeof value === 'string' && value.trim().length > 0) return value;
    if (Array.isArray(value) && value.length > 0) {
      const parts = value.filter(
        (part): part is string => typeof part === 'string'
      );
      if (parts.length > 0) return parts.join(' ');
    }
  }
  return null;
}

const EDIT_INPUT_KEYS =
  'old_string new_string old_str new_str oldText newText content contents patch diff edits replacement'.split(
    ' '
  );

/** An edit/write carries the new contents; a plain read never does. */
function looksLikeEdit(obj: Record<string, unknown>): boolean {
  if (Array.isArray(obj.changes)) return true;
  return EDIT_INPUT_KEYS.some((key) => key in obj);
}

const SHELL_NAMES = new Set(
  'bash shell sh zsh fish pwsh powershell cmd exec execcommand executecommand execute command commandexecution commandrun runcommand run terminal localshell shellcommand containerexec'.split(
    ' '
  )
);
const READ_NAMES = new Set(
  'read readfile readtextfile viewfile view cat open openfile'.split(' ')
);
const SEARCH_NAMES = new Set(
  'grep glob search find ripgrep rg filesearch codesearch websearch'.split(' ')
);
const LIST_DIR_NAMES = new Set(
  'listdir listdirectory listfolder readdir lsdir'.split(' ')
);
const WEB_NAMES = new Set(
  'webfetch websearch webfetchtool fetch httpfetch browse openurl urlfetch'.split(
    ' '
  )
);
const EDIT_NAMES = new Set(
  'edit editfile filechange multiedit write writefile createfile applypatch strreplace strreplaceeditor update notebookedit'.split(
    ' '
  )
);

const PATCH_SENTINEL = '*** Begin Patch';

/** Codex/OpenAI apply_patch payload — a bare string or nested under any field. */
function patchPayload(parsed: unknown, raw: string | null): string | null {
  // Prefer the parsed (unescaped) form so the header lines keep real newlines.
  if (typeof parsed === 'string' && parsed.includes(PATCH_SENTINEL)) {
    return parsed;
  }
  for (const value of Object.values(asRecord(parsed))) {
    if (typeof value === 'string' && value.includes(PATCH_SENTINEL)) {
      return value;
    }
  }
  // Last resort: a bare patch string that failed to JSON-parse arrives as raw.
  if (raw && raw.includes(PATCH_SENTINEL) && !raw.trimStart().startsWith('{')) {
    return raw;
  }
  return null;
}

/**
 * Turn whatever edit payload a tool carried into a unified-diff FileChange so
 * the rich inline-diff card renders. Fragment line numbers are not file positions.
 */
function editChanges(
  obj: Record<string, unknown>
): { path: string; changes: FileChange[] } | null {
  const path = firstPath(obj);
  if (!path) return null;

  const rawChangeKind =
    typeof obj.kind === 'string'
      ? obj.kind
      : firstString(asRecord(obj.kind), 'type');
  if (rawChangeKind?.trim().toLowerCase() === 'delete') {
    return {
      path,
      changes: [{ action: 'delete' }],
    };
  }

  const diff = firstString(obj, 'unified_diff', 'diff', 'patch');
  if (diff) {
    return {
      path,
      changes: [
        {
          action: 'edit',
          unified_diff: normalizeToolDiff(path, diff),
          has_line_numbers: /^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/m.test(diff),
        },
      ],
    };
  }

  const oldStr = firstText(
    obj,
    ...'old_string old_str oldText old_text old'.split(' ')
  );
  const newStr = firstText(
    obj,
    ...'new_string new_str newText new_text new replacement'.split(' ')
  );
  if (oldStr != null || newStr != null) {
    return {
      path,
      changes: [
        {
          action: 'edit',
          unified_diff: replacementDiff(path, oldStr ?? '', newStr ?? ''),
          has_line_numbers: false,
        },
      ],
    };
  }

  const content = firstText(obj, 'content', 'contents', 'new_content', 'text');
  if (content != null) {
    return {
      path,
      changes: [
        {
          action: 'edit',
          unified_diff: replacementDiff(path, '', content),
          has_line_numbers: false,
        },
      ],
    };
  }

  // ACP edit calls may advertise only the target location while the actual
  // patch is applied out-of-band. Preserve edit semantics so the UI can still
  // name and open the affected file instead of misclassifying it as a read.
  return {
    path,
    changes: [{ action: 'edit', unified_diff: '', has_line_numbers: false }],
  };
}

/** Normalize a tool/kind name for set membership (drops spaces, _, -, dots). */
function canonicalName(toolName: string): string {
  return toolName
    .replace(/^Running\s+/i, '')
    .replace(/[\s._-]/g, '')
    .toLowerCase();
}

/**
 * The backend frequently sets tool_name to the raw shell command (its ACP
 * title), e.g. "Get-ChildItem -Recurse" or "git status --short". Treat a
 * command-shaped title as a terminal so it renders as a 终端 card and aggregates
 * with other commands rather than the generic 工具调用 bucket.
 */
function looksLikeShellCommand(toolName: string): boolean {
  const value = toolName.trim();
  if (!value || OPAQUE_TOOL_ID.test(value)) return false;
  // PowerShell verb-noun cmdlet (Get-ChildItem, Where-Object, Set-Location…).
  if (/^[A-Z][a-z]+-[A-Z][A-Za-z]/.test(value)) return true;
  // A CLI flag, pipe, redirect, or command chain.
  return /\s--?[A-Za-z]|[|]|&&|>>?/.test(value);
}

type CommandRunAction = Extract<ActionType, { action: 'command_run' }>;

type ResolvedToolStatusKind =
  | 'created'
  | 'success'
  | 'failed'
  | 'denied'
  | 'timed_out';

function commandResult(
  status: ResolvedToolStatusKind,
  output: string | null,
  toolResult: ToolResult | null
): CommandRunAction {
  const record = asRecord(toolResult?.value);
  const reportedCode = record.exit_code ?? record.exitCode;
  const exitCode =
    typeof reportedCode === 'number' && Number.isInteger(reportedCode)
      ? reportedCode
      : null;
  const exitStatus =
    exitCode != null
      ? ({ type: 'exit_code', code: exitCode } as const)
      : status === 'success' || status === 'failed'
        ? ({ type: 'success', success: status === 'success' } as const)
        : null;
  return {
    action: 'command_run',
    category: 'other',
    command: '',
    result:
      status === 'created'
        ? output != null
          ? { exit_status: null, output }
          : null
        : {
            exit_status: exitStatus,
            output,
          },
  };
}

function firstText(
  obj: Record<string, unknown>,
  ...keys: string[]
): string | null {
  for (const key of keys) {
    if (typeof obj[key] === 'string') return obj[key];
  }
  return null;
}

function fileEditPreviews(
  parsed: unknown,
  raw: string | null
): FileEditPreview[] {
  const patch = patchPayload(parsed, raw);
  if (patch) return parseApplyPatch(patch);
  const obj = asRecord(parsed);
  const members = obj.edits ?? obj.changes;
  if (Array.isArray(members)) {
    const parentPath = firstPath(obj);
    const mergedByPath = new Map<string, FileEditPreview>();
    for (const member of members) {
      const record = asRecord(member);
      const edit = editChanges({
        ...(parentPath ? { file_path: parentPath } : {}),
        ...record,
      });
      if (!edit) continue;
      const existing = mergedByPath.get(edit.path);
      if (existing) {
        existing.changes.push(...edit.changes);
      } else {
        mergedByPath.set(edit.path, {
          path: edit.path,
          changes: [...edit.changes],
        });
      }
    }
    return Array.from(mergedByPath.values());
  }
  const edit = editChanges(obj);
  return edit ? [edit] : [];
}

export function toolResultFromPreview(
  preview: string | null
): ToolResult | null {
  if (preview == null) return null;
  try {
    const value: JsonValue = JSON.parse(preview);
    if (
      value &&
      typeof value === 'object' &&
      !Array.isArray(value) &&
      (value as Record<string, unknown>).type === 'mcpToolCall' &&
      'result' in (value as Record<string, unknown>) &&
      (value as Record<string, unknown>).result != null
    ) {
      return {
        type: { type: 'json' },
        value: (value as Record<string, unknown>).result as JsonValue,
      };
    }
    return typeof value === 'string'
      ? { type: { type: 'markdown' }, value }
      : { type: { type: 'json' }, value };
  } catch {
    return { type: { type: 'markdown' }, value: preview };
  }
}

function toolActionType(
  toolName: string,
  kind: string | null,
  parsed: unknown,
  output: string | null,
  status: ResolvedToolStatusKind,
  rawInput: string | null,
  structuredResult: ToolResult | null,
  getFileEdits: () => FileEditPreview[],
  meta: JsonValue | null = null
): ActionType {
  // A bare-string input (not a JSON object) is, for exec-style tools, the
  // command itself — render it as a terminal card instead of a generic one.
  if (
    typeof parsed === 'string' &&
    parsed.trim().length > 0 &&
    !parsed.includes(PATCH_SENTINEL) &&
    (kind == null || kind === 'execute' || kind === 'other')
  ) {
    return {
      ...commandResult(status, output, structuredResult),
      command: parsed.trim(),
    };
  }

  const obj = asRecord(parsed);
  const reportedName = toolName.trim();
  const reportedCanonical = canonicalName(reportedName);
  const reportedIsOpaque = OPAQUE_TOOL_ID.test(reportedName);
  const variant =
    reportedCanonical.length === 0 ||
    reportedIsOpaque ||
    PLACEHOLDER_TOOL_NAMES.has(reportedCanonical)
      ? firstString(obj, 'variant')
      : null;
  const name = canonicalName(variant ?? reportedName);
  const labelName = (variant ?? reportedName).trim();

  const command = firstCommand(obj);
  const path = firstPath(obj);
  const dirPath =
    firstStringDeep(obj, 'target_directory', 'directory', 'dir') ??
    (LIST_DIR_NAMES.has(name) ? path : null);
  const parsedOutput = structuredResult?.value;
  const outputRecord = asRecord(parsedOutput);
  const actionQueries = nestedRecord(obj, 'action').queries;
  const firstActionQuery = Array.isArray(actionQueries)
    ? (actionQueries.find(
        (q): q is string => typeof q === 'string' && q.trim().length > 0
      ) ?? null)
    : null;
  const query =
    firstStringDeep(obj, 'pattern', 'query', 'q', 'glob', 'regex') ??
    firstActionQuery ??
    (outputRecord
      ? firstStringDeep(outputRecord, 'pattern', 'query', 'q')
      : null);
  const url = firstUrl(obj);

  if (/(^|__)browser_/.test(toolName) || isDimoSemanticMcpTool(toolName)) {
    return {
      action: 'tool',
      tool_name: toolName,
      arguments: (parsed ?? null) as JsonValue,
      result: structuredResult,
    };
  }

  // Command — by ACP kind first (agents' titles are free-form prose, so the
  // declared kind is the reliable signal), then by name, by a `command` field,
  // or by a command-shaped tool title.
  if (
    kind === 'execute' ||
    SHELL_NAMES.has(name) ||
    (command && !READ_NAMES.has(name) && !SEARCH_NAMES.has(name)) ||
    (!command && looksLikeShellCommand(labelName))
  ) {
    return {
      ...commandResult(status, output, structuredResult),
      command: command ?? (OPAQUE_TOOL_ID.test(labelName) ? '' : labelName),
    };
  }

  if (LIST_DIR_NAMES.has(name)) {
    return {
      action: 'tool',
      tool_name: 'list_dir',
      arguments: {
        path: dirPath ?? path ?? '',
        ...(asRecord(parsed) ?? {}),
      } as JsonValue,
      result:
        output != null
          ? {
              type: { type: 'json' },
              value: (parsedOutput ?? output) as JsonValue,
            }
          : null,
    };
  }

  // Search — by kind, by name, or a bare pattern with no file path.
  if (kind === 'search' || SEARCH_NAMES.has(name) || (query && !path)) {
    return {
      action: 'search',
      query: query ?? '',
      arguments: (parsed ?? null) as JsonValue,
      result: structuredResult ?? undefined,
    };
  }

  // Web fetch — by kind, by name, or a url with no command.
  if (kind === 'fetch' || WEB_NAMES.has(name) || (url && !command)) {
    return { action: 'web_fetch', url: url ?? '' };
  }

  const isReadTool = kind === 'read' || READ_NAMES.has(name);

  // File edit / apply_patch — render an inline diff card (early style).
  if (
    !isReadTool &&
    (kind === 'edit' ||
      EDIT_NAMES.has(name) ||
      looksLikeEdit(obj) ||
      patchPayload(parsed, rawInput))
  ) {
    const edit = getFileEdits()[0];
    if (edit)
      return { action: 'file_edit', path: edit.path, changes: edit.changes };
  }

  // Plain file read — by kind, by name, or a lone path with no edit payload.
  if ((isReadTool || path) && !looksLikeEdit(obj) && path) {
    const stripped = output != null ? stripNumberedFileLines(output) : null;
    const range = readRange(obj);
    const outputRange = readRange(asRecord(structuredResult?.value));
    const lineStart =
      stripped?.startLine ?? outputRange.line_start ?? range.line_start;
    const snippetLines = stripped?.content
      ? stripped.content.split(/\r?\n/).length
      : 0;
    const lineEnd =
      stripped?.startLine != null && snippetLines > 0
        ? stripped.startLine + snippetLines - 1
        : (outputRange.line_end ?? range.line_end);

    return {
      action: 'file_read',
      path,
      ...(lineStart != null ? { line_start: lineStart } : {}),
      ...(lineEnd != null ? { line_end: lineEnd } : {}),
      ...(stripped?.content != null ? { content: stripped.content } : {}),
    };
  }

  const metaRecord = asRecord(meta);
  const subagentMetaRecord = asRecord(metaRecord.subagent);
  const claudeMetaRecord = asRecord(metaRecord.claudeCode);
  const hasSubagentMeta = Object.keys(subagentMetaRecord).length > 0;
  const subagentType =
    firstString(
      obj,
      'subagent_type',
      'agent_type',
      'subagentType',
      'agentRole',
      'TypeName'
    ) ?? firstString(subagentMetaRecord, 'subagentType', 'role');
  const isSubagentAction =
    kind === 'subagent' ||
    hasSubagentMeta ||
    claudeMetaRecord.subagent === true ||
    Boolean(subagentType) ||
    name === 'spawnsubagent' ||
    name === 'spawnagent' ||
    name === 'subagentlaunch' ||
    name === 'invokesubagent' ||
    name === 'usesubagent' ||
    name === 'runsubagent' ||
    name === 'callsubagent' ||
    name === 'dispatchsubagent' ||
    name === 'dispatchagent' ||
    name === 'subagent' ||
    name === 'collabagenttoolcall' ||
    name === 'collabtoolcall' ||
    ((name === 'agent' || name === 'task') &&
      Boolean(
        firstString(obj, 'description', 'prompt', 'Prompt', 'Role', 'objective')
      ));
  if (isSubagentAction) {
    return {
      action: 'task_create',
      description:
        firstString(
          obj,
          'description',
          'Role',
          'objective',
          'title',
          'name',
          'prompt',
          'Prompt',
          'tool'
        ) ??
        firstString(subagentMetaRecord, 'description', 'role') ??
        displayToolName(labelName, obj),
      subagent_type: subagentType ?? firstString(obj, 'tool'),
      result: structuredResult,
    };
  }

  return {
    action: 'tool',
    tool_name: displayToolName(labelName, obj),
    arguments: (parsed ?? null) as JsonValue,
    result: structuredResult,
  };
}

/** A human label for the generic card: keep real names, recover opaque ids. */
function displayToolName(
  toolName: string,
  obj: Record<string, unknown>
): string {
  if (!OPAQUE_TOOL_ID.test(toolName.trim())) return toolName;
  if (looksLikeEdit(obj)) {
    const path = firstPath(obj) ?? fileEditPreviews(obj, null)[0]?.path ?? null;
    return path
      ? i18n.t('app:turnTool.editFile', { path })
      : i18n.t('app:turnTool.editFileGeneric');
  }
  return i18n.t('app:turnTool.toolCall');
}

type McpToolMeta = {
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

function isDimoSemanticMcpTool(toolName: string): boolean {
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

function sanitizeSecretText(text: string, isError: boolean): string {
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

function sanitizeRequestSecretData(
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

function summarizeDimoMcpTool(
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

function unwrapDeferredToolCallProxy(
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

function extractMcpToolMeta(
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

function isAntigravityMcpActionSummary(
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

function resolveMcpToolName(toolName: string, mcpMeta: McpToolMeta): string {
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

type CachedToolEntry = {
  status: string | null | undefined;
  toolName: string;
  inputPreview: string | null | undefined;
  metaRef: JsonValue | null | undefined;
  resultRef: ToolResultBlock | null;
  outputPreview: string | null | undefined;
  isError: boolean | undefined;
  timestamp: string | null;
  language: string;
  entry: ToolDisplayEntry;
};

const toolEntryByUseRef = new WeakMap<ToolUseBlock, CachedToolEntry>();
const toolEntryByKey = new Map<string, CachedToolEntry>();
const MAX_TOOL_ENTRY_CACHE_SIZE = 512;

function resolveStructuredFailureStatus(
  use: ToolUseBlock,
  rawToolResult: ToolResult | null
): ToolStatus {
  const resultRecord = asRecord(rawToolResult?.value);
  const metaRecord = asRecord(use.meta);
  const resultStatus = firstString(resultRecord, 'status')
    ?.trim()
    .toLowerCase();
  const metaStatus = firstString(metaRecord, 'status')?.trim().toLowerCase();
  const exitStatusRecord = asRecord(
    resultRecord.exit_status ?? resultRecord.exitStatus
  );
  const errorRecord = asRecord(resultRecord.error);
  const errorCode = firstString(errorRecord, 'code')?.trim().toUpperCase();

  if (
    resultRecord.timed_out === true ||
    resultRecord.timedOut === true ||
    metaRecord.timed_out === true ||
    metaRecord.timedOut === true ||
    resultStatus === 'timed_out' ||
    resultStatus === 'timedout' ||
    metaStatus === 'timed_out' ||
    metaStatus === 'timedout' ||
    exitStatusRecord.type === 'timed_out' ||
    errorCode === 'ETIMEDOUT'
  ) {
    return { status: 'timed_out' };
  }

  if (
    resultRecord.denied === true ||
    metaRecord.denied === true ||
    resultStatus === 'denied' ||
    resultStatus === 'declined' ||
    metaStatus === 'denied' ||
    metaStatus === 'declined'
  ) {
    return {
      status: 'denied',
      reason:
        firstString(resultRecord, 'reason') ??
        firstString(metaRecord, 'reason') ??
        null,
    };
  }

  return { status: 'failed' };
}

function resolveToolStatus(
  use: ToolUseBlock,
  result: ToolResultBlock | null,
  rawToolResult: ToolResult | null
): ToolStatus {
  const normalized = use.status?.trim().toLowerCase() ?? null;
  if (normalized != null) {
    if (
      normalized === 'completed' ||
      normalized === 'done' ||
      normalized === 'success'
    ) {
      const structured = resolveStructuredFailureStatus(use, rawToolResult);
      if (structured.status !== 'failed') {
        return structured;
      }
      return { status: 'success' };
    }
    if (normalized === 'denied' || normalized === 'declined') {
      const resultRecord = asRecord(rawToolResult?.value);
      const metaRecord = asRecord(use.meta);
      return {
        status: 'denied',
        reason:
          firstString(resultRecord, 'reason') ??
          firstString(metaRecord, 'reason') ??
          null,
      };
    }
    if (normalized === 'timed_out' || normalized === 'timedout') {
      return { status: 'timed_out' };
    }
    if (
      normalized === 'failed' ||
      normalized === 'error' ||
      normalized === 'cancelled' ||
      normalized === 'canceled'
    ) {
      return resolveStructuredFailureStatus(use, rawToolResult);
    }
    return { status: 'created' };
  }

  if (result) {
    return result.is_error
      ? resolveStructuredFailureStatus(use, rawToolResult)
      : { status: 'success' };
  }
  return { status: 'created' };
}

export function toolBlockToNormalizedEntry(
  use: ToolUseBlock,
  result: ToolResultBlock | null,
  timestamp: string | null
): ToolDisplayEntry {
  const language = i18n.language ?? '';
  const outputPreview = result?.output_preview ?? null;
  const isError = result?.is_error;

  const refHit = toolEntryByUseRef.get(use);
  if (
    refHit &&
    refHit.status === use.status &&
    refHit.toolName === use.tool_name &&
    refHit.inputPreview === use.input_preview &&
    refHit.metaRef === use.meta &&
    (refHit.resultRef === result ||
      (refHit.outputPreview === outputPreview && refHit.isError === isError)) &&
    refHit.timestamp === timestamp &&
    refHit.language === language
  ) {
    return refHit.entry;
  }

  const cacheKey = use.tool_use_id
    ? `${use.tool_use_id}:${use.status ?? ''}:${timestamp ?? ''}:${language}`
    : null;
  if (cacheKey) {
    const keyHit = toolEntryByKey.get(cacheKey);
    if (
      keyHit &&
      keyHit.toolName === use.tool_name &&
      keyHit.inputPreview === use.input_preview &&
      keyHit.metaRef === use.meta &&
      keyHit.outputPreview === outputPreview &&
      keyHit.isError === isError
    ) {
      toolEntryByUseRef.set(use, keyHit);
      return keyHit.entry;
    }
  }

  const rawParsedInput = parseRawInput(use);
  const outerParsed = unwrapMcpArguments(rawParsedInput, use.tool_name);
  const rawToolResult = toolResultFromPreview(outputPreview);
  const rawOutput = extractOutputText(outputPreview, rawToolResult);
  const status = resolveToolStatus(use, result, rawToolResult);
  const statusKind: ResolvedToolStatusKind =
    status.status === 'pending_approval' ? 'created' : status.status;

  const mcpMeta = extractMcpToolMeta(use.meta, use.tool_name, rawParsedInput);
  const resolvedOuterName = resolveMcpToolName(use.tool_name, mcpMeta);
  const deferredProxy = unwrapDeferredToolCallProxy(
    outerParsed,
    resolvedOuterName,
    mcpMeta
  );
  const effectiveToolName = deferredProxy?.toolName ?? resolvedOuterName;
  const isRequestSecret =
    effectiveToolName.trim().toLowerCase() === 'request_secret';
  const unwrappedArgs = deferredProxy ? deferredProxy.arguments : outerParsed;
  const parsed = isRequestSecret
    ? sanitizeRequestSecretData(unwrappedArgs)
    : unwrappedArgs;

  const outputIsActionSummary = isAntigravityMcpActionSummary(
    mcpMeta,
    statusKind,
    rawOutput
  );
  const inferredDescription = outputIsActionSummary
    ? (mcpMeta.prompt ?? rawOutput?.trim() ?? null)
    : mcpMeta.prompt;
  const baseResult = outputIsActionSummary ? null : rawToolResult;
  const toolResult =
    isRequestSecret && baseResult
      ? {
          ...baseResult,
          value:
            typeof baseResult.value === 'string'
              ? sanitizeSecretText(baseResult.value, Boolean(isError))
              : sanitizeRequestSecretData(baseResult.value, Boolean(isError)),
        }
      : baseResult;
  const output = outputIsActionSummary || isRequestSecret ? null : rawOutput;

  const semanticSummary = summarizeDimoMcpTool(
    effectiveToolName,
    parsed,
    toolResult?.value ?? null
  );
  const existingMeta = asRecord(use.meta);
  const existingMcp = asRecord(existingMeta.mcp);
  const mcpPatch = deferredProxy
    ? {
        ...existingMcp,
        ...(deferredProxy.server ? { server: deferredProxy.server } : {}),
        tool: deferredProxy.toolName,
        proxyTool: deferredProxy.proxyTool,
      }
    : Boolean(mcpMeta.server && mcpMeta.tool) &&
        firstString(existingMcp, 'tool', 'tool_name', 'toolName') == null
      ? { server: mcpMeta.server, tool: mcpMeta.tool }
      : null;
  const promptPatch =
    inferredDescription && !mcpMeta.prompt ? inferredDescription : null;
  const summaryPatch =
    semanticSummary?.summary &&
    !inferredDescription &&
    !firstString(asRecord(parsed), 'description', 'toolSummary', 'toolAction')
      ? semanticSummary.summary
      : null;
  const effectiveMeta: JsonValue | null =
    promptPatch || mcpPatch || summaryPatch
      ? ({
          ...existingMeta,
          ...(promptPatch ? { prompt: promptPatch } : {}),
          ...(summaryPatch ? { toolSummary: summaryPatch } : {}),
          ...(mcpPatch ? { mcp: mcpPatch } : {}),
        } as JsonValue)
      : ((use.meta ?? null) as JsonValue);

  const effectiveRawInput = deferredProxy ? null : (use.input_preview ?? null);
  let editPreviews: FileEditPreview[] | null = null;
  const getFileEdits = () =>
    (editPreviews ??= fileEditPreviews(parsed, effectiveRawInput));
  const actionType = toolActionType(
    effectiveToolName,
    use.kind ?? null,
    parsed,
    output,
    statusKind,
    effectiveRawInput,
    toolResult,
    getFileEdits,
    effectiveMeta
  );
  const fileEdits = actionType.action === 'file_edit' ? getFileEdits() : [];

  // Inline content used as a fallback label/detail by the rich cards.
  const content =
    actionType.action === 'command_run'
      ? actionType.command
      : actionType.action === 'file_read' || actionType.action === 'file_edit'
        ? actionType.path
        : actionType.action === 'search'
          ? actionType.query
          : actionType.action === 'web_fetch'
            ? actionType.url
            : actionType.action === 'tool'
              ? (semanticSummary?.detail ?? '')
              : effectiveToolName;

  const entry: ToolDisplayEntry = {
    timestamp,
    content,
    ...(fileEdits.length > 0 ? { fileEdits } : {}),
    toolResult,
    toolArguments: (parsed ?? null) as JsonValue,
    toolUseId: use.tool_use_id ?? null,
    toolMeta: effectiveMeta,
    entry_type: {
      type: 'tool_use',
      tool_name: effectiveToolName,
      action_type: actionType,
      status,
    },
  };

  const cachedRecord: CachedToolEntry = {
    status: use.status,
    toolName: use.tool_name,
    inputPreview: use.input_preview,
    metaRef: use.meta,
    resultRef: result,
    outputPreview,
    isError,
    timestamp,
    language,
    entry,
  };
  toolEntryByUseRef.set(use, cachedRecord);
  if (cacheKey) {
    if (
      toolEntryByKey.size >= MAX_TOOL_ENTRY_CACHE_SIZE &&
      !toolEntryByKey.has(cacheKey)
    ) {
      const oldestKey = toolEntryByKey.keys().next().value;
      if (oldestKey !== undefined) {
        toolEntryByKey.delete(oldestKey);
      }
    }
    toolEntryByKey.set(cacheKey, cachedRecord);
  }

  return entry;
}
