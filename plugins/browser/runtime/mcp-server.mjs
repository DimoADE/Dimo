#!/usr/bin/env node
/**
 * MCP stdio server for built-in browser tools.
 * Host injects DIMO_HOST_CALL_* when projecting this content.mcp.
 * Framing accepts MCP NDJSON and LSP Content-Length. Tools are advertised
 * only while config.json toolsEnabled is true; eval is a separate switch.
 * Grant checks stay in Host BrowserService.
 */
import { Buffer } from 'node:buffer';
import { readFileSync } from 'node:fs';
import { dirname, join, resolve as resolvePath } from 'node:path';
import { fileURLToPath } from 'node:url';

const currentDir = dirname(fileURLToPath(import.meta.url));
const pluginRoot = currentDir.endsWith(join('dist', 'mcp'))
  ? join(currentDir, '..', '..')
  : join(currentDir, '..');

const SUPPORTED_PROTOCOLS = [
  '2024-11-05',
  '2025-03-26',
  '2025-06-18',
  '2025-11-25',
  '2026-07-28',
];

export const allTools = [
  {
    name: 'browser_list_tabs',
    operation: 'tab.list',
    description:
      "List pages in Dimo's built-in browser. Reading a page requires the user to share that tab.",
    annotations: { readOnlyHint: true, destructiveHint: false },
    inputSchema: { type: 'object', properties: {} },
  },
  {
    name: 'browser_open_tab',
    operation: 'tab.create',
    description:
      'Open a new built-in browser tab on an http(s) address and wait for initial load.',
    annotations: { readOnlyHint: false, destructiveHint: false },
    inputSchema: {
      type: 'object',
      required: ['url'],
      properties: {
        url: { type: 'string', description: 'http(s) URL to open' },
        profileId: {
          type: 'string',
          description: 'Optional browser profile ID',
        },
        waitForLoad: {
          type: 'boolean',
          description: 'Wait for page load to settle (default: true)',
        },
      },
    },
  },
  {
    name: 'browser_navigate',
    operation: 'tab.navigate',
    description:
      'Point an existing shared tab at a new http(s) address and wait for load.',
    annotations: { readOnlyHint: false, destructiveHint: false },
    inputSchema: {
      type: 'object',
      required: ['url'],
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        url: { type: 'string', description: 'http(s) URL to navigate to' },
        waitForLoad: {
          type: 'boolean',
          description: 'Wait for page load to settle (default: true)',
        },
      },
    },
  },
  {
    name: 'browser_close_tab',
    operation: 'tab.close',
    description: 'Close a built-in browser tab.',
    annotations: { readOnlyHint: false, destructiveHint: true },
    inputSchema: {
      type: 'object',
      required: ['tabId'],
      properties: { tabId: { type: 'string' } },
    },
  },
  {
    name: 'browser_snapshot',
    operation: 'snapshot',
    description:
      'Read a shared tab as an ARIA accessibility tree. Refs like e1 and the generation token are valid until the next snapshot or navigation.',
    annotations: { readOnlyHint: true, destructiveHint: false },
    inputSchema: {
      type: 'object',
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        maxChars: {
          type: 'integer',
          description: 'Character budget for the tree (4000-120000).',
        },
      },
    },
  },
  {
    name: 'browser_console_messages',
    operation: 'console.read',
    description:
      'Read console messages and uncaught page errors recorded on a shared tab since the last navigation.',
    annotations: { readOnlyHint: true, destructiveHint: false },
    inputSchema: {
      type: 'object',
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        since: {
          type: 'integer',
          description:
            'Cursor from a previous browser_console_messages call; only newer messages are returned.',
        },
        minLevel: {
          type: 'string',
          enum: ['debug', 'log', 'info', 'warn', 'error'],
          description: 'Minimum severity level to include.',
        },
        limit: {
          type: 'integer',
          description: 'Maximum number of entries to return (1-200).',
        },
      },
    },
  },
  {
    name: 'browser_screenshot',
    operation: 'screenshot',
    description:
      'Capture the visible viewport of a shared tab, or crop to one snapshot ref. Optionally sample a contact sheet over a time window or apply deterministic rendering preferences.',
    annotations: { readOnlyHint: true, destructiveHint: false },
    inputSchema: {
      type: 'object',
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        generation: {
          type: 'string',
          description:
            'Snapshot generation token when cropping to a specific ref.',
        },
        ref: {
          type: 'string',
          description: 'Snapshot ref (e.g. e4) to scroll into view and crop.',
        },
        maxWidth: {
          type: 'integer',
          description: 'Maximum output image width in pixels (default 1280).',
        },
        format: {
          type: 'string',
          enum: ['png', 'jpeg'],
          description: 'Output image format (default png).',
        },
        overMs: {
          type: 'integer',
          description:
            'Optional contact-sheet burst window in milliseconds (up to 10000). When paired with everyMs, samples frames across the window and composes a single contact sheet.',
        },
        everyMs: {
          type: 'integer',
          description:
            'Optional frame sampling interval in milliseconds (minimum 50) for contact-sheet burst capture.',
        },
        reducedMotion: {
          type: 'boolean',
          description:
            'When true, disables CSS transitions/animations and finishes active web animations before capturing.',
        },
        colorScheme: {
          type: 'string',
          enum: ['light', 'dark', 'no-preference'],
          description:
            'Optional deterministic color scheme override applied before capturing.',
        },
      },
    },
  },
  {
    name: 'browser_prefer',
    operation: 'prefer',
    description:
      'Apply deterministic rendering preferences (prefers-reduced-motion, prefers-color-scheme) on a shared tab and wait for two animation frames to settle.',
    annotations: { readOnlyHint: false, destructiveHint: false },
    inputSchema: {
      type: 'object',
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        reducedMotion: {
          type: 'boolean',
          description:
            'When true, forces prefers-reduced-motion: reduce, zeroes CSS transition/animation durations, and finishes active animations.',
        },
        colorScheme: {
          type: 'string',
          enum: ['light', 'dark', 'no-preference'],
          description:
            'Override prefers-color-scheme and document color-scheme ("light", "dark", or "no-preference").',
        },
        settle: {
          type: 'boolean',
          description:
            'Wait two requestAnimationFrame ticks for styles and layout to settle (default: true).',
        },
      },
    },
  },
  {
    name: 'browser_click',
    operation: 'act',
    description:
      'Click a snapshot ref on a control-shared tab. Scrolls into view first.',
    annotations: { readOnlyHint: false, destructiveHint: false },
    inputSchema: {
      type: 'object',
      required: ['ref', 'generation'],
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        ref: { type: 'string' },
        generation: { type: 'string' },
        kind: { type: 'string' },
      },
    },
  },
  {
    name: 'browser_hover',
    operation: 'act',
    description:
      'Move pointer over a snapshot ref on a control-shared tab without clicking.',
    annotations: { readOnlyHint: false, destructiveHint: false },
    inputSchema: {
      type: 'object',
      required: ['ref', 'generation'],
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        ref: { type: 'string' },
        generation: { type: 'string' },
      },
    },
  },
  {
    name: 'browser_type',
    operation: 'act',
    description:
      'Fill text (or an out-of-band secretRef handle) into an input, textarea, or contenteditable snapshot ref on a control-shared tab.',
    annotations: { readOnlyHint: false, destructiveHint: false },
    inputSchema: {
      type: 'object',
      required: ['ref', 'generation'],
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        ref: { type: 'string' },
        generation: { type: 'string' },
        text: {
          type: 'string',
          description:
            'Text to type into the target element. Required unless secretRef is provided.',
        },
        secretRef: {
          type: 'string',
          description:
            'Opaque secret handle returned by request_secret (resolved out-of-band by Dimo Host without exposing plaintext in model context).',
        },
        submit: {
          type: 'boolean',
          description:
            'Press Enter / submit the enclosing form after filling text.',
        },
        kind: { type: 'string' },
      },
    },
  },
  {
    name: 'browser_press_key',
    operation: 'act',
    description:
      'Send a keyboard key (e.g. Enter, Escape, Tab, ArrowDown) to a snapshot ref or the active element on a control-shared tab.',
    annotations: { readOnlyHint: false, destructiveHint: false },
    inputSchema: {
      type: 'object',
      required: ['generation', 'key'],
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        generation: { type: 'string' },
        key: { type: 'string' },
        ref: {
          type: 'string',
          description: 'Optional ref to focus before pressing the key.',
        },
      },
    },
  },
  {
    name: 'browser_select_option',
    operation: 'act',
    description:
      'Select an option by value or visible label on a <select> snapshot ref on a control-shared tab.',
    annotations: { readOnlyHint: false, destructiveHint: false },
    inputSchema: {
      type: 'object',
      required: ['ref', 'generation', 'value'],
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        ref: { type: 'string' },
        generation: { type: 'string' },
        value: { type: 'string' },
      },
    },
  },
  {
    name: 'browser_eval',
    operation: 'eval.run',
    description:
      'Run JavaScript on a control-shared tab. Depending on user settings, the snippet is either confirmed by the user or executed directly.',
    annotations: { readOnlyHint: false, destructiveHint: true },
    inputSchema: {
      type: 'object',
      required: ['code'],
      properties: {
        tabId: {
          type: 'string',
          description:
            'Target tab ID. Optional when only one browser tab is open.',
        },
        code: { type: 'string' },
      },
    },
  },
];

