import { describe, expect, it, vi } from 'vitest';
import {
  MAX_VISUALS_PER_MESSAGE,
  normalizeVisualDirectiveFile,
  parseVisualDirectiveLine,
  stripVisualDirectiveLines,
  withoutPendingVisualDirectiveTail,
} from './visualDirective';
import { buildVisualCsp } from './visualCsp';
import {
  VISUAL_MAX_HEIGHT_PX,
  VISUAL_MIN_HEIGHT_PX,
  VisualHeightGovernor,
  visualHeightCache,
} from './visualHeightGovernor';
import {
  extractStaticAnchorUrls,
  inlineLocalVisualImages,
  resolveLocalVisualImagePath,
} from './visualImages';
import {
  DEFAULT_VISUAL_THEME,
  buildVisualDocument,
  parseVisualFrameMessage,
} from './visualShell';
import { splitMessageVisualSegments } from './splitMessageVisualSegments';

describe('visualDirective', () => {
  it('parses valid ::dimo-visual directives with quoted or unquoted attributes', () => {
    expect(
      parseVisualDirectiveLine(
        '::dimo-visual{file="reports/q4.html" title="Q4 Summary"}'
      )
    ).toEqual({ file: 'reports/q4.html', title: 'Q4 Summary' });

    expect(parseVisualDirectiveLine('::dimo-visual{file=./chart.htm}')).toEqual(
      { file: 'chart.htm' }
    );
  });

  it('rejects traversal, schemes, absolute paths, and non-HTML files', () => {
    expect(normalizeVisualDirectiveFile('../secret.html')).toBeNull();
    expect(normalizeVisualDirectiveFile('/etc/passwd.html')).toBeNull();
    expect(normalizeVisualDirectiveFile('https://evil.test/x.html')).toBeNull();
    expect(normalizeVisualDirectiveFile('javascript:alert(1).html')).toBeNull();
    expect(normalizeVisualDirectiveFile('script.js')).toBeNull();
    expect(
      parseVisualDirectiveLine('::dimo-visual{file="../a.html"}')
    ).toBeNull();
  });

  it('suppresses incomplete trailing directive lines while streaming', () => {
    expect(
      withoutPendingVisualDirectiveTail('Here is the chart:\n::dimo-vis')
    ).toBe('Here is the chart:');
    expect(
      withoutPendingVisualDirectiveTail(
        'Here is the chart:\n::dimo-visual{file="a.html"'
      )
    ).toBe('Here is the chart:');
    expect(
      withoutPendingVisualDirectiveTail(
        'Here is the chart:\n::dimo-visual{file="a.html"}'
      )
    ).toBe('Here is the chart:\n::dimo-visual{file="a.html"}');
  });

  it('strips standalone directives while preserving fenced code examples', () => {
    const input = [
      'Before',
      '::dimo-visual{file="a.html"}',
      '```markdown',
      '::dimo-visual{file="example.html"}',
      '```',
      'After',
    ].join('\n');
    expect(stripVisualDirectiveLines(input)).toBe(
      [
        'Before',
        '```markdown',
        '::dimo-visual{file="example.html"}',
        '```',
        'After',
      ].join('\n')
    );
  });
});

describe('visualCsp', () => {
  it('emits standard allowlisted CDN policy blocking network egress and nested frames', () => {
    const csp = buildVisualCsp('standard', 'nonce123');
    expect(csp).toContain("default-src 'none'");
    expect(csp).toContain('https://cdn.jsdelivr.net');
    expect(csp).toContain("connect-src 'none'");
    expect(csp).toContain("frame-src 'none'");
    expect(csp).toContain("worker-src 'none'");
    expect(csp).toContain("base-uri 'none'");
  });

  it('downgrades to fail-closed isolated policy with nonce-only scripts and zero CDNs', () => {
    const csp = buildVisualCsp('isolated', 'abc999');
    expect(csp).toContain("script-src 'nonce-abc999'");
    expect(csp).not.toContain("unsafe-inline' 'unsafe-eval");
    expect(csp).not.toContain('cdn.jsdelivr.net');
    expect(csp).toContain('img-src data:');
    expect(csp).toContain("connect-src 'none'");
  });
});

