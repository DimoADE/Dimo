import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';
import { usePluginConfirmStore } from '@/stores/usePluginConfirmStore';
import { PluginConfirmStack } from '../conversation/PluginConfirmCard';
import type { ToolResultBlock, ToolUseBlock } from '../messageTurnBlocks';
import {
  ComputerControlRequestCard,
  isComputerControlRequestTool,
  parseComputerControlRequestFromToolUse,
} from './ComputerControlRequestCard';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => {
      const normalized = key.replace(/^(?:conversation|dialogs):/, '');
      const dict: Record<string, string> = {
        'computerControlRequest.title': '窗口控制授权申请',
        'computerControlRequest.wholeScreenTitle': '整个屏幕',
        'computerControlRequest.reasonLabel': '申请原因',
        'computerControlRequest.revokeHint':
          '可随时在状态栏或按急停快捷键撤销授权',
        'computerControlRequest.confirmBelowHint':
          '请在下方授权卡片中点击允许或拒绝',
        'computerControlRequest.scope.window': '单个窗口',
        'computerControlRequest.scope.screen': '整个屏幕',
        'computerControlRequest.level.read': '仅读取',
        'computerControlRequest.level.control': '可交互控制',
        'computerControlRequest.status.pending': '等待授权',
        'computerControlRequest.status.grantedControl': '已授权 · 可交互控制',
        'computerControlRequest.status.grantedRead': '已授权 · 仅读取',
        'computerControlRequest.status.denied': '已拒绝',
        'computerControlRequest.status.blocked': '安全拦截',
        'pluginConfirm.deny': '拒绝',
        'pluginConfirm.allow': '允许',
        'pluginConfirm.expired': '已过期',
        'permissionRequestCard.allowActions': '授权操作',
        'permissionRequestCard.expandAllow': '展开更多选项',
      };
      if (normalized === 'computerControlRequest.stopShortcut') {
        return `急停: ${String(opts?.shortcut ?? '')}`;
      }
      if (normalized === 'computerControlRequest.scope.app') {
        return `整个应用 · ${String(opts?.count ?? 1)} 个窗口`;
      }
      return dict[normalized] ?? normalized;
    },
  }),
}));

function makeToolUse(command: string): ToolUseBlock {
  return {
    type: 'tool_use',
    tool_use_id: 'call-1',
    tool_name: 'Bash',
    input_preview: JSON.stringify({ command }),
  };
}

function makeToolResult(data: unknown, isError = false): ToolResultBlock {
  return {
    type: 'tool_result',
    tool_use_id: 'call-1',
    output_preview: JSON.stringify({ ok: true, data: { result: data } }),
    is_error: isError,
  };
}

function makeTransport(
  callMock = vi.fn().mockResolvedValue(true)
): BackendTransport {
  return {
    environment: 'desktop',
    call: callMock,
  };
}

