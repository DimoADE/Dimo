import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { EventEmitter } from 'node:events';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  CACHE_TTL_1H_MS,
  CACHE_TTL_5M_MS,
  DIMO_CLI_ALLOWED_TOOLS,
  PROBE_OK,
  PromptCacheTtlTracker,
  buildClaudeCliArgs,
  createClaudeCliSdkFallback,
  isOfficialAnthropicSession,
  isReadOnlyDimoCliBashCommand,
  isSafeDimoCliBashCommand,
  normalizeSdkEvent,
  startClaudeNativeDriverStdioServer,
} from './claude-native-driver.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const DRIVER_SCRIPT = path.join(__dirname, 'claude-native-driver.mjs');

test('从目录联接启动驱动可以通过探测', async () => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'claude-entry-'));
  const alias = path.join(root, 'scripts');
  try {
    await fs.symlink(__dirname, alias, process.platform === 'win32' ? 'junction' : 'dir');
    const output = execFileSync(process.execPath, [path.join(alias, path.basename(DRIVER_SCRIPT)), '--probe'], { encoding: 'utf8' });
    assert.equal(output.trim(), PROBE_OK);
  } finally {
    await fs.rm(alias, { force: true });
    await fs.rmdir(root);
  }
});

function createHarness({ env = {}, sdkLoader, now, fetchImpl } = {}) {
  const stdin = new PassThrough();
  const stdout = new PassThrough();
  const frames = [];
  const waiters = [];

  let buffer = '';
  stdout.setEncoding('utf8');
  stdout.on('data', (chunk) => {
    buffer += chunk;
    let idx = buffer.indexOf('\n');
    while (idx >= 0) {
      const line = buffer.slice(0, idx).trim();
      buffer = buffer.slice(idx + 1);
      if (line) {
        const parsed = JSON.parse(line);
        frames.push(parsed);
        for (let i = waiters.length - 1; i >= 0; i -= 1) {
          if (waiters[i].predicate(parsed)) {
            const [{ resolve }] = waiters.splice(i, 1);
            resolve(parsed);
          }
        }
      }
      idx = buffer.indexOf('\n');
    }
  });

  const instance = startClaudeNativeDriverStdioServer({
    stdin,
    stdout,
    env,
    sdkLoader,
    now,
    fetchImpl,
  });

  function send(frame) {
    stdin.write(`${JSON.stringify(frame)}\n`);
  }

  function waitFor(predicate, timeoutMs = 3_000) {
    const existing = frames.find(predicate);
    if (existing) {
      return Promise.resolve(existing);
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        reject(new Error(`Timed out waiting for frame. Seen: ${JSON.stringify(frames)}`));
      }, timeoutMs);
      waiters.push({
        predicate,
        resolve: (frame) => {
          clearTimeout(timer);
          resolve(frame);
        },
      });
    });
  }

  async function request(id, method, params = {}) {
    send({ jsonrpc: '2.0', id, method, params });
    return waitFor((frame) => frame.id === id);
  }

  async function close() {
    stdin.end();
    instance.readline.close();
  }

  return { frames, send, waitFor, request, close };
}

test('PromptCacheTtlTracker synthesizes 5m/1h expiry only for official Anthropic sessions and omits raw token counts', () => {
  let clock = 1_700_000_000_000;
  const tracker = new PromptCacheTtlTracker({
    officialSession: true,
    now: () => clock,
  });

  tracker.markRequestSent(clock);
  clock += 1_500;
  const created5m = tracker.observeUsage({
    input_tokens: 1200,
    output_tokens: 300,
    cache_creation_input_tokens: 900,
    cache_read_input_tokens: 0,
  });

  assert.ok(created5m);
  assert.equal(created5m.cacheTtlTier, '5m');
  assert.equal(created5m.cacheEvent, 'created');
  assert.equal(
    created5m.promptCacheExpiresAt,
    new Date(1_700_000_000_000 + CACHE_TTL_5M_MS).toISOString()
  );
  // Ensure raw token counts are never leaked in synthesized status payloads.
  assert.equal('cache_creation_input_tokens' in created5m, false);
  assert.equal('cache_read_input_tokens' in created5m, false);
  assert.equal('input_tokens' in created5m, false);

  // Subsequent cache hit must preserve the original creation expiry timestamp.
  clock += 45_000;
  tracker.markRequestSent(clock);
  const hit5m = tracker.observeUsage({
    cache_creation_input_tokens: 0,
    cache_read_input_tokens: 900,
  });
  assert.ok(hit5m);
  assert.equal(hit5m.cacheEvent, 'hit');
  assert.equal(hit5m.promptCacheExpiresAt, created5m.promptCacheExpiresAt);

  // Explicit 1h tier updates expiry to requestSentAt + 1h.
  const sent1hAt = clock + 10_000;
  clock = sent1hAt;
  tracker.markRequestSent(sent1hAt);
  const created1h = tracker.observeUsage({
    cache_creation_input_tokens: 2048,
    cache_creation: { ephemeral_1h_input_tokens: 2048 },
  });
  assert.ok(created1h);
  assert.equal(created1h.cacheTtlTier, '1h');
  assert.equal(
    created1h.promptCacheExpiresAt,
    new Date(sent1hAt + CACHE_TTL_1H_MS).toISOString()
  );

  // Third-party proxy sessions must never synthesize promptCacheExpiresAt.
  assert.equal(
    isOfficialAnthropicSession({
      env: { ANTHROPIC_BASE_URL: 'https://openrouter.ai/api/v1' },
    }),
    false
  );
  assert.equal(
    isOfficialAnthropicSession({
      env: { ANTHROPIC_BASE_URL: 'https://api.anthropic.com' },
    }),
    true
  );

  const proxyTracker = new PromptCacheTtlTracker({
    officialSession: false,
    now: () => clock,
  });
  proxyTracker.markRequestSent(clock);
  assert.equal(
    proxyTracker.observeUsage({ cache_creation_input_tokens: 500 }),
    null
  );
});

test('initialize, prompt/send streaming, SDKRateLimitInfo, subagent lifecycle, hooks, and cache_status_updated work end-to-end', async () => {
  const capturedCalls = [];
  const fixedNow = 1_710_000_000_000;

  const mockSdk = {
    query({ prompt, options }) {
      capturedCalls.push({ prompt, options });
      return (async function* () {
        const firstInput = await prompt[Symbol.asyncIterator]().next();
        assert.equal(firstInput.value.type, 'user');

        yield {
          type: 'system',
          subtype: 'init',
          session_id: 'claude-sess-1',
          model: 'claude-sonnet-4-5',
          tools: ['Bash', 'Task'],
        };

        await options.hooks.Notification[0].hooks[0](
          { message: 'Indexing complete' },
          'hook-tool-1'
        );

        yield {
          type: 'assistant',
          session_id: 'claude-sess-1',
          uuid: 'msg-1',
          usage: {
            cache_creation_input_tokens: 1024,
            cache_read_input_tokens: 0,
          },
          message: {
            content: [
              {
                type: 'tool_use',
                id: 'subagent-tu-1',
                name: 'Task',
                input: {
                  subagent_type: 'research',
                  description: 'Audit module boundaries',
                },
              },
            ],
          },
        };

        yield {
          type: 'stream_event',
          session_id: 'claude-sess-1',
          parent_tool_use_id: 'subagent-tu-1',
          event: {
            type: 'content_block_delta',
            delta: { type: 'text_delta', text: 'Inspecting crates...' },
          },
        };

        yield {
          type: 'user',
          session_id: 'claude-sess-1',
          message: {
            content: [
              {
                type: 'tool_result',
                tool_use_id: 'subagent-tu-1',
                is_error: false,
                content: [{ type: 'text', text: 'Audit finished' }],
              },
            ],
          },
        };

        yield {
          type: 'rate_limit_event',
          session_id: 'claude-sess-1',
          rate_limit_info: {
            status: 'allowed_warning',
            rateLimitType: 'five_hour',
            utilization: 0.82,
            requestsRemaining: 18,
            resetsAt: 1_710_003_600,
          },
        };

        yield {
          type: 'stream_event',
          session_id: 'claude-sess-1',
          uuid: 'msg-2',
          event: {
            type: 'content_block_delta',
            delta: { type: 'text_delta', text: 'All checks green.' },
          },
        };

        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'claude-sess-1',
          uuid: 'res-1',
          stop_reason: 'end_turn',
          result: 'All checks green.',
        };
      })();
    },
  };

  const harness = createHarness({
    sdkLoader: async () => mockSdk,
    now: () => fixedNow,
  });

  try {
    const initRes = await harness.request(1, 'initialize', {
      workspaceId: 'ws-1',
      workingDir: '/repo',
      model: 'claude-sonnet-4-5',
    });
    assert.equal(initRes.result.engineId, 'claude-native');
    assert.equal(initRes.result.officialAnthropicSession, true);

    const sendRes = await harness.request(2, 'prompt/send', {
      promptId: 'prompt-1',
      blocks: [{ type: 'text', text: 'Run full audit' }],
    });
    assert.equal(sendRes.result.accepted, true);

    await harness.waitFor(
      (f) => f.method === 'engine/event' && f.params?.kind === 'turn_completed'
    );

    const events = harness.frames
      .filter((f) => f.method === 'engine/event')
      .map((f) => f.params);

    assert.ok(events.some((e) => e.kind === 'hook_event' && e.hookName === 'Notification'));
    assert.ok(
      events.some(
        (e) =>
          e.kind === 'subagent/spawn' &&
          e.subagentId === 'subagent-tu-1' &&
          e.subagentType === 'research'
      )
    );
    assert.ok(
      events.some(
        (e) =>
          e.kind === 'subagent/update' &&
          e.subagentId === 'subagent-tu-1' &&
          e.textDelta === 'Inspecting crates...'
      )
    );
    assert.ok(
      events.some(
        (e) =>
          e.kind === 'subagent/complete' &&
          e.subagentId === 'subagent-tu-1' &&
          e.status === 'completed'
      )
    );

    const cacheEvt = events.find((e) => e.kind === 'cache_status_updated');
    assert.ok(cacheEvt);
    assert.equal(
      cacheEvt.cacheStatus.promptCacheExpiresAt,
      new Date(fixedNow + CACHE_TTL_5M_MS).toISOString()
    );

    const rateEvt = events.find((e) => e.kind === 'rate_limits_updated');
    assert.ok(rateEvt);
    assert.equal(
      rateEvt.rateLimits.resetAt,
      new Date(1_710_003_600 * 1000).toISOString()
    );
    assert.equal(rateEvt.rateLimits.requestsRemaining, 18);

    assert.ok(
      events.some(
        (e) =>
          e.kind === 'assistant_text_delta' && e.text === 'All checks green.'
      )
    );
    const completedEvt = events.find((e) => e.kind === 'turn_completed');
    assert.ok(completedEvt);
    assert.equal(completedEvt.served_model, 'claude-sonnet-4-5');
  } finally {
    await harness.close();
  }
});

