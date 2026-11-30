import { createContext, useContext } from 'react';

export interface CollaborationSpaceRuntimeSnapshot {
  activeDirectThreadId: string | null;
  selected: { space_id: string; name: string } | null;
  closeAllOverlays: () => void;
  openAssistantDetailsTab: () => void;
  openActiveSpaceDetails?: () => void;
  openSpaceCollectionTab: (spaceId: string, name: string) => void;
  openCreateMemberDialog: () => void;
  openCreateSpaceDialog: () => void;
}

export type CollaborationSpaceListener = () => void;

export interface CollaborationSpaceStore {
  getSnapshot: () => CollaborationSpaceRuntimeSnapshot;
  subscribe: (listener: CollaborationSpaceListener) => () => void;
}

export const CollaborationSpaceStoreContext =
  createContext<CollaborationSpaceStore | null>(null);

export function useHasCollaborationSpaceProvider(): boolean {
  return useContext(CollaborationSpaceStoreContext) !== null;
}

export function useOptionalCollaborationSpaceStore(): CollaborationSpaceStore | null {
  return useContext(CollaborationSpaceStoreContext);
}