describe('VisualHeightGovernor', () => {
  it('clamps reported heights to safe bounds', () => {
    const gov = new VisualHeightGovernor(240);
    expect(gov.accept(10, 1000)).toBe(VISUAL_MIN_HEIGHT_PX);
    expect(gov.accept(9999, 2000)).toBe(VISUAL_MAX_HEIGHT_PX);
  });

  it('detects and freezes runaway equal-step growth feedback loops while still allowing shrink', () => {
    const gov = new VisualHeightGovernor(200);
    expect(gov.accept(300, 1000)).toBe(300);
    expect(gov.accept(400, 1100)).toBe(400);
    expect(gov.accept(500, 1200)).toBe(500);
    // 4th equal-step growth triggers freeze at 500
    expect(gov.accept(600, 1300)).toBeNull();
    expect(gov.isFrozen).toBe(true);
    // Further upward growth remains blocked
    expect(gov.accept(700, 1400)).toBeNull();
    // Legitimate shrink still succeeds
    expect(gov.accept(320, 1500)).toBe(320);
  });

  it('rate-limits updates exceeding 20 per second', () => {
    const gov = new VisualHeightGovernor(100);
    let acceptedCount = 0;
    for (let i = 1; i <= 25; i += 1) {
      // Alternate heights to avoid runaway growth streak
      const h = 100 + (i % 2 === 0 ? i * 5 : i * 2);
      if (gov.accept(h, 5000 + i * 10) !== null) {
        acceptedCount += 1;
      }
    }
    expect(acceptedCount).toBeLessThanOrEqual(20);
  });

  it('caches and recalls heights in LRU visualHeightCache', () => {
    visualHeightCache.clear();
    visualHeightCache.set('doc-a', 412);
    expect(visualHeightCache.get('doc-a')).toBe(412);
  });
});

describe('visualImages', () => {
  it('resolves workspace, external, Chinese, home, and file:// images while ignoring remote URLs', () => {
    expect(
      resolveLocalVisualImagePath(
        'assets/plot.png',
        '/repo/reports/a.html',
        '/repo'
      )
    ).toBe('/repo/reports/assets/plot.png');
    expect(
      resolveLocalVisualImagePath(
        '../../outside/图表.png',
        '/repo/reports/a.html',
        '/repo'
      )
    ).toBe('/outside/图表.png');
    expect(
      resolveLocalVisualImagePath(
        'D:/外部目录/截图.png',
        '/repo/reports/a.html',
        '/repo'
      )
    ).toBe('D:/外部目录/截图.png');
    expect(
      resolveLocalVisualImagePath(
        'file:///D:/外部目录/%E4%B8%AD%E6%96%87%201.png',
        '/repo/reports/a.html',
        '/repo'
      )
    ).toBe('D:/外部目录/中文 1.png');
    expect(
      resolveLocalVisualImagePath(
        '~/Desktop/测试.png',
        '/repo/reports/a.html',
        '/repo'
      )
    ).toBe('~/Desktop/测试.png');
    expect(
      resolveLocalVisualImagePath(
        'https://example.com/a.png',
        '/repo/a.html',
        '/repo'
      )
    ).toBeNull();
  });

  it('inlines local HTML and CSS images and returns static anchor allowlist', async () => {
    const loadAsset = vi.fn(async () => ({
      data_base64: 'AAAA',
      mime_type: 'image/png',
    }));
    const raw = `
      <style>.hero { background-image: url(./bg.png); }</style>
      <img src="assets/chart.png" />
      <a href="https://example.com/docs">Docs</a>
      <a href="javascript:alert(1)">Bad</a>
    `;
    const result = await inlineLocalVisualImages({
      html: raw,
      htmlFilePath: '/repo/out/page.html',
      workspacePath: '/repo',
      loadAsset,
    });
    expect(result.hasInlinedLocalImages).toBe(true);
    expect(result.html).toContain('data:image/png;base64,AAAA');
    expect(result.staticAllowedLinks.has('https://example.com/docs')).toBe(
      true
    );
    expect(result.staticAllowedLinks.size).toBe(1);
    expect(extractStaticAnchorUrls(raw).size).toBe(1);
  });
});

