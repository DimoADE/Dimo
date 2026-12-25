import { describe, expect, it } from 'vitest';
import { WebTransportError } from '@/lib/transport/webTransportSupport';
import {
  defaultRenderedPreview,
  getFilePreviewKind,
  isAutoPreviewPath,
  isBinaryContentError,
  isBinaryPreviewPath,
  isFileNotFoundError,
  isImagePreviewPath,
  isPdfPreviewPath,
  isVideoPreviewPath,
  MAX_VIDEO_PREVIEW_BYTES,
} from './filePreviewKind';

describe('filePreviewKind', () => {
  it('classifies image preview paths', () => {
    expect(isImagePreviewPath('C:/repo/src-tauri/icons/128x128.png')).toBe(
      true
    );
    expect(getFilePreviewKind('C:/repo/src-tauri/icons/128x128.png')).toBe(
      'image'
    );
  });

  it('classifies binary preview paths', () => {
    expect(isBinaryPreviewPath('C:/repo/src-tauri/icons/icon.icns')).toBe(true);
    expect(getFilePreviewKind('C:/repo/src-tauri/icons/icon.icns')).toBe(
      'binary'
    );
  });

  it('classifies mp4 video preview paths and keeps 20MB limit', () => {
    expect(isVideoPreviewPath('C:/repo/assets/demo.mp4')).toBe(true);
    expect(isVideoPreviewPath('C:/repo/assets/demo.MP4')).toBe(true);
    expect(getFilePreviewKind('C:/repo/assets/demo.mp4')).toBe('video');
    expect(MAX_VIDEO_PREVIEW_BYTES).toBe(20 * 1024 * 1024);
  });

  it('classifies pdf paths and leaves Office rendering to plugins', () => {
    expect(isPdfPreviewPath('C:/repo/docs/spec.pdf')).toBe(true);
    expect(getFilePreviewKind('C:/repo/docs/spec.pdf')).toBe('pdf');
    expect(getFilePreviewKind('C:/repo/docs/spec.doc')).toBe('binary');
  });

  it('leaves extension ownership to plugin file opener contributions', () => {
    expect(getFilePreviewKind('C:/repo/docs/spec.docx')).toBe('binary');
    expect(getFilePreviewKind('C:/repo/docs/data.xlsx')).toBe('binary');
    expect(getFilePreviewKind('C:/repo/docs/deck.PPTX')).toBe('binary');
  });

  it('opens HTML rendered; markdown follows editor settings', () => {
    expect(defaultRenderedPreview('markdown')).toBe(false);
    expect(defaultRenderedPreview('html')).toBe(true);
  });

  it('auto-opens only the files that render without an editor', () => {
    expect(isAutoPreviewPath('C:/repo/docs/page.html')).toBe(true);
    expect(isAutoPreviewPath('C:/repo/docs/page.htm')).toBe(true);
    expect(isAutoPreviewPath('C:/repo/docs/icon.SVG')).toBe(true);
    expect(isAutoPreviewPath('C:\\repo\\docs\\icon.svg')).toBe(true);
  });

  it('leaves other renderable files to the user to open', () => {
    // Images render too, but a screenshot appearing is not a reason for a tab.
    expect(isAutoPreviewPath('C:/repo/docs/shot.png')).toBe(false);
    expect(isAutoPreviewPath('C:/repo/docs/spec.pdf')).toBe(false);
    expect(isAutoPreviewPath('C:/repo/README.md')).toBe(false);
    expect(isAutoPreviewPath('C:/repo/page.html.bak')).toBe(false);
    expect(isAutoPreviewPath(null)).toBe(false);
    expect(isAutoPreviewPath(undefined)).toBe(false);
  });

  it('detects binary-content read errors', () => {
    expect(
      isBinaryContentError(
        'Internal error: Failed to read file icon.icns: stream did not contain valid UTF-8'
      )
    ).toBe(true);
    expect(
      isBinaryContentError('Bad request: Binary file cannot be opened as text')
    ).toBe(true);
    expect(isBinaryContentError('Failed to open project')).toBe(false);
  });

  it('classifies explicit file-not-found errors separately from transport and server failures', () => {
    // Explicit structured 404 / not_found errors
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'File not found: /workspace/missing.md',
          'not_found',
          false,
          'op-1',
          404
        )
      )
    ).toBe(true);
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'file /workspace/dir',
          'not_found',
          false,
          'op-2',
          404
        )
      )
    ).toBe(true);
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'Dimo Server returned HTTP 404',
          'remote_http_error',
          false,
          undefined,
          404
        )
      )
    ).toBe(true);
    expect(isFileNotFoundError({ code: 'not_found', message: 'missing' })).toBe(
      true
    );
    expect(isFileNotFoundError({ code: 'ENOENT', message: 'missing' })).toBe(
      true
    );

    // Unstructured missing-file messages
    expect(
      isFileNotFoundError(new Error('File not found: /workspace/missing.md'))
    ).toBe(true);
    expect(
      isFileNotFoundError(
        new Error('ENOENT: no such file or directory, open /tmp/a.md')
      )
    ).toBe(true);
    expect(
      isFileNotFoundError('The system cannot find the path specified.')
    ).toBe(true);

    // Non-not-found structured errors must NEVER trigger fallback search
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'Dimo Server returned HTTP 500',
          'internal',
          true,
          'op-3',
          500
        )
      )
    ).toBe(false);
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'File not found in server stack trace',
          'internal',
          true,
          'op-4',
          500
        )
      )
    ).toBe(false);
    expect(
      isFileNotFoundError(
        new WebTransportError('Network failure', 'network_error', true)
      )
    ).toBe(false);
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'Dimo Server request timed out after 30000ms',
          'request_timeout',
          true
        )
      )
    ).toBe(false);
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'dimo-server sidecar exited permanently',
          'sidecar_exited',
          false
        )
      )
    ).toBe(false);
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'Invalid JSON in command "read_file_content"',
          'invalid_json',
          true
        )
      )
    ).toBe(false);
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'only absolute paths are accepted',
          'bad_request',
          false,
          'op-5',
          400
        )
      )
    ).toBe(false);
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'Access denied',
          'forbidden',
          false,
          'op-6',
          403
        )
      )
    ).toBe(false);
    expect(
      isFileNotFoundError(
        new WebTransportError(
          'Unknown command',
          'command_not_found',
          false,
          'op-7',
          404
        )
      )
    ).toBe(false);

    // Unstructured non-not-found errors
    expect(isFileNotFoundError(new TypeError('Failed to fetch'))).toBe(false);
    expect(isFileNotFoundError(new Error('HTTP 500'))).toBe(false);
    expect(
      isFileNotFoundError(new Error('Binary files cannot be opened as text'))
    ).toBe(false);
    expect(isFileNotFoundError(null)).toBe(false);
    expect(isFileNotFoundError(undefined)).toBe(false);
  });
});
