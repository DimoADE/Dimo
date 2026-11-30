import type { ReactNode } from 'react';

import {
  useHasCollaborationSpaceProvider,
  useOptionalCollaborationSpaceStore,
  type CollaborationSpaceListener,
  type CollaborationSpaceRuntimeSnapshot,
  type CollaborationSpaceStore,
} from './SpaceStoreContext';
import type { SpaceInitialTarget } from './types';

export {
  useHasCollaborationSpaceProvider,
  useOptionalCollaborationSpaceStore,
  type CollaborationSpaceListener,
  type CollaborationSpaceRuntimeSnapshot,
  type CollaborationSpaceStore,
};

export function OptionalCollaborationSpaceProvider({
  children,
}: {
  enabled: boolean;
  workspaceId: string | null;
  initialTarget?: SpaceInitialTarget | null;
  children: ReactNode;
}) {
  return <>{children}</>;
}

export function CollaborationSpaceProvider({
  children,
}: {
  workspaceId: string | null;
  initialTarget?: SpaceInitialTarget | null;
  children: ReactNode;
}) {
  return <>{children}</>;
}
