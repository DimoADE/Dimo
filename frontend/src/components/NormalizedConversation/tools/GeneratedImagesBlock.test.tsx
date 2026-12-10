import { act, render } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { NormalizedEntry } from 'shared/types';
import { GeneratedImagesBlock } from './GeneratedImagesBlock';

const { hostFileSrcMock, releaseHostFileSrcMock, useImageMetadataMock } =
  vi.hoisted(() => ({
    hostFileSrcMock: vi.fn(),
    releaseHostFileSrcMock: vi.fn(),
    useImageMetadataMock: vi.fn(),
  }));

vi.mock('@/lib/hostAsset', () => ({
  hostFileSrc: hostFileSrcMock,
  releaseHostFileSrc: releaseHostFileSrcMock,
  isDirectBrowserDisplayUrl: () => false,
}));

vi.mock('@/hooks/useImageMetadata', () => ({
  useImageMetadata: useImageMetadataMock,
}));

vi.mock('@/contexts/ImagePreviewContext', () => ({
  useOpenImagePreview: () => vi.fn(),
}));

function makeEntry(): NormalizedEntry {
  return {
    timestamp: null,
    entry_type: {
      type: 'tool_use',
      tool_name: 'generate_image',
      action_type: {
        action: 'tool',
        tool_name: 'generate_image',
        arguments: { prompt: 'A cat' },
        result: {
          type: { type: 'json' },
          value: {
            image_path: '.vibe-images/generated.png',
            status: 'ready',
          },
        },
      },
      status: { status: 'success' },
    },
    content: '',
  };
}

describe('GeneratedImagesBlock', () => {
  beforeEach(() => {
    hostFileSrcMock.mockReset();
    releaseHostFileSrcMock.mockReset();
    useImageMetadataMock.mockReset();
    useImageMetadataMock.mockReturnValue({
      data: {
        proxy_url: '/api/images/generated.png',
        file_name: 'generated.png',
        format: 'png',
        size_bytes: 1234,
      },
      isLoading: false,
    });
  });

  it('calls releaseHostFileSrc exactly once when unmounted before hostFileSrc resolves', async () => {
    let resolveHostSrc!: (value: string) => void;
    hostFileSrcMock.mockReturnValue(
      new Promise<string>((resolve) => {
        resolveHostSrc = resolve;
      })
    );

    const { unmount } = render(
      <GeneratedImagesBlock entry={makeEntry()} taskAttemptId="ws-1" />
    );

    expect(hostFileSrcMock).toHaveBeenCalledTimes(1);
    expect(hostFileSrcMock).toHaveBeenCalledWith('/api/images/generated.png');

    // Unmount while hostFileSrc is still pending: cleanup must NOT release yet.
    unmount();
    expect(releaseHostFileSrcMock).not.toHaveBeenCalled();

    // When the pending promise settles after cancel, it must release exactly once.
    await act(async () => {
      resolveHostSrc('blob:generated-preview');
      await Promise.resolve();
    });

    expect(releaseHostFileSrcMock).toHaveBeenCalledTimes(1);
    expect(releaseHostFileSrcMock).toHaveBeenCalledWith(
      '/api/images/generated.png'
    );
  });

  it('calls releaseHostFileSrc exactly once when unmounted after hostFileSrc resolves', async () => {
    hostFileSrcMock.mockResolvedValue('blob:generated-preview');

    const { unmount } = render(
      <GeneratedImagesBlock entry={makeEntry()} taskAttemptId="ws-1" />
    );

    await act(async () => {
      await Promise.resolve();
    });

    expect(releaseHostFileSrcMock).not.toHaveBeenCalled();

    unmount();
    expect(releaseHostFileSrcMock).toHaveBeenCalledTimes(1);
    expect(releaseHostFileSrcMock).toHaveBeenCalledWith(
      '/api/images/generated.png'
    );
  });
});
