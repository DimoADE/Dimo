import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { getContextMenuSelectedText } from '@/components/context-menu/contextMenuHitTest';
import {
  deriveRelativeFilePath,
  resolveFilePathFromRoot,
} from '@/utils/filePaths';
import {
  resolveMarkdownInlineResource,
  resolveMarkdownWorkspacePathTarget,
} from './MarkdownResourceLink';

export const CONVERSATION_RESOURCE_LINK_SELECTOR = '.conv-resource-link';
export const CONVERSATION_TOOL_TARGET_SELECTOR = '.dimo-tool-call-target';

const MAX_SELECTED_RESOURCE_CHARS = 500;

export type ConversationPathResource = {
  kind: 'file' | 'folder';
  absolutePath: string;
  relativePath: string;
};

export type ConversationWebResource = {
  kind: 'web';
  href: string;
  relativePath: string;
};

export type ConversationResourceTarget =
  | ConversationPathResource
  | ConversationWebResource;

export type ConversationResourceMenuLabels = {
  copyRelativePath: string;
  copyAbsolutePath: string;
  openInNewTab: string;
  openInFolder: string;
  openInDefaultBrowser: string;
};

export type ConversationResourceMenuActions = {
  onCopy: (text: string) => void;
  onOpenInNewTab: (resource: ConversationResourceTarget) => void;
  onOpenInFolder: (resource: ConversationPathResource) => void;
  onOpenInDefaultBrowser: (resource: ConversationWebResource) => void;
};

function asElement(target: EventTarget | null): HTMLElement | null {
  if (!target || !(target instanceof Element)) return null;
  return target instanceof HTMLElement
    ? target
    : target.parentElement instanceof HTMLElement
      ? target.parentElement
      : null;
}

function selectionContainsNode(node: Node): boolean {
  const selection = window.getSelection();
  if (!selection || selection.rangeCount === 0 || selection.isCollapsed) {
    return false;
  }
  try {
    return selection.getRangeAt(0).intersectsNode(node);
  } catch {
    return false;
  }
}

function toPathResource(
  kind: 'file' | 'folder',
  path: string,
  displayPath: string | null | undefined,
  workspacePath?: string | null
): ConversationPathResource {
  const absolutePath = resolveFilePathFromRoot(path, workspacePath);
  const relativePath =
    deriveRelativeFilePath(absolutePath, workspacePath) ??
    displayPath ??
    path;
  return { kind, absolutePath, relativePath };
}

export function toWebResource(href: string): ConversationWebResource | null {
  const normalized = href.startsWith('www.') ? `https://${href}` : href;
  try {
    const url = new URL(normalized);
    if (url.protocol !== 'http:' && url.protocol !== 'https:') return null;
    return {
      kind: 'web',
      href: url.href,
      relativePath: `${url.pathname}${url.search}${url.hash}` || '/',
    };
  } catch {
    return null;
  }
}

function resourceFromPathAttrs(
  element: HTMLElement,
  workspacePath?: string | null
): ConversationPathResource | null {
  const kind = element.getAttribute('data-resource-kind');
  const path = element.getAttribute('data-resource-path')?.trim();
  if ((kind !== 'file' && kind !== 'folder') || !path) return null;
  return toPathResource(
    kind,
    path,
    element.getAttribute('data-resource-display-path'),
    workspacePath
  );
}

function resourceFromHref(
  href: string | null | undefined,
  label: string,
  workspacePath?: string | null
): ConversationResourceTarget | null {
  if (!href) return null;
  const pathTarget = resolveMarkdownWorkspacePathTarget(
    href,
    label,
    workspacePath
  );
  if (pathTarget) {
    return toPathResource(
      pathTarget.nodeType,
      pathTarget.path,
      pathTarget.displayPath,
      workspacePath
    );
  }
  return toWebResource(href);
}

