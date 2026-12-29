import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ConversationPermissionView, Project } from 'shared/types';
import {
  detectOutsideWorkspaceLinkTarget,
  extractPermissionTargetPath,
  PermissionRequestCard,
  PermissionRequestStack,
} from './PermissionRequestCard';

function fileEditRequest(
  overrides: Partial<ConversationPermissionView> = {}
): ConversationPermissionView {
  return {
    permission_id: 'perm-1',
    title: 'Edit README.md',
    status: 'pending',
    details: {
      fields: {
        kind: 'edit',
        content: [
          {
            type: 'diff',
            path: 'README.md',
            oldText: 'old line',
            newText: 'new line',
          },
        ],
      },
    },
    options: [
      { id: 'allow', label: 'Allow', kind: 'allow_once' },
      { id: 'deny', label: 'Deny', kind: 'reject_once' },
    ],
    ...overrides,
  };
}

describe('PermissionRequestCard', () => {
  it('presents a terminal permission primarily with its title and reveals the exact command in details', async () => {
    const user = userEvent.setup();
    render(
      <PermissionRequestCard
        request={fileEditRequest({
          title: 'Run the project test command',
          details: {
            fields: {
              kind: 'execute',
              rawInput: { command: 'pnpm test --runInBand' },
            },
          },
        })}
        onRespond={vi.fn()}
      />
    );

    expect(screen.getByText('终端')).toBeInTheDocument();
    expect(
      screen.getByRole('heading', { name: 'Run the project test command' })
    ).toBeInTheDocument();
    expect(screen.queryByTestId('permission-capsule-drawer')).toBeNull();
    expect(screen.queryByText('pnpm test --runInBand')).toBeNull();

    await user.click(screen.getByRole('button', { name: '详情' }));

    expect(screen.getByTestId('permission-capsule-drawer')).toBeInTheDocument();
    expect(screen.getByText('pnpm test --runInBand')).toBeInTheDocument();
  });

  it('renders the real file path from the ACP diff detail when expanded', async () => {
    const user = userEvent.setup();
    render(
      <PermissionRequestCard request={fileEditRequest()} onRespond={vi.fn()} />
    );

    expect(
      screen.getByRole('heading', { name: 'Edit README.md' })
    ).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '详情' }));
    expect(screen.getByText('README.md')).toBeInTheDocument();
    expect(screen.getByText('new line')).toBeInTheDocument();
  });

  it('answers with the selected option id', () => {
    const onRespond = vi.fn();
    render(
      <PermissionRequestCard
        request={fileEditRequest()}
        onRespond={onRespond}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: '允许' }));

    expect(onRespond).toHaveBeenCalledWith('perm-1', {
      kind: 'selected',
      option_id: 'allow',
    });
  });

  it('echoes authoritative backend revision as expected_revision when present', () => {
    const onRespond = vi.fn();
    render(
      <PermissionRequestCard
        request={fileEditRequest({ revision: 7 })}
        onRespond={onRespond}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: '允许' }));

    expect(onRespond).toHaveBeenCalledWith('perm-1', {
      kind: 'selected',
      option_id: 'allow',
      expected_revision: 7,
    });
  });

  it('keeps broader approval scopes behind the allow split menu', async () => {
    const user = userEvent.setup();
    const onRespond = vi.fn();
    render(
      <PermissionRequestCard
        request={fileEditRequest({
          options: [
            {
              id: 'allow-once',
              label: '允许一次',
              kind: 'allow_once',
            },
            {
              id: 'allow-similar',
              label: '允许类似命令',
              kind: 'allow_always',
              description: '本会话中匹配该命令前缀的请求',
            },
            { id: 'reject', label: '拒绝', kind: 'reject_once' },
          ],
        })}
        onRespond={onRespond}
      />
    );

    expect(
      screen.queryByRole('menuitem', { name: '本次会话中允许' })
    ).toBeNull();
    await user.click(screen.getByRole('button', { name: '展开允许选项' }));
    expect(
      screen.getByRole('menuitem', { name: '允许一次' })
    ).toBeInTheDocument();
    expect(
      screen.getByRole('menuitem', { name: '总是允许全部' })
    ).toBeInTheDocument();
    await user.click(screen.getByRole('menuitem', { name: '本次会话中允许' }));

    expect(onRespond).toHaveBeenCalledWith('perm-1', {
      kind: 'selected',
      option_id: 'allow-similar',
      persist: true,
    });
  });

  it('persists agent-wide auto-approve when selecting always allow even when the agent only offers allow-once', async () => {
    const user = userEvent.setup();
    const onRespond = vi.fn();
    render(
      <PermissionRequestCard
        request={fileEditRequest()}
        onRespond={onRespond}
      />
    );

    await user.click(screen.getByRole('button', { name: '展开允许选项' }));
    await user.click(screen.getByRole('menuitem', { name: '总是允许全部' }));

    expect(onRespond).toHaveBeenCalledWith('perm-1', {
      kind: 'selected',
      option_id: 'allow',
      persist: true,
      persist_for_agent: true,
    });
  });

  it('shows engine command-prefix options and submits only the selected rule without host auto-approve', async () => {
    const user = userEvent.setup();
    const onRespond = vi.fn();
    render(
      <PermissionRequestCard
        request={fileEditRequest({
          options: [
            { id: 'accept', label: 'Allow once', kind: 'allow_once' },
            {
              id: 'allow-prefix-1',
              label: 'Remember command prefix',
              description: 'git status',
              kind: 'allow_once',
            },
            { id: 'decline', label: 'Decline', kind: 'reject_once' },
          ],
        })}
        onRespond={onRespond}
      />
    );

    await user.click(screen.getByRole('button', { name: '展开允许选项' }));
    await user.click(
      screen.getByRole('menuitem', { name: /记住命令前缀.*git status/ })
    );

    expect(onRespond).toHaveBeenCalledWith('perm-1', {
      kind: 'selected',
      option_id: 'allow-prefix-1',
    });
  });

  it('exposes Codex MCP tool scopes (accept, acceptForSession, acceptAlways) distinct from host-wide allow-all', async () => {
    const user = userEvent.setup();
    const mcpRequest = fileEditRequest({
      title: 'dimo/list_spaces',
      options: [
        { id: 'accept', label: 'Allow once', kind: 'allow_once' },
        {
          id: 'acceptForSession',
          label: 'Allow for session',
          kind: 'allow_once',
        },
        {
          id: 'acceptAlways',
          label: "Allow and don't ask again",
          kind: 'allow_once',
        },
        { id: 'decline', label: 'Decline', kind: 'reject_once' },
      ],
    });

    const cases: Array<{
      menuLabel: string;
      expected: Record<string, unknown>;
    }> = [
      {
        menuLabel: '允许一次',
        expected: { kind: 'selected', option_id: 'accept' },
      },
      {
        menuLabel: '本次会话中允许此工具',
        expected: { kind: 'selected', option_id: 'acceptForSession' },
      },
      {
        menuLabel: '始终允许此工具',
        expected: { kind: 'selected', option_id: 'acceptAlways' },
      },
      {
        menuLabel: '本次会话中允许全部',
        expected: { kind: 'selected', option_id: 'accept', persist: true },
      },
      {
        menuLabel: '总是允许全部',
        expected: {
          kind: 'selected',
          option_id: 'accept',
          persist: true,
          persist_for_agent: true,
        },
      },
    ];

    for (const testCase of cases) {
      const onRespond = vi.fn();
      const { unmount } = render(
        <PermissionRequestCard request={mcpRequest} onRespond={onRespond} />
      );
      await user.click(screen.getByRole('button', { name: '展开允许选项' }));
      await user.click(
        screen.getByRole('menuitem', { name: testCase.menuLabel })
      );
      expect(onRespond).toHaveBeenCalledWith('perm-1', testCase.expected);
      unmount();
    }
  });

  it('labels session auto-approve honestly as host-wide allow-all when commandExecution omits acceptForSession', async () => {
    const user = userEvent.setup();
    const onRespond = vi.fn();
    render(
      <PermissionRequestCard
        request={fileEditRequest({
          options: [
            { id: 'accept', label: 'Allow once', kind: 'allow_once' },
            {
              id: 'allow-prefix-1',
              label: 'Remember command prefix',
              description: 'git status',
              kind: 'allow_once',
            },
            { id: 'cancel', label: 'Cancel', kind: 'reject_once' },
          ],
        })}
        onRespond={onRespond}
      />
    );

    await user.click(screen.getByRole('button', { name: '展开允许选项' }));
    expect(
      screen.queryByRole('menuitem', { name: '本次会话中允许' })
    ).toBeNull();
    expect(
      screen.queryByRole('menuitem', { name: '本次会话中允许此工具' })
    ).toBeNull();

    await user.click(
      screen.getByRole('menuitem', { name: '本次会话中允许全部' })
    );
    expect(onRespond).toHaveBeenCalledWith('perm-1', {
      kind: 'selected',
      option_id: 'accept',
      persist: true,
    });
  });

  it('uses the agent-provided reject option for the reject action', () => {
    const onRespond = vi.fn();
    render(
      <PermissionRequestCard
        request={fileEditRequest()}
        onRespond={onRespond}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: '拒绝' }));

    expect(onRespond).toHaveBeenCalledWith('perm-1', {
      kind: 'selected',
      option_id: 'deny',
    });
  });

  it('cancels safely when the agent provides no reject option', () => {
    const onRespond = vi.fn();
    render(
      <PermissionRequestCard
        request={fileEditRequest({
          options: [{ id: 'allow', label: 'Allow', kind: 'allow_once' }],
        })}
        onRespond={onRespond}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: '拒绝' }));

    expect(onRespond).toHaveBeenCalledWith('perm-1', { kind: 'cancelled' });
  });

  it('shows a resolved state instead of action buttons once answered', () => {
    render(
      <PermissionRequestCard
        request={fileEditRequest({ status: 'responded' })}
        onRespond={vi.fn()}
      />
    );

    expect(screen.getByText('已响应')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '允许' })).toBeNull();
  });

  it('renders a command preview from rawInput when details are opened', async () => {
    const user = userEvent.setup();
    render(
      <PermissionRequestCard
        request={fileEditRequest({
          title: 'Run command',
          details: {
            fields: { kind: 'execute', rawInput: { command: 'rm -rf build' } },
          },
        })}
        onRespond={vi.fn()}
      />
    );

    expect(
      screen.getByRole('heading', { name: 'Run command' })
    ).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '详情' }));
    expect(screen.getByText('rm -rf build')).toBeInTheDocument();
  });

  it('disables actions while a response is in flight', () => {
    render(
      <PermissionRequestCard
        request={fileEditRequest()}
        onRespond={vi.fn()}
        responding
      />
    );

    expect(screen.getByRole('button', { name: '允许' })).toBeDisabled();
  });

  it('uses _meta.claudeCode.title as the visible heading without duplicating the title', async () => {
    const user = userEvent.setup();
    render(
      <PermissionRequestCard
        request={fileEditRequest({
          title: 'Build',
          details: {
            fields: {
              kind: 'execute',
              title: 'cargo build',
              rawInput: { command: 'cargo build' },
            },
            _meta: {
              claudeCode: { title: 'Build' },
              permission: { title: 'cargo build' },
            },
          },
        })}
        onRespond={vi.fn()}
      />
    );

    expect(screen.getByRole('heading', { name: 'Build' })).toBeInTheDocument();
    expect(
      screen.queryByRole('heading', { name: '权限申请' })
    ).not.toBeInTheDocument();
    expect(screen.getAllByText('Build')).toHaveLength(1);

    await user.click(screen.getByRole('button', { name: '详情' }));
    expect(screen.getByText('cargo build')).toBeInTheDocument();
  });

  it('suppresses _meta.permission.title when it is byte-equal to the command', () => {
    render(
      <PermissionRequestCard
        request={fileEditRequest({
          title: 'pnpm test --runInBand',
          details: {
            fields: {
              kind: 'execute',
              title: 'pnpm test --runInBand',
              rawInput: { command: 'pnpm test --runInBand' },
            },
            _meta: {
              permission: { title: 'pnpm test --runInBand' },
            },
          },
        })}
        onRespond={vi.fn()}
      />
    );

    expect(
      screen.getByRole('heading', { name: '权限申请' })
    ).toBeInTheDocument();
    expect(screen.getAllByText('pnpm test --runInBand')).toHaveLength(1);
  });

  it('uses _meta.permission.title when _meta.claudeCode.title is absent and falls back to toolCall.title without meta', async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      <PermissionRequestCard
        request={fileEditRequest({
          title: 'Run command?',
          details: {
            fields: {
              kind: 'execute',
              title: 'Run command',
              rawInput: { command: 'git status' },
            },
            _meta: {
              permission: { title: 'Run command?' },
            },
          },
        })}
        onRespond={vi.fn()}
      />
    );

    expect(
      screen.getByRole('heading', { name: 'Run command?' })
    ).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '详情' }));
    expect(screen.getByText('git status')).toBeInTheDocument();

    rerender(
      <PermissionRequestCard
        request={fileEditRequest({
          title: '',
          details: {
            fields: {
              kind: 'edit',
              title: 'Update Cargo.toml',
              locations: [{ path: 'Cargo.toml' }],
            },
          },
        })}
        onRespond={vi.fn()}
      />
    );

    expect(
      screen.getByRole('heading', { name: 'Update Cargo.toml' })
    ).toBeInTheDocument();
    expect(screen.getByText('Cargo.toml')).toBeInTheDocument();
  });

  it('renders command and unified diff previews from native details.input and bare input objects', async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      <PermissionRequestCard
        request={fileEditRequest({
          title: 'commandExecution',
          details: {
            toolName: 'commandExecution',
            input: { command: 'cargo test -p conversations --lib' },
          },
        })}
        onRespond={vi.fn()}
      />
    );

    expect(screen.getByText('终端')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '详情' }));
    expect(
      screen.getByText('cargo test -p conversations --lib')
    ).toBeInTheDocument();

    rerender(
      <PermissionRequestCard
        request={fileEditRequest({
          title: 'fileChange',
          details: {
            changes: [
              {
                path: 'src/native.ts',
                kind: 'update',
                diff: '@@ -1 +1 @@\n-const legacy = true;\n+const legacy = false;',
              },
            ],
          },
        })}
        onRespond={vi.fn()}
      />
    );

    expect(screen.getByText('文件')).toBeInTheDocument();
    expect(screen.getAllByText('src/native.ts').length).toBeGreaterThanOrEqual(
      1
    );
    expect(screen.getByText(/const legacy = false;/)).toBeInTheDocument();

    rerender(
      <PermissionRequestCard
        request={fileEditRequest({
          title: 'Edit',
          details: {
            toolName: 'Edit',
            input: {
              file_path: 'src/claude.ts',
              old_string: 'before()',
              new_string: 'after()',
            },
          },
        })}
        onRespond={vi.fn()}
      />
    );

    expect(screen.getAllByText('src/claude.ts').length).toBeGreaterThanOrEqual(
      1
    );
    expect(screen.getByText(/after\(\)/)).toBeInTheDocument();
  });

  it('stacks multiple pending requests into a single capsule deck with a stepper', async () => {
    const user = userEvent.setup();
    const onRespond = vi.fn();
    render(
      <PermissionRequestStack
        items={[
          {
            request: fileEditRequest({
              permission_id: 'perm-1',
              title: '运行单元测试',
            }),
            onRespond,
          },
          {
            request: fileEditRequest({
              permission_id: 'perm-2',
              title: '修改配置文件',
            }),
            onRespond,
          },
        ]}
      />
    );

    expect(screen.getByTestId('permission-capsule-stack')).toBeInTheDocument();
    expect(screen.getByText('1 / 2')).toBeInTheDocument();
    expect(
      screen.getByRole('heading', { name: '运行单元测试' })
    ).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '下一条权限请求' }));

    expect(screen.getByText('2 / 2')).toBeInTheDocument();
    expect(
      screen.getByRole('heading', { name: '修改配置文件' })
    ).toBeInTheDocument();
  });

  it('shows outside-workspace quick-link actions and invokes linkForSession then allow_once', async () => {
    const user = userEvent.setup();
    const callOrder: string[] = [];
    const onLinkAndAllow = vi.fn().mockImplementation(async () => {
      callOrder.push('link');
    });
    const onRespond = vi.fn().mockImplementation(() => {
      callOrder.push('respond');
    });
    const projects: Project[] = [
      {
        id: 'proj-backend',
        name: 'Backend API',
        root_path: '/workspace/backend',
        parent_project_id: null,
        hidden: false,
        is_git: true,
        default_agent_working_dir: null,
        default_main_branch: 'main',
        created_at: new Date('2026-01-01T00:00:00Z'),
        updated_at: new Date('2026-01-01T00:00:00Z'),
        is_home: false,
      },
    ];

    render(
      <PermissionRequestCard
        request={fileEditRequest({
          details: {
            fields: {
              kind: 'edit',
              locations: [{ path: '/workspace/backend/src/lib.rs' }],
            },
          },
        })}
        workingDir="/workspace/frontend"
        projects={projects}
        canLinkPermanently
        onLinkAndAllow={onLinkAndAllow}
        onRespond={onRespond}
      />
    );

    const bar = screen.getByTestId('permission-outside-workspace-bar');
    expect(bar).toHaveTextContent('Backend API');

    await user.click(screen.getByTestId('permission-link-for-session'));

    await waitFor(() => {
      expect(onLinkAndAllow).toHaveBeenCalledWith({
        target: expect.objectContaining({
          targetPath: '/workspace/backend/src/lib.rs',
          linkPath: '/workspace/backend',
          displayName: 'Backend API',
          matchedProject: projects[0],
        }),
        persistToProject: false,
      });
      expect(onRespond).toHaveBeenCalledWith('perm-1', {
        kind: 'selected',
        option_id: 'allow',
      });
    });
    expect(callOrder).toEqual(['link', 'respond']);
  });

  it('invokes linkPermanently with persistToProject=true then allow_once, and hides permanent button without project', async () => {
    const user = userEvent.setup();
    const onLinkAndAllow = vi.fn().mockResolvedValue(undefined);
    const onRespond = vi.fn();

    const { rerender } = render(
      <PermissionRequestCard
        request={fileEditRequest({
          details: {
            blockedPath: '/external/shared/config.json',
          },
        })}
        workingDir="/workspace/frontend"
        projects={[]}
        canLinkPermanently
        onLinkAndAllow={onLinkAndAllow}
        onRespond={onRespond}
      />
    );

    await user.click(screen.getByTestId('permission-link-permanently'));

    await waitFor(() => {
      expect(onLinkAndAllow).toHaveBeenCalledWith({
        target: {
          targetPath: '/external/shared/config.json',
          matchedProject: null,
          linkPath: '/external/shared',
          displayName: 'shared',
        },
        persistToProject: true,
      });
      expect(onRespond).toHaveBeenCalledWith('perm-1', {
        kind: 'selected',
        option_id: 'allow',
      });
    });

    rerender(
      <PermissionRequestCard
        request={fileEditRequest({
          details: {
            blockedPath: '/external/shared/config.json',
          },
        })}
        workingDir="/workspace/frontend"
        projects={[]}
        canLinkPermanently={false}
        onLinkAndAllow={onLinkAndAllow}
        onRespond={onRespond}
      />
    );

    expect(
      screen.getByTestId('permission-link-for-session')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('permission-link-permanently')
    ).not.toBeInTheDocument();
  });
});