describe('ComputerControlRequestCard & PluginConfirmStack', () => {
  beforeEach(() => {
    usePluginConfirmStore.setState({
      pendingById: {},
      resolvingById: {},
      surfaceCounts: {},
    });
  });

  it('detects both short namespace and canonical computer request-control CLI commands', () => {
    const shortUse = makeToolUse(
      'dimo x computer request-control --target-id w1 --level control --reason "Click Save" --json'
    );
    const canonicalUse = makeToolUse(
      'dimo x dimo/dimo-plugin-computer-use request-control --screen --level read --reason "Inspect screen" --json'
    );
    const otherUse = makeToolUse(
      'dimo x computer snapshot --target-id w1 --json'
    );

    expect(isComputerControlRequestTool(shortUse)).toBe(true);
    expect(isComputerControlRequestTool(canonicalUse)).toBe(true);
    expect(isComputerControlRequestTool(otherUse)).toBe(false);

    expect(parseComputerControlRequestFromToolUse(shortUse)).toEqual({
      scope: 'window',
      targetId: 'w1',
      app: null,
      requestedLevel: 'control',
      reason: 'Click Save',
    });
    expect(parseComputerControlRequestFromToolUse(canonicalUse)).toEqual({
      scope: 'screen',
      targetId: null,
      app: null,
      requestedLevel: 'read',
      reason: 'Inspect screen',
    });
  });

  it('renders interactive visual window authorization card in PluginConfirmStack and resolves chosen permission level', async () => {
    const callMock = vi.fn().mockResolvedValue(true);
    const transport = makeTransport(callMock);

    usePluginConfirmStore.getState().upsertPending({
      requestId: 'req-win-1',
      pluginId: 'dimo-plugin-computer-use',
      pluginName: '电脑控制',
      conversationId: 'conv-1',
      title: '允许 Agent 控制此窗口？',
      description: '授权后仅可操作该窗口。',
      reason: '点击保存按钮',
      cancelLabel: '拒绝',
      options: [
        { id: 'read', label: '仅允许读取', style: 'secondary' },
        { id: 'control', label: '允许控制', style: 'primary' },
      ],
      metadata: {
        kind: 'computer_access',
        scope: 'window',
        targetId: 'w1',
        appName: 'Calculator',
        windowTitle: 'Standard Calculator',
        pid: 4242,
        requestedLevel: 'control',
        stopShortcut: 'Ctrl+Alt+Esc',
        thumbnailDataUrl: 'data:image/png;base64,iVBORw0KGgo=',
      },
      expiresAtMs: Date.now() + 60_000,
    });

    render(
      <BackendTransportProvider transport={transport}>
        <PluginConfirmStack conversationId="conv-1" />
      </BackendTransportProvider>
    );

    expect(usePluginConfirmStore.getState().hasMountedSurface('conv-1')).toBe(
      true
    );
    expect(screen.getByTestId('plugin-confirm-card')).toBeInTheDocument();
    expect(screen.getByTestId('computer-confirm-thumbnail')).toHaveAttribute(
      'src',
      'data:image/png;base64,iVBORw0KGgo='
    );
    expect(
      screen.getByTestId('computer-confirm-target-name')
    ).toHaveTextContent('Calculator');
    expect(screen.getByText(/Standard Calculator/)).toBeInTheDocument();
    expect(screen.queryByText('PID 4242')).not.toBeInTheDocument();
    expect(screen.queryByText(/急停/)).not.toBeInTheDocument();
    expect(screen.queryByText('点击保存按钮')).not.toBeInTheDocument();

    // Primary split-button half resolves with the primary control option.
    expect(
      screen.getByRole('button', { name: '允许控制' })
    ).toBeInTheDocument();
    // Secondary option & deny live inside the split-button dropdown menu.
    const expandBtn = screen.getByRole('button', { name: '展开更多选项' });
    fireEvent.pointerDown(expandBtn, { button: 0, ctrlKey: false });
    fireEvent.click(expandBtn);
    const readMenuItem = await screen.findByRole('menuitem', {
      name: '仅允许读取',
    });
    expect(screen.getByRole('menuitem', { name: '拒绝' })).toBeInTheDocument();
    fireEvent.click(readMenuItem);

    await waitFor(() => {
      expect(callMock).toHaveBeenCalledWith('plugin_resolve_confirm', {
        requestId: 'req-win-1',
        approved: true,
        choice: 'read',
      });
    });
  });

  it('renders inline interactive card when no composer dock is mounted, and avoids duplicate buttons when docked', () => {
    const transport = makeTransport();
    const use = makeToolUse(
      'dimo x computer request-control --target-id w2 --level control --reason "Run build" --json'
    );

    usePluginConfirmStore.getState().upsertPending({
      requestId: 'req-win-2',
      pluginId: 'dimo-plugin-computer-use',
      pluginName: '电脑控制',
      conversationId: 'conv-2',
      title: '允许 Agent 控制此窗口？',
      description: '授权后仅可操作该窗口。',
      reason: 'Run build',
      options: [
        { id: 'read', label: '仅允许读取', style: 'secondary' },
        { id: 'control', label: '允许控制', style: 'primary' },
      ],
      metadata: {
        kind: 'computer_access',
        scope: 'window',
        targetId: 'w2',
        appName: 'Xcode',
        windowTitle: 'Dimo.xcodeproj',
        requestedLevel: 'control',
      },
    });

    const { rerender } = render(
      <BackendTransportProvider transport={transport}>
        <ComputerControlRequestCard use={use} conversationId="conv-2" />
      </BackendTransportProvider>
    );

    // Without composer dock mounted, inline card renders full interactive buttons.
    expect(screen.getByTestId('plugin-confirm-card')).toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: '允许控制' })
    ).toBeInTheDocument();

    // Once composer dock registers the conversation surface, inline card switches to non-duplicate status banner.
    let unregister: () => void = () => undefined;
    act(() => {
      unregister = usePluginConfirmStore
        .getState()
        .registerConversationSurface('conv-2');
    });
    rerender(
      <BackendTransportProvider transport={transport}>
        <ComputerControlRequestCard use={use} conversationId="conv-2" />
      </BackendTransportProvider>
    );

    expect(
      screen.getByTestId('computer-control-request-card')
    ).toBeInTheDocument();
    expect(
      screen.getByText('请在下方授权卡片中点击允许或拒绝')
    ).toBeInTheDocument();
    act(() => {
      unregister();
    });
  });

  it('renders permanent resolved authorization record cards from historical CLI results', () => {
    const transport = makeTransport();
    const use = makeToolUse(
      'dimo x computer request-control --target-id w3 --level control --reason "Submit form" --json'
    );
    const grantedResult = makeToolResult({
      granted: true,
      status: 'granted',
      scope: 'window',
      targetId: 'w3',
      appName: 'Browser',
      title: 'Dashboard',
      level: 'read',
      downgradedFrom: 'control',
    });

    const { rerender } = render(
      <BackendTransportProvider transport={transport}>
        <ComputerControlRequestCard
          use={use}
          result={grantedResult}
          conversationId="conv-3"
        />
      </BackendTransportProvider>
    );

    expect(
      screen.getByTestId('computer-control-request-status')
    ).toHaveTextContent('已授权 · 仅读取');
    expect(screen.getByText('Browser')).toBeInTheDocument();
    expect(screen.getByText(/Dashboard/)).toBeInTheDocument();

    const deniedResult = makeToolResult({
      granted: false,
      status: 'denied',
      scope: 'window',
      targetId: 'w3',
      appName: 'Browser',
      title: 'Dashboard',
    });

    rerender(
      <BackendTransportProvider transport={transport}>
        <ComputerControlRequestCard
          use={use}
          result={deniedResult}
          conversationId="conv-3"
        />
      </BackendTransportProvider>
    );

    expect(
      screen.getByTestId('computer-control-request-status')
    ).toHaveTextContent('已拒绝');
  });
});
