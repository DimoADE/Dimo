import { describe, expect, it } from 'vitest';
import {
  safeAtob,
  safeBase64ToBytes,
  safeDecodeURIComponent,
  safeJsonParse,
  tryDecodeURIComponent,
} from './safeDecode';

describe('safeDecode', () => {
  it('decodes valid URI components and falls back safely on malformed percent-encoding', () => {
    expect(safeDecodeURIComponent('hello%20world')).toBe('hello world');
    expect(safeDecodeURIComponent('file://%E0%A4%A')).toBe('file://%E0%A4%A');
    expect(safeDecodeURIComponent('file://%E0%A4%A', 'fallback')).toBe(
      'fallback'
    );

    expect(tryDecodeURIComponent('hello%20world')).toBe('hello world');
    expect(tryDecodeURIComponent('file://%E0%A4%A')).toBeNull();
  });

  it('decodes valid base64 and returns null on malformed base64 payloads', () => {
    expect(safeAtob('SGk=')).toBe('Hi');
    expect(safeAtob('!!!not-valid-base64%%%')).toBeNull();

    expect(safeBase64ToBytes('SGk=')).toEqual(new Uint8Array([72, 105]));
    expect(safeBase64ToBytes('!!!not-valid-base64%%%')).toBeNull();
  });

  it('parses valid JSON and returns structured failure on malformed JSON', () => {
    const valid = safeJsonParse<{ ok: number }>('{"ok":42}');
    expect(valid).toEqual({ ok: true, value: { ok: 42 } });

    const invalid = safeJsonParse('{broken json');
    expect(invalid.ok).toBe(false);
    if (!invalid.ok) {
      expect(invalid.error).toBeInstanceOf(Error);
    }
  });
});