test('canUseTool suspends until permission/respond resolves allow or deny, and prompt/steer injects in-flight user message', async () => {
  const receivedUserMessages = [];
  let permissionDecision = null;

  const mockSdk = {
    query({ prompt, options }) {
      return (async function* () {
        const iter = prompt[Symbol.asyncIterator]();
        const first = await iter.next();
        receivedUserMessages.push(first.value);

        permissionDecision = await options.canUseTool(
          'Bash',
          { command: 'rm -rf build' },
          { toolUseID: 'perm-bash-1', decisionReason: 'Destructive command' }
        );

        const steered = await iter.next();
        receivedUserMessages.push(steered.value);

        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-perm',
          result: 'Completed after steer',
        };
      })();
    },
  };

  const harness = createHarness({ sdkLoader: async () => mockSdk });

  try {
    await harness.request(1, 'initialize', {});
    await harness.request(2, 'prompt/send', {
      promptId: 'prompt-perm',
      sessionId: 'sess-perm',
      text: 'Clean build artifacts',
    });

    const permEvent = await harness.waitFor(
      (f) =>
        f.method === 'engine/event' && f.params?.kind === 'permission_requested'
    );
    assert.equal(permEvent.params.permissionId, 'perm-bash-1');
    assert.equal(permEvent.params.toolName, 'Bash');

    const permRes = await harness.request(3, 'permission/respond', {
      permissionId: 'perm-bash-1',
      decision: 'allow',
      updatedInput: { command: 'rm -rf dist' },
    });
    assert.equal(permRes.result.resolved, true);
    assert.equal(permRes.result.behavior, 'allow');

    const steerRes = await harness.request(4, 'prompt/steer', {
      expectedPromptId: 'prompt-perm',
      text: 'Also keep sourcemaps',
    });
    assert.equal(steerRes.result.status, 'accepted');

    await harness.waitFor(
      (f) => f.method === 'engine/event' && f.params?.kind === 'turn_completed'
    );

    assert.deepEqual(permissionDecision, {
      behavior: 'allow',
      updatedInput: { command: 'rm -rf dist' },
    });
    assert.equal(receivedUserMessages.length, 2);
    assert.equal(
      receivedUserMessages[1].message.content[0].text,
      'Also keep sourcemaps'
    );
  } finally {
    await harness.close();
  }
});

test('session/fork (forkSession) and session/revert (resumeSessionAt) stage exact SDK options and prompt/interrupt aborts active turn', async () => {
  const capturedOptions = [];
  let releaseHangingTurn;

  const mockSdk = {
    query({ options }) {
      capturedOptions.push(options);
      const handle = (async function* () {
        if (options.sessionId === 'sess-forked') {
          yield {
            type: 'result',
            subtype: 'success',
            session_id: 'sess-forked',
            result: 'Forked turn ok',
          };
          return;
        }
        if (options.resumeSessionAt === 'msg-checkpoint-7') {
          yield {
            type: 'result',
            subtype: 'success',
            session_id: 'sess-origin',
            result: 'Reverted turn ok',
          };
          return;
        }
        await new Promise((resolve) => {
          releaseHangingTurn = resolve;
          options.abortController.signal.addEventListener('abort', resolve, {
            once: true,
          });
        });
      })();
      handle.interrupt = async () => {
        if (options.abortController.signal.aborted) {
          throw new Error('Operation aborted');
        }
      };
      return handle;
    },
  };

  const harness = createHarness({ sdkLoader: async () => mockSdk });

  try {
    await harness.request(1, 'initialize', {});

    // 1. Fork session and verify next prompt/send receives forkSession + resume
    const forkRes = await harness.request(2, 'session/fork', {
      sessionId: 'sess-origin',
      newSessionId: 'sess-forked',
      resumeSessionAt: 'msg-branch-3',
    });
    assert.equal(forkRes.result.forked, true);

    await harness.request(3, 'prompt/send', {
      promptId: 'p-fork',
      sessionId: 'sess-forked',
      text: 'Continue on fork',
      waitForCompletion: true,
    });
    assert.equal(capturedOptions[0].forkSession, true);
    assert.equal(capturedOptions[0].resume, 'sess-origin');
    assert.equal(capturedOptions[0].sessionId, 'sess-forked');
    assert.equal(capturedOptions[0].resumeSessionAt, 'msg-branch-3');

    // 2. Revert session and verify next prompt/send receives resumeSessionAt
    const revertRes = await harness.request(4, 'session/revert', {
      sessionId: 'sess-origin',
      resumeSessionAt: 'msg-checkpoint-7',
    });
    assert.equal(revertRes.result.reverted, true);

    await harness.request(5, 'prompt/send', {
      promptId: 'p-revert',
      sessionId: 'sess-origin',
      text: 'Retry after rewind',
      waitForCompletion: true,
    });
    assert.equal(capturedOptions[1].resume, 'sess-origin');
    assert.equal(capturedOptions[1].resumeSessionAt, 'msg-checkpoint-7');

    // 3. Start hanging turn and verify prompt/interrupt aborts cleanly
    await harness.request(6, 'prompt/send', {
      promptId: 'p-hang',
      sessionId: 'sess-origin',
      text: 'Long running task',
    });
    const interruptRes = await harness.request(7, 'prompt/interrupt', {
      reason: 'user_cancelled',
    });
    assert.equal(interruptRes.result.interrupted, true);
    assert.equal(capturedOptions[2].abortController.signal.aborted, true);
    releaseHangingTurn?.();
  } finally {
    await harness.close();
  }
});

test('CLI subprocess --probe and DIMO_CLAUDE_SDK_PATH dynamic module resolution work over real OS pipes', async () => {
  const probeOutput = await new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [DRIVER_SCRIPT, '--probe'], {
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let out = '';
    child.stdout.on('data', (d) => {
      out += d.toString('utf8');
    });
    child.on('error', reject);
    child.on('exit', (code) => {
      if (code !== 0) reject(new Error(`Probe exited with ${code}`));
      else resolve(out.trim());
    });
  });
  assert.equal(probeOutput, PROBE_OK);

  const tmpDir = await fs.mkdtemp(path.join(os.tmpdir(), 'dimo-claude-sdk-'));
  const mockSdkFile = path.join(tmpDir, 'mock-sdk.mjs');
  await fs.writeFile(
    mockSdkFile,
    `export function query() {
      return (async function* () {
        yield { type: 'result', subtype: 'success', session_id: 'subproc-1', result: 'hello from subprocess' };
      })();
    }\n`,
    'utf8'
  );

  try {
    const child = spawn(process.execPath, [DRIVER_SCRIPT], {
      env: { ...process.env, DIMO_CLAUDE_SDK_PATH: mockSdkFile },
      stdio: ['pipe', 'pipe', 'pipe'],
    });

    const lines = [];
    const done = new Promise((resolve, reject) => {
      let buf = '';
      child.stdout.on('data', (chunk) => {
        buf += chunk.toString('utf8');
        let idx = buf.indexOf('\n');
        while (idx >= 0) {
          const line = buf.slice(0, idx).trim();
          buf = buf.slice(idx + 1);
          if (line) {
            const parsed = JSON.parse(line);
            lines.push(parsed);
            if (parsed.id === 99) {
              resolve();
            }
          }
          idx = buf.indexOf('\n');
        }
      });
      child.on('error', reject);
    });

    child.stdin.write(
      `${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: {} })}\n`
    );
    child.stdin.write(
      `${JSON.stringify({
        jsonrpc: '2.0',
        id: 2,
        method: 'prompt/send',
        params: { promptId: 'sub-p1', text: 'Ping', waitForCompletion: true },
      })}\n`
    );
    child.stdin.write(
      `${JSON.stringify({ jsonrpc: '2.0', id: 99, method: 'shutdown', params: {} })}\n`
    );

    await done;
    child.kill();

    assert.ok(
      lines.some(
        (frame) =>
          frame.method === 'engine/event' &&
          frame.params?.kind === 'turn_completed' &&
          frame.params?.result === 'hello from subprocess'
      )
    );
  } finally {
    await fs.rm(tmpDir, { recursive: true, force: true });
  }
});

test('turn_completed captures assistant message.model as served_model and session/fork fails closed on empty checkpoint', async () => {
  const mockSdk = {
    query() {
      return (async function* () {
        yield {
          type: 'assistant',
          session_id: 'sess-model-check',
          uuid: 'msg-m1',
          message: {
            model: 'claude-sonnet-4-5-20250929',
            content: [{ type: 'text', text: 'Proxy downgraded response' }],
          },
        };
        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-model-check',
          uuid: 'res-m1',
          stop_reason: 'end_turn',
          result: 'Proxy downgraded response',
        };
      })();
    },
  };

  const harness = createHarness({ sdkLoader: async () => mockSdk });
  try {
    await harness.request(1, 'initialize', { model: 'claude-opus-4-6' });

    const invalidFork = await harness.request(2, 'session/fork', {
      sessionId: 'sess-model-check',
      resumeSessionAt: '   ',
    });
    assert.ok(invalidFork.error);
    assert.equal(invalidFork.error.code, -32602);

    await harness.request(3, 'prompt/send', {
      promptId: 'p-model',
      text: 'Check served model',
      waitForCompletion: true,
    });
    const completed = await harness.waitFor(
      (f) => f.method === 'engine/event' && f.params?.kind === 'turn_completed'
    );
    assert.equal(completed.params.served_model, 'claude-sonnet-4-5-20250929');
  } finally {
    await harness.close();
  }
});