describe('detectOutsideWorkspaceLinkTarget', () => {
  const makeProject = (
    id: string,
    name: string,
    root_path: string
  ): Project => ({
    id,
    name,
    root_path,
    parent_project_id: null,
    hidden: false,
    is_git: true,
    default_agent_working_dir: null,
    default_main_branch: 'main',
    created_at: new Date('2026-01-01T00:00:00Z'),
    updated_at: new Date('2026-01-01T00:00:00Z'),
    is_home: false,
  });

  it('returns null for paths inside workingDir across POSIX and Windows casing/slashes', () => {
    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: '/workspace/dimo/src/main.ts',
        workingDir: '/workspace/dimo',
        projects: [],
      })
    ).toBeNull();

    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: 'c:\\Users\\Dev\\Dimo\\src\\app.ts',
        workingDir: 'C:/Users/Dev/Dimo',
        projects: [],
      })
    ).toBeNull();

    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: '\\\\?\\C:\\Users\\Dev\\Dimo\\README.md',
        workingDir: 'C:\\Users\\Dev\\Dimo',
        projects: [],
      })
    ).toBeNull();

    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: 'README.md',
        workingDir: '/workspace/dimo',
        projects: [],
      })
    ).toBeNull();
  });

  it('matches the longest imported project root_path prefix for outside paths', () => {
    const parent = makeProject('p-parent', 'Monorepo', '/workspace');
    const child = makeProject('p-child', 'Backend', '/workspace/backend');

    const result = detectOutsideWorkspaceLinkTarget({
      targetPath: '/workspace/backend/crates/api/lib.rs',
      workingDir: '/workspace/frontend',
      projects: [parent, child],
    });

    expect(result).toEqual({
      targetPath: '/workspace/backend/crates/api/lib.rs',
      matchedProject: child,
      linkPath: '/workspace/backend',
      displayName: 'Backend',
    });
  });

  it('does not treat sibling prefix directories as inside workingDir and falls back to parent directory', () => {
    const posixResult = detectOutsideWorkspaceLinkTarget({
      targetPath: '/workspace/dimo-extra/src/index.ts',
      workingDir: '/workspace/dimo',
      projects: [],
    });
    expect(posixResult).toEqual({
      targetPath: '/workspace/dimo-extra/src/index.ts',
      matchedProject: null,
      linkPath: '/workspace/dimo-extra/src',
      displayName: 'src',
    });

    const winResult = detectOutsideWorkspaceLinkTarget({
      targetPath: 'C:\\Projects\\Other\\file.ts',
      workingDir: 'C:\\Projects\\Dimo',
      projects: [],
    });
    expect(winResult).toEqual({
      targetPath: 'C:\\Projects\\Other\\file.ts',
      matchedProject: null,
      linkPath: 'C:\\Projects\\Other',
      displayName: 'Other',
    });
  });

  it('preserves directory targets when isDirectoryHint is true or path has a trailing slash', () => {
    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: '/workspace/shared-assets',
        workingDir: '/workspace/dimo',
        projects: [],
        isDirectoryHint: true,
      })
    ).toEqual({
      targetPath: '/workspace/shared-assets',
      matchedProject: null,
      linkPath: '/workspace/shared-assets',
      displayName: 'shared-assets',
    });

    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: '/workspace/shared-assets/',
        workingDir: '/workspace/dimo',
        projects: [],
      })
    ).toEqual({
      targetPath: '/workspace/shared-assets/',
      matchedProject: null,
      linkPath: '/workspace/shared-assets',
      displayName: 'shared-assets',
    });
  });

  it('handles Windows extended UNC paths and preserves UNC share roots', () => {
    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: '\\\\?\\UNC\\fileserver\\teamshare\\repo\\src\\main.ts',
        workingDir: 'C:\\Projects\\Dimo',
        projects: [],
      })
    ).toEqual({
      targetPath: '\\\\?\\UNC\\fileserver\\teamshare\\repo\\src\\main.ts',
      matchedProject: null,
      linkPath: '\\\\fileserver\\teamshare\\repo\\src',
      displayName: 'src',
    });

    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: '\\\\?\\UNC\\fileserver\\teamshare\\notes.md',
        workingDir: 'C:\\Projects\\Dimo',
        projects: [],
      })
    ).toEqual({
      targetPath: '\\\\?\\UNC\\fileserver\\teamshare\\notes.md',
      matchedProject: null,
      linkPath: '\\\\fileserver\\teamshare',
      displayName: 'teamshare',
    });

    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: '\\\\?\\UNC\\fileserver\\teamshare\\repo\\src\\main.ts',
        workingDir: '\\\\fileserver\\teamshare\\repo',
        projects: [],
      })
    ).toBeNull();
  });

  it('refuses proposing bare filesystem or drive roots', () => {
    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: '/etc',
        workingDir: '/workspace/dimo',
        projects: [],
      })
    ).toBeNull();

    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: '/',
        workingDir: '/workspace/dimo',
        projects: [],
        isDirectoryHint: true,
      })
    ).toBeNull();

    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: 'C:\\boot.ini',
        workingDir: 'C:\\Projects\\Dimo',
        projects: [],
      })
    ).toBeNull();

    expect(
      detectOutsideWorkspaceLinkTarget({
        targetPath: 'C:\\',
        workingDir: 'C:\\Projects\\Dimo',
        projects: [],
        isDirectoryHint: true,
      })
    ).toBeNull();
  });

  it('extracts Codex grantRoot, diff-less changes[].path, cwd, and additionalPermissions paths', () => {
    expect(
      extractPermissionTargetPath(
        {
          grantRoot: '/external/api-service',
          changes: [
            { path: '/external/api-service/src/lib.rs', kind: 'update' },
          ],
        },
        null
      )
    ).toEqual({
      path: '/external/api-service',
      isDirectoryHint: true,
    });

    expect(
      extractPermissionTargetPath(
        {
          changes: [
            { path: '/external/api-service/src/lib.rs', kind: 'update' },
          ],
        },
        null
      )
    ).toEqual({
      path: '/external/api-service/src/lib.rs',
      isDirectoryHint: false,
    });

    expect(
      extractPermissionTargetPath(
        {
          cwd: '/external/tools-dir',
          command: 'cargo check',
        },
        null
      )
    ).toEqual({
      path: '/external/tools-dir',
      isDirectoryHint: true,
    });

    expect(
      extractPermissionTargetPath(
        {
          cwd: '/workspace/dimo',
          additionalPermissions: {
            writableRoots: ['/external/extra-output'],
          },
        },
        null
      )
    ).toEqual({
      path: '/external/extra-output',
      isDirectoryHint: true,
    });
  });

  it('links Codex grantRoot and cwd directories directly and guards handleLinkAndAllow against unmount or permission switch', async () => {
    const user = userEvent.setup();
    const onLinkAndAllow = vi.fn().mockResolvedValue(undefined);
    const onRespond = vi.fn();

    const { rerender, unmount } = render(
      <PermissionRequestCard
        request={fileEditRequest({
          permission_id: 'perm-codex-grant',
          details: {
            grantRoot: '/external/codex-target',
            changes: [{ path: '/external/codex-target/Cargo.toml' }],
          },
        })}
        workingDir="/workspace/frontend"
        projects={[]}
        onLinkAndAllow={onLinkAndAllow}
        onRespond={onRespond}
      />
    );

    await user.click(screen.getByTestId('permission-link-for-session'));
    await waitFor(() => {
      expect(onLinkAndAllow).toHaveBeenCalledWith({
        target: {
          targetPath: '/external/codex-target',
          matchedProject: null,
          linkPath: '/external/codex-target',
          displayName: 'codex-target',
        },
        persistToProject: false,
      });
      expect(onRespond).toHaveBeenCalledWith('perm-codex-grant', {
        kind: 'selected',
        option_id: 'allow',
      });
    });

    // Diff-less Codex changes[].path without grantRoot still proposes linking parent dir.
    onLinkAndAllow.mockClear();
    onRespond.mockClear();
    rerender(
      <PermissionRequestCard
        request={fileEditRequest({
          permission_id: 'perm-codex-diffless',
          details: {
            changes: [
              { path: '/external/diffless-dir/app.ts', kind: 'update' },
            ],
          },
        })}
        workingDir="/workspace/frontend"
        projects={[]}
        onLinkAndAllow={onLinkAndAllow}
        onRespond={onRespond}
      />
    );
    expect(
      screen.getByTestId('permission-outside-workspace-bar')
    ).toHaveTextContent('diffless-dir');

    // If permission_id changes while onLinkAndAllow is in flight, do NOT call onRespond for the stale request.
    const pendingDeferred: { resolve?: () => void } = {};
    const pendingLink = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          pendingDeferred.resolve = resolve;
        })
    );
    rerender(
      <PermissionRequestCard
        request={fileEditRequest({
          permission_id: 'perm-stale-1',
          details: {
            cwd: '/external/cmd-dir',
          },
        })}
        workingDir="/workspace/frontend"
        projects={[]}
        onLinkAndAllow={pendingLink}
        onRespond={onRespond}
      />
    );

    await user.click(screen.getByTestId('permission-link-for-session'));
    expect(pendingLink).toHaveBeenCalledWith({
      target: {
        targetPath: '/external/cmd-dir',
        matchedProject: null,
        linkPath: '/external/cmd-dir',
        displayName: 'cmd-dir',
      },
      persistToProject: false,
    });

    rerender(
      <PermissionRequestCard
        request={fileEditRequest({
          permission_id: 'perm-stale-2',
          details: {
            cwd: '/external/cmd-dir',
          },
        })}
        workingDir="/workspace/frontend"
        projects={[]}
        onLinkAndAllow={pendingLink}
        onRespond={onRespond}
      />
    );

    pendingDeferred.resolve?.();
    await waitFor(() => {
      expect(pendingLink).toHaveBeenCalledTimes(1);
    });
    expect(onRespond).not.toHaveBeenCalled();

    // Unmounting while in flight also prevents calling onRespond.
    const unmountDeferred: { resolve?: () => void } = {};
    const unmountPendingLink = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          unmountDeferred.resolve = resolve;
        })
    );
    rerender(
      <PermissionRequestCard
        request={fileEditRequest({
          permission_id: 'perm-unmount',
          details: {
            cwd: '/external/unmount-dir',
          },
        })}
        workingDir="/workspace/frontend"
        projects={[]}
        onLinkAndAllow={unmountPendingLink}
        onRespond={onRespond}
      />
    );
    await user.click(screen.getByTestId('permission-link-for-session'));
    unmount();
    unmountDeferred.resolve?.();
    await Promise.resolve();
    expect(onRespond).not.toHaveBeenCalled();
  });
});
