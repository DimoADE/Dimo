import { useCallback, useRef } from 'react';

import {
  INITIAL_SPACE_SESSION_STATE,
  type SpaceSessionState,
} from '../spaceModel';
import type { SidebarDropTarget, SpaceInitialTarget } from './types';

export function useStableCallback<Args extends unknown[], R>(
  fn: (...args: Args) => R
): (...args: Args) => R {
  const ref = useRef(fn);
  ref.current = fn;
  return useCallback((...args: Args) => ref.current(...args), []);
}

export function isSameSidebarDropTarget(
  left: SidebarDropTarget,
  right: SidebarDropTarget
): boolean {
  if (left === right) return true;
  if (!left || !right || left.kind !== right.kind) return false;
  if (left.kind === 'supervisor') return true;
  if (left.kind === 'section' && right.kind === 'section') {
    return left.sectionId === right.sectionId;
  }
  if (
    (left.kind === 'space' && right.kind === 'space') ||
    (left.kind === 'blocked' && right.kind === 'blocked')
  ) {
    return left.spaceId === right.spaceId;
  }
  return false;
}

export function buildScopedSpaceSessionState(
  target: SpaceInitialTarget | null | undefined
): SpaceSessionState | null {
  if (!target) return null;
  if (target.targetType === 'direct') {
    const directThreadId =
      target.threadId ||
      (target.memberId
        ? `direct:${target.memberId}`
        : target.conversationId
          ? `direct:${target.conversationId}`
          : '');
    const paneId = directThreadId || target.spaceId || '';
    const memberKey = `${paneId}:${target.conversationId || target.memberId || target.memberNickname || ''}`;
    return {
      ...INITIAL_SPACE_SESSION_STATE,
      selectedId: paneId,
      selectedMemberKey: memberKey,
      activeDirect: directThreadId
        ? {
            spaceId: paneId,
            memberKey,
            threadId: directThreadId,
            name: target.memberNickname || '',
          }
        : null,
    };
  }
  const groupSpaceId = target.spaceId || target.threadId || '';
  return {
    ...INITIAL_SPACE_SESSION_STATE,
    selectedId: groupSpaceId,
    expanded: groupSpaceId ? { [groupSpaceId]: true } : {},
  };
}

export type DraggingMemberState = {
  fromSpaceId: string;
  conversationId: string;
  nickname: string;
  memberId?: string;
} | null;

export type SupervisorOverrideState = {
  workspace: string;
  active: boolean;
  memberRef: string | null;
};

export type ContextMenuState<Item> = {
  x: number;
  y: number;
  items: Item[];
} | null;