test('standalone claude CLI fallback handles bidirectional stream-json, permissions, AskUserQuestion, TodoWrite, usage, placeholder stripping, and multi-turn resume', async () => {
  const tmpDir = await fs.mkdtemp(path.join(os.tmpdir(), 'dimo-claude-cli-'));
  const argsLogFile = path.join(tmpDir, 'cli-invocations.jsonl');
  const mockCliScript = path.join(tmpDir, 'mock-claude-cli.mjs');
  const isWindows = process.platform === 'win32';
  const mockCliEntry = isWindows
    ? path.join(tmpDir, 'mock-claude.cmd')
    : mockCliScript;

  await fs.writeFile(
    mockCliScript,
    `#!/usr/bin/env node
import fs from 'node:fs';
import readline from 'node:readline';

const args = process.argv.slice(2);
fs.appendFileSync(${JSON.stringify(argsLogFile)}, JSON.stringify(args) + '\\n');

const isResume = args.some((a) => a.startsWith('--resume='));
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
const pendingControl = new Map();

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + '\\n');
}

function requestControl(requestId, request) {
  return new Promise((resolve) => {
    pendingControl.set(requestId, resolve);
    send({ type: 'control_request', request_id: requestId, request });
  });
}

rl.on('line', async (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.type === 'control_request' && msg.request?.subtype === 'initialize') {
    send({
      type: 'control_response',
      response: {
        subtype: 'success',
        request_id: msg.request_id,
        response: {
          models: [{ value: 'claude-opus-4-7', displayName: 'Claude Opus 4.7' }],
          commands: [{ name: 'compact' }, { name: 'review' }],
        },
      },
    });
    return;
  }
  if (msg.type === 'control_response') {
    const reqId = msg.response?.request_id;
    const resolver = pendingControl.get(reqId);
    if (resolver) {
      pendingControl.delete(reqId);
      resolver(msg.response);
    }
    return;
  }
  if (msg.type === 'user') {
    if (isResume) {
      send({
        type: 'stream_event',
        session_id: 'cli-sess-42',
        uuid: 'msg-r2',
        event: {
          type: 'content_block_delta',
          delta: { type: 'text_delta', text: 'Resumed turn ok' },
        },
      });
      send({
        type: 'result',
        subtype: 'success',
        session_id: 'cli-sess-42',
        uuid: 'res-r2',
        stop_reason: 'end_turn',
        result: 'Resumed turn ok',
      });
      setTimeout(() => process.exit(0), 20);
      return;
    }

    send({
      type: 'system',
      subtype: 'init',
      session_id: 'cli-sess-42',
      model: 'claude-opus-4-7',
      tools: ['Bash', 'AskUserQuestion', 'TodoWrite'],
      slash_commands: ['compact', 'review'],
    });

    const permResp = await requestControl('ctrl-perm-1', {
      subtype: 'can_use_tool',
      tool_name: 'Bash',
      tool_use_id: 'tu-bash-1',
      input: { command: 'cargo test' },
      decision_reason: 'Needs shell execution',
      permission_suggestions: [{ type: 'addRules', rules: [{ toolName: 'Bash' }] }],
    });

    const questionResp = await requestControl('ctrl-q-1', {
      subtype: 'can_use_tool',
      tool_name: 'AskUserQuestion',
      tool_use_id: 'tu-ask-1',
      input: {
        questions: [
          {
            question: 'Which profile?',
            header: 'Profile',
            multiSelect: false,
            options: [
              { label: 'Debug', description: 'Fast compile' },
              { label: 'Release', description: 'Optimized' },
            ],
          },
        ],
      },
    });

    send({
      type: 'assistant',
      session_id: 'cli-sess-42',
      uuid: 'msg-todo-1',
      message: {
        model: 'claude-opus-4-7',
        content: [
          {
            type: 'tool_use',
            id: 'tu-todo-1',
            name: 'TodoWrite',
            input: {
              todos: [
                { content: 'Verify CLI transport', status: 'in_progress', priority: 'high' },
              ],
            },
          },
        ],
      },
    });

    const chosenProfile =
      questionResp?.response?.updatedInput?.answers?.['Which profile?'] ?? 'unknown';
    const hasUpdatedPerms = Array.isArray(permResp?.response?.updatedPermissions);
    const reply = \`Profile=\${chosenProfile};Perms=\${hasUpdatedPerms}\`;

    send({
      type: 'stream_event',
      session_id: 'cli-sess-42',
      uuid: 'msg-stream-1',
      event: {
        type: 'content_block_delta',
        delta: { type: 'text_delta', text: reply },
      },
    });

    send({
      type: 'result',
      subtype: 'success',
      session_id: 'cli-sess-42',
      uuid: 'res-cli-1',
      stop_reason: 'end_turn',
      result: reply,
      total_cost_usd: 0.042,
      usage: {
        input_tokens: 1500,
        output_tokens: 250,
        cache_read_input_tokens: 500,
        cache_creation_input_tokens: 100,
      },
      modelUsage: {
        'claude-opus-4-7': {
          inputTokens: 1500,
          outputTokens: 250,
          contextWindow: 200000,
        },
      },
    });
    setTimeout(() => process.exit(0), 20);
  }
});
`,
    { encoding: 'utf8', mode: 0o755 }
  );

  if (isWindows) {
    await fs.writeFile(
      mockCliEntry,
      `@echo off\r\n"${process.execPath}" "${mockCliScript}" %*\r\n`,
      'utf8'
    );
  }

  const extraDir = path.join(tmpDir, 'extra-workspace');
  await fs.mkdir(extraDir, { recursive: true });

  const harness = createHarness({
    env: {
      ...process.env,
      CLAUDE_CONFIG_DIR: tmpDir,
      DIMO_FORCE_CLAUDE_CLI_FALLBACK: '1',
      CLAUDE_CODE_EXECUTABLE: mockCliEntry,
    },
  });

  try {
    const initRes = await harness.request(1, 'initialize', {
      workingDir: tmpDir,
      model: 'claude-opus-4-7',
      mcpServers: {
        companion: { command: 'node', args: ['mcp.js'] },
      },
      additionalDirectories: [extraDir],
    });
    assert.equal(initRes.result.transport, 'cli-fallback');

    // Turn 1 passes a placeholder sessionId ("prepared-*"), which must NOT be forwarded as --resume or --session-id.
    const sendRes = await harness.request(2, 'prompt/send', {
      promptId: 'cli-turn-1',
      sessionId: 'prepared-00000000-0000-0000-0000-000000000001',
      effort: 'high',
      text: 'Run checks',
    });
    assert.equal(sendRes.result.accepted, true);

    const permEvt = await harness.waitFor(
      (f) => f.method === 'engine/event' && f.params?.kind === 'permission_requested'
    );
    assert.equal(permEvt.params.toolName, 'Bash');
    await harness.request(3, 'permission/respond', {
      permissionId: permEvt.params.permissionId,
      decision: 'allow_always',
    });

    const questionEvt = await harness.waitFor(
      (f) => f.method === 'engine/event' && f.params?.kind === 'question_requested'
    );
    assert.equal(questionEvt.params.questions[0].question, 'Which profile?');
    await harness.request(4, 'question/respond', {
      requestId: questionEvt.params.requestId,
      answers: { 'Which profile?': 'Release' },
    });

    const done1 = await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'turn_completed' &&
        f.params?.promptId === 'cli-turn-1'
    );
    assert.equal(done1.params.result, 'Profile=Release;Perms=true');

    const events = harness.frames
      .filter((f) => f.method === 'engine/event')
      .map((f) => f.params);
    const planEvt = events.find((e) => e.kind === 'plan_updated');
    assert.ok(planEvt);
    assert.equal(planEvt.entries[0].content, 'Verify CLI transport');

    const usageEvt = events.find(
      (e) => e.kind === 'usage_updated' && e.usage?.totalCostUsd === 0.042
    );
    assert.ok(usageEvt);
    assert.equal(usageEvt.usage.inputTokens, 1500);
    assert.equal(usageEvt.usage.outputTokens, 250);
    assert.equal(usageEvt.usage.contextWindow, 200000);

    // Turn 2 reuses the established real session 'cli-sess-42' -> must pass --resume=cli-sess-42
    await harness.request(5, 'prompt/send', {
      promptId: 'cli-turn-2',
      sessionId: 'cli-sess-42',
      text: 'Follow up',
      waitForCompletion: true,
    });

    const invocationsRaw = await fs.readFile(argsLogFile, 'utf8');
    const invocations = invocationsRaw
      .trim()
      .split('\n')
      .map((line) => JSON.parse(line));
    assert.equal(invocations.length, 2);

    const turn1Args = invocations[0];
    assert.ok(turn1Args.includes('--print'));
    assert.ok(turn1Args.includes('--permission-prompt-tool=stdio'));
    assert.ok(turn1Args.includes('--model=claude-opus-4-7'));
    assert.ok(turn1Args.includes('--effort=high'));
    assert.ok(turn1Args.includes('--mcp-config'));
    assert.ok(turn1Args.some((a) => a.startsWith('--add-dir=')));
    assert.equal(
      turn1Args.some((a) => a.includes('prepared-')),
      false
    );

    const turn2Args = invocations[1];
    assert.ok(turn2Args.includes('--resume=cli-sess-42'));

    await harness.request(99, 'shutdown', {});
  } finally {
    await harness.close();
    await fs.rm(tmpDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 });
  }
});