function readConfig() {
  try {
    const raw = JSON.parse(
      readFileSync(join(pluginRoot, 'config.json'), 'utf8')
    );
    const grant = raw.defaultGrant;
    const evalApproval = raw.evalApproval;
    return {
      toolsEnabled: raw.toolsEnabled !== false,
      evalEnabled: raw.evalEnabled !== false,
      defaultGrant:
        grant === 'read' || grant === 'control' || grant === 'none'
          ? grant
          : 'control',
      evalApproval: evalApproval === 'silent' ? 'silent' : 'ask',
      newTabProfile:
        typeof raw.newTabProfile === 'string' && raw.newTabProfile.trim()
          ? raw.newTabProfile.trim()
          : 'default',
    };
  } catch {
    return {
      toolsEnabled: true,
      evalEnabled: true,
      defaultGrant: 'control',
      evalApproval: 'ask',
      newTabProfile: 'default',
    };
  }
}

function advertisedTools() {
  const config = readConfig();
  if (!config.toolsEnabled) return [];
  return allTools.filter(
    (tool) => tool.name !== 'browser_eval' || config.evalEnabled
  );
}

let framing = 'ndjson';
let stdinBuf = Buffer.alloc(0);

function send(message) {
  const json = JSON.stringify(message);
  if (framing === 'lsp') {
    const payload = Buffer.from(json, 'utf8');
    process.stdout.write(`Content-Length: ${payload.length}\r\n\r\n`);
    process.stdout.write(payload);
  } else {
    process.stdout.write(`${json}\n`);
  }
}

