import {
  useCallback,
  useEffect,
  useRef,
  type Dispatch,
  type SetStateAction,
} from 'react';
import type { ExecutorProfileId } from 'shared/types';
import { imagesApi } from '@/lib/api';
import { getInvokeErrorMessage } from '@/lib/errors';
import type { SessionComposerImage } from './SessionComposerInput';
import {
  getUploadedImageApplication,
  revokeComposerImagePreviewUrl,
} from './sessionComposerImages';

export function useSessionComposerImageUpload({
  workspaceId,
  sessionId,
  draftMessage,
  executorProfile,
  saveToScratch,
  setAttachedImages,
  onError,
}: {
  workspaceId: string | null | undefined;
  sessionId: string | null | undefined;
  draftMessage: string;
  executorProfile: ExecutorProfileId | null;
  saveToScratch: (
    message: string,
    executorProfileId: ExecutorProfileId | null,
    images?: string[]
  ) => Promise<void> | void;
  setAttachedImages: Dispatch<SetStateAction<SessionComposerImage[]>>;
  onError?: (message: string) => void;
}) {
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const latestRef = useRef({
    workspaceId,
    sessionId,
    draftMessage,
    executorProfile,
    saveToScratch,
    onError,
  });
  latestRef.current = {
    workspaceId,
    sessionId,
    draftMessage,
    executorProfile,
    saveToScratch,
    onError,
  };

  const handleAttachImages = useCallback(
    async (files: File[]) => {
      if (!workspaceId) return;
      const targetWorkspaceId = workspaceId;
      const targetSessionId = sessionId;
      const isTargetStillActive = () =>
        mountedRef.current &&
        latestRef.current.workspaceId === targetWorkspaceId &&
        latestRef.current.sessionId === targetSessionId;

      for (const file of files) {
        if (!isTargetStillActive()) {
          return;
        }
        try {
          const response = await imagesApi.uploadForAttempt(
            targetWorkspaceId,
            file
          );
          if (!isTargetStillActive()) {
            return;
          }
          const previewUrl = URL.createObjectURL(file);

          setAttachedImages((prev) => {
            if (!isTargetStillActive()) {
              URL.revokeObjectURL(previewUrl);
              return prev;
            }
            const {
              draftMessage: currentDraft,
              executorProfile: currentExecutorProfile,
              saveToScratch: persistScratch,
            } = latestRef.current;
            const nextApplication = getUploadedImageApplication({
              fallbackMessage: currentDraft,
              currentAttachments: prev,
              uploadResponse: response,
              previewUrl,
            });
            if (nextApplication.imageToRevoke) {
              revokeComposerImagePreviewUrl(nextApplication.imageToRevoke);
            }

            void persistScratch(
              nextApplication.scratchMessage,
              currentExecutorProfile,
              nextApplication.scratchImagePaths
            );

            return nextApplication.attachments;
          });
        } catch (error) {
          if (!isTargetStillActive()) {
            return;
          }
          const message = getInvokeErrorMessage(error).trim();
          latestRef.current.onError?.(message || 'Could not attach file');
        }
      }
    },
    [sessionId, setAttachedImages, workspaceId]
  );

  return { handleAttachImages };
}