test('initialize fails immediately when neither @anthropic-ai/claude-agent-sdk nor standalone claude CLI is available', async () => {
  const emptyDir = await fs.mkdtemp(path.join(os.tmpdir(), 'dimo-no-claude-'));
  const harness = createHarness({
    env: {
      DIMO_FORCE_CLAUDE_CLI_FALLBACK: '1',
      PATH: emptyDir,
      Path: emptyDir,
      HOME: emptyDir,
      USERPROFILE: emptyDir,
      APPDATA: emptyDir,
      LOCALAPPDATA: emptyDir,
    },
  });

  try {
    const initRes = await harness.request(1, 'initialize', {
      workingDir: emptyDir,
    });
    assert.ok(initRes.error);
    assert.match(initRes.error.message, /Claude runtime not found/i);
  } finally {
    await harness.close();
    await fs.rm(emptyDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});

test('agent-sdk mode unwraps npm claude.cmd to bundled bin/claude.exe or cli.js instead of passing .cmd directly to sdk.query', async () => {
  const tmpDir = await fs.mkdtemp(path.join(os.tmpdir(), 'dimo-claude-npm-shim-'));
  const npmBinDir = path.join(tmpDir, 'npm');
  const pkgBinDir = path.join(npmBinDir, 'node_modules', '@anthropic-ai', 'claude-code', 'bin');
  await fs.mkdir(pkgBinDir, { recursive: true });

  const shimCmd = path.join(npmBinDir, 'claude.cmd');
  const realBinExe = path.join(pkgBinDir, 'claude.exe');
  await fs.writeFile(shimCmd, '@ECHO off\r\n"%~dp0\\node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe" %*\r\n', 'utf8');
  await fs.writeFile(realBinExe, 'MZ-fake-pe-binary', 'utf8');

  let capturedOptions = null;
  const mockSdk = {
    query({ options }) {
      capturedOptions = options;
      return (async function* () {
        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-unwrapped-exe',
          stop_reason: 'end_turn',
          result: 'ok',
        };
      })();
    },
  };

  const harness = createHarness({
    env: { CLAUDE_CODE_EXECUTABLE: shimCmd },
    sdkLoader: async () => mockSdk,
  });

  try {
    await harness.request(1, 'initialize', { workingDir: tmpDir });
    const sendRes = await harness.request(2, 'prompt/send', {
      promptId: 'prompt-unwrap-1',
      text: 'hello',
      waitForCompletion: true,
    });
    assert.equal(sendRes.error, undefined);
    assert.equal(capturedOptions.pathToClaudeCodeExecutable, realBinExe);
  } finally {
    await harness.close();
    await fs.rm(tmpDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});

test('agent-sdk mode never triggers spawn EINVAL when CLAUDE_CODE_EXECUTABLE points to a custom .cmd wrapper on Windows', async () => {
  const tmpDir = await fs.mkdtemp(path.join(os.tmpdir(), 'dimo-claude-cmd-sdk-'));
  const isWindows = process.platform === 'win32';
  const mockScript = path.join(tmpDir, 'mock-sdk-cli.mjs');
  const customWrapper = isWindows ? path.join(tmpDir, 'custom-claude.cmd') : mockScript;

  await fs.writeFile(
    mockScript,
    `#!/usr/bin/env node
import readline from 'node:readline';
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.type === 'user') {
    process.stdout.write(JSON.stringify({
      type: 'result',
      subtype: 'success',
      session_id: 'sess-cmd-sdk',
      stop_reason: 'end_turn',
      result: 'Custom wrapper ok',
    }) + '\\n');
    setTimeout(() => process.exit(0), 10);
  }
});
`,
    { encoding: 'utf8', mode: 0o755 }
  );

  if (isWindows) {
    await fs.writeFile(
      customWrapper,
      `@echo off\r\n"${process.execPath}" "${mockScript}" %*\r\n`,
      'utf8'
    );
  }

  // Mirrors @anthropic-ai/claude-agent-sdk's ProcessTransport.initialize():
  // treats non-.js/.mjs paths as native binaries and calls child_process.spawn()
  // directly without shell unless options.spawnClaudeCodeProcess is provided.
  const realisticAgentSdk = {
    query({ prompt, options }) {
      const target = options.pathToClaudeCodeExecutable;
      const isJs = ['.js', '.mjs', '.tsx', '.ts', '.jsx'].some((ext) => target.endsWith(ext));
      const command = isJs ? process.execPath : target;
      const args = isJs
        ? [target, '--output-format', 'stream-json', '--input-format', 'stream-json']
        : ['--output-format', 'stream-json', '--input-format', 'stream-json'];
      const child = options.spawnClaudeCodeProcess
        ? options.spawnClaudeCodeProcess({ command, args, cwd: options.cwd, env: options.env })
        : spawn(command, args, {
            cwd: options.cwd,
            env: options.env,
            stdio: ['pipe', 'pipe', 'pipe'],
            windowsHide: true,
          });

      return (async function* () {
        const first = await prompt[Symbol.asyncIterator]().next();
        child.stdin.write(`${JSON.stringify(first.value)}\n`);
        let stdoutBuf = '';
        for await (const chunk of child.stdout) {
          stdoutBuf += chunk.toString('utf8');
          const lines = stdoutBuf.split('\n');
          stdoutBuf = lines.pop() ?? '';
          for (const line of lines) {
            if (line.trim()) yield JSON.parse(line.trim());
          }
        }
      })();
    },
  };

  const harness = createHarness({
    env: { CLAUDE_CODE_EXECUTABLE: customWrapper },
    sdkLoader: async () => realisticAgentSdk,
  });

  try {
    await harness.request(1, 'initialize', { workingDir: tmpDir });
    const sendRes = await harness.request(2, 'prompt/send', {
      promptId: 'prompt-cmd-sdk-1',
      text: 'ping',
      waitForCompletion: true,
    });
    assert.equal(sendRes.error, undefined, `unexpected RPC error: ${JSON.stringify(sendRes.error)}`);
    assert.equal(sendRes.result.accepted, true);
  } finally {
    await harness.close();
    await fs.rm(tmpDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 });
  }
});

test('agent-sdk mode retries with unwrapped standalone claude binary when optional SDK platform binary is absent', async () => {
  const tmpDir = await fs.mkdtemp(path.join(os.tmpdir(), 'dimo-claude-omit-opt-'));
  const npmBinDir = path.join(tmpDir, 'npm');
  const pkgBinDir = path.join(npmBinDir, 'node_modules', '@anthropic-ai', 'claude-code', 'bin');
  await fs.mkdir(pkgBinDir, { recursive: true });

  const shimCmd = path.join(npmBinDir, 'claude.cmd');
  const realBinExe = path.join(pkgBinDir, 'claude.exe');
  await fs.writeFile(shimCmd, '@ECHO off\r\n"%~dp0\\node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe" %*\r\n', 'utf8');
  await fs.writeFile(realBinExe, 'MZ-fake-pe-binary', 'utf8');
  if (process.platform !== 'win32') {
    const unixBin = path.join(npmBinDir, 'claude');
    await fs.writeFile(unixBin, '#!/bin/sh\n', { encoding: 'utf8', mode: 0o755 });
  }

  let calls = 0;
  let secondCallExecutable = null;
  const omitOptionalSdk = {
    query({ options }) {
      calls += 1;
      if (!options.pathToClaudeCodeExecutable) {
        throw new Error(
          `Native CLI binary for ${process.platform}-${process.arch} not found. Reinstall @anthropic-ai/claude-agent-sdk without --omit=optional, or set options.pathToClaudeCodeExecutable.`
        );
      }
      secondCallExecutable = options.pathToClaudeCodeExecutable;
      return (async function* () {
        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-omit-opt',
          stop_reason: 'end_turn',
          result: 'ok',
        };
      })();
    },
  };

  const harness = createHarness({
    env: {
      PATH: npmBinDir,
      Path: npmBinDir,
      HOME: tmpDir,
      USERPROFILE: tmpDir,
      APPDATA: tmpDir,
      LOCALAPPDATA: tmpDir,
    },
    sdkLoader: async () => omitOptionalSdk,
  });

  try {
    await harness.request(1, 'initialize', { workingDir: tmpDir });
    const sendRes = await harness.request(2, 'prompt/send', {
      promptId: 'prompt-omit-opt-1',
      text: 'hello',
      waitForCompletion: true,
    });
    assert.equal(sendRes.error, undefined);
    assert.equal(calls, 2);
    if (process.platform === 'win32') {
      assert.equal(secondCallExecutable, realBinExe);
    } else {
      assert.ok(secondCallExecutable);
    }
  } finally {
    await harness.close();
    await fs.rm(tmpDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});

test('discoverClaudeModels merges gateway /v1/models, query().supportedModels(), and settings.json env, prioritizes concrete models, and marks isDefault', async () => {
  const tmpDir = await fs.mkdtemp(path.join(os.tmpdir(), 'dimo-claude-models-'));
  await fs.writeFile(
    path.join(tmpDir, 'settings.json'),
    JSON.stringify({
      env: {
        ANTHROPIC_BASE_URL: 'https://gateway.example/anthropic',
        ANTHROPIC_AUTH_TOKEN: 'tok-test-only',
        ANTHROPIC_MODEL: 'claude-opus-5-5',
        ANTHROPIC_DEFAULT_SONNET_MODEL: 'claude-sonnet-5-5',
        ANTHROPIC_DEFAULT_FABLE_MODEL: 'claude-fable-5-2',
      },
    }),
    'utf8'
  );

  let seenUrl = null;
  let seenAuth = null;
  let probeClosed = false;
  let probeAborted = false;

  const mockSdk = {
    __supportsQueryModelProbe: true,
    query({ prompt, options }) {
      const isWarmProbe = prompt && typeof prompt[Symbol.asyncIterator] === 'function' && !options?.permissionPromptToolName && !options?.canUseTool && options?.settingSources;
      if (isWarmProbe) {
        options.abortController?.signal?.addEventListener('abort', () => {
          probeAborted = true;
        });
        return {
          async supportedModels() {
            return [
              { value: 'sonnet', displayName: 'Sonnet (Latest Alias)' },
              { value: 'claude-fable-5-2', displayName: 'claude-fable-5-2' },
              { value: 'opus', displayName: 'Opus (Latest Alias)' },
            ];
          },
          close() {
            probeClosed = true;
          },
        };
      }
      throw new Error('Unexpected query invocation');
    },
  };

  const harness = createHarness({
    env: { CLAUDE_CONFIG_DIR: tmpDir },
    sdkLoader: async () => mockSdk,
    fetchImpl: async (url, init) => {
      seenUrl = url;
      seenAuth = init?.headers?.Authorization ?? null;
      return {
        ok: true,
        async json() {
          return {
            data: [{ id: 'claude-opus-5-5' }, { id: 'claude-haiku-5-5' }],
          };
        },
      };
    },
  });

  try {
    const initRes = await harness.request(1, 'initialize', { workingDir: tmpDir });
    assert.equal(initRes.error, undefined);
    assert.equal(seenUrl, 'https://gateway.example/anthropic/v1/models');
    assert.equal(seenAuth, 'Bearer tok-test-only');
    assert.equal(initRes.result.officialAnthropicSession, false);
    assert.equal(probeAborted, true);
    assert.equal(probeClosed, true);

    const models = initRes.result.models;
    const ids = models.map((m) => m.value);
    assert.deepEqual(ids, [
      'claude-opus-5-5',
      'claude-haiku-5-5',
      'claude-fable-5-2',
      'claude-sonnet-5-5',
      'sonnet',
      'opus',
    ]);
    assert.equal(models.find((m) => m.value === 'claude-opus-5-5')?.displayName, 'Claude Opus 5.5');
    assert.equal(models.find((m) => m.value === 'claude-opus-5-5')?.isDefault, true);
    assert.equal(models.find((m) => m.value === 'claude-fable-5-2')?.displayName, 'Claude Fable 5.2');
    assert.equal(models.find((m) => m.value === 'claude-sonnet-5-5')?.displayName, 'Claude Sonnet 5.5');
    assert.equal(models.find((m) => m.value === 'sonnet')?.displayName, 'Claude Sonnet 5.5');
    assert.equal(models.find((m) => m.value === 'opus')?.displayName, 'Opus (Latest Alias)');
    assert.equal(models.find((m) => m.value === 'sonnet')?.isDefault, undefined);
  } finally {
    await harness.close();
    await fs.rm(tmpDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});

test('effectiveEnv does not inject ANTHROPIC_API_KEY when ANTHROPIC_AUTH_TOKEN is already set', async () => {
  const tmpDir = await fs.mkdtemp(path.join(os.tmpdir(), 'dimo-claude-auth-guard-'));
  let capturedEnv = null;
  const mockSdk = {
    query({ options }) {
      capturedEnv = options.env;
      return (async function* () {
        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-auth-guard',
          stop_reason: 'end_turn',
          result: 'ok',
        };
      })();
    },
  };

  const harness = createHarness({
    env: {
      CLAUDE_CONFIG_DIR: tmpDir,
      ANTHROPIC_AUTH_TOKEN: 'tok-existing',
      ANTHROPIC_BASE_URL: 'https://gateway.example/v1',
    },
    sdkLoader: async () => mockSdk,
    fetchImpl: async () => {
      throw new Error('offline');
    },
  });

  try {
    const initRes = await harness.request(1, 'initialize', {
      workingDir: tmpDir,
      auth: { apiKey: 'sk-should-not-override-token' },
    });
    assert.equal(initRes.error, undefined);
    const sendRes = await harness.request(2, 'prompt/send', {
      promptId: 'prompt-auth-guard',
      text: 'hi',
      waitForCompletion: true,
    });
    assert.equal(sendRes.error, undefined);
    assert.equal(capturedEnv.ANTHROPIC_AUTH_TOKEN, 'tok-existing');
    assert.equal(capturedEnv.ANTHROPIC_API_KEY, undefined);
  } finally {
    await harness.close();
    await fs.rm(tmpDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 50 });
  }
});

test('multi-step usage separates single-step contextUsed from result isTurnSummary and links task_started/task_notification to parentToolUseId', async () => {
  const mockSdk = {
    query() {
      return (async function* () {
        yield {
          type: 'system',
          subtype: 'init',
          session_id: 'sess-usage-sub',
          model: 'claude-sonnet-4-6',
          tools: ['Agent'],
        };
        yield {
          type: 'assistant',
          session_id: 'sess-usage-sub',
          uuid: 'msg-step-1',
          usage: {
            input_tokens: 2_000,
            output_tokens: 300,
            cache_read_input_tokens: 50_000,
            cache_creation_input_tokens: 0,
          },
          message: {
            content: [
              {
                type: 'tool_use',
                id: 'toolu_agent_1',
                name: 'Agent',
                input: {
                  subagent_type: 'Explore',
                  description: 'Check runtime module',
                },
              },
            ],
          },
        };
        yield {
          type: 'system',
          subtype: 'task_started',
          session_id: 'sess-usage-sub',
          task_id: 'task-bg-99',
          tool_use_id: 'toolu_agent_1',
          description: 'Check runtime module',
        };
        yield {
          type: 'system',
          subtype: 'task_notification',
          session_id: 'sess-usage-sub',
          task_id: 'task-bg-99',
          status: 'completed',
          summary: 'Runtime checked cleanly',
        };
        yield {
          type: 'stream_event',
          session_id: 'sess-usage-sub',
          event: {
            type: 'message_delta',
            usage: { output_tokens: 450 },
          },
        };
        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-usage-sub',
          stop_reason: 'end_turn',
          usage: {
            input_tokens: 8_000,
            output_tokens: 1_500,
            cache_read_input_tokens: 260_000,
            cache_creation_input_tokens: 0,
          },
          modelUsage: {
            'claude-sonnet-4-6': { contextWindow: 200_000 },
          },
          result: 'Done.',
        };
      })();
    },
  };

  const harness = createHarness({ sdkLoader: async () => mockSdk });
  try {
    await harness.request(1, 'initialize', {});
    await harness.request(2, 'prompt/send', {
      promptId: 'prompt-usage-sub',
      text: 'Audit runtime',
      waitForCompletion: true,
    });

    const events = harness.frames
      .filter((f) => f.method === 'engine/event')
      .map((f) => f.params);

    const toolCallIdx = events.findIndex(
      (e) => e.kind === 'tool_call' && e.toolUseId === 'toolu_agent_1'
    );
    const spawnIdx = events.findIndex(
      (e) => e.kind === 'subagent/spawn' && e.parentToolUseId === 'toolu_agent_1'
    );
    assert.ok(toolCallIdx >= 0 && spawnIdx > toolCallIdx);

    const completeEvt = events.find(
      (e) => e.kind === 'subagent/complete' && e.subagentId === 'task-bg-99'
    );
    assert.ok(completeEvt);
    assert.equal(completeEvt.parentToolUseId, 'toolu_agent_1');
    assert.equal(completeEvt.summary, 'Runtime checked cleanly');

    const usageEvents = events.filter((e) => e.kind === 'usage_updated');
    assert.equal(usageEvents.length, 3);
    assert.equal(usageEvents[0].usage.contextUsed, 52_000);
    assert.equal(usageEvents[0].usage.contextEstimated, true);
    assert.equal(usageEvents[0].usage.isTurnSummary, false);
    assert.equal(usageEvents[1].usage.contextUsed, null);
    assert.equal(usageEvents[1].usage.outputTokens, 450);
    assert.equal(usageEvents[1].usage.isTurnSummary, false);
    assert.equal(usageEvents[2].usage.isTurnSummary, true);
    assert.equal(usageEvents[2].usage.contextUsed, null);
    assert.equal(usageEvents[2].usage.cacheReadInputTokens, 260_000);
  } finally {
    await harness.close();
  }
});

test('prompt/send calls queryHandle.getContextUsage({ detail: summary }) on result and emits authoritative category breakdown', async () => {
  const receivedArgs = [];
  const mockSdk = {
    query() {
      const iter = (async function* () {
        yield {
          type: 'system',
          subtype: 'init',
          session_id: 'sess-ctx-report',
          model: 'claude-opus-4-6[1m]',
        };
        yield {
          type: 'assistant',
          session_id: 'sess-ctx-report',
          uuid: 'msg-ctx-1',
          usage: {
            input_tokens: 1_200,
            output_tokens: 300,
            cache_read_input_tokens: 400_000,
            cache_creation_input_tokens: 10_000,
          },
          message: {
            model: 'claude-opus-4-6[1m]',
            content: [{ type: 'text', text: 'Done.' }],
          },
        };
        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-ctx-report',
          stop_reason: 'end_turn',
          usage: {
            input_tokens: 1_200,
            output_tokens: 300,
            cache_read_input_tokens: 400_000,
            cache_creation_input_tokens: 10_000,
          },
          modelUsage: {
            'claude-opus-4-6[1m]': { contextWindow: 1_000_000 },
          },
          result: 'Done.',
        };
      })();
      iter.getContextUsage = async (arg) => {
        receivedArgs.push(arg);
        return {
          model: 'claude-opus-4-6[1m]',
          totalTokens: 447_400,
          rawMaxTokens: 1_000_000,
          maxTokens: 967_000,
          categories: [
            { name: 'Free space', tokens: 520_000 },
            { name: 'Messages', tokens: 425_000 },
            { name: 'System prompt', tokens: 9_000 },
            { name: 'MCP tools (deferred)', tokens: 32_200, isDeferred: true },
          ],
        };
      };
      return iter;
    },
  };

  const harness = createHarness({ sdkLoader: async () => mockSdk });
  try {
    await harness.request(1, 'initialize', {});
    await harness.request(2, 'prompt/send', {
      promptId: 'prompt-ctx-report',
      text: 'Summarize',
      waitForCompletion: true,
    });

    assert.deepEqual(receivedArgs, [{ detail: 'summary' }]);
    const usageEvents = harness.frames
      .filter((f) => f.method === 'engine/event' && f.params?.kind === 'usage_updated')
      .map((f) => f.params.usage);

    assert.equal(usageEvents.length, 3);
    // Step estimate uses [1m] window hint before result arrives
    assert.equal(usageEvents[0].contextUsed, 411_200);
    assert.equal(usageEvents[0].contextWindow, 1_000_000);
    assert.equal(usageEvents[0].contextEstimated, true);
    // Final getContextUsage report is authoritative with categories
    const report = usageEvents[2];
    assert.equal(report.contextUsed, 447_400);
    assert.equal(report.contextWindow, 1_000_000);
    assert.equal(report.contextEstimated, false);
    assert.deepEqual(report.contextCategories, [
      { name: 'Free space', tokens: 520_000, deferred: false },
      { name: 'Messages', tokens: 425_000, deferred: false },
      { name: 'System prompt', tokens: 9_000, deferred: false },
      { name: 'MCP tools (deferred)', tokens: 32_200, deferred: true },
    ]);
  } finally {
    await harness.close();
  }
});

test('normalizeSdkEvent correlates stream_event deltas and assistant messages via message.id and emits assistant_message before tool_call', async () => {
  const streamMessageIds = new Map();
  const baseCtx = {
    promptId: 'p-dedup',
    sessionId: 'sess-dedup',
    streamMessageIds,
  };

  assert.deepEqual(
    normalizeSdkEvent(
      {
        type: 'stream_event',
        uuid: 'uuid-start',
        event: {
          type: 'message_start',
          message: { id: 'msg_api_1' },
        },
      },
      baseCtx
    ),
    []
  );

  const deltaEvents = normalizeSdkEvent(
    {
      type: 'stream_event',
      uuid: 'uuid-delta',
      event: {
        type: 'content_block_delta',
        delta: { type: 'text_delta', text: 'Hello ' },
      },
    },
    baseCtx
  );
  assert.deepEqual(deltaEvents, [
    {
      kind: 'assistant_text_delta',
      promptId: 'p-dedup',
      sessionId: null,
      messageId: 'msg_api_1',
      text: 'Hello ',
    },
  ]);

  const mixedAssistantEvents = normalizeSdkEvent(
    {
      type: 'assistant',
      uuid: 'uuid-assistant',
      message: {
        id: 'msg_api_1',
        content: [
          { type: 'text', text: 'Hello ' },
          { type: 'tool_use', id: 'tu-1', name: 'Read', input: { file_path: 'a.txt' } },
        ],
      },
    },
    baseCtx
  );
  assert.equal(mixedAssistantEvents.length, 2);
  assert.equal(mixedAssistantEvents[0].kind, 'assistant_message');
  assert.equal(mixedAssistantEvents[0].messageId, 'msg_api_1');
  assert.equal(mixedAssistantEvents[0].uuid, 'uuid-assistant');
  assert.equal(mixedAssistantEvents[0].text, 'Hello ');
  assert.equal(mixedAssistantEvents[1].kind, 'tool_call');
  assert.equal(mixedAssistantEvents[1].toolUseId, 'tu-1');

  normalizeSdkEvent(
    {
      type: 'stream_event',
      uuid: 'uuid-stop',
      event: { type: 'message_stop' },
    },
    baseCtx
  );
  assert.equal(streamMessageIds.size, 0);
});

test('session/set_mode updates config.permissionMode and forwards live setPermissionMode to activeTurn.queryHandle', async () => {
  const capturedOptions = [];
  const liveModeCalls = [];
  let releaseFirstTurn;
  let turnIndex = 0;

  const mockSdk = {
    query({ options }) {
      capturedOptions.push(options);
      const currentTurn = turnIndex++;
      const handle = (async function* () {
        if (currentTurn === 0) {
          yield {
            type: 'system',
            subtype: 'init',
            session_id: 'sess-live-mode',
            model: 'claude-sonnet-4-5',
          };
          await new Promise((resolve) => {
            releaseFirstTurn = resolve;
          });
        }
        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-live-mode',
          result: `turn-${currentTurn}-ok`,
        };
      })();
      handle.setPermissionMode = async (mode) => {
        liveModeCalls.push(mode);
      };
      return handle;
    },
  };

  const harness = createHarness({ sdkLoader: async () => mockSdk });

  try {
    await harness.request(1, 'initialize', {
      permissionMode: 'default',
    });

    // Start first turn and wait until SDK query is active.
    await harness.request(2, 'prompt/send', {
      promptId: 'p-live-1',
      text: 'Hold turn open',
    });
    await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'session_initialized'
    );

    // Send session/set_mode concurrently during the active turn.
    const setModeRes = await harness.request(3, 'session/set_mode', {
      mode: 'acceptEdits',
    });
    assert.equal(setModeRes.result.ok, true);
    assert.equal(setModeRes.result.appliedImmediately, true);
    assert.equal(setModeRes.result.permissionMode, 'acceptEdits');
    assert.deepEqual(liveModeCalls, ['acceptEdits']);

    releaseFirstTurn?.();
    await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'turn_completed' &&
        f.params?.promptId === 'p-live-1'
    );

    // Next turn without explicit permissionMode must inherit the updated config.permissionMode.
    await harness.request(4, 'prompt/send', {
      promptId: 'p-live-2',
      text: 'Second turn',
      waitForCompletion: true,
    });
    assert.equal(capturedOptions[1].permissionMode, 'acceptEdits');
  } finally {
    await harness.close();
  }
});

