import type { BotHomeFileEntry } from 'shared/types';

export const HOST_MANAGED_BOOTSTRAP_MARKER = '<!-- Managed by Dimo Host -->';

const HOST_MANAGED_FILES = new Set([
  'AGENTS.md',
  'CLAUDE.md',
  'memory/readd-guard.json',
]);

const HOST_MANAGED_PREFIXES = ['memory/undo/', '.dimo/'];

export type SpecialFileTone = 'accent' | 'readonly' | 'neutral';

export interface SpecialEntryMeta {
  badgeKey: string;
  descriptionKey: string;
  tone: SpecialFileTone;
  sortOrder: number;
  highlight: boolean;
}

export interface HomeFileTreeNode {
  name: string;
  relativePath: string;
  isDir: boolean;
  sizeBytes: number;
  modifiedAt: string | null;
  sha256: string | null;
  children: HomeFileTreeNode[];
}

export function normalizeRelativePath(path: string): string {
  return path.replaceAll('\\', '/').replace(/^\/+|\/+$/g, '');
}

export function isHostManagedFile(
  relativePath: string,
  content?: string | null
): boolean {
  const normalized = normalizeRelativePath(relativePath);
  if (HOST_MANAGED_FILES.has(normalized)) {
    return true;
  }
  if (HOST_MANAGED_PREFIXES.some((prefix) => normalized.startsWith(prefix))) {
    return true;
  }
  if (content && content.includes(HOST_MANAGED_BOOTSTRAP_MARKER)) {
    return true;
  }
  return false;
}

export function isDeletableHomeFile(
  relativePath: string,
  content?: string | null
): boolean {
  const normalized = normalizeRelativePath(relativePath);
  if (!normalized || normalized === 'bot.json') {
    return false;
  }
  return !isHostManagedFile(normalized, content);
}

export function getSpecialEntryMeta(
  relativePath: string,
  isDir: boolean
): SpecialEntryMeta | null {
  const normalized = normalizeRelativePath(relativePath);

  if (!isDir) {
    switch (normalized) {
      case 'SOUL.md':
        return {
          badgeKey: 'homeFiles.meta.soul.badge',
          descriptionKey: 'homeFiles.meta.soul.desc',
          tone: 'accent',
          sortOrder: 10,
          highlight: true,
        };
      case 'MEMORY.md':
        return {
          badgeKey: 'homeFiles.meta.memory.badge',
          descriptionKey: 'homeFiles.meta.memory.desc',
          tone: 'accent',
          sortOrder: 20,
          highlight: true,
        };
      case 'connectors.json':
        return {
          badgeKey: 'homeFiles.meta.connectors.badge',
          descriptionKey: 'homeFiles.meta.connectors.desc',
          tone: 'accent',
          sortOrder: 30,
          highlight: true,
        };
      case 'AGENTS.md':
      case 'CLAUDE.md':
        return {
          badgeKey: 'homeFiles.meta.systemManaged.badge',
          descriptionKey: 'homeFiles.meta.systemManaged.desc',
          tone: 'readonly',
          sortOrder: 40,
          highlight: true,
        };
      case 'bot.json':
        return {
          badgeKey: 'homeFiles.meta.manifest.badge',
          descriptionKey: 'homeFiles.meta.manifest.desc',
          tone: 'neutral',
          sortOrder: 50,
          highlight: false,
        };
      case 'memory/archive.md':
        return {
          badgeKey: 'homeFiles.meta.archive.badge',
          descriptionKey: 'homeFiles.meta.archive.desc',
          tone: 'neutral',
          sortOrder: 60,
          highlight: false,
        };
      case 'memory/readd-guard.json':
        return {
          badgeKey: 'homeFiles.meta.readdGuard.badge',
          descriptionKey: 'homeFiles.meta.readdGuard.desc',
          tone: 'readonly',
          sortOrder: 70,
          highlight: true,
        };
      default:
        return null;
    }
  }

  switch (normalized) {
    case 'memory':
      return {
        badgeKey: 'homeFiles.meta.memoryDir.badge',
        descriptionKey: 'homeFiles.meta.memoryDir.desc',
        tone: 'neutral',
        sortOrder: 100,
        highlight: true,
      };
    case 'skills':
      return {
        badgeKey: 'homeFiles.meta.skillsDir.badge',
        descriptionKey: 'homeFiles.meta.skillsDir.desc',
        tone: 'neutral',
        sortOrder: 110,
        highlight: true,
      };
    case 'automations':
      return {
        badgeKey: 'homeFiles.meta.automationsDir.badge',
        descriptionKey: 'homeFiles.meta.automationsDir.desc',
        tone: 'neutral',
        sortOrder: 120,
        highlight: true,
      };
    case 'artifacts':
      return {
        badgeKey: 'homeFiles.meta.artifactsDir.badge',
        descriptionKey: 'homeFiles.meta.artifactsDir.desc',
        tone: 'neutral',
        sortOrder: 130,
        highlight: true,
      };
    case 'collection':
      return {
        badgeKey: 'homeFiles.meta.collectionDir.badge',
        descriptionKey: 'homeFiles.meta.collectionDir.desc',
        tone: 'neutral',
        sortOrder: 140,
        highlight: true,
      };
    default:
      return null;
  }
}