describe('visualShell', () => {
  it('prepends <base href="about:srcdoc"> before CSP meta and bootstrap script', () => {
    const doc = buildVisualDocument({
      html: '<!DOCTYPE html><html><head><title>T</title></head><body><p>Hi</p></body></html>',
      channel: 'chan-1',
      cspMode: 'isolated',
      theme: { ...DEFAULT_VISUAL_THEME, isDark: true, colorScheme: 'dark' },
      nonce: 'n-123',
    });
    const baseIdx = doc.indexOf('<base href="about:srcdoc">');
    const cspIdx = doc.indexOf('http-equiv="Content-Security-Policy"');
    const scriptIdx = doc.indexOf('<script nonce="n-123">');
    expect(baseIdx).toBeGreaterThan(-1);
    expect(cspIdx).toBeGreaterThan(baseIdx);
    expect(scriptIdx).toBeGreaterThan(cspIdx);
    expect(doc).toContain('<html class="dark">');
    expect(doc).toContain("script-src 'nonce-n-123'");
  });

  it('validates postMessage payloads strictly by channel and safe URL schemes', () => {
    expect(
      parseVisualFrameMessage(
        { type: 'dimo-visual:height', channel: 'right', height: 320 },
        'right'
      )
    ).toEqual({ type: 'height', height: 320 });
    expect(
      parseVisualFrameMessage(
        { type: 'dimo-visual:height', channel: 'wrong', height: 320 },
        'right'
      )
    ).toBeNull();
    expect(
      parseVisualFrameMessage(
        {
          type: 'dimo-visual:open-link',
          channel: 'right',
          href: 'javascript:alert(1)',
        },
        'right'
      )
    ).toBeNull();
    expect(
      parseVisualFrameMessage(
        {
          type: 'dimo-visual:open-link',
          channel: 'right',
          href: 'https://dimo.dev/',
        },
        'right'
      )
    ).toEqual({ type: 'open-link', href: 'https://dimo.dev/' });
  });
});

describe('splitMessageVisualSegments', () => {
  it('splits ::dimo-visual directives outside fences while keeping ```html code blocks in markdown', () => {
    const input = [
      'Summary:',
      '::dimo-visual{file="dash/metrics.html" title="Metrics"}',
      '```html',
      '<div class="chip">Snippet</div>',
      '```',
      '```markdown',
      '::dimo-visual{file="ignored-inside-fence.html"}',
      '```',
    ].join('\n');

    const segments = splitMessageVisualSegments(input, {
      workspacePath: '/workspace',
    });
    expect(segments).toHaveLength(3);
    expect(segments[0]).toEqual({ kind: 'markdown', text: 'Summary:' });
    expect(segments[1]).toEqual({
      kind: 'visual',
      source: 'directive',
      filePath: '/workspace/dash/metrics.html',
      displayPath: 'dash/metrics.html',
      title: 'Metrics',
    });
    expect(segments[2].kind).toBe('markdown');
    if (segments[2].kind === 'markdown') {
      expect(segments[2].text).toContain('<div class="chip">Snippet</div>');
      expect(segments[2].text).toContain('ignored-inside-fence.html');
    }
  });

  it('enforces MAX_VISUALS_PER_MESSAGE cap', () => {
    const lines = Array.from(
      { length: MAX_VISUALS_PER_MESSAGE + 4 },
      (_, i) => `::dimo-visual{file="v${i}.html"}`
    ).join('\n');
    const segments = splitMessageVisualSegments(lines, {
      workspacePath: '/repo',
    });
    expect(segments.filter((s) => s.kind === 'visual')).toHaveLength(
      MAX_VISUALS_PER_MESSAGE
    );
  });

  it('suppresses partial streaming directive tail', () => {
    const segments = splitMessageVisualSegments(
      'Done.\n::dimo-visual{file="chart.ht',
      { workspacePath: '/repo', isStreaming: true }
    );
    expect(segments).toEqual([{ kind: 'markdown', text: 'Done.' }]);
  });
});
