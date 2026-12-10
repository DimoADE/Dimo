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

  it('tracks focus and blur window events', () => {
    const { result } = renderHook(() => useWindowFocused());
    expect(result.current).toBe(true);
    expect(isWindowFocused()).toBe(true);

    act(() => {
      window.dispatchEvent(new Event('blur'));
    });
    expect(result.current).toBe(false);
    expect(isWindowFocused()).toBe(false);

    act(() => {
      window.dispatchEvent(new Event('focus'));
    });
    expect(result.current).toBe(true);
    expect(isWindowFocused()).toBe(true);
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
