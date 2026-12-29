import { useEffect, useState } from 'react';
import {
  DEFAULT_VISUAL_THEME,
  type VisualThemeTokens,
} from '@/lib/conversation-rendering/visuals/visualShell';

const HSL_TRIPLET_RE = /^-?[\d.]+\s+[\d.]+%\s+[\d.]+%$/;

function formatCssColorToken(raw: string, fallback: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return fallback;
  if (HSL_TRIPLET_RE.test(trimmed)) {
    return ['hsl(', trimmed, ')'].join('');
  }
  return trimmed;
}

function parseRgbChannels(
  computedColor: string
): [number, number, number] | null {
  const match = computedColor.match(
    /rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)/i
  );
  if (!match) return null;
  const r = Number(match[1]);
  const g = Number(match[2]);
  const b = Number(match[3]);
  if (![r, g, b].every(Number.isFinite)) return null;
  return [r, g, b];
}

function relativeLuminance([r, g, b]: [number, number, number]): number {
  const toLinear = (channel: number) => {
    const s = Math.min(255, Math.max(0, channel)) / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * toLinear(r) + 0.7152 * toLinear(g) + 0.0722 * toLinear(b);
}

export function contrastRatioBetweenRgb(
  a: [number, number, number],
  b: [number, number, number]
): number {
  const l1 = relativeLuminance(a);
  const l2 = relativeLuminance(b);
  const lighter = Math.max(l1, l2);
  const darker = Math.min(l1, l2);
  return (lighter + 0.05) / (darker + 0.05);
}

function resolveComputedRgb(
  colorValue: string,
  scope: HTMLElement
): [number, number, number] | null {
  if (typeof document === 'undefined' || !colorValue) return null;
  try {
    const probe = document.createElement('span');
    probe.style.color = colorValue;
    probe.style.display = 'none';
    scope.appendChild(probe);
    const resolved = window.getComputedStyle(probe).color;
    probe.remove();
    return parseRgbChannels(resolved);
  } catch {
    return null;
  }
}

function readToken(style: CSSStyleDeclaration, names: string[]): string {
  for (const name of names) {
    const value = style.getPropertyValue(name).trim();
    if (value) return value;
  }
  return '';
}

export function readHostVisualTheme(): VisualThemeTokens {
  if (typeof window === 'undefined' || typeof document === 'undefined') {
    return DEFAULT_VISUAL_THEME;
  }

  const root = document.documentElement;
  const scope =
    (document.querySelector('.legacy-design') as HTMLElement | null) ??
    document.body ??
    root;
  const style = window.getComputedStyle(scope);
  const rootStyle = window.getComputedStyle(root);

  const isDark =
    root.classList.contains('dark') ||
    scope.classList.contains('dark') ||
    style.colorScheme.includes('dark') ||
    rootStyle.colorScheme.includes('dark');

  const background = formatCssColorToken(
    readToken(style, [
      '--conv-surface-card',
      '--surface-content',
      '--background',
    ]),
    DEFAULT_VISUAL_THEME.background
  );
  const foreground = formatCssColorToken(
    readToken(style, ['--conv-text-primary', '--text-strong', '--foreground']),
    DEFAULT_VISUAL_THEME.foreground
  );
  const card = formatCssColorToken(
    readToken(style, ['--surface-topbar', '--surface-content', '--card']),
    background
  );
  const muted = formatCssColorToken(
    readToken(style, ['--surface-control', '--muted']),
    card
  );
  const mutedForeground = formatCssColorToken(
    readToken(style, [
      '--conv-text-secondary',
      '--text-muted',
      '--muted-foreground',
    ]),
    DEFAULT_VISUAL_THEME.mutedForeground
  );
  const border = formatCssColorToken(
    readToken(style, ['--conv-border-subtle', '--border-content', '--border']),
    DEFAULT_VISUAL_THEME.border
  );

  let primary = formatCssColorToken(
    readToken(style, ['--color-accent', '--primary']),
    DEFAULT_VISUAL_THEME.primary
  );
  const bgRgb = resolveComputedRgb(background, scope);
  const primaryRgb = resolveComputedRgb(primary, scope);
  if (bgRgb && primaryRgb && contrastRatioBetweenRgb(bgRgb, primaryRgb) < 3.0) {
    primary = foreground;
  }

  const primaryForeground = formatCssColorToken(
    readToken(style, ['--color-on-accent', '--primary-foreground']),
    DEFAULT_VISUAL_THEME.primaryForeground
  );
  const accent = formatCssColorToken(
    readToken(style, ['--accent', '--color-accent']),
    primary
  );
  const accentForeground = formatCssColorToken(
    readToken(style, ['--accent-foreground']),
    foreground
  );
  const destructive = formatCssColorToken(
    readToken(style, ['--conv-tool-error', '--destructive']),
    DEFAULT_VISUAL_THEME.destructive
  );
  const success = formatCssColorToken(
    readToken(style, ['--conv-tool-success', '--success']),
    primary
  );
  const warning = formatCssColorToken(
    readToken(style, ['--conv-tool-pending', '--warning']),
    accent
  );
  const info = formatCssColorToken(readToken(style, ['--info']), primary);
  const radius =
    readToken(style, ['--radius-element', '--radius']) ||
    DEFAULT_VISUAL_THEME.radius;
  const fontSans =
    readToken(style, ['--font-sans']) ||
    style.fontFamily ||
    DEFAULT_VISUAL_THEME.fontSans;
  const fontMono =
    readToken(style, ['--font-mono']) || DEFAULT_VISUAL_THEME.fontMono;

  return {
    isDark,
    colorScheme: isDark ? 'dark' : 'light',
    background,
    foreground,
    card,
    cardForeground: foreground,
    muted,
    mutedForeground,
    border,
    primary,
    primaryForeground,
    accent,
    accentForeground,
    destructive,
    radius,
    fontSans,
    fontMono,
    chart1: primary,
    chart2: info,
    chart3: success,
    chart4: warning,
    chart5: destructive,
  };
}

function areThemesEqual(a: VisualThemeTokens, b: VisualThemeTokens): boolean {
  return (
    a.isDark === b.isDark &&
    a.background === b.background &&
    a.foreground === b.foreground &&
    a.card === b.card &&
    a.muted === b.muted &&
    a.mutedForeground === b.mutedForeground &&
    a.border === b.border &&
    a.primary === b.primary &&
    a.accent === b.accent &&
    a.destructive === b.destructive &&
    a.radius === b.radius &&
    a.fontSans === b.fontSans &&
    a.fontMono === b.fontMono &&
    a.chart1 === b.chart1 &&
    a.chart2 === b.chart2 &&
    a.chart3 === b.chart3 &&
    a.chart4 === b.chart4 &&
    a.chart5 === b.chart5
  );
}

/**
 * Tracks Dimo's live Tahoe CSS theme tokens and dark/light state via
 * MutationObserver so embedded visual iframes stay visually coherent and
 * hot-sync theme changes without reloading.
 */
export function useVisualTheme(): VisualThemeTokens {
  const [theme, setTheme] = useState<VisualThemeTokens>(() =>
    readHostVisualTheme()
  );

  useEffect(() => {
    if (
      typeof document === 'undefined' ||
      typeof MutationObserver === 'undefined'
    ) {
      return;
    }
    const sync = () => {
      const next = readHostVisualTheme();
      setTheme((prev) => (areThemesEqual(prev, next) ? prev : next));
    };

    const observer = new MutationObserver(sync);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['class', 'style', 'data-theme'],
    });
    const scope = document.querySelector('.legacy-design');
    if (scope && scope !== document.documentElement) {
      observer.observe(scope, {
        attributes: true,
        attributeFilter: ['class', 'style', 'data-theme'],
      });
    }

    sync();
    return () => observer.disconnect();
  }, []);

  return theme;
}
