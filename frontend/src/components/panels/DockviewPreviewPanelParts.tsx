import {
  Component,
  type ComponentType,
  type MouseEventHandler,
  type ReactNode,
} from 'react';
import { FileWarning } from 'lucide-react';
import { ZoomableImagePreview } from '@/components/previews/ZoomableImagePreview';
import type { MarkdownPreviewMode } from '@/utils/markdownPreviewMode';
import i18n from '@/i18n';

export function previewMarkdownScroller(
  root: HTMLElement | null
): HTMLElement | null {
  if (!root) {
    return null;
  }
  const frame =
    root.querySelector<HTMLElement>('.astryx-rich-text-editor') ??
    root.querySelector<HTMLElement>('[data-pressable-container]');
  const body = frame?.lastElementChild;
  if (body instanceof HTMLElement) {
    return body;
  }
  return root.querySelector<HTMLElement>('[contenteditable="true"]') ?? root;
}

export function getLanguageFromPath(filePath: string): string {
  const ext = filePath.split('.').pop()?.toLowerCase() ?? '';
  const langMap: Record<string, string> = {
    ts: 'typescript',
    tsx: 'typescriptreact',
    js: 'javascript',
    jsx: 'javascriptreact',
    json: 'json',
    html: 'html',
    css: 'css',
    scss: 'scss',
    less: 'less',
    md: 'markdown',
    rs: 'rust',
    py: 'python',
    go: 'go',
    java: 'java',
    cpp: 'cpp',
    c: 'c',
    h: 'c',
    hpp: 'cpp',
    sh: 'shell',
    bash: 'shell',
    zsh: 'shell',
    yml: 'yaml',
    yaml: 'yaml',
    toml: 'toml',
    xml: 'xml',
    sql: 'sql',
    graphql: 'graphql',
    dockerfile: 'dockerfile',
    makefile: 'makefile',
    lua: 'lua',
    rb: 'ruby',
    swift: 'swift',
    kt: 'kotlin',
    dart: 'dart',
    svelte: 'html',
    vue: 'html',
  };
  return langMap[ext] || 'plaintext';
}

export function fileExtension(filePath: string) {
  const name = filePath.replace(/\\/g, '/').split('/').pop() ?? '';
  const index = name.lastIndexOf('.');
  return index >= 0 ? name.slice(index + 1).toLowerCase() : undefined;
}

export function getPathSegments(filePath: string): string[] {
  return filePath
    .replace(/\\/g, '/')
    .split('/')
    .filter((segment) => segment.length > 0);
}

/** Directory containing `filePath` (forward slashes; `C:/` for drive roots). */
export function dirnamePath(filePath: string): string {
  const normalized = filePath.replace(/\\/g, '/');
  const index = normalized.lastIndexOf('/');
  if (index <= 0) return normalized;
  return normalized.slice(0, index);
}

export function WorkspaceImagePreviewShell({
  src,
  alt,
  isPanelRoot = false,
  onContextMenu,
}: {
  src: string;
  alt: string;
  isPanelRoot?: boolean;
  onContextMenu?: MouseEventHandler<HTMLDivElement>;
}) {
  return (
    <div
      className="h-full min-h-0 w-full overflow-hidden bg-muted/10 p-1"
      data-panel={isPanelRoot ? 'preview' : undefined}
      data-testid="workspace-image-preview-shell"
      onContextMenu={onContextMenu}
    >
      <ZoomableImagePreview
        src={src}
        alt={alt}
        chromeDefaultVisible
        className="h-full min-h-0 w-full"
        viewportClassName="border border-border bg-background"
      />
    </div>
  );
}

export function PreviewPlaceholder({
  icon,
  title,
  description,
  action,
}: {
  icon: ComponentType<{ className?: string }>;
  title: string;
  description?: string;
  action?: ReactNode;
}) {
  const Icon = icon;

  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 px-6 text-center text-muted-foreground">
      <Icon className="h-10 w-10 opacity-50" />
      <div className="space-y-1">
        <p className="text-sm font-medium text-foreground">{title}</p>
        {description && description !== title ? (
          <p className="text-xs">{description}</p>
        ) : null}
      </div>
      {action ? <div className="pt-1">{action}</div> : null}
    </div>
  );
}

export function ContentLoadingFallback({ label }: { label: string }) {
  return (
    <div className="flex h-full items-center justify-center text-xs text-muted-foreground">
      {label}
    </div>
  );
}

export class PreviewSubviewErrorBoundary extends Component<
  { children: ReactNode },
  { hasError: boolean }
> {
  state = { hasError: false };

  static getDerivedStateFromError(): { hasError: boolean } {
    return { hasError: true };
  }

  componentDidCatch(error: Error) {
    console.error('[PreviewSubview] Failed to load:', error);
  }

  render() {
    if (this.state.hasError) {
      return (
        <PreviewPlaceholder
          icon={FileWarning}
          title={i18n.t('panels:ui.preview.filePreviewFailed')}
        />
      );
    }
    return this.props.children;
  }
}

/** Remembered rendered/source choice per file, so a tab keeps its view. */
export const MAX_REMEMBERED_PREVIEW_STATES = 64;
export const renderStateMap = new Map<string, boolean>();
export const markdownViewStateMap = new Map<string, MarkdownPreviewMode>();

export function setBoundedPreviewState<T>(
  map: Map<string, T>,
  key: string,
  value: T
): void {
  if (map.has(key)) {
    map.delete(key);
  }
  map.set(key, value);
  while (map.size > MAX_REMEMBERED_PREVIEW_STATES) {
    const oldestKey = map.keys().next().value;
    if (oldestKey === undefined) break;
    map.delete(oldestKey);
  }
}
