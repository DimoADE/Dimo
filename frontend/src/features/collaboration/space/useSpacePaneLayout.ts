import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MutableRefObject,
  type PointerEvent as ReactPointerEvent,
} from 'react';

import { useCollaborationArrangement } from '@/lib/layoutArrangement';
import type { Space } from './types';
import { VIRTUAL_DEFAULT_SPACE_ID } from '../spaceModel';

export interface UseSpacePaneLayoutParams {
  phone: boolean;
  isSpacesVisible: boolean;
  isThreadVisible: boolean;
  isPreviewVisible: boolean;
  setHasOpenedSpaceThread: (value: boolean) => void;
  setHasMountedPreviewTabs: (value: boolean) => void;
  selected: Space | null;
  selectedId: string;
  spaces: Space[];
  error: string;
  hasActiveOverlay: boolean;
  hasMountedPreviewTabs: boolean;
  paneResizeCleanupRef: MutableRefObject<(() => void) | null>;
}

export function useSpacePaneLayout({
  phone,
  isSpacesVisible,
  isThreadVisible,
  isPreviewVisible,
  setHasOpenedSpaceThread,
  setHasMountedPreviewTabs,
  selected,
  selectedId,
  spaces,
  error,
  hasActiveOverlay,
  hasMountedPreviewTabs,
  paneResizeCleanupRef,
}: UseSpacePaneLayoutParams) {
  const spacesPaneRef = useRef<HTMLElement | null>(null);
  const previewPaneRef = useRef<HTMLElement | null>(null);
  const [spacesPaneWidth, setSpacesPaneWidth] = useState<number | null>(null);
  const [previewPaneWidth, setPreviewPaneWidth] = useState<number | null>(null);
  const [isResizingPane, setIsResizingPane] = useState(false);

  const isDefaultVirtualSpaceSelected =
    spaces.length === 0 && selectedId === VIRTUAL_DEFAULT_SPACE_ID;
  const hasOpenedSpaceThread =
    Boolean(selected) || isDefaultVirtualSpaceSelected;
  const hasThread =
    Boolean(error) ||
    hasActiveOverlay ||
    (hasOpenedSpaceThread && isThreadVisible);
  const showSpaces = isSpacesVisible && (!phone || !hasActiveOverlay);
  const showPreview = hasMountedPreviewTabs && isPreviewVisible;

  const collaborationArrangement = useCollaborationArrangement();
  const orderedZones = useMemo(
    () =>
      [
        collaborationArrangement.left,
        collaborationArrangement.center,
        collaborationArrangement.right,
      ] as const,
    [collaborationArrangement]
  );
  const visibleOrderedZones = useMemo(
    () =>
      orderedZones.filter((zone) =>
        zone === 'spaces'
          ? showSpaces
          : zone === 'thread'
            ? hasThread
            : showPreview
      ),
    [hasThread, orderedZones, showPreview, showSpaces]
  );
  const shellGridTemplateColumns = useMemo(() => {
    if (visibleOrderedZones.length <= 1) return 'minmax(0, 1fr)';
    return visibleOrderedZones
      .map((zone) => {
        if (zone === 'spaces') {
          return 'var(--collaboration-spaces-width, 16.65rem)';
        }
        if (zone === 'thread') {
          return 'minmax(0, 1fr)';
        }
        return hasThread
          ? 'var(--collaboration-preview-width, minmax(22rem, 1.05fr))'
          : 'minmax(0, 1fr)';
      })
      .join(' ');
  }, [hasThread, visibleOrderedZones]);

  const spacesOrder = orderedZones.indexOf('spaces');
  const threadOrder = orderedZones.indexOf('thread');
  const previewOrder = orderedZones.indexOf('preview');
  const spacesResizerSide: 'left' | 'right' = hasThread
    ? spacesOrder < threadOrder
      ? 'right'
      : 'left'
    : spacesOrder < previewOrder
      ? 'right'
      : 'left';
  const previewResizerSide: 'left' | 'right' =
    previewOrder < threadOrder ? 'right' : 'left';
  const spacesResizerSideRef = useRef<'left' | 'right'>(spacesResizerSide);
  spacesResizerSideRef.current = spacesResizerSide;
  const previewResizerSideRef = useRef<'left' | 'right'>(previewResizerSide);
  previewResizerSideRef.current = previewResizerSide;

  useEffect(() => {
    setHasOpenedSpaceThread(hasOpenedSpaceThread);
  }, [hasOpenedSpaceThread, setHasOpenedSpaceThread]);

  useEffect(() => {
    setHasMountedPreviewTabs(hasMountedPreviewTabs);
  }, [hasMountedPreviewTabs, setHasMountedPreviewTabs]);

  const handleSpacesResizePointerDown = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      const startX = event.clientX;
      const measured =
        spacesPaneRef.current?.getBoundingClientRect().width ?? 0;
      const startWidth = spacesPaneWidth ?? (measured > 0 ? measured : 266);
      setIsResizingPane(true);

      const handleMove = (moveEvent: PointerEvent) => {
        const delta =
          spacesResizerSideRef.current === 'right'
            ? moveEvent.clientX - startX
            : startX - moveEvent.clientX;
        const nextWidth = Math.min(
          Math.max(Math.round(startWidth + delta), 180),
          640
        );
        setSpacesPaneWidth(nextWidth);
      };

      const handleUp = () => {
        if (paneResizeCleanupRef.current === handleUp) {
          paneResizeCleanupRef.current = null;
        }
        setIsResizingPane(false);
        window.removeEventListener('pointermove', handleMove);
        window.removeEventListener('pointerup', handleUp);
        window.removeEventListener('pointercancel', handleUp);
      };

      paneResizeCleanupRef.current?.();
      paneResizeCleanupRef.current = handleUp;
      window.addEventListener('pointermove', handleMove);
      window.addEventListener('pointerup', handleUp);
      window.addEventListener('pointercancel', handleUp);
    },
    [paneResizeCleanupRef, spacesPaneWidth]
  );

  const handlePreviewResizePointerDown = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      const startX = event.clientX;
      const measured =
        previewPaneRef.current?.getBoundingClientRect().width ?? 0;
      const startWidth = previewPaneWidth ?? (measured > 0 ? measured : 420);
      setIsResizingPane(true);

      const handleMove = (moveEvent: PointerEvent) => {
        const delta =
          previewResizerSideRef.current === 'right'
            ? moveEvent.clientX - startX
            : startX - moveEvent.clientX;
        const nextWidth = Math.min(
          Math.max(Math.round(startWidth + delta), 240),
          960
        );
        setPreviewPaneWidth(nextWidth);
      };

      const handleUp = () => {
        if (paneResizeCleanupRef.current === handleUp) {
          paneResizeCleanupRef.current = null;
        }
        setIsResizingPane(false);
        window.removeEventListener('pointermove', handleMove);
        window.removeEventListener('pointerup', handleUp);
        window.removeEventListener('pointercancel', handleUp);
      };

      paneResizeCleanupRef.current?.();
      paneResizeCleanupRef.current = handleUp;
      window.addEventListener('pointermove', handleMove);
      window.addEventListener('pointerup', handleUp);
      window.addEventListener('pointercancel', handleUp);
    },
    [paneResizeCleanupRef, previewPaneWidth]
  );

  return {
    spacesPaneRef,
    previewPaneRef,
    spacesPaneWidth,
    setSpacesPaneWidth,
    previewPaneWidth,
    setPreviewPaneWidth,
    isResizingPane,
    setIsResizingPane,
    isDefaultVirtualSpaceSelected,
    hasOpenedSpaceThread,
    hasThread,
    showSpaces,
    showPreview,
    collaborationArrangement,
    orderedZones,
    visibleOrderedZones,
    shellGridTemplateColumns,
    spacesOrder,
    threadOrder,
    previewOrder,
    spacesResizerSide,
    previewResizerSide,
    spacesResizerSideRef,
    previewResizerSideRef,
    handleSpacesResizePointerDown,
    handlePreviewResizePointerDown,
  };
}
