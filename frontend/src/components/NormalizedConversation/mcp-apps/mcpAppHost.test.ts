import { describe, expect, it } from 'vitest';
import {
  buildMcpAppCspPolicy,
  clampMcpAppHeight,
  extractMcpAppDescriptor,
  isAllowedExternalUrl,
  MCP_APP_DEFAULT_HEIGHT_PX,
  MCP_APP_MAX_HEIGHT_PX,
  MCP_APP_MIN_HEIGHT_PX,
  sanitizeMcpAppHtml,
} from './mcpAppHost';

describe('mcpAppHost', () => {
  it('extracts MCP App descriptors from tool metadata and inline ui:// resources', () => {
    const fromMeta = extractMcpAppDescriptor({
      meta: {
        ui: { resourceUri: 'ui://analytics/chart', title: 'Sales Chart' },
      },
      toolName: 'render_chart',
      serverName: 'analytics',
      toolInput: { range: '7d' },
      result: { ok: true },
    });
    expect(fromMeta).toMatchObject({
      serverName: 'analytics',
      resourceUri: 'ui://analytics/chart',
      title: 'Sales Chart',
      prefersBorder: true,
    });

    const fromInline = extractMcpAppDescriptor({
      result: {
        content: [
          {
            type: 'resource',
            resource: {
              uri: 'ui://demo/widget',
              mimeType: 'text/html;profile=mcp-app',
              text: '<div>Hello MCP App</div>',
            },
          },
        ],
      },
      toolName: 'open_widget',
    });
    expect(fromInline?.resourceUri).toBe('ui://demo/widget');
    expect(fromInline?.inlineHtml).toBe('<div>Hello MCP App</div>');

    // Non-ui:// URIs must be ignored.
    expect(
      extractMcpAppDescriptor({
        meta: { ui: { resourceUri: 'https://evil.example.com' } },
      })
    ).toBeNull();
  });

  it('strips <base> tags and injects strict CSP meta policy into HTML', () => {
    const html =
      '<html><head><base href="https://evil.com/"><title>App</title></head><body>Hi</body></html>';
    const sanitized = sanitizeMcpAppHtml(html, {
      connectDomains: ['https://api.example.com'],
      resourceDomains: ['https://cdn.example.com'],
      frameDomains: [],
      baseUriDomains: [],
    });
    expect(sanitized).not.toContain('<base');
    expect(sanitized).toContain('http-equiv="Content-Security-Policy"');
    expect(sanitized).toContain("default-src 'none'");
    expect(sanitized).toContain("connect-src 'none' https://api.example.com");
    expect(sanitized).toContain("form-action 'none'");
    expect(buildMcpAppCspPolicy(null)).toContain("frame-src 'none'");
  });

  it('clamps iframe height and restricts external links to http/https', () => {
    expect(clampMcpAppHeight(40)).toBe(MCP_APP_MIN_HEIGHT_PX);
    expect(clampMcpAppHeight(5000)).toBe(MCP_APP_MAX_HEIGHT_PX);
    expect(clampMcpAppHeight('invalid')).toBe(MCP_APP_DEFAULT_HEIGHT_PX);
    expect(clampMcpAppHeight(420)).toBe(420);

    expect(isAllowedExternalUrl('https://example.com/docs')).toBe(true);
    expect(isAllowedExternalUrl('http://example.com')).toBe(true);
    expect(isAllowedExternalUrl('javascript:alert(1)')).toBe(false);
    expect(isAllowedExternalUrl('file:///etc/passwd')).toBe(false);
  });
});
