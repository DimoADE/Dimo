import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  MAX_DECODED_TIMELINE_IMAGES,
  claimTimelineImage,
  decodeBase64,
  releaseTimelineImage,
  resetTimelineImagesForTests,
  timelineImageHash,
  timelineImageSrc,
} from './timelineImageDecode';
import { decodeBase64ToBlob } from '@/hooks/useFileContent';
import { decodeBase64ToBytes } from '@/hooks/useHostTerminal';

describe('timeline image decode cap', () => {
  afterEach(() => {
    resetTimelineImagesForTests();
    vi.unstubAllGlobals();
  });

  it('accepts only a content-addressed hash', () => {
    expect(timelineImageHash('dimo-image:' + 'a'.repeat(64))).toBe(
      'a'.repeat(64)
    );
    expect(timelineImageHash('dimo-image:../secret')).toBeNull();
    expect(timelineImageHash('C:\\images\\shot.png')).toBeNull();
  });

  it('keeps two decoded images per panel and revokes the oldest', () => {
    const revoke = vi.fn();
    vi.stubGlobal('URL', { createObjectURL: vi.fn(), revokeObjectURL: revoke });
    claimTimelineImage('panel', 'one', 'blob:one', true);
    claimTimelineImage('panel', 'two', 'blob:two', true);
    claimTimelineImage('panel', 'three', 'blob:three', true);

    expect(timelineImageSrc('panel', 'one')).toBeNull();
    expect(timelineImageSrc('panel', 'two')).toBe('blob:two');
    expect(timelineImageSrc('panel', 'three')).toBe('blob:three');
    expect(revoke).toHaveBeenCalledWith('blob:one');
    expect(MAX_DECODED_TIMELINE_IMAGES).toBe(2);

    releaseTimelineImage('panel', 'three');
    expect(revoke).toHaveBeenCalledWith('blob:three');
    expect(timelineImageSrc('panel', 'three')).toBeNull();
  });

  it('handles malformed base64 payloads without throwing across image, file, and terminal decoders', () => {
    const malformed = '!!!not-valid-base64%%%';
    expect(decodeBase64(malformed)).toEqual(new Uint8Array(0));
    expect(decodeBase64ToBlob(malformed, 'image/png')).toBeNull();
    expect(decodeBase64ToBytes(malformed)).toBeNull();

    expect(decodeBase64('SGk=')).toEqual(new Uint8Array([72, 105]));
    expect(decodeBase64ToBytes('SGk=')).toEqual(new Uint8Array([72, 105]));
    const validBlob = decodeBase64ToBlob('SGk=', 'text/plain');
    expect(validBlob).toBeInstanceOf(Blob);
    expect(validBlob?.size).toBe(2);
  });
});