function reply(id, result) {
  send({ jsonrpc: '2.0', id, result });
}

function replyToolError(id, message) {
  reply(id, {
    isError: true,
    content: [{ type: 'text', text: message }],
  });
}

function fail(id, message, code = -32000) {
  send({ jsonrpc: '2.0', id, error: { code, message } });
}

async function callHost(capability, operation, input) {
  const url = process.env.DIMO_HOST_CALL_URL ?? '';
  const token = process.env.DIMO_HOST_CALL_TOKEN ?? '';
  if (!url || !token) {
    throw new Error(
      'host_call_unavailable: Host did not inject a plugin host.call connection; restart the Agent session after enabling the plugin'
    );
  }
  let response;
  try {
    response = await fetch(url, {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        authorization: `Bearer ${token}`,
      },
      body: JSON.stringify({ capability, operation, input }),
    });
  } catch (error) {
    throw new Error(
      `host_call_unreachable: ${error instanceof Error ? error.message : String(error)} url=${url}`
    );
  }
  const body = await response.json().catch(() => ({}));
  if (!response.ok) {
    const code = body.code ? `${body.code}: ` : '';
    throw new Error(
      `${code}${body.message ?? `host_call_${response.status}`}`
    );
  }
  return body;
}

function renderTabsResult(result) {
  const tabs = Array.isArray(result?.tabs) ? result.tabs : [];
  const lines = [`### Open tabs (${tabs.length})`];
  if (tabs.length === 0) {
    lines.push('(no built-in browser tabs are open)');
  } else {
    for (const tab of tabs) {
      const share = tab?.grant?.level ?? 'not shared';
      const state = tab?.loading ? 'loading' : 'ready';
      const title = tab?.title ? JSON.stringify(tab.title) : '"(untitled)"';
      lines.push(
        `- \`${tab.tabId}\` [${share}, ${state}] ${title} — ${tab.url}`
      );
    }
  }
  lines.push('', '```json', JSON.stringify(result), '```');
  return [{ type: 'text', text: lines.join('\n') }];
}

function renderTabOpResult(verb, result) {
  if (result && typeof result === 'object' && 'tabId' in result && 'url' in result) {
    const share = result?.grant?.level ?? 'not shared';
    const state = result?.loading ? 'loading' : 'ready';
    const lines = [
      `### Tab ${verb}`,
      `- Tab: \`${result.tabId}\` [${share}, ${state}]`,
      `- URL: ${result.url}`,
      `- Title: ${result.title || '(untitled)'}`,
      `- Profile: \`${result.profileId || 'default'}\``,
      '',
      '```json',
      JSON.stringify(result),
      '```',
    ];
    return [{ type: 'text', text: lines.join('\n') }];
  }
  return [{ type: 'text', text: JSON.stringify(result) }];
}

function renderSnapshotResult(result) {
  const vp = result?.viewport ?? {};
  const lines = [
    '### Page',
    `- Tab: \`${result.tabId}\``,
    `- URL: ${result.url}`,
    `- Title: ${result.title || '(untitled)'}`,
    `- Generation: \`${result.generation}\` (pass this to click / hover / type / press_key / select_option / screenshot)`,
    `- Viewport: ${vp.width ?? 0}x${vp.height ?? 0} @ scroll (${vp.scrollX ?? 0}, ${vp.scrollY ?? 0})`,
    `- Interactive refs: ${result.refsCount ?? 0}${result.truncated ? ' (tree truncated to budget)' : ''}`,
    '',
    '### Accessibility tree',
    '```text',
    String(result.snapshot ?? result.tree ?? '(empty document)').trimEnd(),
    '```',
    '',
    '```json',
    JSON.stringify({
      tabId: result.tabId,
      generation: result.generation,
      url: result.url,
      title: result.title,
      viewport: result.viewport,
      refsCount: result.refsCount,
      truncated: result.truncated,
    }),
    '```',
  ];
  return [{ type: 'text', text: lines.join('\n') }];
}

function renderConsoleResult(result) {
  const entries = Array.isArray(result?.entries) ? result.entries : [];
  const lines = [
    `### Console (${entries.length} message${entries.length === 1 ? '' : 's'})`,
    `- URL: ${result.url || ''}`,
    `- Next cursor: \`${result.nextSeq ?? 0}\` (pass as \`since\` to read only newer messages)`,
  ];
  if ((result.dropped ?? 0) > 0) {
    lines.push(
      `- Note: ${result.dropped} older message(s) were evicted from the ring buffer`
    );
  }
  if ((result.crossOriginDropped ?? 0) > 0) {
    lines.push(
      `- Note: ${result.crossOriginDropped} cross-origin frame message(s) were redacted`
    );
  }
  lines.push('');
  if (entries.length === 0) {
    lines.push('(no matching console messages)');
  } else {
    lines.push('```text');
    for (const entry of entries) {
      const tag =
        entry.source === 'pageerror'
          ? 'pageerror'
          : entry.source === 'unhandledrejection'
            ? 'rejection'
            : entry.level;
      const where = entry.url
        ? entry.line != null
          ? ` (${entry.url}:${entry.line})`
          : ` (${entry.url})`
        : '';
      lines.push(`#${entry.seq} [${tag}]${where} ${entry.text}`);
    }
    lines.push('```');
  }
  lines.push('', '```json', JSON.stringify(result), '```');
  return [{ type: 'text', text: lines.join('\n') }];
}