test('initialize with skipModelProbe skips SDK query probe and gateway fetch while models/list performs full discovery', async () => {
  let sdkQueryCalls = 0;
  let fetchCalls = 0;

  const mockSdk = {
    __supportsQueryModelProbe: true,
    query() {
      sdkQueryCalls += 1;
      const handle = (async function* () {
        yield { type: 'result', session_id: 'probe-sess', result: 'ok' };
      })();
      handle.supportedModels = async () => [
        { value: 'claude-opus-4-7', displayName: 'Claude Opus 4.7' },
        { value: 'sonnet', displayName: 'Sonnet' },
      ];
      handle.close = () => {};
      return handle;
    },
  };

  const fetchImpl = async () => {
    fetchCalls += 1;
    return {
      ok: true,
      async json() {
        return { data: [{ id: 'proxy-claude-model', display_name: 'Proxy Claude' }] };
      },
    };
  };

  const tmpDir = await fs.mkdtemp(path.join(os.tmpdir(), 'claude-skip-probe-'));
  const harness = createHarness({
    env: {
      CLAUDE_CONFIG_DIR: tmpDir,
      ANTHROPIC_BASE_URL: 'https://proxy.example.com/v1',
      ANTHROPIC_API_KEY: 'sk-test-proxy',
      ANTHROPIC_MODEL: 'custom-configured-model',
    },
    sdkLoader: async () => mockSdk,
    fetchImpl,
  });

  try {
    const initRes = await harness.request(1, 'initialize', {
      skipModelProbe: true,
    });
    assert.equal(initRes.result.modelsProbeSkipped, true);
    assert.equal(sdkQueryCalls, 0);
    assert.equal(fetchCalls, 0);
    assert.ok(
      initRes.result.models.some((m) => m.value === 'custom-configured-model' && m.isDefault === true)
    );

    const listRes = await harness.request(2, 'models/list', {});
    assert.equal(sdkQueryCalls, 1);
    assert.equal(fetchCalls, 1);
    const ids = listRes.result.models.map((m) => m.value);
    assert.ok(ids.includes('proxy-claude-model'));
    assert.ok(ids.includes('claude-opus-4-7'));
    assert.ok(ids.includes('custom-configured-model'));
  } finally {
    await harness.close();
    await fs.rm(tmpDir, { recursive: true, force: true });
  }
});

