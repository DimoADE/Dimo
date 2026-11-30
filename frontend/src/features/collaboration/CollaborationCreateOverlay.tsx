import type { ReactNode } from 'react';

interface CollaborationCreateOverlayProps {
  surface?: 'thread' | 'canvas';
  fallback?: ReactNode;
}

export function CollaborationCanvasCreateOverlay() {
  return null;
}

export function CollaborationStageCreateOverlay() {
  return null;
}

export function CollaborationCreateOverlay({
  fallback = null,
}: CollaborationCreateOverlayProps) {
  return <>{fallback}</>;
}