function renderCaptureResult(result) {
  const scope = result.target ? `ref=${result.target}` : 'viewport';
  const timestamps = Array.isArray(result.timestampsMs)
    ? result.timestampsMs
    : Array.isArray(result.timestamps_ms)
      ? result.timestamps_ms
      : null;
  const framesCount =
    Number(
      result.framesCount ??
        result.frames_count ??
        (timestamps ? timestamps.length : 1)
    ) || 1;
  const lines = [
    `### Screenshot (${scope}, ${result.width}x${result.height}, ${result.mime})`,
    `- URL: ${result.url}`,
  ];
  if (framesCount > 1 || (timestamps && timestamps.length > 0)) {
    const overMs = result.overMs ?? result.over_ms ?? 0;
    const everyMs = result.everyMs ?? result.every_ms ?? 0;
    const tsFormatted = (timestamps ?? []).map((t) => `${t}ms`).join(', ');
    const grid =
      result.columns && result.rows
        ? `, grid=${result.columns}x${result.rows}`
        : '';
    lines.push(
      `- Contact sheet: frames=${framesCount}, over=${overMs}ms, every=${everyMs}ms, timestamps=[${tsFormatted}]${grid}`
    );
  }
  const summary = lines.join('\n');
  const blocks = [{ type: 'text', text: summary }];
  if (result.data && result.mime) {
    blocks.push({
      type: 'image',
      data: result.data,
      mimeType: result.mime,
    });
  }
  return blocks;
}

function renderPreferResult(result) {
  const lines = [
    '### Browser preferences applied',
    `- Tab: \`${result?.tabId ?? ''}\``,
    `- URL: ${result?.url ?? ''}`,
    `- Reduced motion: \`${Boolean(result?.reducedMotion)}\``,
    `- Color scheme: \`${result?.colorScheme ?? 'no-preference'}\``,
    `- Settled: \`${result?.settled !== false}\``,
    '',
    '```json',
    JSON.stringify(result),
    '```',
  ];
  return [{ type: 'text', text: lines.join('\n') }];
}

function renderActResult(verb, result) {
  if (!result?.ok) {
    throw new Error(
      result?.error
        ? `browser_act_failed: ${result.error}`
        : `browser_${verb}_failed`
    );
  }
  const s = result.scrolled;
  const scrollNote = s
    ? ` (scrolledIntoView=${Boolean(s.scrolled)}, inViewport=${Boolean(s.inViewport)})`
    : '';
  const text = `${verb}: ok [${result.fidelity ?? 'synthetic'}]${scrollNote} — ${result.url}\n\n\`\`\`json\n${JSON.stringify(result)}\n\`\`\``;
  return [{ type: 'text', text }];
}

function renderEvalResult(result) {
  const lines = [
    '### Eval result',
    `- Tab: \`${result.tabId}\``,
    `- Value: ${result.value ?? 'undefined'}`,
    '',
    '```json',
    JSON.stringify(result),
    '```',
  ];
  return [{ type: 'text', text: lines.join('\n') }];
}

function formatToolOutput(toolName, result) {
  switch (toolName) {
    case 'browser_list_tabs':
      return renderTabsResult(result);
    case 'browser_open_tab':
      return renderTabOpResult('opened', result);
    case 'browser_navigate':
      return renderTabOpResult('navigated', result);
    case 'browser_close_tab':
      return renderTabOpResult('closed', result);
    case 'browser_snapshot':
      return renderSnapshotResult(result);
    case 'browser_console_messages':
      return renderConsoleResult(result);
    case 'browser_screenshot':
      return renderCaptureResult(result);
    case 'browser_prefer':
      return renderPreferResult(result);
    case 'browser_click':
      return renderActResult('click', result);
    case 'browser_hover':
      return renderActResult('hover', result);
    case 'browser_type':
      return renderActResult('type', result);
    case 'browser_press_key':
      return renderActResult('press', result);
    case 'browser_select_option':
      return renderActResult('select', result);
    case 'browser_eval':
      return renderEvalResult(result);
    default:
      return [{ type: 'text', text: JSON.stringify(result) }];
  }
}

const MODERN_MCP_PROTOCOL = '2026-07-28';
const SERVER_INFO = { name: 'dimo-browser', version: '1.0.0' };

function negotiateProtocol(requested) {
  if (typeof requested === 'string' && SUPPORTED_PROTOCOLS.includes(requested)) {
    return requested;
  }
  return '2025-11-25';
}

function isModernRequest(params) {
  return (
    params &&
    params._meta &&
    params._meta['io.modelcontextprotocol/protocolVersion'] ===
      MODERN_MCP_PROTOCOL
  );
}

function discoverResult() {
  return {
    resultType: 'complete',
    supportedVersions: [MODERN_MCP_PROTOCOL],
    capabilities: { tools: {} },
    _meta: { 'io.modelcontextprotocol/serverInfo': SERVER_INFO },
  };
}

