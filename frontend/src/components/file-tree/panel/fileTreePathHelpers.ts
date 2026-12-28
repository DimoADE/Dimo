import type { FileReferencePayload } from '@/utils/fileReferences';
import type { FileTreeLazyListing } from '../file-tree-utils';

export function resolveParentFolderForNode(
  relativePath: string | null,
  nodeType: 'file' | 'folder' | null
): string {
  if (!relativePath) {
    return '';
  }
  if (nodeType === 'folder') {
    return relativePath;
  }
  const separatorIndex = relativePath.lastIndexOf('/');
  return separatorIndex >= 0 ? relativePath.slice(0, separatorIndex) : '';
}

export function getParentDirectoryPath(relativePath: string): string {
  return relativePath.includes('/')
    ? relativePath.slice(0, relativePath.lastIndexOf('/'))
    : '';
}

export function buildMoveDestinationRelativePath(
  sourceRelativePath: string,
  targetDirectoryPath: string
): string {
  const segments = sourceRelativePath.split('/').filter(Boolean);
  const leafName = segments.at(-1) ?? sourceRelativePath;
  return targetDirectoryPath ? `${targetDirectoryPath}/${leafName}` : leafName;
}

export function canDropFileReferenceIntoDirectory(
  dragged: FileReferencePayload | null,
  targetDirectoryPath: string
): boolean {
  if (!dragged) {
    return false;
  }

  const sourcePath = dragged.relativePath;
  if (!sourcePath) {
    return false;
  }

  if (sourcePath === targetDirectoryPath) {
    return false;
  }

  const sourceType = dragged.kind === 'directory' ? 'folder' : 'file';
  const sourceParent = resolveParentFolderForNode(sourcePath, sourceType);
  if (sourceParent === targetDirectoryPath) {
    return false;
  }

  return !(
    dragged.kind === 'directory' &&
    targetDirectoryPath.startsWith(`${sourcePath}/`)
  );
}

export function isInvalidFileTreeItemName(name: string): boolean {
  return (
    !name ||
    name === '.' ||
    name === '..' ||
    /[<>:"/\\|?*]/.test(name) ||
    Array.from(name).some((character) => character.charCodeAt(0) < 32)
  );
}

export function isInvalidFileTreeRelativePath(rawPath: string): boolean {
  const trimmed = rawPath.trim();
  if (!trimmed || trimmed.startsWith('/') || trimmed.endsWith('/')) {
    return true;
  }
  return trimmed
    .split('/')
    .some((segment) => isInvalidFileTreeItemName(segment));
}

export function collectAncestorDirectoryPaths(relativePath: string): string[] {
  const segments = relativePath.split('/').filter(Boolean);
  const ancestors: string[] = [];
  let current = '';
  for (let index = 0; index < segments.length - 1; index += 1) {
    current = current ? `${current}/${segments[index]}` : segments[index]!;
    ancestors.push(current);
  }
  return ancestors;
}

export function remapPathSet(
  paths: Set<string>,
  sourcePath: string,
  nextPath: string
): Set<string> {
  const remap = (path: string) =>
    path === sourcePath || path.startsWith(`${sourcePath}/`)
      ? nextPath + path.slice(sourcePath.length)
      : path;
  return new Set(Array.from(paths, remap));
}

export function remapLazyListingPaths(
  current: FileTreeLazyListing,
  sourcePath: string,
  nextPath: string
): FileTreeLazyListing {
  return {
    files: remapPathSet(current.files, sourcePath, nextPath),
    directories: remapPathSet(current.directories, sourcePath, nextPath),
    gitignoredFiles: remapPathSet(
      current.gitignoredFiles,
      sourcePath,
      nextPath
    ),
    gitignoredDirectories: remapPathSet(
      current.gitignoredDirectories,
      sourcePath,
      nextPath
    ),
    loadableDirectories: remapPathSet(
      current.loadableDirectories,
      sourcePath,
      nextPath
    ),
    loadedDirectories: remapPathSet(
      current.loadedDirectories,
      sourcePath,
      nextPath
    ),
  };
}
