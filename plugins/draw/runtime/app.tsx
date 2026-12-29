import React from 'react';
import { defineDimoPlugin, type DimoPluginContext } from '@dimoai/plugin-sdk';
import { DrawRoot } from '../src/components/DrawRoot';
import { SettingsPage } from '../src/components/SettingsPage';
import { tDraw } from '../src/i18n';
import { DRAW_PLUGIN_CSS, DRAW_PLUGIN_STYLE_ID } from '../src/styles/drawStyles';

function createDrawKanbanView(ctx: DimoPluginContext) {
  return function DrawKanbanView() {
    return <DrawRoot ctx={ctx} initialTab="studio" />;
  };
}

function createDrawSettingsView(ctx: DimoPluginContext) {
  return function DrawSettingsView() {
    const invoke = <T = unknown,>(handler: string, input?: Record<string, unknown>) =>
      ctx.worker.invoke<T>(handler, (input ?? {}) as never);
    return (
      <div className="dimo-draw-root dimo-draw-standalone-settings">
        <SettingsPage
          invoke={invoke}
          embedded={false}
          onSaved={(savedConfig) => {
            if (typeof window !== 'undefined') {
              window.dispatchEvent(new CustomEvent('dimo-draw:config-updated', { detail: savedConfig }));
            }
          }}
        />
      </div>
    );
  };
}

export default defineDimoPlugin({
  id: 'dimo.draw',
  activate(ctx) {
    // Inject scoped Tahoe stylesheet with automatic cleanup on plugin dispose
    ctx.effect(() => {
      if (typeof document === 'undefined' || !document.head) {
        return undefined;
      }
      let styleEl = document.getElementById(DRAW_PLUGIN_STYLE_ID) as HTMLStyleElement | null;
      const created = !styleEl;
      if (!styleEl) {
        styleEl = document.createElement('style');
        styleEl.id = DRAW_PLUGIN_STYLE_ID;
        document.head.appendChild(styleEl);
      }
      styleEl.textContent = DRAW_PLUGIN_CSS;
      return () => {
        if (created && styleEl && styleEl.parentNode) {
          styleEl.remove();
        }
      };
    });

    const DrawKanbanView = createDrawKanbanView(ctx);
    const DrawSettingsView = createDrawSettingsView(ctx);
    const appTitle = tDraw('appName');

    ctx.ui.registerKanbanView({
      id: 'draw-studio',
      title: appTitle,
      icon: 'sparkles',
      hidesBottomDock: true,
      order: 40,
      component: DrawKanbanView,
    });

    ctx.ui.registerSettingsPage({
      id: 'draw-settings',
      title: appTitle,
      icon: 'settings',
      component: DrawSettingsView,
    });

    ctx.ui.registerCommand({
      id: 'dimo.draw.open',
      title: tDraw('openStudioCmd'),
      category: appTitle,
      icon: 'sparkles',
      handler: () => {
        ctx.events.emit('draw:open');
        if (typeof window !== 'undefined') {
          window.dispatchEvent(new CustomEvent('dimo-draw:command', { detail: { type: 'open' } }));
        }
      },
    });

    ctx.ui.registerCommand({
      id: 'dimo.draw.new-record',
      title: tDraw('newRecordCmd'),
      category: appTitle,
      icon: 'layers',
      handler: () => {
        ctx.events.emit('draw:new-record');
        if (typeof window !== 'undefined') {
          window.dispatchEvent(new CustomEvent('dimo-draw:command', { detail: { type: 'new-record' } }));
        }
      },
    });
  },
});