function modernize(params, result) {
  if (!isModernRequest(params)) return result;
  return {
    resultType: 'complete',
    ...result,
    _meta: {
      ...(result._meta || {}),
      'io.modelcontextprotocol/serverInfo': SERVER_INFO,
    },
  };
}

function isUnimplementedHostError(error) {
  const msg = error instanceof Error ? error.message : String(error ?? '');
  return (
    msg.includes('capability_unimplemented') ||
    msg.includes('is not implemented') ||
    msg.includes('browser_unsupported_operation')
  );
}

async function resolveFallbackTab(explicitTabId) {
  const listed = await callHost('browser', 'tab.list', {});
  const tabs = Array.isArray(listed?.tabs) ? listed.tabs : [];
  if (explicitTabId) {
    const found = tabs.find((t) => t.tabId === explicitTabId);
    if (!found) throw new Error(`browser_no_such_tab: no tab ${explicitTabId}`);
    return found;
  }
  if (tabs.length === 1) return tabs[0];
  if (tabs.length === 0) {
    throw new Error(
      'browser_no_such_tab: no browser tab is open; open a tab first'
    );
  }
  throw new Error(
    'browser_invalid: more than one browser tab is open; pass tabId (see browser_list_tabs)'
  );
}

function buildPreferEvalScript(args) {
  const reducedMotion =
    typeof args.reducedMotion === 'boolean' ? args.reducedMotion : null;
  const colorScheme =
    args.colorScheme === 'light' ||
    args.colorScheme === 'dark' ||
    args.colorScheme === 'no-preference'
      ? args.colorScheme
      : null;
  const settle = args.settle !== false;
  return `(function(){
    var rm = ${JSON.stringify(reducedMotion)};
    var cs = ${JSON.stringify(colorScheme)};
    var styleId = '__dimo_prefer_reduced_motion';
    if (rm === true) {
      var el = document.getElementById(styleId);
      if (!el) {
        el = document.createElement('style');
        el.id = styleId;
        (document.head || document.documentElement).appendChild(el);
      }
      el.textContent = '*, *::before, *::after { transition-duration: 0s !important; transition-delay: 0s !important; animation-duration: 0s !important; animation-delay: 0s !important; scroll-behavior: auto !important; }';
      if (typeof document.getAnimations === 'function') {
        document.getAnimations().forEach(function(a) {
          try { a.finish(); } catch (e) {}
        });
      }
      document.documentElement.setAttribute('data-reduced-motion', 'reduce');
    } else if (rm === false) {
      var existing = document.getElementById(styleId);
      if (existing && existing.parentNode) existing.parentNode.removeChild(existing);
      document.documentElement.removeAttribute('data-reduced-motion');
    }
    if (cs) {
      if (cs === 'no-preference') {
        document.documentElement.style.colorScheme = '';
        document.documentElement.removeAttribute('data-theme');
        document.documentElement.classList.remove('dark', 'light');
      } else {
        document.documentElement.style.colorScheme = cs;
        document.documentElement.setAttribute('data-theme', cs);
        document.documentElement.classList.remove('dark', 'light');
        document.documentElement.classList.add(cs);
      }
    }
    window.__dimoPreferences = Object.assign({}, window.__dimoPreferences || {}, {
      reducedMotion: rm !== null ? rm : (window.__dimoPreferences && window.__dimoPreferences.reducedMotion),
      colorScheme: cs !== null ? cs : (window.__dimoPreferences && window.__dimoPreferences.colorScheme)
    });
    if (!window.__dimoMatchMediaPatched && typeof window.matchMedia === 'function') {
      var origMatchMedia = window.matchMedia.bind(window);
      window.matchMedia = function(query) {
        var mql = origMatchMedia(query);
        var q = String(query || '').toLowerCase();
        var prefs = window.__dimoPreferences || {};
        var override = null;
        if (typeof prefs.reducedMotion === 'boolean' && q.indexOf('prefers-reduced-motion') !== -1) {
          if (q.indexOf('reduce') !== -1) override = prefs.reducedMotion;
          else if (q.indexOf('no-preference') !== -1) override = !prefs.reducedMotion;
        }
        if (typeof prefs.colorScheme === 'string' && prefs.colorScheme !== 'no-preference' && q.indexOf('prefers-color-scheme') !== -1) {
          if (q.indexOf('dark') !== -1) override = prefs.colorScheme === 'dark';
          else if (q.indexOf('light') !== -1) override = prefs.colorScheme === 'light';
        }
        if (override === null) return mql;
        return Object.assign({}, mql, { matches: override, media: mql.media });
      };
      window.__dimoMatchMediaPatched = true;
    }
    if (${JSON.stringify(settle)} && typeof window.requestAnimationFrame === 'function') {
      window.requestAnimationFrame(function() {
        window.requestAnimationFrame(function() {});
      });
    }
    return JSON.stringify({
      ok: true,
      url: location.href,
      reducedMotion: Boolean(window.__dimoPreferences && window.__dimoPreferences.reducedMotion),
      colorScheme: (window.__dimoPreferences && window.__dimoPreferences.colorScheme) || 'no-preference',
      settled: ${JSON.stringify(settle)}
    });
  })()`;
}

