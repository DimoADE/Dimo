import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { MouseEvent } from 'react';
import { fileTreeApi } from '../../../lib/api';
import { useBinaryAssetPreview } from '@/hooks/useFileContent';
import {
  deriveFilePreviewAnchor,
  deriveFilePreviewDisplayState,
  deriveFilePreviewSelectionRange,
  getFilePreviewImagePath,
  getFilePreviewInsertionText,
  getFilePreviewKind,
  getFilePreviewSelectionHints,
} from '../file-tree-utils';

export interface FileTreePreviewAnchor {
  top: number;
  left: number;
  arrowTop: number;
  height: number;
}

export interface FileTreePreviewSelection {
  start: number;
  end: number;
}

export interface UseFileTreePreviewOptions {
  workspacePath: string;
  resolvePath: (relativePath: string) => string;
  onInsertText?: (text: string) => void;
}

export function useFileTreePreview({
  workspacePath,
  resolvePath,
  onInsertText,
}: UseFileTreePreviewOptions) {
  const [previewPath, setPreviewPath] = useState<string | null>(null);
  const [previewAnchor, setPreviewAnchor] =
    useState<FileTreePreviewAnchor | null>(null);
  const [previewContent, setPreviewContent] = useState<string>('');
  const [previewTruncated, setPreviewTruncated] = useState(false);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [previewSelection, setPreviewSelection] =
    useState<FileTreePreviewSelection | null>(null);
  const [isDragSelecting, setIsDragSelecting] = useState(false);
  const dragAnchorLineRef = useRef<number | null>(null);
  const dragMovedRef = useRef(false);

  const previewKind = useMemo(
    () => getFilePreviewKind(previewPath),
    [previewPath]
  );

  const previewImagePath = useMemo(
    () =>
      getFilePreviewImagePath({
        previewKind,
        previewPath,
        workspacePath,
      }),
    [previewKind, previewPath, workspacePath]
  );

  const {
    assetUrl: previewImageSrc,
    isLoading: isLoadingPreviewImage,
    error: previewImageError,
  } = useBinaryAssetPreview(previewImagePath);

  const closePreview = useCallback(() => {
    setPreviewPath(null);
    setPreviewAnchor(null);
    setPreviewSelection(null);
    setPreviewContent('');
    setPreviewTruncated(false);
    setPreviewError(null);
    setPreviewLoading(false);
    setIsDragSelecting(false);
    dragAnchorLineRef.current = null;
    dragMovedRef.current = false;
  }, []);

  useEffect(() => {
    closePreview();
  }, [closePreview, workspacePath]);

  useEffect(() => {
    if (!previewPath) {
      return;
    }
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        closePreview();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [previewPath, closePreview]);

  const openPreview = useCallback((path: string, target: HTMLElement) => {
    const rect = target.getBoundingClientRect();
    const anchor = deriveFilePreviewAnchor({
      targetRect: rect,
      viewportWidth: window.innerWidth,
      viewportHeight: window.innerHeight,
    });
    setPreviewPath(path);
    setPreviewAnchor(anchor);
    setPreviewSelection(null);
    setIsDragSelecting(false);
    dragAnchorLineRef.current = null;
    dragMovedRef.current = false;
  }, []);

  // Load file content for preview
  useEffect(() => {
    if (!previewPath) {
      return;
    }
    let cancelled = false;
    if (previewKind === 'image') {
      setPreviewContent('');
      setPreviewTruncated(false);
      setPreviewError(null);
      setPreviewLoading(false);
      return () => {
        cancelled = true;
      };
    }
    setPreviewLoading(true);
    setPreviewError(null);
    const absolutePath = resolvePath(previewPath);
    fileTreeApi
      .readFileWithTruncation(absolutePath)
      .then((response) => {
        if (cancelled) {
          return;
        }
        setPreviewContent(response.content ?? '');
        setPreviewTruncated(Boolean(response.truncated));
      })
      .catch((error) => {
        if (cancelled) {
          return;
        }
        setPreviewError(error instanceof Error ? error.message : String(error));
      })
      .finally(() => {
        if (!cancelled) {
          setPreviewLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [previewKind, previewPath, resolvePath]);

  useEffect(() => {
    if (!isDragSelecting) {
      return;
    }
    const handleMouseUp = () => {
      setIsDragSelecting(false);
      dragAnchorLineRef.current = null;
    };
    window.addEventListener('mouseup', handleMouseUp);
    return () => window.removeEventListener('mouseup', handleMouseUp);
  }, [isDragSelecting]);

  const { loading: effectivePreviewLoading, error: effectivePreviewError } =
    deriveFilePreviewDisplayState({
      previewKind,
      textLoading: previewLoading,
      textError: previewError,
      imageLoading: isLoadingPreviewImage,
      imageError: previewImageError,
    });

  const selectRangeFromAnchor = useCallback((anchor: number, index: number) => {
    setPreviewSelection(deriveFilePreviewSelectionRange(anchor, index));
  }, []);

  const handleSelectLine = useCallback(
    (index: number, event: MouseEvent<HTMLButtonElement>) => {
      if (dragMovedRef.current) {
        dragMovedRef.current = false;
        return;
      }
      if (event.shiftKey && previewSelection) {
        const anchor = previewSelection.start;
        selectRangeFromAnchor(anchor, index);
        return;
      }
      setPreviewSelection({ start: index, end: index });
    },
    [previewSelection, selectRangeFromAnchor]
  );

  const handleLineMouseDown = useCallback(
    (index: number, event: MouseEvent<HTMLButtonElement>) => {
      if (previewKind !== 'text' || event.button !== 0) {
        return;
      }
      event.preventDefault();
      setIsDragSelecting(true);
      const anchor =
        event.shiftKey && previewSelection ? previewSelection.start : index;
      dragAnchorLineRef.current = anchor;
      dragMovedRef.current = false;
      selectRangeFromAnchor(anchor, index);
    },
    [previewKind, previewSelection, selectRangeFromAnchor]
  );

  const handleLineMouseEnter = useCallback(
    (index: number, _event: MouseEvent<HTMLButtonElement>) => {
      if (!isDragSelecting) {
        return;
      }
      const anchor = dragAnchorLineRef.current;
      if (anchor === null) {
        return;
      }
      if (anchor !== index) {
        dragMovedRef.current = true;
      }
      selectRangeFromAnchor(anchor, index);
    },
    [isDragSelecting, selectRangeFromAnchor]
  );

  const handleLineMouseUp = useCallback(() => {
    if (!isDragSelecting) {
      return;
    }
    setIsDragSelecting(false);
    dragAnchorLineRef.current = null;
  }, [isDragSelecting]);

  const selectionHints = useMemo(
    () => getFilePreviewSelectionHints(previewKind),
    [previewKind]
  );

  const handleAddSelection = useCallback(() => {
    if (!onInsertText) {
      return;
    }

    const insertionText = getFilePreviewInsertionText({
      previewKind,
      path: previewPath,
      content: previewContent,
      selection: previewSelection,
    });
    if (!insertionText) {
      return;
    }

    onInsertText(insertionText);
    closePreview();
  }, [
    previewContent,
    previewKind,
    previewPath,
    previewSelection,
    onInsertText,
    closePreview,
  ]);

  const clearPreviewSelection = useCallback(() => {
    setPreviewSelection(null);
  }, []);

  return {
    previewPath,
    previewAnchor,
    previewContent,
    previewTruncated,
    previewKind,
    previewImageSrc,
    previewSelection,
    effectivePreviewLoading,
    effectivePreviewError,
    selectionHints,
    openPreview,
    closePreview,
    handleSelectLine,
    handleLineMouseDown,
    handleLineMouseEnter,
    handleLineMouseUp,
    handleAddSelection,
    clearPreviewSelection,
  };
}
