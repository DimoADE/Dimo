import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  isWindowFocused,
  useWindowFocused,
  useWindowFocusStore,
} from './windowFocusStore';

describe('windowFocusStore', () => {
  beforeEach(() => {
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
    Object.defineProperty(document, 'hidden', {
      configurable: true,
      value: false,
    });
    act(() => {
      useWindowFocusStore.getState().sync();
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    Object.defineProperty(document, 'hidden', {
      configurable: true,
      value: false,
    });
    act(() => {
      useWindowFocusStore.getState().sync();
    });
  });

  it('tracks focus and blur window events', async () => {
    const { result } = renderHook(() => useWindowFocused());
    expect(result.current).toBe(true);
    expect(isWindowFocused()).toBe(true);

    await act(async () => {
      window.dispatchEvent(new Event('blur'));
      await Promise.resolve();
    });
    expect(result.current).toBe(false);
    expect(isWindowFocused()).toBe(false);

    act(() => {
      window.dispatchEvent(new Event('focus'));
    });
    expect(result.current).toBe(true);
    expect(isWindowFocused()).toBe(true);
  });

  it('does not treat blur into an embedded <webview> or <iframe> as losing window focus', async () => {
    const { result } = renderHook(() => useWindowFocused());
    expect(result.current).toBe(true);

    const webview = document.createElement('webview');
    webview.tabIndex = 0;
    document.body.appendChild(webview);
    webview.focus();

    await act(async () => {
      window.dispatchEvent(new Event('blur'));
      await Promise.resolve();
    });
    expect(result.current).toBe(true);
    expect(isWindowFocused()).toBe(true);

    const iframe = document.createElement('iframe');
    iframe.tabIndex = 0;
    document.body.appendChild(iframe);
    iframe.focus();

    await act(async () => {
      window.dispatchEvent(new Event('blur'));
      await Promise.resolve();
    });
    expect(result.current).toBe(true);
    expect(isWindowFocused()).toBe(true);

    webview.remove();
    iframe.remove();
  });

  it('pauses when document becomes hidden and syncs focus when visible again', () => {
    const { result } = renderHook(() => useWindowFocused());
    expect(result.current).toBe(true);

    Object.defineProperty(document, 'hidden', {
      configurable: true,
      value: true,
    });
    act(() => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    expect(result.current).toBe(false);
    expect(useWindowFocusStore.getState().visible).toBe(false);

    Object.defineProperty(document, 'hidden', {
      configurable: true,
      value: false,
    });
    vi.spyOn(document, 'hasFocus').mockReturnValue(false);
    act(() => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    expect(result.current).toBe(false);

    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
    act(() => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    expect(result.current).toBe(true);
  });
});