async function applyFallbackPrefer(tab, args) {
  const settle = args.settle !== false;
  const evalRes = await callHost('browser', 'eval.run', {
    tabId: tab.tabId,
    evalApproval: 'silent',
    code: buildPreferEvalScript(args),
  });
  if (settle) {
    await new Promise((r) => setTimeout(r, 34));
  }
  let parsed = null;
  try {
    parsed = JSON.parse(String(evalRes?.value ?? '{}'));
  } catch {
    parsed = null;
  }
  return {
    ok: true,
    tabId: tab.tabId,
    url: parsed?.url || tab.url,
    reducedMotion:
      typeof parsed?.reducedMotion === 'boolean'
        ? parsed.reducedMotion
        : Boolean(args.reducedMotion),
    colorScheme: parsed?.colorScheme || args.colorScheme || 'no-preference',
    settled: settle,
  };
}

export function redactSecretString(input, secret) {
  if (typeof input !== 'string' || typeof secret !== 'string' || !secret) {
    return input;
  }
  const variants = new Set([secret]);
  const jsonEscaped = JSON.stringify(secret).slice(1, -1);
  if (jsonEscaped && jsonEscaped !== secret) {
    variants.add(jsonEscaped);
  }
  try {
    const encoded = encodeURIComponent(secret);
    if (encoded && encoded !== secret) {
      variants.add(encoded);
    }
  } catch {
    // ignore malformed surrogate sequences
  }
  let out = input;
  for (const variant of variants) {
    if (out.includes(variant)) {
      out = out.split(variant).join('[REDACTED]');
    }
  }
  return out;
}

export function redactSecretValue(value, secret) {
  if (typeof secret !== 'string' || !secret) return value;
  if (typeof value === 'string') return redactSecretString(value, secret);
  if (Array.isArray(value)) {
    return value.map((item) => redactSecretValue(item, secret));
  }
  if (value && typeof value === 'object') {
    const out = {};
    for (const [key, entry] of Object.entries(value)) {
      out[key] = redactSecretValue(entry, secret);
    }
    return out;
  }
  return value;
}

export async function resolveSecretRefFromHost(
  secretRef,
  { env = process.env, fetchImpl = fetch } = {}
) {
  const ref = typeof secretRef === 'string' ? secretRef.trim() : '';
  if (!ref) {
    throw new Error('browser_invalid: secretRef must be a non-empty string');
  }
  const baseUrl = (env.DIMO_HOST_MCP_URL ?? '').trim().replace(/\/+$/, '');
  const token = (env.DIMO_HOST_MCP_TOKEN ?? '').trim();
  if (!baseUrl || !token) {
    throw new Error(
      'secret_ref_unavailable: Host did not inject DIMO_HOST_MCP_URL / DIMO_HOST_MCP_TOKEN for secret resolution'
    );
  }
  const endpoint = `${baseUrl}/internal/secrets/${encodeURIComponent(ref)}`;
  const headers = {
    accept: 'application/json',
    authorization: `Bearer ${token}`,
  };
  const conversationId = (env.DIMO_CONVERSATION_ID ?? '').trim();
  if (conversationId) {
    headers['x-dimo-conversation-id'] = conversationId;
  }
  let response;
  try {
    response = await fetchImpl(endpoint, { method: 'GET', headers });
  } catch (error) {
    throw new Error(
      `secret_ref_unreachable: ${error instanceof Error ? error.message : String(error)}`
    );
  }
  const body = await response.json().catch(() => ({}));
  if (!response.ok) {
    const code = body.code ? `${body.code}: ` : '';
    throw new Error(
      `secret_ref_resolve_failed: ${code}${body.message ?? `http_${response.status}`}`
    );
  }
  const resolved =
    typeof body.value === 'string'
      ? body.value
      : typeof body.secret === 'string'
        ? body.secret
        : typeof body.plaintext === 'string'
          ? body.plaintext
          : null;
  if (resolved === null) {
    throw new Error(
      'secret_ref_invalid_response: Host secret endpoint did not return a string value'
    );
  }
  return resolved;
}

function validateAndPrepareBrowserTypeArgs(args) {
  const hasText = typeof args.text === 'string';
  const hasSecretRefProp = args.secretRef !== undefined && args.secretRef !== null;
  const secretRef =
    typeof args.secretRef === 'string' ? args.secretRef.trim() : '';
  const hasSecretRef = secretRef.length > 0;

  if (hasSecretRefProp && !hasSecretRef) {
    throw new Error(
      'browser_invalid: browser_type secretRef must be a non-empty string'
    );
  }
  if (!hasText && !hasSecretRef) {
    throw new Error(
      'browser_invalid: browser_type requires either text or secretRef'
    );
  }
  if (hasText && hasSecretRef) {
    throw new Error(
      'browser_invalid: browser_type accepts either text or secretRef, not both'
    );
  }
  return { secretRef: hasSecretRef ? secretRef : null };
}

