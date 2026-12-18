import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';

import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  convertFileSrcToAssetUrl,
  decodeAssetUrlPath,
} from '../shared/ipcContract';
import {
  APP_CONTENT_SECURITY_POLICY,
  PreviewAssetScope,
  VisualDocumentStore,
  handleAppProtocolRequestAsync,
  handleAssetProtocolRequestAsync,
  handleVisualProtocolRequestAsync,
  isBlockedPreviewAssetPath,
  isValidAbsolutePath,
  mimeTypeForPath,
  parseByteRange,
  resolveAppDistFileAsync,
  stripWindowsVerbatimPrefix,
  toSafeWebStream,
} from './protocol';

const tempDirs: string[] = [];

function makeTempDir(prefix: string): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

afterEach(() => {
  vi.restoreAllMocks();
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

describe('asset URL encoding & decoding', () => {
  it('round-trips Windows drive paths with spaces, CJK, #, ?, and % while keeping relative URL resolution', () => {
    const winPath = 'C:\\Users\\Alice\\My Folder\\测试 #1?v=100%\\index.html';
    const url = convertFileSrcToAssetUrl(winPath);
    expect(url.startsWith('dimo-asset://localhost/')).toBe(true);
    expect(decodeAssetUrlPath(url, 'win32')).toBe(winPath);

    // Relative links inside previewed HTML must resolve within the same folder.
    const relativeScript = new URL('./assets/app.js', url).toString();
    expect(decodeAssetUrlPath(relativeScript, 'win32')).toBe(
      'C:\\Users\\Alice\\My Folder\\测试 #1?v=100%\\assets\\app.js'
    );
  });

  it('round-trips POSIX and Windows UNC paths', () => {
    const posixPath = '/Users/alice/my project/chart #2.svg';
    const posixUrl = convertFileSrcToAssetUrl(posixPath);
    expect(decodeAssetUrlPath(posixUrl, 'darwin')).toBe(posixPath);

    const uncPath = '\\\\fileserver\\share\\reports\\summary 2026.html';
    const uncUrl = convertFileSrcToAssetUrl(uncPath);
    expect(uncUrl.startsWith('dimo-asset://localhost/__unc__/')).toBe(true);
    expect(decodeAssetUrlPath(uncUrl, 'win32')).toBe(uncPath);
  });

  it('rejects non-localhost hosts and null bytes', () => {
    expect(decodeAssetUrlPath('dimo-asset://evil.com/etc/passwd', 'linux')).toBeNull();
    expect(decodeAssetUrlPath('dimo-asset://localhost/foo%00bar', 'linux')).toBeNull();
  });
});

describe('PreviewAssetScope & Windows path normalization', () => {
  it('strips Windows verbatim prefixes and rejects Windows drive-relative paths', () => {
    expect(stripWindowsVerbatimPrefix('\\\\?\\C:\\Users\\Alice\\a.txt', 'win32')).toBe(
      'C:\\Users\\Alice\\a.txt'
    );
    expect(
      stripWindowsVerbatimPrefix('\\\\?\\UNC\\fileserver\\share\\a.txt', 'win32')
    ).toBe('\\\\fileserver\\share\\a.txt');
    expect(stripWindowsVerbatimPrefix('/etc/hosts', 'linux')).toBe('/etc/hosts');

    expect(isValidAbsolutePath('C:\\Users\\Alice', 'win32')).toBe(true);
    expect(isValidAbsolutePath('C:/Users/Alice', 'win32')).toBe(true);
    expect(isValidAbsolutePath('\\\\?\\C:\\Users\\Alice', 'win32')).toBe(true);
    expect(isValidAbsolutePath('\\\\?\\UNC\\srv\\share\\file.txt', 'win32')).toBe(true);
    expect(isValidAbsolutePath('\\\\srv\\share\\file.txt', 'win32')).toBe(true);
    // Drive-relative paths on Windows are NOT absolute.
    expect(isValidAbsolutePath('/foo', 'win32')).toBe(false);
    expect(isValidAbsolutePath('\\foo', 'win32')).toBe(false);
    expect(isValidAbsolutePath('C:foo', 'win32')).toBe(false);
    expect(isValidAbsolutePath('relative\\file.txt', 'win32')).toBe(false);
    expect(isValidAbsolutePath('/foo', 'linux')).toBe(true);
  });

  it('allows explicitly granted files and directories while rejecting siblings, drive-relative paths, and unallowed paths', async () => {
    const root = makeTempDir('dimo-scope-');
    const allowedDir = path.join(root, 'preview');
    const siblingDir = path.join(root, 'preview-evil');
    fs.mkdirSync(allowedDir, { recursive: true });
    fs.mkdirSync(siblingDir, { recursive: true });

    const insideFile = path.join(allowedDir, 'index.html');
    const siblingFile = path.join(siblingDir, 'secret.txt');
    const singleFile = path.join(root, 'single.png');
    fs.writeFileSync(insideFile, '<h1>ok</h1>');
    fs.writeFileSync(siblingFile, 'secret');
    fs.writeFileSync(singleFile, 'png');

    const scope = new PreviewAssetScope();
    expect(scope.isAllowed(insideFile)).toBe(false);
    expect(scope.isAllowed(singleFile)).toBe(false);

    scope.allow({ directories: [allowedDir] });
    expect(scope.isAllowed(insideFile)).toBe(true);
    expect(await scope.isAllowedAsync(insideFile)).toBe(true);
    expect(scope.isAllowed(siblingFile)).toBe(false);
    expect(scope.isAllowed(path.join(allowedDir, '..', 'preview-evil', 'secret.txt'))).toBe(
      false
    );
    expect(scope.isAllowed(singleFile)).toBe(false);

    scope.allow({ path: singleFile });
    expect(scope.isAllowed(singleFile)).toBe(true);

    if (process.platform === 'win32') {
      const verbatimDir = `\\\\?\\${allowedDir}`;
      const verbatimInside = `\\\\?\\${insideFile}`;
      const verbatimSingle = `\\\\?\\${singleFile}`;

      expect(scope.isAllowed(verbatimInside)).toBe(true);
      expect(await scope.isAllowedAsync(verbatimInside)).toBe(true);
      expect(scope.isAllowed(verbatimSingle)).toBe(true);

      const verbatimScope = new PreviewAssetScope('win32');
      verbatimScope.allow({ directories: [verbatimDir] });
      expect(verbatimScope.isAllowed(insideFile)).toBe(true);
      expect(await verbatimScope.isAllowedAsync(insideFile)).toBe(true);
      expect(() => verbatimScope.allow({ path: '/drive-relative/file.txt' })).toThrow(
        /Invalid preview asset path/
      );
    }
  });

  it('rejects filesystem roots, home root, and sensitive system or credential directories while allowing workspace/temp directories', () => {
    expect(isBlockedPreviewAssetPath('/', 'linux', '/home/alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('/home/alice', 'linux', '/home/alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('/etc', 'linux', '/home/alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('/etc/passwd', 'linux', '/home/alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('/home/alice/.ssh', 'linux', '/home/alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('/home/alice/.aws/credentials', 'linux', '/home/alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('/home/alice/.config/gcloud', 'linux', '/home/alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('/home/alice/projects/app/dist', 'linux', '/home/alice')).toBe(false);
    expect(isBlockedPreviewAssetPath('/tmp/dimo-preview', 'linux', '/home/alice')).toBe(false);

    expect(isBlockedPreviewAssetPath('C:\\', 'win32', 'C:\\Users\\Alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('C:\\Users', 'win32', 'C:\\Users\\Alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('C:\\Users\\Alice', 'win32', 'C:\\Users\\Alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('C:\\Windows\\System32', 'win32', 'C:\\Users\\Alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('C:\\Users\\Alice\\.ssh\\id_rsa', 'win32', 'C:\\Users\\Alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('C:\\Users\\Alice\\projects\\demo\\dist', 'win32', 'C:\\Users\\Alice')).toBe(false);

    const scope = new PreviewAssetScope();
    expect(() => scope.allow({ directories: [os.homedir()] })).toThrow(
      /not allowed/i
    );
    const root = makeTempDir('dimo-scope-sensitive-');
    const sshDir = path.join(root, '.ssh');
    fs.mkdirSync(sshDir, { recursive: true });
    const keyFile = path.join(sshDir, 'id_ed25519');
    fs.writeFileSync(keyFile, 'private');
    expect(() => scope.allow({ directories: [sshDir] })).toThrow(/not allowed/i);
    // Even if parent temp dir is allowed, sensitive descendants remain blocked by isAllowed
    scope.allow({ directories: [root] });
    expect(scope.isAllowed(keyFile)).toBe(false);
  });

  it('allows single-file preview directly inside $HOME while blocking $HOME directory grant, handles Linux /root homedir vs non-root, and blocks sensitive credential dotfiles', () => {
    // 1. Linux homedir === '/root': exact /root and /root/.ssh blocked, subdirectories allowed
    expect(isBlockedPreviewAssetPath('/root', 'linux', '/root')).toBe(true);
    expect(isBlockedPreviewAssetPath('/root/', 'linux', '/root')).toBe(true);
    expect(isBlockedPreviewAssetPath('/root/.ssh/id_rsa', 'linux', '/root')).toBe(true);
    expect(isBlockedPreviewAssetPath('/root/workspace/report.html', 'linux', '/root')).toBe(false);

    // Non-root user: /root and everything beneath it remain blocked
    expect(isBlockedPreviewAssetPath('/root', 'linux', '/home/alice')).toBe(true);
    expect(isBlockedPreviewAssetPath('/root/workspace/report.html', 'linux', '/home/alice')).toBe(true);

    // 2. Sensitive credential dotfiles are blocked across POSIX and Windows
    for (const dotfile of [
      '.npmrc',
      '.netrc',
      '.pypirc',
      '.git-credentials',
      '.gitconfig',
    ]) {
      expect(
        isBlockedPreviewAssetPath(`/home/alice/${dotfile}`, 'linux', '/home/alice')
      ).toBe(true);
      expect(
        isBlockedPreviewAssetPath(`/root/project/${dotfile}`, 'linux', '/root')
      ).toBe(true);
      expect(
        isBlockedPreviewAssetPath(`C:\\Users\\Alice\\${dotfile}`, 'win32', 'C:\\Users\\Alice')
      ).toBe(true);
    }

    // 3. $HOME directory grant is blocked, while single-file grant for ~/report.html succeeds
    // without exposing sibling files or sensitive dotfiles in $HOME
    const fakeHome = makeTempDir('dimo-fake-home-');
    const reportHtml = path.join(fakeHome, 'report.html');
    const siblingSecret = path.join(fakeHome, 'notes.txt');
    const npmrc = path.join(fakeHome, '.npmrc');
    fs.writeFileSync(reportHtml, '<h1>Report</h1>', 'utf8');
    fs.writeFileSync(siblingSecret, 'private notes', 'utf8');
    fs.writeFileSync(npmrc, '//registry.npmjs.org/:_authToken=secret', 'utf8');

    vi.spyOn(os, 'homedir').mockReturnValue(fakeHome);

    const scope = new PreviewAssetScope();
    expect(() => scope.allow({ directories: [fakeHome] })).toThrow(/not allowed/i);
    expect(() => scope.allow({ path: npmrc })).toThrow(/not allowed/i);

    // Fallback single-file grant via allow({ directories: [filePath] }) or allow({ path: filePath })
    scope.allow({ directories: [reportHtml] });
    expect(scope.isAllowed(reportHtml)).toBe(true);
    expect(scope.isAllowed(siblingSecret)).toBe(false);
    expect(scope.isAllowed(npmrc)).toBe(false);
  });
});

describe('resolveAppDistFileAsync', () => {
  it('serves dist files, falls back to index.html for extensionless and dotted SPA routes, and blocks missing static assets and traversal', async () => {
    const distDir = makeTempDir('dimo-dist-');
    const assetsDir = path.join(distDir, 'assets');
    fs.mkdirSync(assetsDir, { recursive: true });
    const indexHtml = path.join(distDir, 'index.html');
    const mainJs = path.join(assetsDir, 'main.js');
    fs.writeFileSync(indexHtml, '<!doctype html>');
    fs.writeFileSync(mainJs, 'console.log(1);');

    const realDist = stripWindowsVerbatimPrefix(fs.realpathSync(distDir));
    const expectedIndex = path.join(realDist, 'index.html');
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/')).toBe(expectedIndex);
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/assets/main.js')).toBe(
      path.join(realDist, 'assets', 'main.js')
    );
    // Extensionless SPA deep link falls back to index.html
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/settings/general')).toBe(
      expectedIndex
    );
    // Dotted SPA routes (e.g. reverse-DNS plugin IDs) also fall back to index.html
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/plugins/com.dimo.foo')).toBe(
      expectedIndex
    );
    expect(
      await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/settings/plugin/com.dimo.foo')
    ).toBe(expectedIndex);
    // Explicit missing static asset extensions return null instead of HTML
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/assets/missing.js')).toBeNull();
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/assets/missing.css')).toBeNull();
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/assets/missing.png')).toBeNull();
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/assets/missing.json')).toBeNull();
    // Directory traversal outside dist root is blocked
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/..%2F..%2Fetc/passwd')).toBeNull();
    expect(await resolveAppDistFileAsync(distDir, 'dimo-app://other-host/index.html')).toBeNull();
  });

  it('caches fs.promises.realpath(distRoot) across repeated resolveAppDistFileAsync requests', async () => {
    const distDir = makeTempDir('dimo-dist-cache-');
    const assetsDir = path.join(distDir, 'assets');
    fs.mkdirSync(assetsDir, { recursive: true });
    fs.writeFileSync(path.join(distDir, 'index.html'), '<!doctype html>');
    fs.writeFileSync(path.join(assetsDir, 'main.js'), 'export {};');

    const realpathSpy = vi.spyOn(fs.promises, 'realpath');

    const first = await resolveAppDistFileAsync(distDir, 'dimo-app://localhost/');
    const second = await resolveAppDistFileAsync(
      distDir,
      'dimo-app://localhost/assets/main.js'
    );
    expect(first).toBeTruthy();
    expect(second).toBeTruthy();

    const distRootCalls = realpathSpy.mock.calls.filter(
      (call) => String(call[0]) === distDir
    );
    expect(distRootCalls).toHaveLength(1);
  });
});

describe('dimo-app:// CSP & dimo-asset:// CORS/OPTIONS protocol handlers', () => {
  it('attaches Content-Security-Policy on dimo-app:// HTML responses but not on JS bundles', async () => {
    const distDir = makeTempDir('dimo-app-csp-');
    const assetsDir = path.join(distDir, 'assets');
    fs.mkdirSync(assetsDir, { recursive: true });
    fs.writeFileSync(path.join(distDir, 'index.html'), '<!doctype html><html></html>');
    fs.writeFileSync(path.join(assetsDir, 'main.js'), 'export const ok = true;');

    const rootRes = await handleAppProtocolRequestAsync(
      distDir,
      new Request('dimo-app://localhost/')
    );
    expect(rootRes.status).toBe(200);
    expect(rootRes.headers.get('content-security-policy')).toBe(
      APP_CONTENT_SECURITY_POLICY
    );
    expect(APP_CONTENT_SECURITY_POLICY).toContain(
      "script-src 'self' dimo-app://localhost dimo-asset://localhost http://127.0.0.1:* https://127.0.0.1:* http://localhost:* https://localhost:* blob: 'wasm-unsafe-eval'"
    );
    expect(APP_CONTENT_SECURITY_POLICY).toContain(
      "style-src 'self' dimo-app://localhost http://127.0.0.1:* https://127.0.0.1:* http://localhost:* https://localhost:* 'unsafe-inline'"
    );
    expect(APP_CONTENT_SECURITY_POLICY).toContain(
      "font-src 'self' dimo-app://localhost dimo-asset://localhost http://127.0.0.1:* https://127.0.0.1:* http://localhost:* https://localhost:* data:"
    );
    expect(APP_CONTENT_SECURITY_POLICY).toContain(
      "worker-src 'self' dimo-app://localhost http://127.0.0.1:* https://127.0.0.1:* http://localhost:* https://localhost:* blob:"
    );
    expect(APP_CONTENT_SECURITY_POLICY).toContain("object-src 'none'");
    expect(APP_CONTENT_SECURITY_POLICY).not.toContain("'unsafe-eval'");
    expect(await rootRes.text()).toContain('<!doctype html>');

    // Dotted SPA fallback also receives HTML + CSP
    const spaRes = await handleAppProtocolRequestAsync(
      distDir,
      new Request('dimo-app://localhost/plugins/com.dimo.foo')
    );
    expect(spaRes.status).toBe(200);
    expect(spaRes.headers.get('content-security-policy')).toBe(
      APP_CONTENT_SECURITY_POLICY
    );
    await spaRes.body?.cancel();

    // Static JS asset has no HTML CSP header
    const jsRes = await handleAppProtocolRequestAsync(
      distDir,
      new Request('dimo-app://localhost/assets/main.js')
    );
    expect(jsRes.status).toBe(200);
    expect(jsRes.headers.get('content-security-policy')).toBeNull();
    expect(await jsRes.text()).toBe('export const ok = true;');

    // Missing JS returns 404
    const missingRes = await handleAppProtocolRequestAsync(
      distDir,
      new Request('dimo-app://localhost/assets/missing.js')
    );
    expect(missingRes.status).toBe(404);
  });

  it('handles OPTIONS preflight and sets CORS headers on GET/HEAD/Range responses for dimo-asset://', async () => {
    const root = makeTempDir('dimo-asset-cors-');
    const moduleFile = path.join(root, 'app.mjs');
    fs.writeFileSync(moduleFile, 'export const answer = 42;\n');

    const scope = new PreviewAssetScope();
    scope.allow({ directories: [root] });
    const assetUrl = convertFileSrcToAssetUrl(moduleFile);

    const optionsRes = await handleAssetProtocolRequestAsync(
      scope,
      new Request(assetUrl, { method: 'OPTIONS' })
    );
    expect(optionsRes.status).toBe(204);
    expect(optionsRes.headers.get('access-control-allow-origin')).toBe('*');
    expect(optionsRes.headers.get('access-control-allow-methods')).toBe(
      'GET, HEAD, OPTIONS'
    );
    expect(optionsRes.headers.get('access-control-allow-headers')).toBe(
      'Range, Content-Type'
    );
    expect(optionsRes.headers.get('access-control-expose-headers')).toBe(
      'Content-Length, Content-Range, Accept-Ranges'
    );

    const getRes = await handleAssetProtocolRequestAsync(scope, new Request(assetUrl));
    expect(getRes.status).toBe(200);
    expect(getRes.headers.get('access-control-allow-origin')).toBe('*');
    expect(getRes.headers.get('access-control-expose-headers')).toBe(
      'Content-Length, Content-Range, Accept-Ranges'
    );
    expect(await getRes.text()).toBe('export const answer = 42;\n');

    const rangeRes = await handleAssetProtocolRequestAsync(
      scope,
      new Request(assetUrl, { headers: { Range: 'bytes=0-5' } })
    );
    expect(rangeRes.status).toBe(206);
    expect(rangeRes.headers.get('access-control-allow-origin')).toBe('*');
    expect(rangeRes.headers.get('access-control-expose-headers')).toBe(
      'Content-Length, Content-Range, Accept-Ranges'
    );
    expect(await rangeRes.text()).toBe('export');

    const headRes = await handleAssetProtocolRequestAsync(
      scope,
      new Request(assetUrl, { method: 'HEAD' })
    );
    expect(headRes.status).toBe(200);
    expect(headRes.headers.get('access-control-allow-origin')).toBe('*');
    expect(headRes.headers.get('access-control-expose-headers')).toBe(
      'Content-Length, Content-Range, Accept-Ranges'
    );
  });
});

describe('toSafeWebStream', () => {
  it('propagates mid-read Node stream errors to the Web reader without uncaught EventEmitter errors', async () => {
    const nodeStream = new PassThrough();
    const webStream = toSafeWebStream(nodeStream);
    const reader = webStream.getReader();

    nodeStream.write(Buffer.from('hello'));
    const first = await reader.read();
    expect(first.done).toBe(false);
    expect(Buffer.from(first.value!).toString()).toBe('hello');

    const readNext = reader.read();
    nodeStream.destroy(new Error('simulated EIO'));

    await expect(readNext).rejects.toThrow('simulated EIO');
  });

  it('propagates errors from an already-errored stream instead of silently closing', async () => {
    const nodeStream = new PassThrough();
    nodeStream.on('error', () => {
      // Absorb initial error event before wrapping so stream.errored is populated.
    });
    nodeStream.destroy(new Error('early open failure'));

    const webStream = toSafeWebStream(nodeStream);
    const reader = webStream.getReader();

    await expect(reader.read()).rejects.toThrow('early open failure');
  });

  it('keeps the underlying Node stream paused before attaching data listeners and applies backpressure', async () => {
    const nodeStream = new PassThrough();
    const pauseSpy = vi.spyOn(nodeStream, 'pause');
    const webStream = toSafeWebStream(nodeStream);

    // Paused immediately during wrapping before any consumer reads.
    expect(pauseSpy).toHaveBeenCalled();

    nodeStream.write(Buffer.from('chunk-1'));
    nodeStream.write(Buffer.from('chunk-2'));
    nodeStream.end();

    const reader = webStream.getReader();
    const chunks: string[] = [];
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      chunks.push(Buffer.from(value).toString());
    }
    expect(chunks.join('')).toBe('chunk-1chunk-2');
  });

  it('destroys the underlying Node stream on reader cancel and ignores late stream errors', async () => {
    const nodeStream = new PassThrough();
    const webStream = toSafeWebStream(nodeStream);
    const reader = webStream.getReader();

    await reader.cancel('seek aborted');
    expect(nodeStream.destroyed).toBe(true);

    // Emitting a late error must not throw an uncaught EventEmitter error.
    expect(() => nodeStream.emit('error', new Error('late error'))).not.toThrow();
  });

  it('destroys the underlying Node stream when the request AbortSignal aborts', async () => {
    const controller = new AbortController();
    const nodeStream = new PassThrough();
    const webStream = toSafeWebStream(nodeStream, controller.signal);
    const reader = webStream.getReader();

    controller.abort();
    expect(nodeStream.destroyed).toBe(true);

    const end = await reader.read();
    expect(end.done).toBe(true);
  });
});

describe('parseByteRange & mimeTypeForPath', () => {
  it('parses bounded, open-ended, suffix, and invalid byte ranges', () => {
    expect(parseByteRange(null, 100)).toBeNull();
    expect(parseByteRange('bytes=0-9', 100)).toEqual({ start: 0, end: 9 });
    expect(parseByteRange('bytes=50-', 100)).toEqual({ start: 50, end: 99 });
    expect(parseByteRange('bytes=-10', 100)).toEqual({ start: 90, end: 99 });
    expect(parseByteRange('bytes=90-500', 100)).toEqual({ start: 90, end: 99 });
    expect(parseByteRange('bytes=100-120', 100)).toBe('invalid');
    expect(parseByteRange('bytes=20-10', 100)).toBe('invalid');
    expect(parseByteRange('items=0-5', 100)).toBe('invalid');
  });

  it('resolves common MIME types', () => {
    expect(mimeTypeForPath('index.html')).toContain('text/html');
    expect(mimeTypeForPath('video.mp4')).toBe('video/mp4');
    expect(mimeTypeForPath('unknown.binxyz')).toBe('application/octet-stream');
  });
});

describe('dimo-visual:// isolated inline visual protocol', () => {
  it('allows dimo-visual://localhost in APP_CONTENT_SECURITY_POLICY frame-src without weakening script-src', () => {
    expect(APP_CONTENT_SECURITY_POLICY).toContain('dimo-visual://localhost');
    expect(APP_CONTENT_SECURITY_POLICY).not.toContain("'unsafe-eval'");
    const scriptDirective = APP_CONTENT_SECURITY_POLICY.split(';').find((d) =>
      d.trim().startsWith('script-src')
    );
    expect(scriptDirective).toBeDefined();
    expect(scriptDirective).not.toContain("'unsafe-inline'");
  });

  it('serves registered visual HTML with its own CSP header and cleans up on unregister or LRU eviction', async () => {
    const store = new VisualDocumentStore({ maxEntries: 2 });
    const csp = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'";
    const first = store.register('<!doctype html><html><body>hi</body></html>', csp);
    expect(first.url).toMatch(/^dimo-visual:\/\/localhost\/frame\/[a-f0-9]{32}$/);

    const okRes = await handleVisualProtocolRequestAsync(
      store,
      new Request(first.url)
    );
    expect(okRes.status).toBe(200);
    expect(okRes.headers.get('content-type')).toBe('text/html; charset=utf-8');
    expect(okRes.headers.get('cache-control')).toBe('no-store');
    expect(okRes.headers.get('content-security-policy')).toBe(csp);
    expect(await okRes.text()).toContain('<body>hi</body>');

    const postRes = await handleVisualProtocolRequestAsync(
      store,
      new Request(first.url, { method: 'POST' })
    );
    expect(postRes.status).toBe(405);

    const badHostRes = await handleVisualProtocolRequestAsync(
      store,
      new Request(`dimo-visual://evil.example/frame/${first.token}`)
    );
    expect(badHostRes.status).toBe(404);

    // LRU eviction when exceeding maxEntries=2
    const second = store.register('<html>2</html>', csp);
    const third = store.register('<html>3</html>', csp);
    expect(store.size).toBe(2);
    expect(
      (await handleVisualProtocolRequestAsync(store, new Request(first.url))).status
    ).toBe(404);
    expect(
      (await handleVisualProtocolRequestAsync(store, new Request(second.url))).status
    ).toBe(200);
    expect(
      (await handleVisualProtocolRequestAsync(store, new Request(third.url))).status
    ).toBe(200);

    expect(store.unregister(second.url)).toBe(true);
    expect(
      (await handleVisualProtocolRequestAsync(store, new Request(second.url))).status
    ).toBe(404);
  });
});
