import { describe, expect, it } from 'vitest';
import type { ToolUseBlock } from '../messageTurnBlocks';
import {
  extractDimoCliToolCall,
  mapDimoCliToSyntheticDelegation,
  parseDimoCliCommand,
  parseDimoCliEnvelope,
} from './dimoCliCardModel';
import {
  collectBindingIds,
  hostDelegationLifecycleKind,
  isHostDelegationLifecycleTool,
  isHostDelegationTool,
  isNativeSubagentTool,
  peelHostDelegationCall,
} from './subagentCardModel';

function use(
  toolName: string,
  input: unknown,
  overrides: Partial<ToolUseBlock> = {}
): ToolUseBlock {
  return {
    type: 'tool_use',
    tool_use_id: 'call-cli-1',
    tool_name: toolName,
    kind: null,
    input_preview: input == null ? null : JSON.stringify(input),
    meta: null,
    ...overrides,
  };
}

describe('dimoCliCardModel', () => {
  describe('parseDimoCliCommand', () => {
    it('parses standard POSIX invocations with global flags and quoted arguments', () => {
      const parsed = parseDimoCliCommand(
        '/usr/local/bin/dimo --json --env local worker dispatch --item itm_42 --agent codex --prompt "Fix \\"broken\\" tests && verify" --role reviewer --grant gh-1 --grant linear-2'
      );

      expect(parsed).not.toBeNull();
      expect(parsed?.binary).toBe('/usr/local/bin/dimo');
      expect(parsed?.domain).toBe('worker');
      expect(parsed?.subcommand).toBe('dispatch');
      expect(parsed?.commandKey).toBe('worker dispatch');
      expect(parsed?.jsonMode).toBe(true);
      expect(parsed?.flags).toEqual({
        json: true,
        env: 'local',
        item: 'itm_42',
        agent: 'codex',
        prompt: 'Fix "broken" tests && verify',
        role: 'reviewer',
        grant: ['gh-1', 'linear-2'],
      });
    });

    it('parses Windows quoted and unquoted dimo.exe paths and PowerShell call operator', () => {
      const quotedWin = parseDimoCliCommand(
        '"C:\\Program Files\\Dimo\\resources\\bin\\dimo.exe" worker transfer wrk_9 --to-bot bot_ops --note "Handing off"'
      );
      expect(quotedWin?.binary).toBe(
        'C:\\Program Files\\Dimo\\resources\\bin\\dimo.exe'
      );
      expect(quotedWin?.commandKey).toBe('worker transfer');
      expect(quotedWin?.positionalArgs).toEqual(['wrk_9']);
      expect(quotedWin?.flags['to-bot']).toBe('bot_ops');
      expect(quotedWin?.flags.note).toBe('Handing off');

      const unquotedWin = parseDimoCliCommand(
        'C:\\Users\\dev\\AppData\\Local\\Dimo\\bin\\dimo.exe task status run_77 --wait --json'
      );
      expect(unquotedWin?.binary).toBe(
        'C:\\Users\\dev\\AppData\\Local\\Dimo\\bin\\dimo.exe'
      );
      expect(unquotedWin?.commandKey).toBe('task status');
      expect(unquotedWin?.positionalArgs).toEqual(['run_77']);
      expect(unquotedWin?.flags.wait).toBe(true);
      expect(unquotedWin?.jsonMode).toBe(true);

      const psCall = parseDimoCliCommand(
        '& "C:\\Dimo\\bin\\dimo-dev.exe" worker steer wrk_3 --message "Focus on error handling" --json'
      );
      expect(psCall?.binary).toBe('C:\\Dimo\\bin\\dimo-dev.exe');
      expect(psCall?.commandKey).toBe('worker steer');
      expect(psCall?.positionalArgs).toEqual(['wrk_3']);
      expect(psCall?.flags.message).toBe('Focus on error handling');
    });

    it('parses dimo-dev, env-var binary references, shell wrappers, and chained commands', () => {
      const dev = parseDimoCliCommand(
        'dimo-dev session hand-to-bot conv_1 --bot bot_qa --title "Verify release" --json'
      );
      expect(dev?.binary).toBe('dimo-dev');
      expect(dev?.commandKey).toBe('session hand-to-bot');
      expect(dev?.positionalArgs).toEqual(['conv_1']);
      expect(dev?.flags.bot).toBe('bot_qa');

      const envBin = parseDimoCliCommand(
        '"$DIMO_CLI_BIN" session send conv_1 --message - --mode=steer --json'
      );
      expect(envBin?.commandKey).toBe('session send');
      expect(envBin?.positionalArgs).toEqual(['conv_1']);
      expect(envBin?.flags.message).toBe('-');
      expect(envBin?.flags.mode).toBe('steer');

      const wrapped = parseDimoCliCommand(
        "bash -lc 'cd /repo && DIMO_HOST_URL=http://127.0.0.1:4123 dimo worktree switch feat/cli-first --json | jq .'"
      );
      expect(wrapped?.commandKey).toBe('worktree switch');
      expect(wrapped?.positionalArgs).toEqual(['feat/cli-first']);
      expect(wrapped?.jsonMode).toBe(true);
    });

    it('recognizes browser, bot, secret, pulse, workflow, and skills domains', () => {
      expect(
        parseDimoCliCommand('dimo browser snapshot --json')?.commandKey
      ).toBe('browser snapshot');
      expect(
        parseDimoCliCommand('dimo browser click ref_12 --json')?.positionalArgs
      ).toEqual(['ref_12']);
      expect(
        parseDimoCliCommand(
          'dimo bot offer --provider github --reason "Need PR write access" --json'
        )?.commandKey
      ).toBe('bot offer');
      expect(
        parseDimoCliCommand(
          'dimo secret offer --key OPENAI_API_KEY --label "OpenAI Key" --scope project --json'
        )?.commandKey
      ).toBe('secret offer');
      expect(
        parseDimoCliCommand('dimo pulse rule-save --file rule.json --json')
          ?.commandKey
      ).toBe('pulse rule-save');
      expect(
        parseDimoCliCommand(
          'dimo workflow validate graph.dimo-workflow.json --json'
        )?.commandKey
      ).toBe('workflow validate');
      const skills = parseDimoCliCommand('dimo skills get bots');
      expect(skills?.commandKey).toBe('skills get');
      expect(skills?.positionalArgs).toEqual(['bots']);
      expect(skills?.jsonMode).toBe(false);
    });

    it('recognizes unified CLI domains (open, serve, host, agent, worktree, file, terminal, browser, connectors, plugin)', () => {
      const openHeadless = parseDimoCliCommand(
        'dimo open --headless --wait-timeout 15 --json'
      );
      expect(openHeadless?.domain).toBe('open');
      expect(openHeadless?.subcommand).toBe('');
      expect(openHeadless?.commandKey).toBe('open');
      expect(openHeadless?.flags).toEqual({
        headless: true,
        'wait-timeout': '15',
        json: true,
      });

      const serve = parseDimoCliCommand(
        'dimo serve --port 8080 --lan --rotate-token --json'
      );
      expect(serve?.domain).toBe('serve');
      expect(serve?.commandKey).toBe('serve');
      expect(serve?.flags).toEqual({
        port: '8080',
        lan: true,
        'rotate-token': true,
        json: true,
      });

      const hostPairing = parseDimoCliCommand(
        'dimo host pairing --ttl 300 --json'
      );
      expect(hostPairing?.domain).toBe('host');
      expect(hostPairing?.commandKey).toBe('host pairing');
      expect(hostPairing?.flags.ttl).toBe('300');

      const agentList = parseDimoCliCommand(
        'dimo agent list --all --refresh --json'
      );
      expect(agentList?.commandKey).toBe('agent list');
      expect(agentList?.flags).toEqual({
        all: true,
        refresh: true,
        json: true,
      });

      const agentModels = parseDimoCliCommand(
        'dimo agent models claude_code --refresh --json'
      );
      expect(agentModels?.domain).toBe('agent');
      expect(agentModels?.subcommand).toBe('models');
      expect(agentModels?.commandKey).toBe('agent models');
      expect(agentModels?.positionalArgs).toEqual(['claude_code']);
      expect(agentModels?.flags).toEqual({ refresh: true, json: true });

      const worktreePs = parseDimoCliCommand(
        'dimo worktree ps --limit 10 --json'
      );
      expect(worktreePs?.domain).toBe('worktree');
      expect(worktreePs?.subcommand).toBe('ps');
      expect(worktreePs?.commandKey).toBe('worktree ps');
      expect(worktreePs?.flags.limit).toBe('10');

      const fileDiff = parseDimoCliCommand(
        'dimo file diff --staged src/app.ts --focus --json'
      );
      expect(fileDiff?.domain).toBe('file');
      expect(fileDiff?.subcommand).toBe('diff');
      expect(fileDiff?.commandKey).toBe('file diff');
      expect(fileDiff?.positionalArgs).toEqual(['src/app.ts']);
      expect(fileDiff?.flags).toEqual({
        staged: true,
        focus: true,
        json: true,
      });

      const fileOpen = parseDimoCliCommand(
        'dimo file open --focus src/index.ts --line 42 --column 7 --json'
      );
      expect(fileOpen?.commandKey).toBe('file open');
      expect(fileOpen?.positionalArgs).toEqual(['src/index.ts']);
      expect(fileOpen?.flags).toEqual({
        focus: true,
        line: '42',
        column: '7',
        json: true,
      });

      const terminalWait = parseDimoCliCommand(
        'dimo terminal wait term_1 --for pattern --pattern "Ready" --timeout 30 --json'
      );
      expect(terminalWait?.domain).toBe('terminal');
      expect(terminalWait?.subcommand).toBe('wait');
      expect(terminalWait?.commandKey).toBe('terminal wait');
      expect(terminalWait?.positionalArgs).toEqual(['term_1']);
      expect(terminalWait?.flags).toEqual({
        for: 'pattern',
        pattern: 'Ready',
        timeout: '30',
        json: true,
      });

      const terminalSend = parseDimoCliCommand(
        'dimo terminal send --enter term_1 --text "cargo test" --json'
      );
      expect(terminalSend?.commandKey).toBe('terminal send');
      expect(terminalSend?.positionalArgs).toEqual(['term_1']);
      expect(terminalSend?.flags).toEqual({
        enter: true,
        text: 'cargo test',
        json: true,
      });

      const terminalInterrupt = parseDimoCliCommand(
        'dimo terminal send --interrupt term_1 --json'
      );
      expect(terminalInterrupt?.positionalArgs).toEqual(['term_1']);
      expect(terminalInterrupt?.flags).toEqual({
        interrupt: true,
        json: true,
      });

      const browserUpload = parseDimoCliCommand(
        'dimo browser upload --ref e9 --files ./fixture.png --expect-url https://app.example.com/upload --json'
      );
      expect(browserUpload?.domain).toBe('browser');
      expect(browserUpload?.subcommand).toBe('upload');
      expect(browserUpload?.commandKey).toBe('browser upload');
      expect(browserUpload?.flags).toEqual({
        ref: 'e9',
        files: './fixture.png',
        'expect-url': 'https://app.example.com/upload',
        json: true,
      });

      const browserType = parseDimoCliCommand(
        'dimo browser type --value-stdin e5 --expect-url https://app.example.com/login --json'
      );
      expect(browserType?.commandKey).toBe('browser type');
      expect(browserType?.positionalArgs).toEqual(['e5']);
      expect(browserType?.flags).toEqual({
        'value-stdin': true,
        'expect-url': 'https://app.example.com/login',
        json: true,
      });

      const connectorList = parseDimoCliCommand('dimo connector list --json');
      expect(connectorList?.domain).toBe('connector');
      expect(connectorList?.commandKey).toBe('connector list');

      const googleMail = parseDimoCliCommand(
        'dimo google mail search --query "from:alice" --json'
      );
      expect(googleMail?.domain).toBe('google');
      expect(googleMail?.subcommand).toBe('mail');
      expect(googleMail?.commandKey).toBe('google mail');
      expect(googleMail?.positionalArgs).toEqual(['search']);
      expect(googleMail?.flags).toEqual({ query: 'from:alice', json: true });

      const slackPost = parseDimoCliCommand(
        'dimo slack post --channel C123 --text "Shipped" --json'
      );
      expect(slackPost?.domain).toBe('slack');
      expect(slackPost?.commandKey).toBe('slack post');
      expect(slackPost?.flags).toEqual({
        channel: 'C123',
        text: 'Shipped',
        json: true,
      });

      const linearCreate = parseDimoCliCommand(
        'dimo linear create --team ENG --title "Track CLI" --json'
      );
      expect(linearCreate?.domain).toBe('linear');
      expect(linearCreate?.commandKey).toBe('linear create');
      expect(linearCreate?.flags).toEqual({
        team: 'ENG',
        title: 'Track CLI',
        json: true,
      });

      const githubPrs = parseDimoCliCommand(
        'dimo github prs --repo DimoADE/Dimo --json'
      );
      expect(githubPrs?.domain).toBe('github');
      expect(githubPrs?.commandKey).toBe('github prs');
      expect(githubPrs?.flags).toEqual({ repo: 'DimoADE/Dimo', json: true });

      const pluginList = parseDimoCliCommand('dimo plugin list --json');
      expect(pluginList?.domain).toBe('plugin');
      expect(pluginList?.commandKey).toBe('plugin list');
    });

    it('parses dimo x plugin commands for both short namespaces and canonical publisher/plugin-id targets', () => {
      const shortNs = parseDimoCliCommand(
        'dimo x computer snapshot --window win_1 --max-chars 8000 --json'
      );
      expect(shortNs).not.toBeNull();
      expect(shortNs?.domain).toBe('x');
      expect(shortNs?.pluginTarget).toEqual({
        kind: 'namespace',
        raw: 'computer',
        namespace: 'computer',
      });
      expect(shortNs?.subcommand).toBe('snapshot');
      expect(shortNs?.commandKey).toBe('x computer snapshot');
      expect(shortNs?.flags).toEqual({
        window: 'win_1',
        'max-chars': '8000',
        json: true,
      });

      const canonical = parseDimoCliCommand(
        'dimo x dimo/dimo-plugin-computer-use click --window win_1 --ref e12 --json'
      );
      expect(canonical).not.toBeNull();
      expect(canonical?.domain).toBe('x');
      expect(canonical?.pluginTarget).toEqual({
        kind: 'canonical',
        raw: 'dimo/dimo-plugin-computer-use',
        publisher: 'dimo',
        pluginId: 'dimo-plugin-computer-use',
      });
      expect(canonical?.subcommand).toBe('click');
      expect(canonical?.commandKey).toBe(
        'x dimo/dimo-plugin-computer-use click'
      );
      expect(canonical?.flags).toEqual({
        window: 'win_1',
        ref: 'e12',
        json: true,
      });

      const thirdPartyWithGlobalFlags = parseDimoCliCommand(
        'dimo --env local x acme/my-tool run target-1 --value-stdin --json'
      );
      expect(thirdPartyWithGlobalFlags?.pluginTarget).toEqual({
        kind: 'canonical',
        raw: 'acme/my-tool',
        publisher: 'acme',
        pluginId: 'my-tool',
      });
      expect(thirdPartyWithGlobalFlags?.subcommand).toBe('run');
      expect(thirdPartyWithGlobalFlags?.positionalArgs).toEqual(['target-1']);
      expect(thirdPartyWithGlobalFlags?.flags).toEqual({
        env: 'local',
        'value-stdin': true,
        json: true,
      });
    });

    it('rejects non-dimo commands and unrelated dimo binaries', () => {
      expect(parseDimoCliCommand('ls -la')).toBeNull();
      expect(parseDimoCliCommand('git status')).toBeNull();
      expect(
        parseDimoCliCommand('echo "dimo worker dispatch --item itm_1"')
      ).toBeNull();
      expect(parseDimoCliCommand('dimo-mcp --stdio')).toBeNull();
      expect(parseDimoCliCommand('dimo-server --desktop')).toBeNull();
      expect(parseDimoCliCommand('dimo --help')).toBeNull();
      expect(parseDimoCliCommand('dimo unknown-domain foo')).toBeNull();
      expect(parseDimoCliCommand('dimo x')).toBeNull();
      expect(parseDimoCliCommand('dimo x computer')).toBeNull();
      expect(parseDimoCliCommand('dimo x a/b/c snapshot')).toBeNull();
      expect(parseDimoCliCommand('dimo x /bad snapshot')).toBeNull();
    });
  });

  describe('parseDimoCliEnvelope', () => {
    it('parses success and error JSON envelopes', () => {
      const ok = parseDimoCliEnvelope(
        JSON.stringify({
          ok: true,
          data: { worker_run_id: 'wrk_1', status: 'running' },
          meta: { operationId: 'op_1', hostId: 'local', durationMs: 28 },
        })
      );
      expect(ok).toEqual({
        ok: true,
        data: { worker_run_id: 'wrk_1', status: 'running' },
        meta: { operationId: 'op_1', hostId: 'local', durationMs: 28 },
      });

      const okNull = parseDimoCliEnvelope('{"ok":true,"data":null}');
      expect(okNull).toEqual({ ok: true, data: null });

      const err = parseDimoCliEnvelope(
        JSON.stringify({
          ok: false,
          error: {
            code: 'optimistic_lock_conflict',
            message: 'BotItem itm_123 is at version 4 (expected 3)',
            retryable: true,
            hint: 'Run dimo item list --json',
          },
        })
      );
      expect(err).toEqual({
        ok: false,
        error: {
          code: 'optimistic_lock_conflict',
          message: 'BotItem itm_123 is at version 4 (expected 3)',
          retryable: true,
          hint: 'Run dimo item list --json',
        },
      });
    });

    it('unwraps shell execution JSON wrappers and ignores leading/trailing noise', () => {
      const wrapped = parseDimoCliEnvelope(
        JSON.stringify({
          stdout: '{"ok":true,"data":{"task_id":"task_9","status":"running"}}',
          stderr: '',
          exit_code: 0,
        })
      );
      expect(wrapped).toEqual({
        ok: true,
        data: { task_id: 'task_9', status: 'running' },
      });

      const noisy = parseDimoCliEnvelope(
        '\u001b[2m[dimo] connecting via named pipe\u001b[0m\n{"ok":false,"error":{"code":"forbidden","message":"Worker cannot dispatch"}}\nCommand exited with code 3'
      );
      expect(noisy).toEqual({
        ok: false,
        error: {
          code: 'forbidden',
          message: 'Worker cannot dispatch',
        },
      });
    });

    it('returns null for non-envelope payloads or malformed JSON', () => {
      expect(parseDimoCliEnvelope(null)).toBeNull();
      expect(parseDimoCliEnvelope('')).toBeNull();
      expect(parseDimoCliEnvelope('plain terminal output')).toBeNull();
      expect(parseDimoCliEnvelope('{"status":"running"}')).toBeNull();
      expect(parseDimoCliEnvelope('{"ok":true}')).toBeNull();
      expect(
        parseDimoCliEnvelope('{"ok":false,"error":{"code":"only_code"}}')
      ).toBeNull();
    });
  });

  describe('extractDimoCliToolCall and synthetic delegation mapping', () => {
    it('extracts dimo CLI calls across shell tool naming conventions', () => {
      expect(
        extractDimoCliToolCall(
          use('Bash', { command: 'dimo browser tabs --json' })
        )?.commandKey
      ).toBe('browser tabs');

      expect(
        extractDimoCliToolCall(
          use('run_command', {
            CommandLine: 'dimo worker inspect wrk_12 --json',
          })
        )?.commandKey
      ).toBe('worker inspect');

      expect(
        extractDimoCliToolCall(
          use('command_execution', {
            command: [
              '/bin/bash',
              '-lc',
              'dimo task delegate --agent codex --prompt "Check tests" --json',
            ],
          })
        )?.commandKey
      ).toBe('task delegate');

      expect(
        extractDimoCliToolCall(
          use('call_AbCd1234', {
            cmd: 'dimo session launch --agent claude_code --prompt "Audit"',
          })
        )?.commandKey
      ).toBe('session launch');

      // Non-shell tools must not match
      expect(
        extractDimoCliToolCall(
          use('read_file', { command: 'dimo worker dispatch --item 1' })
        )
      ).toBeNull();
    });

    it('maps CLI delegation & lifecycle commands into subagentCardModel seamlessly', () => {
      const delegateCall = use('Bash', {
        command:
          'dimo task delegate --agent codex --model gpt-5.4 --prompt "Review migration" --project proj_1 --json',
      });
      expect(mapDimoCliToSyntheticDelegation(delegateCall)).toEqual({
        name: 'delegate_task',
        input: {
          target: { agent_id: 'codex', model: 'gpt-5.4' },
          agent_id: 'codex',
          agent_type: 'codex',
          model: 'gpt-5.4',
          task: 'Review migration',
          prompt: 'Review migration',
          project_id: 'proj_1',
        },
      });
      expect(peelHostDelegationCall(delegateCall).name).toBe('delegate_task');
      expect(isHostDelegationTool(delegateCall)).toBe(true);
      expect(isNativeSubagentTool(delegateCall)).toBe(false);
      expect(isHostDelegationLifecycleTool(delegateCall)).toBe(false);

      const workerDispatch = use('execute_command', {
        command:
          '"C:\\Program Files\\Dimo\\bin\\dimo.exe" worker dispatch --item itm_5 --agent claude_code --prompt "Write tests" --role qa --json',
      });
      expect(mapDimoCliToSyntheticDelegation(workerDispatch)).toEqual({
        name: 'worker_dispatch',
        input: {
          target: { agent_id: 'claude_code' },
          agent_id: 'claude_code',
          agent_type: 'claude_code',
          task: 'Write tests',
          prompt: 'Write tests',
          item_id: 'itm_5',
          role: 'qa',
        },
      });
      expect(isHostDelegationTool(workerDispatch)).toBe(true);
      expect(isNativeSubagentTool(workerDispatch)).toBe(false);

      const sessionLaunch = use('shell', {
        command:
          'dimo session launch --agent codex --prompt "Explore module" --worktree new --json',
      });
      expect(mapDimoCliToSyntheticDelegation(sessionLaunch)?.name).toBe(
        'delegate_task'
      );
      expect(isHostDelegationTool(sessionLaunch)).toBe(true);

      const worktreeCreateDelegation = use('Bash', {
        command:
          'dimo worktree create --project proj_1 --branch feat/auth --base-ref main --agent codex --prompt "Implement auth" --json',
      });
      expect(mapDimoCliToSyntheticDelegation(worktreeCreateDelegation)).toEqual(
        {
          name: 'delegate_task',
          input: {
            target: { agent_id: 'codex' },
            agent_id: 'codex',
            agent_type: 'codex',
            task: 'Implement auth',
            prompt: 'Implement auth',
            project_id: 'proj_1',
            branch: 'feat/auth',
            base_ref: 'main',
          },
        }
      );
      expect(isHostDelegationTool(worktreeCreateDelegation)).toBe(true);

      const plainWorktreeCreate = use('Bash', {
        command:
          'dimo worktree create --project proj_1 --branch feat/auth --json',
      });
      expect(mapDimoCliToSyntheticDelegation(plainWorktreeCreate)).toBeNull();
      expect(isHostDelegationTool(plainWorktreeCreate)).toBe(false);

      const taskStatus = use('Bash', {
        command: 'dimo task status run_42 --wait --json',
      });
      expect(mapDimoCliToSyntheticDelegation(taskStatus)).toEqual({
        name: 'task_status',
        input: {
          task_id: 'run_42',
          run_id: 'run_42',
          wait: true,
        },
      });
      expect(hostDelegationLifecycleKind(taskStatus)).toBe('status');
      expect(isHostDelegationLifecycleTool(taskStatus)).toBe(true);
      expect(collectBindingIds(taskStatus, null)).toContain('run_42');

      const workerInspect = use('Bash', {
        command: 'dimo worker inspect wrk_77 --json',
      });
      expect(mapDimoCliToSyntheticDelegation(workerInspect)).toEqual({
        name: 'task_status',
        input: {
          task_id: 'wrk_77',
          run_id: 'wrk_77',
          worker_run_id: 'wrk_77',
        },
      });
      expect(hostDelegationLifecycleKind(workerInspect)).toBe('status');

      const taskCancel = use('Bash', {
        command: 'dimo task cancel run_42 --reason "superseded" --json',
      });
      expect(mapDimoCliToSyntheticDelegation(taskCancel)).toEqual({
        name: 'task_cancel',
        input: {
          task_id: 'run_42',
          run_id: 'run_42',
          reason: 'superseded',
        },
      });
      expect(hostDelegationLifecycleKind(taskCancel)).toBe('cancel');

      const workerCancel = use('Bash', {
        command: 'dimo worker cancel wrk_77 --reason "no longer needed"',
      });
      expect(mapDimoCliToSyntheticDelegation(workerCancel)).toEqual({
        name: 'task_cancel',
        input: {
          task_id: 'wrk_77',
          run_id: 'wrk_77',
          worker_run_id: 'wrk_77',
          reason: 'no longer needed',
        },
      });
      expect(hostDelegationLifecycleKind(workerCancel)).toBe('cancel');

      // Non-delegation dimo CLI calls do not map to delegation cards
      const browserCall = use('Bash', {
        command: 'dimo browser snapshot --json',
      });
      expect(mapDimoCliToSyntheticDelegation(browserCall)).toBeNull();
      expect(isHostDelegationTool(browserCall)).toBe(false);
      expect(isHostDelegationLifecycleTool(browserCall)).toBe(false);

      // Plain shell calls remain unaffected
      const plainBash = use('Bash', { command: 'pnpm test' });
      expect(mapDimoCliToSyntheticDelegation(plainBash)).toBeNull();
      expect(peelHostDelegationCall(plainBash).name).toBe('Bash');
    });
  });
});
