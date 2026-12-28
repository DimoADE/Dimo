export type FileTreeKeyIntentInput = {
  key: string;
  code?: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey?: boolean;
  isMac: boolean;
  hasSelection: boolean;
  selectedNodeType?: 'file' | 'folder' | null;
  isEditingInput?: boolean;
  isTreeFocused?: boolean;
};

export type FileTreeKeyIntent =
  | {
      type: 'move';
      direction: 'prev' | 'next' | 'first' | 'last';
      extendSelection: boolean;
    }
  | { type: 'expandOrDescend' }
  | { type: 'collapseOrAscend' }
  | { type: 'activate' }
  | { type: 'rename' }
  | { type: 'delete' }
  | { type: 'copyAbsolutePath' }
  | { type: 'copyRelativePath' }
  | { type: 'openSearch'; mode: 'filename' }
  | { type: 'findInFolder'; mode: 'content' }
  | { type: 'toggleHiddenFiles' }
  | { type: 'undo' }
  | { type: 'redo' }
  | { type: 'typeToFilter'; char: string };

function isSinglePrintableNonSpaceChar(key: string): boolean {
  if (key.length !== 1) {
    return false;
  }
  const codePoint = key.charCodeAt(0);
  if (codePoint < 32 || codePoint === 127) {
    return false;
  }
  return key.trim().length === 1;
}

export function resolveFileTreeKeyIntent(
  input: FileTreeKeyIntentInput
): FileTreeKeyIntent | null {
  if (input.isEditingInput) {
    return null;
  }

  const altKey = Boolean(input.altKey);
  const primaryModifier = input.isMac ? input.metaKey : input.ctrlKey;
  const secondaryModifier = input.isMac ? input.ctrlKey : input.metaKey;
  const noModifiers =
    !input.ctrlKey && !input.metaKey && !altKey && !input.shiftKey;
  const lowerKey = input.key.toLowerCase();

  // Undo / Redo
  if (primaryModifier && !secondaryModifier && !altKey && lowerKey === 'z') {
    return input.shiftKey ? { type: 'redo' } : { type: 'undo' };
  }
  if (
    !input.isMac &&
    input.ctrlKey &&
    !input.metaKey &&
    !altKey &&
    !input.shiftKey &&
    lowerKey === 'y'
  ) {
    return { type: 'redo' };
  }

  // Search / Find in Folder
  if (primaryModifier && !secondaryModifier && !altKey && lowerKey === 'f') {
    return input.shiftKey
      ? { type: 'findInFolder', mode: 'content' }
      : { type: 'openSearch', mode: 'filename' };
  }

  // Toggle hidden files (Cmd/Ctrl+Shift+.)
  if (
    primaryModifier &&
    !secondaryModifier &&
    !altKey &&
    input.shiftKey &&
    (input.key === '.' || input.key === '>' || input.code === 'Period')
  ) {
    return { type: 'toggleHiddenFiles' };
  }

  // Copy relative / absolute path
  if (primaryModifier && !secondaryModifier && lowerKey === 'c') {
    if (!input.hasSelection) {
      return null;
    }
    if (input.shiftKey && (!altKey || input.isMac)) {
      return { type: 'copyRelativePath' };
    }
    if (!input.shiftKey && !altKey) {
      return { type: 'copyAbsolutePath' };
    }
    return null;
  }

  // macOS explicit open/activate shortcuts (Cmd+O, Cmd+ArrowDown)
  if (
    input.isMac &&
    input.metaKey &&
    !input.ctrlKey &&
    !altKey &&
    !input.shiftKey &&
    (lowerKey === 'o' || input.key === 'ArrowDown')
  ) {
    return input.hasSelection ? { type: 'activate' } : null;
  }

  // Delete shortcuts: Cmd+Backspace / Cmd+Delete on Mac; Delete or Ctrl+Delete/Backspace on Win/Linux
  if (
    !altKey &&
    !input.shiftKey &&
    (input.key === 'Delete' || input.key === 'Backspace')
  ) {
    if (!input.hasSelection) {
      return null;
    }
    if (input.isMac) {
      if (input.metaKey && !input.ctrlKey) {
        return { type: 'delete' };
      }
      return null;
    }
    if (
      (input.key === 'Delete' && !input.metaKey) ||
      (input.key === 'Backspace' && input.ctrlKey && !input.metaKey)
    ) {
      return { type: 'delete' };
    }
    return null;
  }

  // Rename: F2 on all platforms; Enter on macOS
  if (noModifiers && input.key === 'F2') {
    return input.hasSelection ? { type: 'rename' } : null;
  }
  if (noModifiers && input.key === 'Enter') {
    if (!input.hasSelection) {
      return null;
    }
    return input.isMac ? { type: 'rename' } : { type: 'activate' };
  }
  if (noModifiers && input.key === ' ') {
    return input.hasSelection ? { type: 'activate' } : null;
  }

  // Tree navigation
  if (!input.ctrlKey && !input.metaKey && !altKey) {
    switch (input.key) {
      case 'ArrowUp':
        return {
          type: 'move',
          direction: 'prev',
          extendSelection: input.shiftKey,
        };
      case 'ArrowDown':
        return {
          type: 'move',
          direction: 'next',
          extendSelection: input.shiftKey,
        };
      case 'Home':
        return {
          type: 'move',
          direction: 'first',
          extendSelection: input.shiftKey,
        };
      case 'End':
        return {
          type: 'move',
          direction: 'last',
          extendSelection: input.shiftKey,
        };
      case 'ArrowRight':
        if (!input.shiftKey && input.hasSelection) {
          return { type: 'expandOrDescend' };
        }
        return null;
      case 'ArrowLeft':
        if (!input.shiftKey && input.hasSelection) {
          return { type: 'collapseOrAscend' };
        }
        return null;
      default:
        break;
    }

    // Type-to-filter for single printable non-space characters when focused in tree list
    if (
      input.isTreeFocused !== false &&
      isSinglePrintableNonSpaceChar(input.key)
    ) {
      return { type: 'typeToFilter', char: input.key };
    }
  }

  return null;
}
