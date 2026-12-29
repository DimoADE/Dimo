import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  isLoopbackOrLocalEsmUrl,
  isPluginArtifactEsmUrl,
  loadEsmUrlModule,
} from './esmUrlLoader';

describe('esmUrlLoader HTTPS loopback & authenticated Electron plugin artifacts', () => {
  afterEach(() => {
    delete (window as unknown as Record<string, unknown>).dimoDesktop;
    vi.restoreAllMocks();
  });

  it('allows https:// loopback URLs alongside http:// loopback URLs while rejecting remote origins', () => {
    expect(
      isLoopbackOrLocalEsmUrl(
        'https://127.0.0.1:43210/api/v1/plugin-artifacts/demo/main.js'
      )
    ).toBe(true);
    expect(
      isLoopbackOrLocalEsmUrl(
        'https://localhost:43210/api/v1/plugin-artifacts/demo/main.js'
      )
    ).toBe(true);
    expect(
      isLoopbackOrLocalEsmUrl(
        'https://[::1]:43210/api/v1/plugin-artifacts/demo/main.js'
      )
    ).toBe(true);
    expect(
      isPluginArtifactEsmUrl(
        'https://127.0.0.1:43210/api/v1/plugin-artifacts/demo/main.js'
      )
    ).toBe(true);
    expect(
      isPluginArtifactEsmUrl(
        'http://127.0.0.1:43210/api/v1/plugin-artifacts/demo/main.js'
      )
    ).toBe(true);
    expect(
      isPluginArtifactEsmUrl(
        'https://evil.example/api/v1/plugin-artifacts/demo/main.js'
      )
    ).toBe(false);
    expect(
      isPluginArtifactEsmUrl('https://127.0.0.1:43210/other/main.js')
    ).toBe(false);
  });

  it('loads /api/v1/plugin-artifacts/ via Electron hostRpc.fetchPluginArtifact into a temporary Blob URL without unauthenticated import()', async () => {
    const fetchPluginArtifact = vi.fn(async (_url: string) => ({
      ok: true as const,
      status: 200,
      text: "import { x } from 'bare-pkg';\nimport './helper.js';\nexport default x;",
      contentType: 'text/javascript; charset=utf-8',
      incarnation: 'inc-1',
    }));

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      hostRpc: {
        call: vi.fn(),
        fetchPluginArtifact,
      },
    };

    let capturedCode = '';
    const importedUrls: string[] = [];
    const registered: string[] = [];
    const revoked: string[] = [];

    const mod = await loadEsmUrlModule(
      'https://127.0.0.1:43210/api/v1/plugin-artifacts/acme.demo/app/main.js',
      {
        rewriteBareImports: (code) =>
          code.replace("'bare-pkg'", "'__rewritten__'"),
        importModule: async (url) => {
          importedUrls.push(url);
          return { default: { via: url } };
        },
        createBlobUrl: (code) => {
          capturedCode = code;
          return 'blob:dimo-app://localhost/plugin-artifact-1';
        },
        registerBlobUrl: (url) => registered.push(url),
        revokeBlobUrl: (url) => revoked.push(url),
      }
    );

    expect(fetchPluginArtifact).toHaveBeenCalledWith(
      'https://127.0.0.1:43210/api/v1/plugin-artifacts/acme.demo/app/main.js'
    );
    expect(importedUrls).toEqual([
      'blob:dimo-app://localhost/plugin-artifact-1',
    ]);
    expect(registered).toEqual(['blob:dimo-app://localhost/plugin-artifact-1']);
    expect(revoked).toEqual(['blob:dimo-app://localhost/plugin-artifact-1']);
    expect(capturedCode).toContain("'__rewritten__'");
    expect(capturedCode).toContain(
      "import 'https://127.0.0.1:43210/api/v1/plugin-artifacts/acme.demo/app/helper.js';"
    );
    expect(mod).toEqual({
      default: { via: 'blob:dimo-app://localhost/plugin-artifact-1' },
    });
  });
});
