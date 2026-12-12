import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { ConversationQuestionRequest } from 'shared/types';
import { AgentQuestionCard } from './AgentQuestionCard';

function delegatedQuestion(): ConversationQuestionRequest {
  return {
    question_id: 'question-set-1',
    prompt: 'Choose how to continue\nAdd any constraints',
    options: [],
    asked_at: '2026-08-08T10:05:00+08:00',
    schema: {
      type: 'object',
      'x-dimo-questions': [
        {
          id: 'approach',
          header: 'Approach',
          question: 'Choose how to continue',
          multiSelect: false,
          options: [
            {
              label: 'Focused patch (Recommended)',
              description: 'Change only the affected surface.',
            },
            {
              label: 'Broad refactor',
              description: 'Rework the surrounding architecture too.',
            },
          ],
        },
        {
          id: 'constraints',
          header: 'Constraints',
          question: 'Add any constraints',
          multiSelect: false,
          options: [
            {
              label: 'No extra constraints',
              description: 'Use the project defaults.',
            },
            {
              label: 'Keep the current API',
              description: 'Do not change the public boundary.',
            },
          ],
        },
      ],
    },
  };
}

describe('AgentQuestionCard', () => {
  it('starts expanded above the composer with the recommended option selected and rolling step counter', () => {
    render(
      <AgentQuestionCard request={delegatedQuestion()} onRespond={vi.fn()} />
    );

    const card = screen.getByRole('group', { name: '智能体提问' });
    expect(card).toHaveAttribute('data-expanded', 'true');
    const pos = screen.getByTestId('agent-question-position');
    expect(pos).toHaveTextContent('1 / 2');
    expect(pos).toHaveAttribute('aria-label', '1 / 2');
    expect(pos).toHaveClass('tabular-nums');
    expect(screen.getByText('推荐')).toBeInTheDocument();
    expect(screen.getByRole('radio', { name: /Focused patch/ })).toBeChecked();
    expect(screen.getByRole('button', { name: '上一个' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '下一个' })).toBeEnabled();
    expect(screen.getByRole('button', { name: '跳过' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '继续' })).toBeEnabled();
  });

  it('supports manual step navigation and submits option plus inline free-text answers', () => {
    const onRespond = vi.fn();
    render(
      <AgentQuestionCard request={delegatedQuestion()} onRespond={onRespond} />
    );

    fireEvent.click(screen.getByRole('radio', { name: /Broad refactor/ }));
    expect(screen.getByTestId('agent-question-position')).toHaveTextContent(
      '1 / 2'
    );
    fireEvent.click(screen.getByRole('radio', { name: /Focused patch/ }));
    fireEvent.click(screen.getByRole('button', { name: '继续' }));
    expect(screen.getByTestId('agent-question-position')).toHaveTextContent(
      '2 / 2'
    );
    expect(screen.getByText('Add any constraints')).toBeInTheDocument();

    fireEvent.change(screen.getByRole('textbox', { name: '输入回答' }), {
      target: { value: 'Keep tests at the public UI seam.' },
    });
    fireEvent.click(screen.getByRole('button', { name: '提交回答' }));

    expect(onRespond).toHaveBeenCalledWith('question-set-1', {
      action: 'accept',
      content: {
        answers: [
          {
            questionId: 'approach',
            labels: ['Focused patch (Recommended)'],
          },
          {
            questionId: 'constraints',
            labels: ['Keep tests at the public UI seam.'],
          },
        ],
      },
    });
    expect(screen.getByRole('button', { name: '上一个' })).toBeEnabled();
    expect(screen.getByRole('button', { name: '下一个' })).toBeDisabled();
  });

  it('auto-advances single-choice questions after 480ms and waits for multi-select questions', async () => {
    vi.useFakeTimers();
    const onRespond = vi.fn();
    const multiRequest: ConversationQuestionRequest = {
      question_id: 'multi-auto',
      prompt: 'Pick one then pick many',
      options: [],
      schema: {
        type: 'object',
        'x-dimo-questions': [
          {
            id: 'q1',
            header: 'Flavors',
            question: 'How many flavors?',
            multiSelect: false,
            options: [{ label: 'Three' }, { label: 'Five' }],
          },
          {
            id: 'q2',
            header: 'Mix-ins',
            question: 'Which mix-ins?',
            multiSelect: true,
            options: [{ label: 'Chocolate chips' }, { label: 'Sprinkles' }],
          },
        ],
      },
    };

    try {
      render(
        <AgentQuestionCard request={multiRequest} onRespond={onRespond} />
      );

      fireEvent.click(screen.getByRole('radio', { name: 'Three' }));
      expect(screen.getByTestId('agent-question-position')).toHaveTextContent(
        '1 / 2'
      );

      await act(async () => {
        await vi.advanceTimersByTimeAsync(480);
      });
      expect(screen.getByTestId('agent-question-position')).toHaveTextContent(
        '2 / 2'
      );

      fireEvent.click(
        screen.getByRole('checkbox', { name: 'Chocolate chips' })
      );
      await act(async () => {
        await vi.advanceTimersByTimeAsync(600);
      });
      expect(onRespond).not.toHaveBeenCalled();

      fireEvent.click(screen.getByRole('button', { name: '提交回答' }));
      await act(async () => {
        await Promise.resolve();
      });

      expect(onRespond).toHaveBeenCalledWith('multi-auto', {
        action: 'accept',
        content: {
          answers: [
            { questionId: 'q1', labels: ['Three'] },
            { questionId: 'q2', labels: ['Chocolate chips'] },
          ],
        },
      });
      expect(screen.getByTestId('agent-question-sent')).toHaveTextContent(
        '已发送回答'
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it('collapses to a full-width title row above the composer and preserves state when expanded', () => {
    render(
      <AgentQuestionCard request={delegatedQuestion()} onRespond={vi.fn()} />
    );

    const expandedCard = screen.getByTestId('agent-question-card');
    expect(expandedCard).toHaveAttribute('data-expanded', 'true');
    expect(expandedCard.parentElement).toHaveClass('w-full');
    expect(expandedCard.parentElement).not.toHaveClass('max-w-[26rem]');

    fireEvent.click(screen.getByRole('radio', { name: /Broad refactor/ }));
    fireEvent.click(screen.getByRole('button', { name: '收起智能体提问' }));

    const collapsedCard = screen.getByTestId('agent-question-card');
    expect(collapsedCard).toHaveAttribute('data-expanded', 'false');
    expect(collapsedCard.parentElement).toHaveClass('w-full');
    expect(screen.queryByRole('radio', { name: /Broad refactor/ })).toBeNull();
    expect(screen.queryByRole('button', { name: '继续' })).toBeNull();

    const reopen = screen.getByTestId('agent-question-reopen');
    expect(reopen).toHaveAttribute('aria-expanded', 'false');
    expect(reopen).toHaveTextContent('Choose how to continue');
    expect(reopen).toHaveTextContent('1 / 2');

    fireEvent.click(reopen);
    expect(screen.getByTestId('agent-question-card')).toHaveAttribute(
      'data-expanded',
      'true'
    );
    expect(screen.getByRole('radio', { name: /Broad refactor/ })).toBeChecked();
  });

  it('maps a standard ACP form schema back to its property-keyed content', () => {
    const onRespond = vi.fn();
    const request: ConversationQuestionRequest = {
      question_id: 'form-question',
      prompt: 'Configure the change',
      options: [],
      schema: {
        type: 'object',
        properties: {
          scope: {
            type: 'string',
            title: 'Scope',
            description: 'Choose the rollout scope.',
            oneOf: [
              { const: 'project', title: 'Project (Recommended)' },
              { const: 'workspace', title: 'Workspace' },
            ],
          },
          note: {
            type: 'string',
            title: 'Note',
            description: 'Add a note for the agent.',
          },
        },
        required: ['scope', 'note'],
      },
    };

    render(<AgentQuestionCard request={request} onRespond={onRespond} />);

    fireEvent.click(screen.getByRole('button', { name: '下一个' }));
    fireEvent.change(screen.getByRole('textbox', { name: '输入回答' }), {
      target: { value: 'Preserve the public API.' },
    });
    fireEvent.click(screen.getByRole('button', { name: '提交回答' }));

    expect(onRespond).toHaveBeenCalledWith('form-question', {
      action: 'accept',
      content: {
        scope: 'project',
        note: 'Preserve the public API.',
      },
    });
  });

  it('lets the user skip intermediate questions and decline on the final step without choosing', () => {
    const onRespond = vi.fn();
    render(
      <AgentQuestionCard request={delegatedQuestion()} onRespond={onRespond} />
    );

    fireEvent.click(screen.getByRole('button', { name: '跳过' }));
    expect(screen.getByTestId('agent-question-position')).toHaveTextContent(
      '2 / 2'
    );

    const decline = screen.getByRole('button', { name: '跳过' });
    expect(decline).toHaveClass('agent-question-decline');
    fireEvent.click(decline);

    expect(onRespond).toHaveBeenCalledWith('question-set-1', {
      action: 'decline',
    });
  });

  describe('Claude Code AskUserQuestion form', () => {
    function claudeRequest(): ConversationQuestionRequest {
      return {
        question_id: 'claude-question',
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
            question_0_custom: {
              type: 'string',
              title: 'Other',
              description:
                'Type your own answer, or add a note to the option you chose above (optional).',
            },
          },
        },
      };
    }

    it('shows one page with the question text and submits a plain pick', () => {
      const onRespond = vi.fn();
      render(
        <AgentQuestionCard request={claudeRequest()} onRespond={onRespond} />
      );

      expect(screen.getByTestId('agent-question-position')).toHaveTextContent(
        '1 / 1'
      );
      expect(
        screen.getByText('Which approach should I take?')
      ).toBeInTheDocument();
      expect(screen.getByRole('button', { name: '下一个' })).toBeDisabled();

      const submit = screen.getByRole('button', { name: '提交回答' });
      expect(submit).toBeDisabled();
      fireEvent.click(screen.getByRole('radio', { name: 'Rewrite' }));
      expect(submit).toBeEnabled();
      fireEvent.click(submit);

      expect(onRespond).toHaveBeenCalledWith('claude-question', {
        action: 'accept',
        content: { question_0: 'Rewrite' },
      });
    });

    it('submits typed text through the companion field', () => {
      const onRespond = vi.fn();
      render(
        <AgentQuestionCard request={claudeRequest()} onRespond={onRespond} />
      );

      fireEvent.change(screen.getByRole('textbox', { name: '输入回答' }), {
        target: { value: 'Split it by module.' },
      });
      fireEvent.click(screen.getByRole('button', { name: '提交回答' }));

      expect(onRespond).toHaveBeenCalledWith('claude-question', {
        action: 'accept',
        content: { question_0_custom: 'Split it by module.' },
      });
    });

    it('lets the user decline without choosing', () => {
      const onRespond = vi.fn();
      render(
        <AgentQuestionCard request={claudeRequest()} onRespond={onRespond} />
      );

      fireEvent.click(screen.getByRole('button', { name: '跳过' }));

      expect(onRespond).toHaveBeenCalledWith('claude-question', {
        action: 'decline',
      });
    });
  });

  it('recognizes Antigravity prefix (Recommended) option labels and pre-selects them', () => {
    const onRespond = vi.fn();
    const request: ConversationQuestionRequest = {
      question_id: 'interaction-question',
      prompt: '您倾向于哪种 HTML 课件视觉风格？',
      options: [],
      schema: {
        type: 'object',
        'x-dimo-questions': [
          {
            id: 'interaction_b8486ad3',
            header: '您倾向于哪种 HTML 课件视…',
            question: '您倾向于哪种 HTML 课件视觉风格？',
            multiSelect: false,
            options: [
              {
                id: '1',
                label: '(Recommended) 方案 A：极夜极客风',
                description: '',
              },
              {
                id: '2',
                label: '方案 B：现代学术白',
                description: '',
              },
            ],
          },
        ],
      },
    };

    render(<AgentQuestionCard request={request} onRespond={onRespond} />);

    expect(screen.getByText('推荐')).toBeInTheDocument();
    expect(
      screen.getByRole('radio', { name: /方案 A：极夜极客风/ })
    ).toBeChecked();

    fireEvent.click(screen.getByRole('button', { name: '提交回答' }));

    expect(onRespond).toHaveBeenCalledWith('interaction-question', {
      action: 'accept',
      content: {
        answers: [
          {
            questionId: 'interaction_b8486ad3',
            labels: ['方案 A：极夜极客风 (Recommended)'],
          },
        ],
      },
    });
  });

  it('shows error and dismiss fallback when submit fails on orphaned question and auto-dismisses orphaned decline', async () => {
    const onDismiss = vi.fn();
    const onRespond = vi
      .fn()
      .mockRejectedValue(
        new Error(
          'Conversation has no active Agent connection for question response'
        )
      );

    render(
      <AgentQuestionCard
        request={delegatedQuestion()}
        onRespond={onRespond}
        onDismiss={onDismiss}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: '下一个' }));
    fireEvent.click(
      screen.getByRole('radio', { name: /No extra constraints/ })
    );
    fireEvent.click(screen.getByRole('button', { name: '提交回答' }));

    const alert = await screen.findByTestId('agent-question-error');
    expect(alert).toHaveTextContent(
      'Conversation has no active Agent connection for question response'
    );

    fireEvent.click(screen.getByTestId('agent-question-dismiss'));
    expect(onDismiss).toHaveBeenCalledWith('question-set-1');
    expect(screen.queryByTestId('agent-question-card')).toBeNull();
  });

  it('auto-dismisses when declining an orphaned question with BadRequest/no active connection', async () => {
    const onDismiss = vi.fn();
    const onRespond = vi
      .fn()
      .mockRejectedValue(
        new Error(
          'Conversation has no active Agent connection for question response'
        )
      );

    render(
      <AgentQuestionCard
        request={delegatedQuestion()}
        onRespond={onRespond}
        onDismiss={onDismiss}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: '跳过' }));
    fireEvent.click(screen.getByRole('button', { name: '跳过' }));

    await vi.waitFor(() => {
      expect(onDismiss).toHaveBeenCalledWith('question-set-1');
    });
    expect(screen.queryByTestId('agent-question-card')).toBeNull();
  });

  it('frames the custom option cleanly without border-radius caret clipping and keeps readonly custom answers transparent over the green pill', async () => {
    const { readFileSync } = await import('node:fs');
    const { resolve } = await import('node:path');
    const legacyCss = readFileSync(
      resolve(process.cwd(), 'src/styles/legacy/index.css'),
      'utf8'
    );

    const { unmount } = render(
      <AgentQuestionCard request={delegatedQuestion()} onRespond={vi.fn()} />
    );

    const [customInput] = screen.getAllByLabelText('输入回答');
    expect(customInput.closest('[data-control-frame="true"]')).toHaveClass(
      'agent-question-custom-row'
    );
    expect(customInput).toHaveClass(
      'agent-question-custom-field',
      'bg-transparent',
      'px-[1px]',
      'leading-[1.45]'
    );

    const customFieldRule =
      legacyCss.match(
        /\.agent-question-custom-field,\s*\.agent-question-custom-field:focus,\s*\.agent-question-custom-field:focus-visible\s*\{[^}]+\}/u
      )?.[0] ?? '';
    expect(customFieldRule).toContain('border-radius: 0;');
    expect(customFieldRule).toContain('line-height: 1.45;');
    unmount();

    render(
      <AgentQuestionCard
        request={delegatedQuestion()}
        mode="readonly"
        answers={{
          approach: {
            selected: [],
            customActive: true,
            customText: '不用了，我只是测试下',
          },
        }}
      />
    );

    const readonlyInput = screen.getByDisplayValue('不用了，我只是测试下');
    expect(readonlyInput).toHaveClass(
      'agent-question-custom-input--readonly',
      'bg-transparent'
    );
    expect(readonlyInput.closest('[data-control-frame="true"]')).toHaveClass(
      'agent-question-custom-readonly',
      'is-answered'
    );

    const readonlyRule =
      legacyCss.match(
        /\.agent-question-custom-input--readonly\s*\{[^}]+\}/u
      )?.[0] ?? '';
    expect(readonlyRule).toContain('background: transparent;');
    expect(readonlyRule).toContain('background-color: transparent;');
    expect(readonlyRule).toContain('border-radius: 0;');
  });

  it('hides custom input when allowCustom is false with preset options while keeping option submit and skip working', () => {
    const onRespond = vi.fn();
    const request: ConversationQuestionRequest = {
      question_id: 'interaction-no-custom',
      prompt: '您倾向于哪种 HTML 课件视觉风格？',
      options: [],
      schema: {
        type: 'object',
        'x-dimo-questions': [
          {
            id: 'interaction_b8486ad3',
            header: '视觉风格',
            question: '您倾向于哪种 HTML 课件视觉风格？',
            multiSelect: false,
            allowCustom: false,
            options: [
              {
                id: '1',
                label: '(Recommended) 方案 A：极夜极客风',
                description: '',
              },
              {
                id: '2',
                label: '方案 B：现代学术白',
                description: '',
              },
            ],
          },
        ],
      },
    };

    const { unmount } = render(
      <AgentQuestionCard request={request} onRespond={onRespond} />
    );

    expect(screen.queryByRole('textbox', { name: '输入回答' })).toBeNull();
    fireEvent.click(screen.getByRole('radio', { name: /方案 B：现代学术白/ }));
    fireEvent.click(screen.getByRole('button', { name: '提交回答' }));

    expect(onRespond).toHaveBeenCalledWith('interaction-no-custom', {
      action: 'accept',
      content: {
        answers: [
          {
            questionId: 'interaction_b8486ad3',
            labels: ['方案 B：现代学术白'],
          },
        ],
      },
    });
    unmount();

    const onDecline = vi.fn();
    render(<AgentQuestionCard request={request} onRespond={onDecline} />);
    expect(screen.queryByRole('textbox', { name: '输入回答' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '跳过' }));
    expect(onDecline).toHaveBeenCalledWith('interaction-no-custom', {
      action: 'decline',
    });
  });

  it('keeps custom input as a fallback when allowCustom is false but choices are empty', () => {
    const onRespond = vi.fn();
    const request: ConversationQuestionRequest = {
      question_id: 'interaction-empty-choices',
      prompt: '请补充说明',
      options: [],
      schema: {
        type: 'object',
        'x-dimo-questions': [
          {
            id: 'q-empty',
            header: '补充说明',
            question: '请补充说明',
            multiSelect: false,
            allowCustom: false,
            options: [],
          },
        ],
      },
    };

    render(<AgentQuestionCard request={request} onRespond={onRespond} />);

    const input = screen.getByRole('textbox', { name: '输入回答' });
    fireEvent.change(input, { target: { value: '兜底输入' } });
    fireEvent.click(screen.getByRole('button', { name: '提交回答' }));

    expect(onRespond).toHaveBeenCalledWith('interaction-empty-choices', {
      action: 'accept',
      content: {
        answers: [
          {
            questionId: 'q-empty',
            labels: ['兜底输入'],
          },
        ],
      },
    });
  });

  it('preserves historical custom answers in readonly mode even when allowCustom is false', () => {
    const request: ConversationQuestionRequest = {
      question_id: 'interaction-readonly-legacy',
      prompt: '选择风格',
      options: [],
      schema: {
        type: 'object',
        'x-dimo-questions': [
          {
            id: 'interaction_legacy',
            header: '选择风格',
            question: '选择风格',
            multiSelect: false,
            allowCustom: false,
            options: [
              { id: '1', label: '方案 A', description: '' },
              { id: '2', label: '方案 B', description: '' },
            ],
          },
        ],
      },
    };

    render(
      <AgentQuestionCard
        request={request}
        mode="readonly"
        answers={{
          interaction_legacy: {
            selected: [],
            customActive: true,
            customText: '历史自定义回答',
          },
        }}
      />
    );

    expect(screen.getByDisplayValue('历史自定义回答')).toBeInTheDocument();
  });
});
