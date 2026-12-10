import { act, render } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { SurfaceVisibilityProvider } from '@/contexts/SurfaceVisibilityContext';
import { useWindowFocusStore } from '@/stores/windowFocusStore';
import { MemberBotAvatar, deriveMemberBotAvatar } from './MemberBotAvatar';

describe('MemberBotAvatar session motion', () => {
  afterEach(() => {
    vi.useRealTimers();
    act(() => {
      useWindowFocusStore.getState().setFocused(true);
      useWindowFocusStore.getState().setVisible(true);
    });
  });

  it('defaults to non-animated with no idle blink class', () => {
    const { getByTestId } = render(
      <MemberBotAvatar
        config={deriveMemberBotAvatar('小A')}
        data-testid="default-avatar"
      />
    );
    const avatar = getByTestId('default-avatar');
    expect(avatar).not.toHaveClass('collaboration-bot-avatar--animated');
    expect(avatar).not.toHaveClass('collaboration-bot-avatar--idle-blink');
    expect(avatar).toHaveAttribute('data-bot-emote', 'idle');
  });

  it('stays static when sessionActive is off', () => {
    const { getByTestId } = render(
      <MemberBotAvatar
        config={deriveMemberBotAvatar('小A')}
        animated={false}
        sessionActive={false}
        data-testid="message-avatar"
      />
    );
    const avatar = getByTestId('message-avatar');
    expect(avatar).toHaveAttribute('data-bot-session-active', 'false');
    expect(avatar).not.toHaveClass('collaboration-bot-avatar--animated');
    expect(avatar).not.toHaveClass('collaboration-bot-avatar--idle-blink');
    expect(avatar).not.toHaveAttribute('data-bot-animation-nonce');
  });

  it('animates automatically when sessionActive is true while explicit animated={false} still forces static', () => {
    const config = deriveMemberBotAvatar('小A');
    const { getByTestId } = render(
      <>
        <MemberBotAvatar
          config={config}
          sessionActive
          data-testid="active-default-avatar"
        />
        <MemberBotAvatar
          config={config}
          sessionActive
          animated={false}
          data-testid="active-forced-static-avatar"
        />
      </>
    );

    const activeDefault = getByTestId('active-default-avatar');
    expect(activeDefault).toHaveClass('collaboration-bot-avatar--animated');
    expect(activeDefault.getAttribute('data-bot-emote')).not.toBe('idle');

    const forcedStatic = getByTestId('active-forced-static-avatar');
    expect(forcedStatic).not.toHaveClass('collaboration-bot-avatar--animated');
    expect(forcedStatic).toHaveAttribute('data-bot-emote', 'idle');
  });

  it('gates emote timers on SurfaceVisibilityProvider and window focus', async () => {
    vi.useFakeTimers();
    const config = deriveMemberBotAvatar('小A');
    const { getByTestId, rerender } = render(
      <SurfaceVisibilityProvider visible={false}>
        <MemberBotAvatar
          config={config}
          animated
          sessionActive
          data-testid="gated-avatar"
        />
      </SurfaceVisibilityProvider>
    );

    const avatar = getByTestId('gated-avatar');
    expect(avatar).not.toHaveClass('collaboration-bot-avatar--animated');
    expect(avatar).toHaveAttribute('data-bot-emote', 'idle');

    rerender(
      <SurfaceVisibilityProvider visible>
        <MemberBotAvatar
          config={config}
          animated
          sessionActive
          data-testid="gated-avatar"
        />
      </SurfaceVisibilityProvider>
    );
    expect(avatar).toHaveClass('collaboration-bot-avatar--animated');
    expect(avatar.getAttribute('data-bot-emote')).not.toBe('idle');

    await act(async () => {
      window.dispatchEvent(new Event('blur'));
      await Promise.resolve();
    });
    expect(avatar).not.toHaveClass('collaboration-bot-avatar--animated');
    expect(avatar).toHaveAttribute('data-bot-emote', 'idle');
  });

  it('gives working instances independent animation nonces', () => {
    const config = deriveMemberBotAvatar('小A');
    const { getByTestId } = render(
      <>
        <MemberBotAvatar
          config={config}
          sessionActive
          data-testid="sidebar-avatar"
        />
        <MemberBotAvatar
          config={config}
          sessionActive
          data-testid="header-avatar"
        />
        <MemberBotAvatar
          config={config}
          sessionActive
          data-testid="working-avatar"
        />
      </>
    );
    const nonces = [
      getByTestId('sidebar-avatar').getAttribute('data-bot-animation-nonce'),
      getByTestId('header-avatar').getAttribute('data-bot-animation-nonce'),
      getByTestId('working-avatar').getAttribute('data-bot-animation-nonce'),
    ];
    expect(nonces.every((nonce) => Boolean(nonce))).toBe(true);
    expect(new Set(nonces).size).toBe(3);
  });
});
