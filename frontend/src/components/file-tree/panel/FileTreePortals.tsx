import { Suspense, lazy } from 'react';
import type { MouseEvent } from 'react';
import { createPortal } from 'react-dom';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import type {
  FilePreviewKind,
  FileTreeContextMenuHeader,
} from '../file-tree-utils';
import type { FileTreeDragOverlayState } from './useFileTreeDragAndDrop';
import type {
  FileTreeContextMenuState,
  FileTreeMenuAnchor,
} from './useFileTreeMenus';
import type {
  FileTreePreviewAnchor,
  FileTreePreviewSelection,
} from './useFileTreePreview';

const LazyFilePreviewPopover = lazy(() =>
  import('../FilePreviewPopover').then((module) => ({
    default: module.FilePreviewPopover,
  }))
);

export interface FileTreePortalsProps {
  moreMenuAnchor: FileTreeMenuAnchor | null;
  moreMenuItems: ProductContextMenuItem[];
  onCloseMoreMenu: () => void;
  contextMenu: FileTreeContextMenuState | null;
  contextMenuHeader: FileTreeContextMenuHeader | null;
  contextMenuItems: ProductContextMenuItem[];
  onCloseContextMenu: () => void;
  previewPath: string | null;
  previewAnchor: FileTreePreviewAnchor | null;
  previewAbsolutePath: string | null;
  previewContent: string;
  previewTruncated: boolean;
  previewKind: FilePreviewKind;
  previewImageSrc: string | null;
  previewSelection: FileTreePreviewSelection | null;
  effectivePreviewLoading: boolean;
  effectivePreviewError: string | null;
  selectionHints: string[];
  onSelectLine: (index: number, event: MouseEvent<HTMLButtonElement>) => void;
  onLineMouseDown: (
    index: number,
    event: MouseEvent<HTMLButtonElement>
  ) => void;
  onLineMouseEnter: (
    index: number,
    event: MouseEvent<HTMLButtonElement>
  ) => void;
  onLineMouseUp: () => void;
  onClearPreviewSelection: () => void;
  onAddSelection: () => void;
  onClosePreview: () => void;
  dragOverlay: FileTreeDragOverlayState | null;
}

export function FileTreePortals({
  moreMenuAnchor,
  moreMenuItems,
  onCloseMoreMenu,
  contextMenu,
  contextMenuHeader,
  contextMenuItems,
  onCloseContextMenu,
  previewPath,
  previewAnchor,
  previewAbsolutePath,
  previewContent,
  previewTruncated,
  previewKind,
  previewImageSrc,
  previewSelection,
  effectivePreviewLoading,
  effectivePreviewError,
  selectionHints,
  onSelectLine,
  onLineMouseDown,
  onLineMouseEnter,
  onLineMouseUp,
  onClearPreviewSelection,
  onAddSelection,
  onClosePreview,
  dragOverlay,
}: FileTreePortalsProps) {
  return (
    <>
      {moreMenuAnchor ? (
        <ProductContextMenu
          x={moreMenuAnchor.x}
          y={moreMenuAnchor.y}
          items={moreMenuItems}
          itemRole="button"
          onClose={onCloseMoreMenu}
        />
      ) : null}
      {contextMenu ? (
        <ProductContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          header={contextMenuHeader ?? undefined}
          items={contextMenuItems}
          itemRole="button"
          onClose={onCloseContextMenu}
        />
      ) : null}
      {previewPath && previewAnchor && previewAbsolutePath
        ? createPortal(
            <Suspense fallback={null}>
              <LazyFilePreviewPopover
                path={previewPath}
                absolutePath={previewAbsolutePath}
                content={previewContent}
                truncated={previewTruncated}
                previewKind={previewKind}
                imageSrc={previewImageSrc}
                selection={previewSelection}
                onSelectLine={onSelectLine}
                onLineMouseDown={onLineMouseDown}
                onLineMouseEnter={onLineMouseEnter}
                onLineMouseUp={onLineMouseUp}
                onClearSelection={onClearPreviewSelection}
                onAddSelection={onAddSelection}
                onClose={onClosePreview}
                selectionHints={selectionHints}
                style={{
                  position: 'fixed',
                  top: previewAnchor.top,
                  left: previewAnchor.left,
                  width: 640,
                  maxHeight: previewAnchor.height,
                  ['--file-preview-arrow-top' as string]: `${previewAnchor.arrowTop}px`,
                }}
                isLoading={effectivePreviewLoading}
                error={effectivePreviewError}
              />
            </Suspense>,
            document.body
          )
        : null}
      {dragOverlay
        ? createPortal(
            <div
              className="pointer-events-none fixed left-0 top-0 z-[10060] rounded-md border border-border/80 bg-popover px-2 py-1 text-xs text-popover-foreground shadow-xl"
              style={{
                transform: `translate3d(${dragOverlay.x + 12}px, ${dragOverlay.y + 12}px, 0)`,
                willChange: 'transform',
              }}
            >
              {dragOverlay.payload.kind === 'directory' ? 'Folder: ' : 'File: '}
              {dragOverlay.payload.fileName}
            </div>,
            document.body
          )
        : null}
    </>
  );
}