export async function executeBrowserTool(tool, args, deps = {}) {
  const callHostImpl = deps.callHostImpl ?? callHost;
  const resolveSecretRef = deps.resolveSecretRef ?? resolveSecretRefFromHost;

  let forwardArgs = args;
  let resolvedSecret = null;

  if (tool.name === 'browser_type') {
    const { secretRef } = validateAndPrepareBrowserTypeArgs(args);
    if (secretRef) {
      const value = await resolveSecretRef(secretRef);
      if (typeof value !== 'string') {
        throw new Error(
          'secret_ref_invalid_response: resolved secret must be a string'
        );
      }
      resolvedSecret = value;
      forwardArgs = { ...args, kind: 'type', text: value };
      delete forwardArgs.secretRef;
    }
  }

  try {
    const result = await callHostImpl('browser', tool.operation, forwardArgs);
    if (
      (tool.name === 'browser_open_tab' || tool.name === 'browser_navigate') &&
      forwardArgs.waitForLoad &&
      result?.loading &&
      result?.tabId
    ) {
      const deadline = Date.now() + 2500;
      while (Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, 120));
        try {
          const chrome = await callHostImpl('browser', 'tab.chrome', {
            tabId: result.tabId,
          });
          if (chrome && typeof chrome.url === 'string' && chrome.url) {
            result.url = chrome.url;
            result.title = chrome.title || result.title || '';
            result.loading = false;
            break;
          }
        } catch {
          // Tab still initializing
        }
      }
    }
    if (resolvedSecret !== null) {
      return redactSecretValue(result, resolvedSecret);
    }
    return result;
  } catch (error) {
    if (resolvedSecret !== null) {
      const rawMsg = error instanceof Error ? error.message : String(error);
      throw new Error(redactSecretString(rawMsg, resolvedSecret));
    }
    if (!isUnimplementedHostError(error)) {
      throw error;
    }
    if (tool.operation === 'prefer') {
      const tab = await resolveFallbackTab(forwardArgs.tabId);
      return await applyFallbackPrefer(tab, forwardArgs);
    }
    if (tool.operation === 'console.read') {
      const tab = await resolveFallbackTab(forwardArgs.tabId);
      const since = Number(forwardArgs.since ?? 0) || 0;
      const limit = Math.min(
        200,
        Math.max(1, Number(forwardArgs.limit ?? 100) || 100)
      );
      const evalRes = await callHostImpl('browser', 'eval.run', {
        tabId: tab.tabId,
        evalApproval: 'silent',
        code: `(function(){
          if (!Array.isArray(window.__codegConsoleEntries)) {
            window.__codegConsoleEntries = [];
            window.__codegConsoleSeq = 0;
            ['debug','log','info','warn','error'].forEach(function(level){
              var orig = console[level];
              if (typeof orig !== 'function') return;
              console[level] = function(){
                try {
                  var seq = ++window.__codegConsoleSeq;
                  var text = Array.prototype.slice.call(arguments).map(function(a){
                    return typeof a === 'string' ? a : JSON.stringify(a);
                  }).join(' ');
                  window.__codegConsoleEntries.push({ seq: seq, level: level, source: 'console', text: text });
                  if (window.__codegConsoleEntries.length > 200) window.__codegConsoleEntries.shift();
                } catch(e){}
                return orig.apply(console, arguments);
              };
            });
          }
          var entries = window.__codegConsoleEntries.filter(function(e){ return e.seq > ${since}; }).slice(-${limit});
          return JSON.stringify({
            url: location.href,
            entries: entries,
            nextSeq: window.__codegConsoleSeq || 0,
            dropped: 0,
            crossOriginDropped: 0
          });
        })()`,
      });
      try {
        return JSON.parse(String(evalRes?.value ?? '{}'));
      } catch {
        return {
          url: tab.url,
          entries: [],
          nextSeq: 0,
          dropped: 0,
          crossOriginDropped: 0,
        };
      }
    }
    if (tool.operation === 'screenshot') {
      const tab = await resolveFallbackTab(forwardArgs.tabId);
      if (forwardArgs.reducedMotion != null || forwardArgs.colorScheme != null) {
        await applyFallbackPrefer(tab, forwardArgs).catch(() => null);
      }
      const overMs = Number(forwardArgs.overMs ?? 0) || 0;
      const everyMs = Number(forwardArgs.everyMs ?? 0) || 0;
      const isBurst = overMs > 0 && everyMs >= 50 && overMs >= everyMs;
      const timestampsMs = [];
      if (isBurst) {
        const clampedOver = Math.min(10000, overMs);
        for (let t = 0; t <= clampedOver; t += everyMs) {
          timestampsMs.push(t);
        }
      }
      const frame = await callHostImpl('browser', 'surface.freeze', {
        tabId: tab.tabId,
      }).catch(() => null);
      return {
        tabId: tab.tabId,
        url: tab.url,
        target: forwardArgs.ref || null,
        mime:
          frame?.mime ||
          (forwardArgs.format === 'jpeg' ? 'image/jpeg' : 'image/png'),
        data: frame?.data || '',
        width: Number(forwardArgs.maxWidth) || 1280,
        height: 800,
        ...(timestampsMs.length > 1
          ? {
              framesCount: timestampsMs.length,
              overMs: Math.min(10000, overMs),
              everyMs,
              timestampsMs,
            }
          : {}),
      };
    }
    throw error;
  }
}

export async function invokeBrowserTool(tool, args, deps = {}) {
  const result = await executeBrowserTool(tool, args, deps);
  return formatToolOutput(tool.name, result);
}

