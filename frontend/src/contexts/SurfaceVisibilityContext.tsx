import { createContext, useContext, type ReactNode } from 'react';

const SurfaceVisibilityContext = createContext<boolean>(true);

/**
 * Tracks whether an ancestor surface (such as KeepAliveSurface or a timeline
 * container) is visibly active. Descendants combine parent visibility with
 * their own local visibility using logical AND.
 */
export function SurfaceVisibilityProvider({
  visible,
  children,
}: {
  visible: boolean;
  children: ReactNode;
}) {
  const parentVisible = useContext(SurfaceVisibilityContext);
  return (
    <SurfaceVisibilityContext.Provider value={parentVisible && visible}>
      {children}
    </SurfaceVisibilityContext.Provider>
  );
}

export function useSurfaceVisible(): boolean {
  return useContext(SurfaceVisibilityContext);
}
