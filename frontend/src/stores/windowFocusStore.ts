import { create } from 'zustand';

export interface WindowFocusState {
  focused: boolean;
  visible: boolean;
  active: boolean;
  setFocused: (focused: boolean) => void;
  setVisible: (visible: boolean) => void;
  sync: () => void;
}

function readDocumentVisible(): boolean {
  if (typeof document === 'undefined') return true;
  return !document.hidden;
}

function isEmbeddedFrameActive(): boolean {
  if (typeof document === 'undefined') return false;
  const tagName = document.activeElement?.tagName?.toUpperCase();
  return tagName === 'WEBVIEW' || tagName === 'IFRAME';
}

function readDocumentFocused(): boolean {
  if (typeof document === 'undefined') return true;
  if (isEmbeddedFrameActive()) {
    return !document.hidden;
  }
  if (typeof document.hasFocus === 'function') {
    return document.hasFocus();
  }
  return !document.hidden;
}

const initialVisible = readDocumentVisible();
const initialFocused = readDocumentFocused();

export const useWindowFocusStore = create<WindowFocusState>((set) => ({
  focused: initialFocused,
  visible: initialVisible,
  active: initialFocused && initialVisible,
  setFocused: (focused) =>
    set((state) => {
      const active = focused && state.visible;
      if (state.focused === focused && state.active === active) {
        return state;
      }
      return { focused, active };
    }),
  setVisible: (visible) =>
    set((state) => {
      const focused = visible ? state.focused : false;
      const active = focused && visible;
      if (
        state.visible === visible &&
        state.focused === focused &&
        state.active === active
      ) {
        return state;
      }
      return { visible, focused, active };
    }),
  sync: () =>
    set((state) => {
      const visible = readDocumentVisible();
      const focused = visible ? readDocumentFocused() : false;
      const active = focused && visible;
      if (
        state.visible === visible &&
        state.focused === focused &&
        state.active === active
      ) {
        return state;
      }
      return { visible, focused, active };
    }),
}));

let listenersInstalled = false;

export function installWindowFocusListeners(): () => void {
  if (typeof window === 'undefined' || typeof document === 'undefined') {
    return () => {};
  }
  if (listenersInstalled) {
    return () => {};
  }
  listenersInstalled = true;

  let focusSeq = 0;

  const handleFocus = () => {
    focusSeq += 1;
    const visible = readDocumentVisible();
    useWindowFocusStore.setState((state) => {
      const active = visible;
      if (
        state.focused === true &&
        state.visible === visible &&
        state.active === active
      ) {
        return state;
      }
      return { focused: true, visible, active };
    });
  };

  const handleBlur = () => {
    const seq = ++focusSeq;
    queueMicrotask(() => {
      if (seq !== focusSeq) {
        return;
      }
      if (isEmbeddedFrameActive()) {
        return;
      }
      useWindowFocusStore.getState().setFocused(false);
    });
  };

  const handleVisibilityChange = () => {
    focusSeq += 1;
    const visible = readDocumentVisible();
    const focused = visible ? readDocumentFocused() : false;
    useWindowFocusStore.setState((state) => {
      const active = focused && visible;
      if (
        state.visible === visible &&
        state.focused === focused &&
        state.active === active
      ) {
        return state;
      }
      return { visible, focused, active };
    });
  };

  window.addEventListener('focus', handleFocus);
  window.addEventListener('blur', handleBlur);
  document.addEventListener('visibilitychange', handleVisibilityChange);

  useWindowFocusStore.getState().sync();

  return () => {
    window.removeEventListener('focus', handleFocus);
    window.removeEventListener('blur', handleBlur);
    document.removeEventListener('visibilitychange', handleVisibilityChange);
    listenersInstalled = false;
  };
}

installWindowFocusListeners();

export function useWindowFocused(): boolean {
  return useWindowFocusStore((state) => state.active);
}

export function useWindowVisible(): boolean {
  return useWindowFocusStore((state) => state.visible);
}

export function isWindowFocused(): boolean {
  return useWindowFocusStore.getState().active;
}
