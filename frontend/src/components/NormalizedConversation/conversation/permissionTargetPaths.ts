import type { Project } from 'shared/types';
import { type OutsideWorkspaceLinkTarget, asObject, pickNonEmptyString } from './PermissionRequestCard';

export interface PermissionTargetCandidate {
  path: string;
  isDirectoryHint: boolean;
}

type NormalizedAbsolutePath = {
  kind: 'posix' | 'drive' | 'unc';
  prefix: string;
  segments: string[];
  minSegments: number;
  normalized: string;
  comparable: string;
  isWindows: boolean;
  preferBackslash: boolean;
};

function parseAbsolutePath(rawPath: string): NormalizedAbsolutePath | null {
  const trimmed = rawPath.trim();
  if (!trimmed) return null;
  const preferBackslash = trimmed.includes('\\') && !trimmed.includes('/');
  let forward = trimmed.replace(/\\/g, '/');
  if (/^\/\/\?\/unc\//i.test(forward)) {
    forward = `//${forward.slice(8)}`;
  } else if (forward.startsWith('//?/')) {
    forward = forward.slice(4);
  }

  let kind: NormalizedAbsolutePath['kind'];
  let prefix = '';
  let rest = '';
  let isWindows = false;
  let minSegments = 0;

  if (/^[a-zA-Z]:(\/|$)/.test(forward)) {
    kind = 'drive';
    prefix = `${forward.slice(0, 2)}/`;
    rest = forward.slice(2);
    isWindows = true;
  } else if (forward.startsWith('//')) {
    kind = 'unc';
    prefix = '//';
    rest = forward.slice(2);
    isWindows = true;
    minSegments = 2; // Preserve //server/share
  } else if (forward.startsWith('/')) {
    kind = 'posix';
    prefix = '/';
    rest = forward.slice(1);
  } else {
    return null;
  }

  const segments: string[] = [];
  for (const part of rest.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') {
      if (segments.length > minSegments) {
        segments.pop();
      }
      continue;
    }
    segments.push(part);
  }

  if (kind === 'unc' && segments.length < minSegments) {
    return null;
  }

  const normalized =
    segments.length > 0 ? `${prefix}${segments.join('/')}` : prefix;
  const comparable = isWindows ? normalized.toLowerCase() : normalized;

  return {
    kind,
    prefix,
    segments,
    minSegments,
    normalized,
    comparable,
    isWindows,
    preferBackslash,
  };
}

function isComparableInsideRoot(
  targetComparable: string,
  rootComparable: string
): boolean {
  if (targetComparable === rootComparable) return true;
  if (rootComparable.endsWith('/')) {
    return targetComparable.startsWith(rootComparable);
  }
  return targetComparable.startsWith(`${rootComparable}/`);
}

export function isPathWithinRoot(
  targetPath: string | null | undefined,
  rootPath: string | null | undefined
): boolean {
  if (!targetPath || !rootPath) return false;
  const parsedTarget = parseAbsolutePath(targetPath);
  const parsedRoot = parseAbsolutePath(rootPath);
  if (!parsedTarget || !parsedRoot) return false;
  return isComparableInsideRoot(parsedTarget.comparable, parsedRoot.comparable);
}