test('prompt/send asynchronously emits models/updated notification from live queryHandle.supportedModels()', async () => {
  const mockSdk = {
    query() {
      const handle = (async function* () {
        yield {
          type: 'system',
          subtype: 'init',
          session_id: 'live-models-sess',
          model: 'claude-sonnet-4-6',
        };
        yield {
          type: 'result',
          session_id: 'live-models-sess',
          result: 'done',
        };
      })();
      handle.supportedModels = async () => [
        { value: 'claude-opus-4-7', displayName: 'Claude Opus 4.7' },
        { value: 'claude-sonnet-4-6', displayName: 'Claude Sonnet 4.6' },
      ];
      return handle;
    },
  };

  const tmpDir = await fs.mkdtemp(path.join(os.tmpdir(), 'claude-live-models-'));
  const harness = createHarness({
    env: { CLAUDE_CONFIG_DIR: tmpDir },
    sdkLoader: async () => mockSdk,
  });

  try {
    await harness.request(1, 'initialize', { skipModelProbe: true });
    await harness.request(2, 'prompt/send', {
      promptId: 'p-live-models',
      text: 'Hi',
      waitForCompletion: true,
    });

    const notification = await harness.waitFor((f) => f.method === 'models/updated');
    const ids = notification.params.models.map((m) => m.value);
    assert.deepEqual(ids, ['claude-opus-4-7', 'claude-sonnet-4-6']);
  } finally {
    await harness.close();
    await fs.rm(tmpDir, { recursive: true, force: true });
  }
});

test('normalizeSdkEvent maps system.api_retry into structured request_retrying event', () => {
  const events = normalizeSdkEvent(
    {
      type: 'system',
      subtype: 'api_retry',
      session_id: 'sess-retry-1',
      attempt: 2,
      max_retries: 5,
      retry_delay_ms: 3500,
      error_status: 429,
      error: 'rate_limit_error',
    },
    { promptId: 'prompt-retry-1' }
  );

  assert.equal(events.length, 1);
  assert.deepEqual(events[0], {
    kind: 'request_retrying',
    sessionId: 'sess-retry-1',
    promptId: 'prompt-retry-1',
    attempt: 2,
    maxAttempts: 5,
    delayMs: 3500,
    reason: 'rate_limit_error',
    code: '429',
  });
});

