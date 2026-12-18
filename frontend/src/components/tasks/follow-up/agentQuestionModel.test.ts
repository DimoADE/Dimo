import { describe, expect, it } from 'vitest';
import type { ConversationQuestionRequest } from 'shared/types';
import type { ToolUseBlock } from '@/components/NormalizedConversation/messageTurnBlocks';
import {
  answerStateFromResponse,
  answerStateFromToolResult,
  displayAnswerLabels,
  firstQuestionTitle,
  isAskQuestionTool,
  mergeQuestionRequestWithToolUse,
  questionRequestFromToolUse,
  questionTabsFromRequest,
  responseContent,
} from './agentQuestionModel';

function grokRequest(): ConversationQuestionRequest {
  return {
    question_id: 'q-1',
    prompt: 'Pick a tracker\nAdd a note\nChoose a host',
    options: [],
    schema: {
      type: 'object',
      'x-dimo-questions': [
        {
          id: 'tracker',
          header: 'Tracker',
          question: 'Pick a tracker',
          options: [
            {
              label: 'Local markdown (推荐)',
              description: 'Write issues locally.',
            },
            { label: 'GitHub Issues', description: 'Needs origin.' },
          ],
        },
        {
          id: 'note',
          header: 'Note',
          question: 'Add a note',
          options: [{ label: 'No note', description: 'Skip.' }],
        },
        {
          id: 'host',
          header: 'Host',
          question: 'Choose a host',
          options: [
            { label: 'GitHub', description: '' },
            { label: 'GitLab', description: '' },
          ],
        },
      ],
    },
  };
}

function claudeCustomField(multiSelect = false) {
  return {
    type: 'string',
    title: 'Other',
    description: multiSelect
      ? 'Type your own answer to add to your selection above (optional).'
      : 'Type your own answer, or add a note to the option you chose above (optional).',
  };
}

function claudeSingleQuestion(): ConversationQuestionRequest {
  return {
    question_id: 'claude-1',
    prompt: 'Which approach should I take?',
    options: [],
    schema: {
      type: 'object',
      properties: {
        question_0: {
          type: 'string',
          title: 'Approach',
          oneOf: [
            { const: 'Incremental', title: 'Incremental' },
            { const: 'Rewrite', title: 'Rewrite' },
          ],
        },
        question_0_custom: claudeCustomField(),
      },
    },
  };
}

function claudeTwoQuestions(): ConversationQuestionRequest {
  return {
    question_id: 'claude-2',
    prompt: 'Please answer the following questions.',
    options: [],
    schema: {
      type: 'object',
      properties: {
        question_0: {
          type: 'string',
          title: 'Approach',
          description: 'Which approach should I take?',
          oneOf: [{ const: 'Incremental', title: 'Incremental' }],
        },
        question_0_custom: claudeCustomField(),
        question_1: {
          type: 'array',
          title: 'Checks',
          description: 'Which checks should run?',
          items: {
            anyOf: [
              { const: 'Lint', title: 'Lint' },
              { const: 'Tests', title: 'Tests' },
            ],
          },
        },
        question_1_custom: claudeCustomField(true),
      },
    },
  };
}