function formatParsedDirectory(
  parsed: NormalizedAbsolutePath,
  targetSegments: string[]
): { linkPath: string; displayName: string } | null {
  if (parsed.kind === 'unc') {
    if (targetSegments.length < parsed.minSegments) {
      return null;
    }
  } else if (targetSegments.length === 0) {
    // Never propose linking a bare filesystem or drive root (`/` or `C:\`).
    return null;
  }
  const rawDir = `${parsed.prefix}${targetSegments.join('/')}`;
  const linkPath = parsed.preferBackslash
    ? rawDir.replace(/\//g, '\\')
    : rawDir;
  const displayName = targetSegments[targetSegments.length - 1] ?? linkPath;
  return { linkPath, displayName };
}

function parentDirectoryForParsed(
  parsed: NormalizedAbsolutePath
): { linkPath: string; displayName: string } | null {
  if (parsed.kind === 'unc') {
    if (parsed.segments.length < parsed.minSegments) {
      return null;
    }
    const parentSegments =
      parsed.segments.length > parsed.minSegments
        ? parsed.segments.slice(0, -1)
        : parsed.segments;
    return formatParsedDirectory(parsed, parentSegments);
  }
  const parentSegments =
    parsed.segments.length > 1 ? parsed.segments.slice(0, -1) : [];
  return formatParsedDirectory(parsed, parentSegments);
}

export function resolveCrossDirectoryLinkTarget({
  targetPath,
  projects,
  isDirectoryHint = false,
}: {
  targetPath: string | null | undefined;
  projects?: ReadonlyArray<Project> | null;
  isDirectoryHint?: boolean;
}): OutsideWorkspaceLinkTarget | null {
  if (!targetPath) return null;
  const parsedTarget = parseAbsolutePath(targetPath);
  if (!parsedTarget) return null;

  let matchedProject: Project | null = null;
  let longestPrefixLen = -1;

  for (const project of projects ?? []) {
    if (project.hidden || !project.root_path) continue;
    const parsedProjectRoot = parseAbsolutePath(project.root_path);
    if (!parsedProjectRoot) continue;
    if (
      isComparableInsideRoot(
        parsedTarget.comparable,
        parsedProjectRoot.comparable
      ) &&
      parsedProjectRoot.comparable.length > longestPrefixLen
    ) {
      matchedProject = project;
      longestPrefixLen = parsedProjectRoot.comparable.length;
    }
  }

  if (matchedProject) {
    return {
      targetPath,
      matchedProject,
      linkPath: matchedProject.root_path,
      displayName: matchedProject.name,
    };
  }

  const treatAsDirectory =
    isDirectoryHint || /[\\/]+$/.test(targetPath.trim());
  const resolvedDir = treatAsDirectory
    ? formatParsedDirectory(parsedTarget, parsedTarget.segments)
    : parentDirectoryForParsed(parsedTarget);
  if (!resolvedDir) return null;

  return {
    targetPath,
    matchedProject: null,
    linkPath: resolvedDir.linkPath,
    displayName: resolvedDir.displayName,
  };
}

export function detectOutsideWorkspaceLinkTarget({
  targetPath,
  workingDir,
  projects,
  isDirectoryHint = false,
}: {
  targetPath: string | null | undefined;
  workingDir: string | null | undefined;
  projects?: ReadonlyArray<Project> | null;
  isDirectoryHint?: boolean;
}): OutsideWorkspaceLinkTarget | null {
  if (!targetPath || !workingDir) return null;
  const parsedTarget = parseAbsolutePath(targetPath);
  const parsedWorkingDir = parseAbsolutePath(workingDir);
  if (!parsedTarget || !parsedWorkingDir) return null;
  if (
    isComparableInsideRoot(
      parsedTarget.comparable,
      parsedWorkingDir.comparable
    )
  ) {
    return null;
  }
  return resolveCrossDirectoryLinkTarget({
    targetPath,
    projects,
    isDirectoryHint,
  });
}

function pushStringListCandidates(
  value: unknown,
  isDirectoryHint: boolean,
  addCandidate: (path: string | null, isDirectoryHint: boolean) => void
) {
  if (!Array.isArray(value)) return;
  for (const item of value) {
    if (typeof item === 'string') {
      const trimmed = item.trim();
      if (trimmed.length > 0) {
        addCandidate(trimmed, isDirectoryHint);
      }
    }
  }
}

function collectAdditionalPermissionPaths(
  rawPermissions: unknown,
  addCandidate: (path: string | null, isDirectoryHint: boolean) => void
) {
  const perms = asObject(rawPermissions);
  if (!perms) return;
  const containers = [
    perms,
    asObject(perms.fileSystem),
    asObject(perms.file_system),
  ];
  for (const container of containers) {
    if (!container) continue;
    pushStringListCandidates(container.writableRoots, true, addCandidate);
    pushStringListCandidates(container.writable_roots, true, addCandidate);
    pushStringListCandidates(container.write, true, addCandidate);
    pushStringListCandidates(container.readableRoots, true, addCandidate);
    pushStringListCandidates(container.readable_roots, true, addCandidate);
    pushStringListCandidates(container.read, true, addCandidate);
    pushStringListCandidates(container.paths, false, addCandidate);
  }
}

export function extractPermissionTargetCandidates(
  details: unknown,
  primaryPath: string | null
): PermissionTargetCandidate[] {
  const record = asObject(details);
  const fields = asObject(record?.fields);
  const candidateObjects = [
    record,
    fields,
    asObject(fields?.rawInput),
    asObject(fields?.input),
    asObject(record?.rawInput),
    asObject(record?.input),
  ];

  const results: PermissionTargetCandidate[] = [];
  const seen = new Set<string>();
  const addCandidate = (path: string | null, isDirectoryHint: boolean) => {
    if (!path) return;
    const trimmed = path.trim();
    if (!trimmed) return;
    const key = `${trimmed}\0${isDirectoryHint ? '1' : '0'}`;
    if (seen.has(key)) return;
    seen.add(key);
    results.push({ path: trimmed, isDirectoryHint });
  };

  // 1) Explicit Claude blocked paths take highest priority.
  for (const obj of candidateObjects) {
    addCandidate(
      pickNonEmptyString(obj, 'blockedPath') ??
        pickNonEmptyString(obj, 'blocked_path'),
      false
    );
  }

  // 2) Codex item/fileChange/requestApproval grantRoot is explicitly a directory.
  for (const obj of candidateObjects) {
    addCandidate(
      pickNonEmptyString(obj, 'grantRoot') ??
        pickNonEmptyString(obj, 'grant_root'),
      true
    );
  }

  // 3) Primary path surfaced from diffs or locations.
  if (primaryPath && primaryPath.trim().length > 0) {
    addCandidate(primaryPath, false);
  }

  // 4) Codex item/fileChange/requestApproval changes[].path even without inline diff fields.
  for (const obj of candidateObjects) {
    if (!Array.isArray(obj?.changes)) continue;
    for (const item of obj.changes) {
      const change = asObject(item);
      if (!change) continue;
      addCandidate(
        pickNonEmptyString(change, 'path') ??
          pickNonEmptyString(change, 'file_path') ??
          pickNonEmptyString(change, 'filePath'),
        false
      );
    }
  }

  // 5) Direct file/target path fields on tool inputs.
  for (const obj of candidateObjects) {
    addCandidate(
      pickNonEmptyString(obj, 'file_path') ??
        pickNonEmptyString(obj, 'filePath') ??
        pickNonEmptyString(obj, 'path') ??
        pickNonEmptyString(obj, 'target_file') ??
        pickNonEmptyString(obj, 'targetPath') ??
        pickNonEmptyString(obj, 'target_path'),
      false
    );
  }

  // 6) Codex item/commandExecution/requestApproval additionalPermissions paths.
  for (const obj of candidateObjects) {
    if (!obj) continue;
    collectAdditionalPermissionPaths(obj.additionalPermissions, addCandidate);
    collectAdditionalPermissionPaths(obj.additional_permissions, addCandidate);
  }

  // 7) Codex item/commandExecution/requestApproval cwd (directory).
  for (const obj of candidateObjects) {
    addCandidate(pickNonEmptyString(obj, 'cwd'), true);
  }

  return results;
}

export function extractPermissionTargetPath(
  details: unknown,
  primaryPath: string | null
): PermissionTargetCandidate | null {
  return extractPermissionTargetCandidates(details, primaryPath)[0] ?? null;
}



