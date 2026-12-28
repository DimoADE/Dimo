export type FileTreeSelectionNodeType = 'file' | 'folder';

export type FileTreeSelectionState = {
  activePath: string | null;
  activeType: FileTreeSelectionNodeType | null;
  anchorPath: string | null;
  selectedPaths: Set<string>;
};

export function createEmptyFileTreeSelection(): FileTreeSelectionState {
  return {
    activePath: null,
    activeType: null,
    anchorPath: null,
    selectedPaths: new Set(),
  };
}

export function selectSingleNode(
  path: string,
  type: FileTreeSelectionNodeType
): FileTreeSelectionState {
  return {
    activePath: path,
    activeType: type,
    anchorPath: path,
    selectedPaths: new Set([path]),
  };
}

export function toggleNodeSelection(
  state: FileTreeSelectionState,
  path: string,
  type: FileTreeSelectionNodeType
): FileTreeSelectionState {
  const nextSelected = new Set(state.selectedPaths);

  if (nextSelected.has(path)) {
    nextSelected.delete(path);
    if (nextSelected.size === 0) {
      return createEmptyFileTreeSelection();
    }

    const activeRemoved = state.activePath === path;
    const nextActivePath = activeRemoved
      ? (Array.from(nextSelected).at(-1) ?? null)
      : state.activePath;
    const nextActiveType = activeRemoved ? null : state.activeType;
    const nextAnchorPath =
      state.anchorPath === path ? nextActivePath : state.anchorPath;

    return {
      activePath: nextActivePath,
      activeType: nextActiveType,
      anchorPath: nextAnchorPath,
      selectedPaths: nextSelected,
    };
  }

  nextSelected.add(path);
  return {
    activePath: path,
    activeType: type,
    anchorPath: path,
    selectedPaths: nextSelected,
  };
}

export function selectNodeRange(
  state: FileTreeSelectionState,
  orderedPaths: readonly string[],
  targetPath: string,
  targetType: FileTreeSelectionNodeType
): FileTreeSelectionState {
  const anchor = state.anchorPath ?? state.activePath;
  if (!anchor) {
    return selectSingleNode(targetPath, targetType);
  }

  const anchorIndex = orderedPaths.indexOf(anchor);
  const targetIndex = orderedPaths.indexOf(targetPath);
  if (anchorIndex === -1 || targetIndex === -1) {
    return selectSingleNode(targetPath, targetType);
  }

  const start = Math.min(anchorIndex, targetIndex);
  const end = Math.max(anchorIndex, targetIndex);
  const selectedPaths = new Set(orderedPaths.slice(start, end + 1));

  return {
    activePath: targetPath,
    activeType: targetType,
    anchorPath: anchor,
    selectedPaths,
  };
}

export function preserveSelectionForContextMenu(
  state: FileTreeSelectionState,
  path: string,
  type: FileTreeSelectionNodeType
): FileTreeSelectionState {
  if (!state.selectedPaths.has(path)) {
    return selectSingleNode(path, type);
  }

  if (state.activePath === path && state.activeType === type) {
    return state;
  }

  return {
    ...state,
    activePath: path,
    activeType: type,
  };
}

export function pruneFileTreeSelection(
  state: FileTreeSelectionState,
  validPaths: ReadonlySet<string>
): FileTreeSelectionState {
  if (
    state.selectedPaths.size === 0 &&
    state.activePath === null &&
    state.anchorPath === null
  ) {
    return state;
  }

  const nextSelected = new Set<string>();
  state.selectedPaths.forEach((path) => {
    if (validPaths.has(path)) {
      nextSelected.add(path);
    }
  });

  const selectedChanged = nextSelected.size !== state.selectedPaths.size;
  const activeValid =
    state.activePath !== null && validPaths.has(state.activePath);
  const anchorValid =
    state.anchorPath !== null && validPaths.has(state.anchorPath);

  if (
    !selectedChanged &&
    (state.activePath === null || activeValid) &&
    (state.anchorPath === null || anchorValid)
  ) {
    return state;
  }

  if (nextSelected.size === 0) {
    return createEmptyFileTreeSelection();
  }

  const nextActivePath = activeValid
    ? state.activePath
    : (Array.from(nextSelected).at(-1) ?? null);
  const nextActiveType = activeValid ? state.activeType : null;
  const nextAnchorPath = anchorValid ? state.anchorPath : nextActivePath;

  return {
    activePath: nextActivePath,
    activeType: nextActiveType,
    anchorPath: nextAnchorPath,
    selectedPaths: nextSelected,
  };
}