test('CLI fallback exiting with code 0 or signal without a result frame fails with turn_error', async () => {
  const scenarios = [
    {
      name: 'exit-code-0',
      closeArgs: [0, null],
      stderr: 'unexpected EOF',
      expectPattern: /code 0.*unexpected EOF/i,
    },
    {
      name: 'signal-sigkill',
      closeArgs: [null, 'SIGKILL'],
      stderr: 'Killed by OOM',
      expectPattern: /signal SIGKILL.*Killed by OOM/i,
    },
  ];

  for (const scenario of scenarios) {
    const cliFallback = createClaudeCliSdkFallback('mock-claude');
    const wrappedSdk = {
      isCliFallback: true,
      query({ prompt, options }) {
        return cliFallback.query({
          prompt,
          options: {
            ...options,
            spawnClaudeCodeProcess() {
              const child = new EventEmitter();
              child.stdin = new PassThrough();
              child.stdout = new PassThrough();
              child.stderr = new PassThrough();
              child.killed = false;
              child.exitCode = null;
              child.kill = () => {
                child.killed = true;
              };
              setTimeout(() => {
                child.stdout.write(
                  `${JSON.stringify({ type: 'system', subtype: 'init', session_id: `sess-${scenario.name}` })}\n`
                );
                child.stderr.write(`${scenario.stderr}\n`);
                child.stdout.end();
                child.stderr.end();
                child.exitCode = scenario.closeArgs[0];
                child.emit('close', ...scenario.closeArgs);
              }, 10);
              return child;
            },
          },
        });
      },
    };

    const harness = createHarness({ sdkLoader: async () => wrappedSdk });
    try {
      await harness.request(1, 'initialize', { skipModelProbe: true });
      const sendRes = await harness.request(2, 'prompt/send', {
        promptId: `p-${scenario.name}`,
        text: 'trigger premature cli exit',
        waitForCompletion: true,
      });
      assert.equal(sendRes.result.accepted, true);

      const errEvent = await harness.waitFor(
        (f) =>
          f.method === 'engine/event' &&
          f.params?.kind === 'turn_error' &&
          f.params?.promptId === `p-${scenario.name}`
      );
      assert.match(errEvent.params.message, scenario.expectPattern);
    } finally {
      await harness.close();
    }
  }
});

test('handlePromptSend emits fallback turn_error after clearing activeTurn when stream ends without a terminal event', async () => {
  let callCount = 0;
  const mockSdk = {
    query() {
      callCount += 1;
      if (callCount === 1) {
        return (async function* () {
          yield {
            type: 'stream_event',
            session_id: 'sess-silent-end',
            event: {
              type: 'content_block_delta',
              delta: { type: 'text_delta', text: 'partial before silent EOF' },
            },
          };
          // Generator ends cleanly without yielding `result` or throwing.
        })();
      }
      return (async function* () {
        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-silent-end',
          result: 'recovered next turn',
        };
      })();
    },
  };

  const harness = createHarness({ sdkLoader: async () => mockSdk });
  try {
    await harness.request(1, 'initialize', { skipModelProbe: true });
    await harness.request(2, 'prompt/send', {
      promptId: 'p-silent-1',
      text: 'first turn',
    });

    const errEvent = await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'turn_error' &&
        f.params?.promptId === 'p-silent-1'
    );
    assert.match(errEvent.params.message, /without a terminal result event/i);

    // activeTurn must already be cleared before turn_error was emitted, so an immediate next turn succeeds.
    const nextRes = await harness.request(3, 'prompt/send', {
      promptId: 'p-silent-2',
      text: 'second turn',
      waitForCompletion: true,
    });
    assert.equal(nextRes.result.accepted, true);
    const doneEvent = await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'turn_completed' &&
        f.params?.promptId === 'p-silent-2'
    );
    assert.equal(doneEvent.params.result, 'recovered next turn');
  } finally {
    await harness.close();
  }
});

test('turn_error clears activeTurn before emitting and does not duplicate when child exits non-zero', async () => {
  let turnIndex = 0;
  let releaseExit;
  const exitGate = new Promise((resolve) => {
    releaseExit = resolve;
  });

  const mockSdk = {
    query() {
      turnIndex += 1;
      if (turnIndex === 1) {
        return (async function* () {
          yield {
            type: 'result',
            subtype: 'error_during_execution',
            is_error: true,
            session_id: 'sess-err-1',
            result: 'Rate limit exceeded',
          };
          await exitGate;
          throw new Error('Claude Code process exited with code 1');
        })();
      }
      return (async function* () {
        yield {
          type: 'result',
          subtype: 'success',
          is_error: false,
          session_id: 'sess-err-1',
          stop_reason: 'end_turn',
          result: 'Queued turn succeeded',
        };
      })();
    },
  };

  const harness = createHarness({ sdkLoader: async () => mockSdk });
  try {
    await harness.request(1, 'initialize', { skipModelProbe: true });
    const first = await harness.request(2, 'prompt/send', {
      promptId: 'p-err-1',
      blocks: [{ type: 'text', text: 'First turn' }],
    });
    assert.equal(first.result.accepted, true);

    // Yield to allow the SDK generator to emit the error result and pause before exiting.
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(
      harness.frames.some((f) => f.method === 'engine/event' && f.params?.kind === 'turn_error'),
      false,
      'turn_error must remain buffered until the turn exits and clears activeTurn'
    );

    releaseExit();
    const errFrame = await harness.waitFor(
      (f) => f.method === 'engine/event' && f.params?.kind === 'turn_error'
    );
    assert.equal(errFrame.params.promptId, 'p-err-1');
    assert.equal(errFrame.params.message, 'Rate limit exceeded');

    // Immediately dispatch a queued second turn upon receiving turn_error.
    const second = await harness.request(3, 'prompt/send', {
      promptId: 'p-ok-2',
      blocks: [{ type: 'text', text: 'Queued turn' }],
    });
    assert.equal(second.error, undefined);
    assert.equal(second.result.accepted, true);

    await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'turn_completed' &&
        f.params?.promptId === 'p-ok-2'
    );

    const turnErrors = harness.frames.filter(
      (f) => f.method === 'engine/event' && f.params?.kind === 'turn_error'
    );
    assert.equal(turnErrors.length, 1, 'non-zero exit after error result must not duplicate turn_error');
  } finally {
    await harness.close();
  }
});

test('stdin EOF skips queued prompt/send after in-flight RPC and flushes stdout before onExit(0)', async () => {
  let releaseSdkLoad;
  const sdkLoadGate = new Promise((resolve) => {
    releaseSdkLoad = resolve;
  });
  let queryCalls = 0;
  const mockSdk = {
    query() {
      queryCalls += 1;
      return (async function* () {
        yield { type: 'result', subtype: 'success', result: 'should not run' };
      })();
    },
  };

  const stdin = new PassThrough();
  const stdout = new PassThrough();
  const chunks = [];
  stdout.setEncoding('utf8');
  stdout.on('data', (chunk) => chunks.push(chunk));

  let exitCode = null;
  let resolveExit;
  const exitPromise = new Promise((resolve) => {
    resolveExit = resolve;
  });

  startClaudeNativeDriverStdioServer({
    stdin,
    stdout,
    sdkLoader: async () => {
      await sdkLoadGate;
      return mockSdk;
    },
    onExit: (code) => {
      exitCode = code;
      resolveExit(code);
    },
  });

  // Queue initialize (which blocks on sdkLoadGate) followed immediately by prompt/send, then close stdin.
  stdin.write(
    `${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { skipModelProbe: true } })}\n`
  );
  stdin.write(
    `${JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'prompt/send', params: { promptId: 'p-eof', text: 'must not start' } })}\n`
  );
  stdin.end();

  // Allow rl 'close' to fire while initialize is still pending, then unblock initialize.
  await new Promise((r) => setTimeout(r, 20));
  releaseSdkLoad();

  const code = await Promise.race([
    exitPromise,
    new Promise((_, reject) => setTimeout(() => reject(new Error('onExit timed out')), 3_000)),
  ]);
  assert.equal(code, 0);
  assert.equal(exitCode, 0);
  assert.equal(queryCalls, 0, 'queued prompt/send must not start after stdin EOF');

  const lines = chunks
    .join('')
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  assert.ok(
    lines.some((frame) => frame.id === 1 && frame.result?.engineId === 'claude-native'),
    'stdout must flush in-flight initialize response before onExit(0)'
  );
  assert.equal(
    lines.some((frame) => frame.id === 2),
    false,
    'queued prompt/send must be skipped once closing is true'
  );
});