export function detectEditorLanguage(
  relativePath: string
): 'markdown' | 'json' | 'text' {
  const lower = relativePath.toLowerCase();
  if (lower.endsWith('.md') || lower.endsWith('.markdown')) {
    return 'markdown';
  }
  if (lower.endsWith('.json')) {
    return 'json';
  }
  return 'text';
}

export function formatBytes(sizeBytes: number): string {
  if (sizeBytes < 1024) {
    return `${sizeBytes} B`;
  }
  const kb = sizeBytes / 1024;
  if (kb < 1024) {
    return `${kb.toFixed(1)} KB`;
  }
  return `${(kb / 1024).toFixed(1)} MB`;
}

function compareNodes(a: HomeFileTreeNode, b: HomeFileTreeNode): number {
  const metaA = getSpecialEntryMeta(a.relativePath, a.isDir);
  const metaB = getSpecialEntryMeta(b.relativePath, b.isDir);
  if (metaA && metaB && metaA.sortOrder !== metaB.sortOrder) {
    return metaA.sortOrder - metaB.sortOrder;
  }
  if (metaA && !metaB) return -1;
  if (!metaA && metaB) return 1;
  if (a.isDir !== b.isDir) {
    return a.isDir ? 1 : -1;
  }
  return a.name.localeCompare(b.name);
}

function sortTree(nodes: HomeFileTreeNode[]): HomeFileTreeNode[] {
  nodes.sort(compareNodes);
  for (const node of nodes) {
    if (node.children.length > 0) {
      sortTree(node.children);
    }
  }
  return nodes;
}

export function buildFileTree(entries: BotHomeFileEntry[]): HomeFileTreeNode[] {
  const nodeMap = new Map<string, HomeFileTreeNode>();
  const roots: HomeFileTreeNode[] = [];

  const ensureNode = (
    relativePath: string,
    isDir: boolean,
    entry?: BotHomeFileEntry
  ): HomeFileTreeNode => {
    const existing = nodeMap.get(relativePath);
    if (existing) {
      if (entry) {
        existing.isDir = entry.isDir;
        existing.sizeBytes = entry.sizeBytes;
        existing.modifiedAt = entry.modifiedAt;
        existing.sha256 = entry.sha256;
      }
      return existing;
    }

    const segments = relativePath.split('/');
    const name = segments[segments.length - 1] ?? relativePath;
    const created: HomeFileTreeNode = {
      name,
      relativePath,
      isDir,
      sizeBytes: entry?.sizeBytes ?? 0,
      modifiedAt: entry?.modifiedAt ?? null,
      sha256: entry?.sha256 ?? null,
      children: [],
    };
    nodeMap.set(relativePath, created);

    if (segments.length > 1) {
      const parentPath = segments.slice(0, -1).join('/');
      const parent = ensureNode(parentPath, true);
      parent.children.push(created);
    } else {
      roots.push(created);
    }

    return created;
  };

  for (const entry of entries) {
    const normalized = normalizeRelativePath(entry.relativePath);
    if (!normalized) continue;
    ensureNode(normalized, entry.isDir, entry);
  }

  return sortTree(roots);
}

export function findDefaultFilePath(
  entries: BotHomeFileEntry[]
): string | null {
  const files = entries
    .filter((entry) => !entry.isDir)
    .map((entry) => normalizeRelativePath(entry.relativePath));

  const preferred = ['SOUL.md', 'MEMORY.md', 'connectors.json', 'bot.json'];
  for (const candidate of preferred) {
    if (files.includes(candidate)) {
      return candidate;
    }
  }
  return files[0] ?? null;
}
