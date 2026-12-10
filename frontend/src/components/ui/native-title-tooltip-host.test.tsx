import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { NativeTitleTooltipHost } from './native-title-tooltip-host';
import { NATIVE_TITLE_SHOW_DELAY_MS } from './native-title-tooltip';

describe('NativeTitleTooltipHost', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(80);
    vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(28);
  });

  afterEach(() => {
    cleanup();
    vi.runOnlyPendingTimers();
    vi.useRealTimers();
  });

  it('shows a capsule tooltip for native title hover and keeps the native title suppressed', () => {
    render(
      <div>
        <NativeTitleTooltipHost />
        <button type="button" title="最近项目">
          项目
        </button>
      </div>
    );

    const trigger = screen.getByRole('button', { name: '项目' });
    fireEvent.pointerOver(trigger, { pointerType: 'mouse' });

    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
    expect(trigger).not.toHaveAttribute('title');
    expect(trigger).toHaveAttribute('data-app-title', '最近项目');

    act(() => {
      vi.advanceTimersByTime(NATIVE_TITLE_SHOW_DELAY_MS);
    });

    const tooltip = screen.getByRole('tooltip');
    expect(tooltip).toHaveTextContent('最近项目');
    expect(tooltip).toHaveClass('app-hover-tooltip');
    expect(tooltip).toHaveAttribute('data-native-title-tooltip', 'true');

    fireEvent.pointerOver(document.body, {
      pointerType: 'mouse',
      relatedTarget: trigger,
    });

    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
    expect(trigger).toHaveAttribute('title', '最近项目');
    expect(trigger).not.toHaveAttribute('data-app-title');
  });

  it('does not show a second tooltip for Radix-owned hover targets', () => {
    render(
      <div>
        <NativeTitleTooltipHost />
        <button type="button" data-app-owned-tooltip="" title="Settings">
          Settings
        </button>
      </div>
    );

    const trigger = screen.getByRole('button', { name: 'Settings' });
    fireEvent.pointerOver(trigger, { pointerType: 'mouse' });
    act(() => {
      vi.advanceTimersByTime(NATIVE_TITLE_SHOW_DELAY_MS);
    });

    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
    expect(trigger).not.toHaveAttribute('title');
    expect(trigger).toHaveAttribute('data-app-title', 'Settings');
  });

  it('hides when the pointer leaves the window', () => {
    render(
      <div>
        <NativeTitleTooltipHost />
        <button type="button" title="最近项目">
          项目
        </button>
      </div>
    );

    const trigger = screen.getByRole('button', { name: '项目' });
    fireEvent.pointerOver(trigger, { pointerType: 'mouse' });
    act(() => {
      vi.advanceTimersByTime(NATIVE_TITLE_SHOW_DELAY_MS);
    });
    expect(screen.getByRole('tooltip')).toBeInTheDocument();

    fireEvent.pointerLeave(document.documentElement);
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
    expect(trigger).toHaveAttribute('title', '最近项目');
    expect(trigger).not.toHaveAttribute('data-app-title');
  });

  it('restores native title from data-app-title on keydown, scroll, and pointerdown hide paths', () => {
    render(
      <div>
        <NativeTitleTooltipHost />
        <button type="button" title="刷新">
          刷新
        </button>
      </div>
    );

    const trigger = screen.getByRole('button', { name: '刷新' });

    for (const dismiss of [
      () => fireEvent.keyDown(document, { key: 'Escape' }),
      () => fireEvent.scroll(window),
      () => fireEvent.pointerDown(trigger),
    ]) {
      fireEvent.pointerOver(trigger, { pointerType: 'mouse' });
      act(() => {
        vi.advanceTimersByTime(NATIVE_TITLE_SHOW_DELAY_MS);
      });
      expect(screen.getByRole('tooltip')).toBeInTheDocument();
      expect(trigger).not.toHaveAttribute('title');

      dismiss();
      expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
      expect(trigger).toHaveAttribute('title', '刷新');
      expect(trigger).not.toHaveAttribute('data-app-title');
    }
  });

  it('does not open on touch pointers', () => {
    render(
      <div>
        <NativeTitleTooltipHost />
        <button type="button" title="复制">
          复制
        </button>
      </div>
    );

    fireEvent.pointerOver(screen.getByRole('button', { name: '复制' }), {
      pointerType: 'touch',
    });
    act(() => {
      vi.advanceTimersByTime(NATIVE_TITLE_SHOW_DELAY_MS);
    });

    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '复制' })).toHaveAttribute(
      'title',
      '复制'
    );
  });

  it('keeps a conversation-tab tooltip hidden until its measured width is centered', () => {
    vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(0);
    vi.spyOn(window, 'requestAnimationFrame').mockImplementation(() => 1);

    render(
      <div>
        <NativeTitleTooltipHost />
        <button type="button" title="新会话4">
          新会话4
        </button>
      </div>
    );

    fireEvent.pointerOver(screen.getByRole('button', { name: '新会话4' }), {
      pointerType: 'mouse',
    });
    act(() => {
      vi.advanceTimersByTime(NATIVE_TITLE_SHOW_DELAY_MS);
    });

    const tooltip = screen.getByRole('tooltip', { hidden: true });
    expect(tooltip).toHaveStyle({ visibility: 'hidden' });
    expect(tooltip).not.toHaveAttribute('data-placed');
  });

  it('centers the tooltip on the measured capsule before showing it', () => {
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
      top: 40,
      left: 200,
      width: 92,
      height: 28,
      right: 292,
      bottom: 68,
      x: 200,
      y: 40,
      toJSON() {
        return this;
      },
    } as DOMRect);
    vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(120);
    vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(28);

    render(
      <div>
        <NativeTitleTooltipHost />
        <button type="button" title="新会话4">
          新会话4
        </button>
      </div>
    );

    fireEvent.pointerOver(screen.getByRole('button', { name: '新会话4' }), {
      pointerType: 'mouse',
    });
    act(() => {
      vi.advanceTimersByTime(NATIVE_TITLE_SHOW_DELAY_MS);
    });

    const tooltip = screen.getByRole('tooltip');
    expect(tooltip).toHaveAttribute('data-placed', 'true');
    expect(tooltip).toHaveStyle({ left: '186px', visibility: 'visible' });
  });

  it('does not mount a native surface occlusion hold and hides on pointerout into native child surfaces', () => {
    render(
      <div>
        <NativeTitleTooltipHost />
        <button type="button" title="开发者工具">
          调试
        </button>
      </div>
    );

    const trigger = screen.getByRole('button', { name: '调试' });
    fireEvent.pointerOver(trigger, { pointerType: 'mouse' });
    act(() => {
      vi.advanceTimersByTime(NATIVE_TITLE_SHOW_DELAY_MS);
    });

    const tooltip = screen.getByRole('tooltip');
    expect(tooltip.querySelector('[data-native-surface-occlusion]')).toBeNull();

    fireEvent.pointerOut(trigger, {
      pointerType: 'mouse',
      relatedTarget: null,
    });
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
    expect(trigger).toHaveAttribute('title', '开发者工具');
    expect(trigger).not.toHaveAttribute('data-app-title');
  });

  it('restores native title on window blur and does not strongly retain unmounted elements', () => {
    const { unmount } = render(
      <div>
        <NativeTitleTooltipHost />
        <button type="button" title="保存">
          保存
        </button>
      </div>
    );

    const saveBtn = screen.getByRole('button', { name: '保存' });
    fireEvent.pointerOver(saveBtn, { pointerType: 'mouse' });
    act(() => {
      vi.advanceTimersByTime(NATIVE_TITLE_SHOW_DELAY_MS);
    });
    expect(screen.getByRole('tooltip')).toBeInTheDocument();
    expect(saveBtn).not.toHaveAttribute('title');

    fireEvent.blur(window);
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
    expect(saveBtn).toHaveAttribute('title', '保存');
    expect(saveBtn).not.toHaveAttribute('data-app-title');

    // Create an ephemeral element, hover it so its title is suppressed, then
    // detach it without pointerout. Unmounting the host must not touch the
    // detached element (proving no strong Set<Element> retains it).
    const ephemeral = document.createElement('button');
    ephemeral.type = 'button';
    ephemeral.setAttribute('title', '临时按钮');
    document.body.appendChild(ephemeral);

    fireEvent.pointerOver(ephemeral, { pointerType: 'mouse' });
    expect(ephemeral).not.toHaveAttribute('title');
    expect(ephemeral).toHaveAttribute('data-app-title', '临时按钮');

    ephemeral.remove();
    const setAttributeSpy = vi.spyOn(ephemeral, 'setAttribute');
    const removeAttributeSpy = vi.spyOn(ephemeral, 'removeAttribute');

    unmount();
    expect(setAttributeSpy).not.toHaveBeenCalled();
    expect(removeAttributeSpy).not.toHaveBeenCalled();
  });
});