function resourceFromText(
  text: string,
  workspacePath?: string | null
): ConversationResourceTarget | null {
  const trimmed = text.trim();
  if (
    !trimmed ||
    trimmed.length > MAX_SELECTED_RESOURCE_CHARS ||
    /[\r\n]/.test(trimmed)
  ) {
    return null;
  }
  const web = toWebResource(trimmed);
  if (web) return web;
  const inline = resolveMarkdownInlineResource(trimmed, workspacePath);
  if (inline?.pathTarget) {
    return toPathResource(
      inline.pathTarget.nodeType,
      inline.pathTarget.path,
      inline.pathTarget.displayPath,
      workspacePath
    );
  }
  if (inline?.href) return toWebResource(inline.href);
  return null;
}

function resourceFromLinkElement(
  link: HTMLElement,
  workspacePath?: string | null
): ConversationResourceTarget | null {
  const fromAttrs = resourceFromPathAttrs(link, workspacePath);
  if (fromAttrs) return fromAttrs;

  const href =
    link.getAttribute('data-resource-href') ||
    (link instanceof HTMLAnchorElement ? link.href : null) ||
    link.getAttribute('href');
  const kind = link.getAttribute('data-resource-kind');
  if (kind === 'web' || (href && /^https?:/i.test(href))) {
    return toWebResource(href ?? '');
  }
  return resourceFromHref(href, link.textContent ?? '', workspacePath);
}

export function findConversationResourceTarget(
  eventTarget: EventTarget | null,
  workspacePath?: string | null
): ConversationResourceTarget | null {
  const element = asElement(eventTarget);
  if (!element) return null;

  const resourceLink = element.closest(CONVERSATION_RESOURCE_LINK_SELECTOR);
  if (resourceLink instanceof HTMLElement) {
    return resourceFromLinkElement(resourceLink, workspacePath);
  }

  const toolTarget = element.closest(CONVERSATION_TOOL_TARGET_SELECTOR);
  if (toolTarget instanceof HTMLElement) {
    const fromTool = resourceFromPathAttrs(toolTarget, workspacePath);
    if (fromTool) return fromTool;
  }

  const anchor = element.closest('a[href]');
  if (anchor instanceof HTMLElement) {
    const fromAnchor = resourceFromLinkElement(anchor, workspacePath);
    if (fromAnchor) return fromAnchor;
  }

  if (selectionContainsNode(element)) {
    const selected = getContextMenuSelectedText(element);
    const fromSelection = resourceFromText(selected, workspacePath);
    if (fromSelection) return fromSelection;
  }

  const code = element.closest('code');
  if (
    code instanceof HTMLElement &&
    !code.closest('pre') &&
    !code.closest(CONVERSATION_RESOURCE_LINK_SELECTOR)
  ) {
    return resourceFromText(code.textContent ?? '', workspacePath);
  }

  return null;
}

export function buildConversationResourceMenuItems(
  resource: ConversationResourceTarget,
  labels: ConversationResourceMenuLabels,
  actions: ConversationResourceMenuActions
): ProductContextMenuItem[] {
  const items: ProductContextMenuItem[] = [
    {
      id: 'copy-relative-path',
      label: labels.copyRelativePath,
      onSelect: () => {
        actions.onCopy(resource.relativePath);
      },
    },
    {
      id: 'copy-absolute-path',
      label: labels.copyAbsolutePath,
      onSelect: () => {
        actions.onCopy(
          resource.kind === 'web' ? resource.href : resource.absolutePath
        );
      },
    },
    {
      id: 'open-in-new-tab',
      label: labels.openInNewTab,
      onSelect: () => {
        actions.onOpenInNewTab(resource);
      },
    },
  ];

  if (resource.kind === 'web') {
    items.push({
      id: 'open-in-default-browser',
      label: labels.openInDefaultBrowser,
      onSelect: () => {
        actions.onOpenInDefaultBrowser(resource);
      },
    });
  } else {
    items.push({
      id: 'open-in-folder',
      label: labels.openInFolder,
      onSelect: () => {
        actions.onOpenInFolder(resource);
      },
    });
  }

  return items;
}