test('driver child process exits promptly with code 0 on stdin EOF', async () => {
  const child = spawn(process.execPath, [DRIVER_SCRIPT], {
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let stdoutText = '';
  child.stdout.setEncoding('utf8');
  child.stdout.on('data', (chunk) => {
    stdoutText += chunk;
  });

  try {
    child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'status/get', params: {} })}\n`);
    await new Promise((resolve, reject) => {
      const deadline = setTimeout(() => reject(new Error('Timed out waiting for status/get reply')), 3_000);
      const check = () => {
        if (stdoutText.includes('"id":1')) {
          clearTimeout(deadline);
          resolve();
        } else {
          setTimeout(check, 10);
        }
      };
      check();
    });

    const exitPromise = new Promise((resolve, reject) => {
      const deadline = setTimeout(() => reject(new Error('Driver process did not exit on stdin EOF')), 5_000);
      child.once('exit', (code, signal) => {
        clearTimeout(deadline);
        resolve({ code, signal });
      });
    });

    child.stdin.end();
    const { code, signal } = await exitPromise;
    assert.equal(code, 0);
    assert.equal(signal, null);
  } finally {
    if (child.exitCode === null) {
      child.kill('SIGKILL');
    }
  }
});

test('isSafeDimoCliBashCommand accepts clean dimo invocations and blocks shell injection & cli install/uninstall', () => {
  const winBin = 'C:\\Program Files\\Dimo\\dimo.exe';
  const customBin = '/opt/dimo/custom-dimo-bin';

  // Accepted clean commands
  assert.equal(
    isSafeDimoCliBashCommand('dimo worker dispatch --bot analyst --prompt "Review PR #42"', winBin),
    true
  );
  assert.equal(
    isSafeDimoCliBashCommand(`"${winBin}" skills get bots`, winBin),
    true
  );
  assert.equal(
    isSafeDimoCliBashCommand("'C:\\Program Files\\Dimo\\dimo.exe' item list --json", winBin),
    true
  );
  assert.equal(
    isSafeDimoCliBashCommand('dimo-dev env topology --json', winBin),
    true
  );
  assert.equal(
    isSafeDimoCliBashCommand('dimo-dev.exe session list --json', winBin),
    true
  );
  assert.equal(
    isSafeDimoCliBashCommand(`"${customBin}" env links --json`, customBin),
    true
  );
  assert.equal(
    isSafeDimoCliBashCommand('dimo item create --title "Fix A; B & C"', winBin),
    true
  );
  if (process.platform === 'win32') {
    assert.equal(
      isSafeDimoCliBashCommand(`& "${winBin}" env topology --json`, winBin),
      true
    );
    assert.equal(
      isSafeDimoCliBashCommand('& dimo item list & whoami', winBin),
      false
    );
  }

  // Rejected shell-chaining, redirection, command substitution, multiline, and malformed quotes
  const forbidden = [
    '',
    '   ',
    null,
    undefined,
    'rm -rf /',
    'bash -c "dimo env"',
    'dimo-evil env',
    'dimo env links && whoami',
    'dimo env links || whoami',
    'dimo item list; rm -rf /',
    'dimo item list | cat',
    'dimo item list $(whoami)',
    'dimo item list "$(whoami)"',
    'dimo item list `id`',
    'dimo item list "`id`"',
    'dimo item list > /tmp/x',
    'dimo item list < /etc/passwd',
    'dimo item list 2>&1',
    'dimo item list & whoami',
    'dimo item list (whoami)',
    'dimo item list\nwhoami',
    'dimo item list\r\nwhoami',
    'dimo item list "unterminated',
    'dimo "foo\\" && whoami"',
    'dimo cli install',
    'dimo cli uninstall',
    'dimo --json cli install',
    'dimo --env prod cli uninstall --yes',
    'dimo --unknown bar cli install',
    '"/opt/dimo/other-bin" env',
  ];
  for (const cmd of forbidden) {
    assert.equal(
      isSafeDimoCliBashCommand(cmd, customBin),
      false,
      `Expected command to be rejected: ${JSON.stringify(cmd)}`
    );
  }
});

test('isReadOnlyDimoCliBashCommand allows strict plan-mode read-only subset and rejects mutating commands', () => {
  const bin = 'C:\\Dimo\\dimo.exe';
  const readOnlyCommands = [
    'dimo skills',
    'dimo skills list',
    'dimo skills get bots',
    'dimo --json skills get orchestration',
    'dimo env',
    'dimo env links',
    'dimo env topology --json',
    'dimo item list --status open --json',
    'dimo worker inspect wrk_1 --json',
    'dimo --env remote-1 worker inspect wrk_1',
    'dimo session list --json',
    'dimo session read sess_1',
    'dimo session info sess_1',
    'dimo project list',
    'dimo project read proj_1',
    'dimo worktree status',
    'dimo browser tabs',
    'dimo browser snapshot',
    'dimo browser console',
    'dimo pulse catalog',
    'dimo workflow catalog',
    'dimo workflow read wf_1',
    'dimo workflow validate wf_1',
    'dimo workflow inspect run_1',
    'dimo bot memory read --bot analyst',
    'dimo bot memory search --query auth',
    'dimo bot automation list',
    'dimo bot list',
    'dimo bot get bot_1',
    'dimo group list',
    'dimo group get grp_1',
    'dimo space list',
    'dimo space read spc_1',
  ];
  for (const cmd of readOnlyCommands) {
    assert.equal(
      isReadOnlyDimoCliBashCommand(cmd, bin),
      true,
      `Expected read-only command to be allowed in plan mode: ${cmd}`
    );
  }

  const blockedInPlan = [
    'dimo worker dispatch --bot analyst --prompt "Do work"',
    'dimo worker cancel wrk_1',
    'dimo item create --title "New item"',
    'dimo session launch --prompt "Hello"',
    'dimo project create --name test',
    'dimo worktree switch main',
    'dimo browser click e1',
    'dimo pulse emit custom.event',
    'dimo workflow publish wf_1',
    'dimo bot memory write --content "note"',
    'dimo bot automation create',
    'dimo group create --name g1',
    'dimo space post --message "hi"',
    'dimo cli install',
    'dimo --unknown skills worker dispatch',
    'dimo skills get bots && whoami',
  ];
  for (const cmd of blockedInPlan) {
    assert.equal(
      isReadOnlyDimoCliBashCommand(cmd, bin),
      false,
      `Expected command to be rejected in plan mode: ${cmd}`
    );
  }
});

test('driver injects DIMO_CLI_ALLOWED_TOOLS and auto-approves safe dimo Bash commands while blocking unsafe & plan-mode mutations', async () => {
  const capturedOptions = [];
  const decisions = {};
  const dimoBin = 'C:\\Program Files\\Dimo\\dimo.exe';

  const mockSdk = {
    query({ options }) {
      capturedOptions.push(options);
      return (async function* () {
        if (options.permissionMode === 'plan') {
          decisions.planReadSkills = await options.canUseTool(
            'Bash',
            { command: 'dimo skills get bots' },
            { toolUseID: 'tu-plan-skills' }
          );
          decisions.planReadWorker = await options.canUseTool(
            'bash',
            { command: 'dimo worker inspect wrk_1' },
            { toolUseID: 'tu-plan-worker' }
          );
          decisions.planMutate = await options.canUseTool(
            'Bash',
            { command: 'dimo worker dispatch --bot analyst --prompt "ship"' },
            { toolUseID: 'tu-plan-dispatch' }
          );
        } else {
          decisions.safeDispatch = await options.canUseTool(
            'Bash',
            { command: 'dimo worker dispatch --bot analyst --prompt "audit"' },
            { toolUseID: 'tu-safe-dispatch' }
          );
          decisions.safeLowercaseTool = await options.canUseTool(
            'bash',
            { command: `"${dimoBin}" env topology --json` },
            { toolUseID: 'tu-safe-quoted' }
          );
          decisions.injectedChain = await options.canUseTool(
            'Bash',
            { command: 'dimo env links && whoami' },
            { toolUseID: 'tu-injected-chain' }
          );
          decisions.cliInstall = await options.canUseTool(
            'Bash',
            { command: 'dimo cli install' },
            { toolUseID: 'tu-cli-install' }
          );
        }

        yield {
          type: 'result',
          subtype: 'success',
          session_id: 'sess-dimo-cli',
          result: 'done',
        };
      })();
    },
  };

  const harness = createHarness({
    env: { DIMO_CLI_BIN: dimoBin },
    sdkLoader: async () => mockSdk,
  });

  try {
    await harness.request(1, 'initialize', {
      skipModelProbe: true,
      allowedTools: ['Read', 'Bash(dimo *)'],
    });

    // 1. Default mode: allowedTools gets deduplicated DIMO_CLI_ALLOWED_TOOLS, safe commands auto-allow, unsafe prompt user.
    await harness.request(2, 'prompt/send', {
      promptId: 'p-default',
      text: 'Run dimo commands',
    });

    const chainPerm = await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'permission_requested' &&
        f.params?.permissionId === 'tu-injected-chain'
    );
    assert.equal(chainPerm.params.input.command, 'dimo env links && whoami');
    await harness.request(3, 'permission/respond', {
      permissionId: 'tu-injected-chain',
      decision: 'deny',
      message: 'Blocked shell chain',
    });

    const installPerm = await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'permission_requested' &&
        f.params?.permissionId === 'tu-cli-install'
    );
    assert.equal(installPerm.params.input.command, 'dimo cli install');
    await harness.request(4, 'permission/respond', {
      permissionId: 'tu-cli-install',
      decision: 'deny',
      message: 'Blocked cli install',
    });

    await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'turn_completed' &&
        f.params?.promptId === 'p-default'
    );

    assert.deepEqual(capturedOptions[0].allowedTools, [
      'Read',
      ...DIMO_CLI_ALLOWED_TOOLS,
    ]);
    assert.deepEqual(decisions.safeDispatch, {
      behavior: 'allow',
      updatedInput: { command: 'dimo worker dispatch --bot analyst --prompt "audit"' },
    });
    assert.deepEqual(decisions.safeLowercaseTool, {
      behavior: 'allow',
      updatedInput: { command: `"${dimoBin}" env topology --json` },
    });
    assert.equal(decisions.injectedChain.behavior, 'deny');
    assert.equal(decisions.cliInstall.behavior, 'deny');

    // Verify no permission_requested events were emitted for auto-approved safe commands.
    const defaultPermIds = harness.frames
      .filter((f) => f.method === 'engine/event' && f.params?.kind === 'permission_requested')
      .map((f) => f.params.permissionId);
    assert.deepEqual(defaultPermIds, ['tu-injected-chain', 'tu-cli-install']);

    // 2. Plan mode: DIMO_CLI_ALLOWED_TOOLS not injected, read-only auto-allowed, mutating requires permission.
    await harness.request(5, 'prompt/send', {
      promptId: 'p-plan',
      permissionMode: 'plan',
      allowedTools: ['Read'],
      text: 'Plan with dimo',
    });

    const planDispatchPerm = await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'permission_requested' &&
        f.params?.permissionId === 'tu-plan-dispatch'
    );
    assert.equal(
      planDispatchPerm.params.input.command,
      'dimo worker dispatch --bot analyst --prompt "ship"'
    );
    await harness.request(6, 'permission/respond', {
      permissionId: 'tu-plan-dispatch',
      decision: 'deny',
      message: 'Mutating command blocked in plan mode',
    });

    await harness.waitFor(
      (f) =>
        f.method === 'engine/event' &&
        f.params?.kind === 'turn_completed' &&
        f.params?.promptId === 'p-plan'
    );

    assert.deepEqual(capturedOptions[1].allowedTools, ['Read']);
    assert.deepEqual(decisions.planReadSkills, {
      behavior: 'allow',
      updatedInput: { command: 'dimo skills get bots' },
    });
    assert.deepEqual(decisions.planReadWorker, {
      behavior: 'allow',
      updatedInput: { command: 'dimo worker inspect wrk_1' },
    });
    assert.equal(decisions.planMutate.behavior, 'deny');
  } finally {
    await harness.close();
  }
});

test('buildClaudeCliArgs forwards --allowedTools entries to Claude CLI args', () => {
  const argsWithTools = buildClaudeCliArgs({
    allowedTools: ['Bash(dimo *)', 'Bash(dimo.exe *)', '  ', 'Read'],
  });
  const forwarded = [];
  for (let i = 0; i < argsWithTools.length; i += 1) {
    if (argsWithTools[i] === '--allowedTools') {
      forwarded.push(argsWithTools[i + 1]);
    }
  }
  assert.deepEqual(forwarded, ['Bash(dimo *)', 'Bash(dimo.exe *)', 'Read']);

  const argsWithoutTools = buildClaudeCliArgs({ allowedTools: [] });
  assert.equal(argsWithoutTools.includes('--allowedTools'), false);
});
