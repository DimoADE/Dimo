import { describe, expect, it, vi } from 'vitest';

// Regression: computer-use uses OS-level fast authorization and must not
// register a main-window status bar icon or full-screen tab view; it only
// exposes its Settings page (`computer-use`).
describe('computer-use plugin registration', () => {
  it('registers only the settings page without a status bar item or tab view', async () => {
    const statusItems: Array<Record<string, unknown>> = [];
    const views: Array<Record<string, unknown>> = [];
    const settingsPages: Array<Record<string, unknown>> = [];
    const noop = vi.fn(() => () => undefined);
    const ctx = {
      pluginId: 'dimo-plugin-computer-use',
      worker: { invoke: vi.fn() },
      events: { emit: vi.fn(), on: noop },
      services: { provide: noop },
      ui: new Proxy(
        {
          registerStatusBarItem: (c: Record<string, unknown>) => {
            statusItems.push(c);
            return () => undefined;
          },
          registerView: (c: Record<string, unknown>) => {
            views.push(c);
            return () => undefined;
          },
          registerSettingsPage: (c: Record<string, unknown>) => {
            settingsPages.push(c);
            return () => undefined;
          },
        } as Record<string, unknown>,
        { get: (target, key: string) => target[key] ?? noop }
      ),
    };
    const mod = await import('../../../../plugins/computer-use/app/main.js');
    await mod.default.activate(ctx as never);

    expect(statusItems).toHaveLength(0);
    expect(views.some((v) => v.id === 'computer-use-status')).toBe(false);
    expect(views.some((v) => v.kind === 'tab' || v.slot === 'tab.main')).toBe(
      false
    );
    expect(settingsPages.some((p) => p.id === 'computer-use')).toBe(true);
  });
});