describe('agentQuestionModel', () => {
  it('recognizes Grok ask_user_question tool calls by title or vendor meta', () => {
    const use: ToolUseBlock = {
      type: 'tool_use',
      tool_use_id: 'call-ask-0',
      tool_name: 'ask_user_question',
      kind: 'ask_user',
      input_preview: '{"questions":[{"question":"Pick a tracker"}]}',
      meta: { 'x.ai/tool': { name: 'ask_user_question', kind: 'ask_user' } },
    };
    expect(isAskQuestionTool(use)).toBe(true);
    expect(
      isAskQuestionTool({
        ...use,
        tool_name: 'call_abc123',
        kind: null,
      })
    ).toBe(true);
  });

  it('does not misclassify agy-ask commands, Claude non-question tools, or standard tool kinds as user questions', () => {
    expect(
      isAskQuestionTool({
        type: 'tool_use',
        tool_use_id: 'toolu_bash_1',
        tool_name: '用 agy-ask 让 Gemini 4 Carbon 审查 PRD',
        kind: 'execute',
        input_preview: '{"command":"agy-ask --prompt review"}',
        meta: { claudeCode: { toolName: 'Bash' } },
      })
    ).toBe(false);
    expect(
      isAskQuestionTool({
        type: 'tool_use',
        tool_use_id: 'toolu_skill_1',
        tool_name: 'agy-ask',
        kind: 'other',
        input_preview: '{"skill":"agy-ask"}',
        meta: { claudeCode: { toolName: 'Skill' } },
      })
    ).toBe(false);
    expect(
      isAskQuestionTool({
        type: 'tool_use',
        tool_use_id: 'toolu_read_1',
        tool_name: 'Read frontend/src/components/AskQuestionToolCard.tsx',
        kind: 'read',
        input_preview: '{"file_path":"AskQuestionToolCard.tsx"}',
        meta: { claudeCode: { toolName: 'Read' } },
      })
    ).toBe(false);
    expect(
      isAskQuestionTool({
        type: 'tool_use',
        tool_use_id: 'toolu_grep_1',
        tool_name: 'Grep ask_user_question',
        kind: 'search',
        input_preview: '{"pattern":"ask_user_question"}',
        meta: null,
      })
    ).toBe(false);
    expect(
      isAskQuestionTool({
        type: 'tool_use',
        tool_use_id: 'toolu_agy_no_meta',
        tool_name: 'agy-ask',
        kind: 'other',
        input_preview: '{}',
        meta: null,
      })
    ).toBe(false);
    expect(
      isAskQuestionTool({
        type: 'tool_use',
        tool_use_id: 'toolu_claude_ask',
        tool_name: 'AskUserQuestion',
        kind: 'other',
        input_preview: '{}',
        meta: { claudeCode: { toolName: 'AskUserQuestion' } },
      })
    ).toBe(true);
    expect(
      isAskQuestionTool({
        type: 'tool_use',
        tool_use_id: 'toolu_claude_mcp_ask',
        tool_name: 'mcp__Dimo-superagent-mcp__ask_user_question',
        kind: 'other',
        input_preview: '{}',
        meta: {
          claudeCode: {
            toolName: 'mcp__Dimo-superagent-mcp__ask_user_question',
          },
        },
      })
    ).toBe(true);
  });

  it('builds question tabs and titles from Grok tool input', () => {
    const request = questionRequestFromToolUse({
      type: 'tool_use',
      tool_use_id: 'call-ask-0',
      tool_name: 'ask_user_question',
      kind: 'ask_user',
      input_preview: JSON.stringify({
        questions: grokRequest().schema
          ? (
              grokRequest().schema as {
                'x-dimo-questions': Array<Record<string, unknown>>;
              }
            )['x-dimo-questions']
          : [],
      }),
      meta: null,
    });
    const questions = questionTabsFromRequest(request);
    expect(firstQuestionTitle(questions)).toBe('Pick a tracker');
    expect(questions).toHaveLength(3);
    expect(questions[0]?.choices[0]?.recommended).toBe(true);
  });

  it('maps mixed choice, custom, and later-choice answers onto every question', () => {
    const questions = questionTabsFromRequest(grokRequest());
    const state = answerStateFromResponse(questions, {
      answer: 'Local markdown (Recommended)',
      content: {
        answers: [
          { questionId: 'tracker', labels: ['Local markdown (推荐)'] },
          { questionId: 'note', labels: ['Keep tests at the public UI seam.'] },
          { questionId: 'host', labels: ['GitLab'] },
        ],
      },
    });

    expect(state).not.toBeNull();
    expect(state?.tracker).toEqual({
      selected: ['Local markdown (推荐)'],
      customActive: false,
      customText: '',
    });
    expect(state?.note).toEqual({
      selected: [],
      customActive: true,
      customText: 'Keep tests at the public UI seam.',
    });
    expect(state?.host).toEqual({
      selected: ['GitLab'],
      customActive: false,
      customText: '',
    });
  });

  it('reads Grok tool-result answer maps and ignores cancelled outcomes', () => {
    const questions = questionTabsFromRequest(grokRequest());
    expect(
      answerStateFromToolResult(questions, {
        type: 'tool_result',
        tool_use_id: 'call-ask-0',
        output_preview: JSON.stringify({
          outcome: 'accepted',
          answers: {
            tracker: ['Local markdown (推荐)'],
            note: ['typed note'],
          },
        }),
        is_error: false,
        agent_stats: null,
      })?.note
    ).toEqual({
      selected: [],
      customActive: true,
      customText: 'typed note',
    });
    expect(
      answerStateFromToolResult(questions, {
        type: 'tool_result',
        tool_use_id: 'call-ask-0',
        output_preview: JSON.stringify({ outcome: 'cancelled' }),
        is_error: false,
        agent_stats: null,
      })
    ).toBeNull();
  });

  it('folds the Claude custom-answer companion into its select question', () => {
    const questions = questionTabsFromRequest(claudeSingleQuestion());
    expect(questions).toHaveLength(1);
    expect(questions[0]?.id).toBe('question_0');
    expect(questions[0]?.customFieldName).toBe('question_0_custom');

    const pair = questionTabsFromRequest(claudeTwoQuestions());
    expect(pair.map((question) => question.id)).toEqual([
      'question_0',
      'question_1',
    ]);
    expect(pair.map((question) => question.customFieldName)).toEqual([
      'question_0_custom',
      'question_1_custom',
    ]);
  });

  it('keeps a free-text field that is not the companion of a select', () => {
    const request = claudeSingleQuestion();
    const schema = request.schema as {
      properties: Record<string, unknown>;
      required?: string[];
    };
    schema.properties.notes_custom = { type: 'string', title: 'Notes' };
    schema.required = ['question_0_custom'];

    expect(
      questionTabsFromRequest(request).map((question) => question.id)
    ).toEqual(['question_0', 'question_0_custom', 'notes_custom']);
  });

  it('asks the message as the question when a single field has no description', () => {
    const [question] = questionTabsFromRequest(claudeSingleQuestion());
    expect(question?.question).toBe('Which approach should I take?');
    expect(question?.header).toBe('Approach');

    const [first] = questionTabsFromRequest(claudeTwoQuestions());
    expect(first?.question).toBe('Which approach should I take?');
  });

  it('writes typed text to the companion field and keeps picks on the main field', () => {
    const request = claudeTwoQuestions();
    const questions = questionTabsFromRequest(request);
    expect(
      responseContent(request, questions, {
        question_0: { selected: [], customActive: true, customText: ' Mixed ' },
        question_1: {
          selected: ['Lint'],
          customActive: true,
          customText: 'Typecheck',
        },
      })
    ).toEqual({
      question_0_custom: 'Mixed',
      question_1: ['Lint'],
      question_1_custom: 'Typecheck',
    });
    expect(
      responseContent(request, questions, {
        question_0: {
          selected: ['Incremental'],
          customActive: false,
          customText: '',
        },
        question_1: {
          selected: ['Tests'],
          customActive: false,
          customText: '',
        },
      })
    ).toEqual({ question_0: 'Incremental', question_1: ['Tests'] });
  });

  it('restores the companion text as the custom answer when recalling a response', () => {
    const request = claudeSingleQuestion();
    const questions = questionTabsFromRequest(request);
    expect(
      answerStateFromResponse(questions, {
        answer: 'Mixed',
        content: { question_0_custom: 'Mixed' },
      })?.question_0
    ).toEqual({ selected: [], customActive: true, customText: 'Mixed' });
  });

  it('unwraps MCP arguments and avoids using raw tool names as question titles', () => {
    const wrapped = questionRequestFromToolUse({
      type: 'tool_use',
      tool_use_id: 'call-mcp-1',
      tool_name: 'dimo-delegation-mcp__ask_user_question',
      kind: 'other',
      input_preview: JSON.stringify({
        server: 'dimo-delegation-mcp',
        tool: 'ask_user_question',
        arguments: {
          questions: [
            {
              id: 'q1',
              question: '接下来先做哪件事？',
              options: [{ label: '拆解第一步', description: '' }],
            },
          ],
        },
      }),
      meta: null,
    });
    const wrappedTabs = questionTabsFromRequest(wrapped);
    expect(firstQuestionTitle(wrappedTabs)).toBe('接下来先做哪件事？');
    expect(wrappedTabs[0]?.choices[0]?.label).toBe('拆解第一步');

    const empty = questionRequestFromToolUse({
      type: 'tool_use',
      tool_use_id: 'call-mcp-2',
      tool_name: 'dimo-delegation-mcp__ask_user_question',
      kind: 'other',
      input_preview: '{}',
      meta: null,
    });
    const emptyTabs = questionTabsFromRequest(empty);
    expect(emptyTabs).toEqual([]);
    expect(firstQuestionTitle(emptyTabs)).toBe('');
  });

  it('preserves fieldName, customFieldName, and option values for collaboration ask cards converted from Claude Code schemas', () => {
    const request: ConversationQuestionRequest = {
      question_id: 'collab-claude-1',
      prompt: '需要你回答 2 个问题',
      options: [],
      schema: {
        type: 'object',
        'x-dimo-questions': [
          {
            id: 'auth',
            fieldName: 'auth',
            customFieldName: 'auth_custom',
            header: '服务器登录',
            question: '如何连接服务器？',
            multiSelect: false,
            options: [
              {
                value: 'ssh_key',
                label: '我生成专用密钥，你贴一条命令装上（推荐）',
                description: '全程免密自动化部署。',
              },
              {
                value: 'password',
                label: '直接把 root 密码给我',
                description: '密码会进入会话上下文。',
              },
            ],
          },
          {
            id: 'checks',
            fieldName: 'checks',
            customFieldName: 'checks_custom',
            header: '验证项',
            question: '需要执行哪些验证？',
            multiSelect: true,
            options: [
              { value: 'lint', label: 'Lint', description: '' },
              { value: 'test', label: 'Tests', description: '' },
            ],
          },
        ],
      },
    };

    const tabs = questionTabsFromRequest(request);
    expect(tabs).toHaveLength(2);
    expect(tabs[0]?.choices).toHaveLength(2);
    expect(tabs[0]?.choices[0]?.value).toBe('ssh_key');
    expect(tabs[0]?.choices[0]?.recommended).toBe(true);
    expect(tabs[0]?.customFieldName).toBe('auth_custom');

    const content = responseContent(request, tabs, {
      auth: { selected: ['ssh_key'], customActive: false, customText: '' },
      checks: {
        selected: ['lint'],
        customActive: true,
        customText: 'e2e',
      },
    });
    expect(content).toEqual({
      answers: [
        {
          questionId: 'auth',
          labels: ['我生成专用密钥，你贴一条命令装上 (Recommended)'],
          selected: ['ssh_key'],
          multiSelect: false,
          customFieldName: 'auth_custom',
        },
        {
          questionId: 'checks',
          labels: ['Lint', 'e2e'],
          selected: ['lint'],
          multiSelect: true,
          customFieldName: 'checks_custom',
          customText: 'e2e',
        },
      ],
    });
  });

  it('restores deepseek-acp multi-question order and full question prompts from ask_user_question tool use', () => {
    const request: ConversationQuestionRequest = {
      question_id: 'elicitation-1',
      prompt: '需要你回答 2 个问题',
      options: [],
      schema: {
        type: 'object',
        properties: {
          create: {
            type: 'string',
            title: '建群与分组',
            oneOf: [{ const: '报错', title: '报错', description: '无响应' }],
          },
          supervisor: {
            type: 'string',
            title: '主管表现',
            oneOf: [{ const: '消失', title: '消失', description: '不见了' }],
          },
        },
        required: ['supervisor', 'create'],
      },
    };
    const use: ToolUseBlock = {
      type: 'tool_use',
      tool_use_id: 'call_00_1',
      tool_name: 'ask_user_question',
      input_preview: JSON.stringify({
        questions: [
          {
            id: 'supervisor',
            header: '主管表现',
            question: '「主管 Bot 不见了」具体是哪种表现？',
            multi_select: false,
            options: [{ label: '消失', description: '不见了' }],
          },
          {
            id: 'create',
            header: '建群与分组',
            question: '「没法建群和建分组」时界面发生了什么？',
            multi_select: false,
            options: [{ label: '报错', description: '无响应' }],
          },
        ],
      }),
    };

    const merged = mergeQuestionRequestWithToolUse(request, use);
    const tabs = questionTabsFromRequest(merged);
    expect(tabs.map((tab) => tab.id)).toEqual(['supervisor', 'create']);
    expect(tabs.map((tab) => tab.header)).toEqual(['主管表现', '建群与分组']);
    expect(tabs.map((tab) => tab.question)).toEqual([
      '「主管 Bot 不见了」具体是哪种表现？',
      '「没法建群和建分组」时界面发生了什么？',
    ]);
  });

  it('preserves recommended badges when mergeQuestionRequestWithToolUse fills choices or enriches plain options', () => {
    const schemaRequest: ConversationQuestionRequest = {
      question_id: 'elicitation-rec',
      prompt: 'Choose DB',
      options: [],
      schema: {
        type: 'object',
        properties: {
          db: { type: 'string', title: 'Database' },
        },
      },
    };
    const use: ToolUseBlock = {
      type: 'tool_use',
      tool_use_id: 'call-rec-1',
      tool_name: 'ask_user_question',
      input_preview: JSON.stringify({
        questions: [
          {
            id: 'db',
            header: 'Database',
            question: 'Which database?',
            options: [
              { label: '(Recommended) Postgres', description: 'Primary store' },
              { label: 'SQLite', description: 'Embedded' },
            ],
          },
        ],
      }),
    };

    const mergedSchema = mergeQuestionRequestWithToolUse(schemaRequest, use);
    const schemaTabs = questionTabsFromRequest(mergedSchema);
    expect(schemaTabs[0]?.choices[0]).toMatchObject({
      label: 'Postgres',
      recommended: true,
    });

    const plainRequest: ConversationQuestionRequest = {
      question_id: 'elicitation-plain',
      prompt: 'Which database?',
      options: ['(Recommended) Postgres', 'SQLite'],
      schema: null,
    };
    const mergedPlain = mergeQuestionRequestWithToolUse(plainRequest, use);
    const plainTabs = questionTabsFromRequest(mergedPlain);
    expect(plainTabs[0]?.choices[0]).toMatchObject({
      label: 'Postgres',
      description: 'Primary store',
      recommended: true,
    });
  });

  it('supports Antigravity interaction options with ids and recalls boolean/number and customFieldName answers', () => {
    const interactionRequest: ConversationQuestionRequest = {
      question_id: 'interaction_1',
      prompt: '选择风格',
      options: [],
      schema: {
        type: 'object',
        'x-dimo-questions': [
          {
            id: 'interaction_1',
            question: '选择风格',
            options: [
              {
                id: 'opt-dark',
                label: '(Recommended) 极夜风',
                description: '',
              },
              { id: 'opt-light', label: '浅色风', description: '' },
            ],
          },
        ],
      },
    };
    const interactionTabs = questionTabsFromRequest(interactionRequest);
    expect(interactionTabs[0]?.choices[0]).toMatchObject({
      value: 'opt-dark',
      label: '极夜风',
      recommended: true,
    });
    expect(
      responseContent(interactionRequest, interactionTabs, {
        interaction_1: {
          selected: ['opt-dark'],
          customActive: false,
          customText: '',
        },
      })
    ).toEqual({
      answers: [
        {
          questionId: 'interaction_1',
          labels: ['极夜风 (Recommended)'],
        },
      ],
    });

    const typedRequest: ConversationQuestionRequest = {
      question_id: 'acp-typed-1',
      prompt: 'Configure limits',
      options: [],
      schema: {
        type: 'object',
        properties: {
          confirm: { type: 'boolean', title: 'Confirm' },
          retries: { type: 'integer', title: 'Retries' },
        },
      },
    };
    const typedTabs = questionTabsFromRequest(typedRequest);
    expect(
      answerStateFromResponse(typedTabs, {
        answer: '',
        content: { confirm: true, retries: 3 },
      })
    ).toEqual({
      confirm: { selected: [true], customActive: false, customText: '' },
      retries: { selected: [], customActive: true, customText: '3' },
    });
    expect(
      responseContent(typedRequest, typedTabs, {
        confirm: { selected: [true], customActive: false, customText: '' },
        retries: { selected: [], customActive: true, customText: 'not-a-num' },
      })
    ).toEqual({
      confirm: true,
      retries: 'not-a-num',
    });
  });

  it('defaults allowCustom to true and parses allowCustom/allow_custom/x-dimo-allow-custom false', () => {
    const defaultTabs = questionTabsFromRequest(grokRequest());
    expect(defaultTabs.every((tab) => tab.allowCustom)).toBe(true);

    const claudeTabs = questionTabsFromRequest(claudeSingleQuestion());
    expect(claudeTabs[0]?.allowCustom).toBe(true);

    const fallbackTabs = questionTabsFromRequest({
      question_id: 'fallback-1',
      prompt: 'Pick one',
      options: ['A', 'B'],
      schema: null,
    });
    expect(fallbackTabs[0]?.allowCustom).toBe(true);

    const restrictedDimo: ConversationQuestionRequest = {
      question_id: 'interaction_allow_custom',
      prompt: 'Choose style',
      options: [],
      schema: {
        type: 'object',
        'x-dimo-questions': [
          {
            id: 'q-camel',
            question: 'Choose style',
            allowCustom: false,
            options: [
              { id: '1', label: 'Dark' },
              { id: '2', label: 'Light' },
            ],
          },
          {
            id: 'q-snake',
            question: 'Choose layout',
            allow_custom: false,
            options: [{ id: '1', label: 'Compact' }],
          },
        ],
      },
    };
    const restrictedTabs = questionTabsFromRequest(restrictedDimo);
    expect(restrictedTabs.map((tab) => tab.allowCustom)).toEqual([
      false,
      false,
    ]);

    const restrictedSchema: ConversationQuestionRequest = {
      question_id: 'schema-no-custom',
      prompt: 'Pick one',
      options: [],
      schema: {
        type: 'object',
        properties: {
          mode: {
            type: 'string',
            title: 'Mode',
            'x-dimo-allow-custom': false,
            oneOf: [
              { const: 'fast', title: 'Fast' },
              { const: 'safe', title: 'Safe' },
            ],
          },
        },
      },
    };
    const schemaTabs = questionTabsFromRequest(restrictedSchema);
    expect(schemaTabs[0]?.allowCustom).toBe(false);
    expect(
      responseContent(restrictedSchema, schemaTabs, {
        mode: { selected: ['fast'], customActive: true, customText: 'ignored' },
      })
    ).toEqual({ mode: 'fast' });

    expect(
      responseContent(restrictedDimo, restrictedTabs, {
        'q-camel': {
          selected: ['1'],
          customActive: true,
          customText: 'should not be sent',
        },
        'q-snake': {
          selected: [],
          customActive: true,
          customText: 'also ignored',
        },
      })
    ).toEqual({
      answers: [
        { questionId: 'q-camel', labels: ['Dark'] },
        { questionId: 'q-snake', labels: [] },
      ],
    });
  });

  it('preserves allowCustom false across mergeQuestionRequestWithToolUse', () => {
    const request: ConversationQuestionRequest = {
      question_id: 'interaction_merge',
      prompt: 'Choose visual style',
      options: [],
      schema: {
        type: 'object',
        'x-dimo-questions': [
          {
            id: 'interaction_merge',
            question: 'Choose visual style',
            allowCustom: false,
            options: [],
          },
        ],
      },
    };
    const use: ToolUseBlock = {
      type: 'tool_use',
      tool_use_id: 'interaction_merge',
      tool_name: 'ask_question',
      input_preview: JSON.stringify({
        questions: [
          {
            id: 'interaction_merge',
            question: 'Choose visual style',
            options: [{ id: '1', label: 'Dark' }],
          },
        ],
      }),
    };

    const merged = mergeQuestionRequestWithToolUse(request, use);
    const tabs = questionTabsFromRequest(merged);
    expect(tabs[0]?.allowCustom).toBe(false);
    expect(tabs[0]?.choices[0]?.label).toBe('Dark');
  });

  it('folds Antigravity _other companions, recognizes Run ask_question, and encodes single/multi/custom answers', () => {
    expect(
      isAskQuestionTool({
        type: 'tool_use',
        tool_use_id: 'call_agy_1',
        tool_name: 'Run ask_question',
        kind: 'other',
        input_preview: '{}',
      })
    ).toBe(true);

    const request: ConversationQuestionRequest = {
      question_id: 'agy-elicit-1',
      prompt: 'The agent has 2 questions.',
      options: [],
      schema: {
        type: 'object',
        required: ['q1', 'q2'],
        properties: {
          q1: {
            type: 'string',
            title: 'Color?',
            description: 'Color?',
            oneOf: [
              { const: '1', title: 'Red' },
              { const: '2', title: 'Blue' },
            ],
          },
          q1_other: {
            type: 'string',
            title: 'Other',
            description: 'Optional free-form answer to: Color?',
          },
          q2: {
            type: 'array',
            title: 'Fruits?',
            description: 'Fruits?',
            items: {
              anyOf: [
                { const: '1', title: 'Apple' },
                { const: '2', title: 'Pear' },
              ],
            },
          },
          q2_other: {
            type: 'string',
            title: 'Other',
            description: 'Optional free-form answer to: Fruits?',
          },
        },
      },
    };

    const tabs = questionTabsFromRequest(request);
    expect(tabs).toHaveLength(2);
    expect(tabs[0]).toMatchObject({
      id: 'q1',
      fieldName: 'q1',
      customFieldName: 'q1_other',
      question: 'Color?',
      multiSelect: false,
    });
    expect(tabs[1]).toMatchObject({
      id: 'q2',
      fieldName: 'q2',
      customFieldName: 'q2_other',
      question: 'Fruits?',
      multiSelect: true,
    });

    const content = responseContent(request, tabs, {
      q1: { selected: [], customActive: true, customText: 'Green' },
      q2: { selected: ['1', '2'], customActive: false, customText: '' },
    });
    expect(content).toEqual({
      q1_other: 'Green',
      q2: ['1', '2'],
    });

    const restored = answerStateFromResponse(tabs, {
      answer: 'Green · Apple, Pear',
      content,
    });
    expect(restored).not.toBeNull();
    expect(displayAnswerLabels(tabs[0]!, restored?.q1)).toEqual(['Green']);
    expect(displayAnswerLabels(tabs[1]!, restored?.q2)).toEqual([
      'Apple',
      'Pear',
    ]);
  });
});