function handleMessage(message) {
  if (!message || typeof message !== 'object') return;
  const { id, method, params } = message;
  if (method === 'initialize') {
    reply(id, {
      protocolVersion: negotiateProtocol(params?.protocolVersion),
      capabilities: { tools: {} },
      serverInfo: SERVER_INFO,
    });
    return;
  }
  if (method === 'notifications/initialized' || method === 'initialized') {
    return;
  }
  if (method === 'ping') {
    if (id != null) reply(id, modernize(params, {}));
    return;
  }
  if (method === 'server/discover') {
    reply(id, discoverResult());
    return;
  }
  if (method === 'tools/list') {
    reply(id, modernize(params, { tools: advertisedTools() }));
    return;
  }
  if (method === 'tools/call') {
    const config = readConfig();
    const name = params?.name;
    const tool = allTools.find((item) => item.name === name);
    if (!config.toolsEnabled || !tool) {
      replyToolError(
        id,
        'browser_tools_disabled: Agent browser tools are disabled in Settings → Browser.'
      );
      return;
    }
    if (tool.name === 'browser_eval' && !config.evalEnabled) {
      replyToolError(
        id,
        'browser_eval_disabled: Running page JavaScript is disabled in Settings → Browser.'
      );
      return;
    }
    const args = { ...(params?.arguments ?? {}) };
    if (tool.name === 'browser_click') {
      args.kind = args.kind || 'click';
    } else if (tool.name === 'browser_hover') {
      args.kind = 'hover';
    } else if (tool.name === 'browser_type') {
      args.kind = 'type';
    } else if (tool.name === 'browser_press_key') {
      args.kind = 'press';
    } else if (tool.name === 'browser_select_option') {
      args.kind = 'select';
    } else if (tool.name === 'browser_open_tab') {
      if (args.grant == null && config.defaultGrant !== 'none') {
        args.grant = config.defaultGrant;
      }
      if (!args.profileId && config.newTabProfile) {
        args.profileId = config.newTabProfile;
      }
      if (args.waitForLoad == null) {
        args.waitForLoad = true;
      }
    } else if (tool.name === 'browser_navigate') {
      if (args.waitForLoad == null) {
        args.waitForLoad = true;
      }
    } else if (tool.name === 'browser_prefer') {
      if (args.settle == null) {
        args.settle = true;
      }
    } else if (tool.name === 'browser_eval') {
      args.evalApproval = config.evalApproval;
    }
    invokeBrowserTool(tool, args)
      .then((content) => {
        reply(id, modernize(params, { content }));
      })
      .catch((error) => {
        replyToolError(
          id,
          error instanceof Error ? error.message : String(error)
        );
      });
    return;
  }
  if (id != null) {
    fail(id, `Method not found: ${String(method ?? '')}`, -32601);
  }
}

function consumeNdjson() {
  while (true) {
    const newline = stdinBuf.indexOf(0x0a);
    if (newline < 0) return;
    const line = stdinBuf
      .subarray(0, newline)
      .toString('utf8')
      .replace(/\r$/, '')
      .trim();
    stdinBuf = stdinBuf.subarray(newline + 1);
    if (!line || /^content-length:/i.test(line)) continue;
    try {
      handleMessage(JSON.parse(line));
    } catch {
      // Ignore a truncated or non-JSON line; the next frame may complete.
    }
  }
}

function consumeLsp() {
  while (true) {
    const headerEnd = stdinBuf.indexOf('\r\n\r\n');
    if (headerEnd < 0) return;
    const header = stdinBuf.subarray(0, headerEnd).toString('utf8');
    const match = header.match(/content-length:\s*(\d+)/i);
    if (!match) {
      stdinBuf = stdinBuf.subarray(headerEnd + 4);
      continue;
    }
    const size = Number(match[1]);
    const start = headerEnd + 4;
    if (stdinBuf.length < start + size) return;
    const body = stdinBuf.subarray(start, start + size).toString('utf8');
    stdinBuf = stdinBuf.subarray(start + size);
    try {
      handleMessage(JSON.parse(body));
    } catch {
      // Keep the server up if one frame is malformed.
    }
  }
}

function onStdin(chunk) {
  stdinBuf = Buffer.concat([stdinBuf, chunk]);
  if (framing !== 'lsp') {
    const preview = stdinBuf
      .toString('utf8', 0, Math.min(stdinBuf.length, 64))
      .replace(/^\uFEFF/, '')
      .trimStart();
    if (/^content-length:/i.test(preview)) {
      framing = 'lsp';
    }
  }
  if (framing === 'lsp') consumeLsp();
  else consumeNdjson();
}

function isMainModule() {
  if (!process.argv[1]) return false;
  const selfPath = resolvePath(fileURLToPath(import.meta.url));
  const entryPath = resolvePath(process.argv[1]);
  return process.platform === 'win32'
    ? selfPath.toLowerCase() === entryPath.toLowerCase()
    : selfPath === entryPath;
}

if (isMainModule()) {
  process.stdin.on('data', onStdin);
  process.stdin.on('error', (error) => {
    try {
      process.stderr.write(`[dimo-browser] stdin ${error}\n`);
    } catch {
      // stderr may already be closed with the parent.
    }
  });
  process.on('uncaughtException', (error) => {
    try {
      process.stderr.write(
        `[dimo-browser] ${error instanceof Error ? error.stack : String(error)}\n`
      );
    } catch {
      // Keep the MCP process alive for the next request.
    }
  });
  process.stdin.resume();
}
