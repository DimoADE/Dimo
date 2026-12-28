export type FileTreeUndoEntry = {
  label: string;
  undo: () => Promise<void>;
  redo: () => Promise<void>;
};

export type FileTreeUndoManager = {
  push: (root: string, entry: FileTreeUndoEntry) => void;
  undo: (root: string) => Promise<FileTreeUndoEntry | null>;
  redo: (root: string) => Promise<FileTreeUndoEntry | null>;
  canUndo: (root: string) => boolean;
  canRedo: (root: string) => boolean;
  clear: (root: string) => void;
  peekUndo: (root: string) => FileTreeUndoEntry | null;
  peekRedo: (root: string) => FileTreeUndoEntry | null;
  isReplaying: (root: string) => boolean;
};

type RootUndoHistory = {
  undoStack: FileTreeUndoEntry[];
  redoStack: FileTreeUndoEntry[];
  replaying: boolean;
  generation: number;
};

export function createFileTreeUndoManager(maxSteps = 50): FileTreeUndoManager {
  const limit = Math.max(1, Math.floor(maxSteps));
  const histories = new Map<string, RootUndoHistory>();

  const getOrCreateHistory = (root: string): RootUndoHistory => {
    let history = histories.get(root);
    if (!history) {
      history = {
        undoStack: [],
        redoStack: [],
        replaying: false,
        generation: 0,
      };
      histories.set(root, history);
    }
    return history;
  };

  return {
    push(root, entry) {
      const history = getOrCreateHistory(root);
      if (history.replaying) {
        return;
      }
      history.undoStack.push(entry);
      if (history.undoStack.length > limit) {
        history.undoStack.splice(0, history.undoStack.length - limit);
      }
      history.redoStack = [];
    },

    async undo(root) {
      const history = histories.get(root);
      if (!history || history.replaying || history.undoStack.length === 0) {
        return null;
      }

      const entry = history.undoStack.pop()!;
      const generation = history.generation;
      history.replaying = true;

      try {
        await entry.undo();
        if (history.generation === generation) {
          history.redoStack.push(entry);
          if (history.redoStack.length > limit) {
            history.redoStack.splice(0, history.redoStack.length - limit);
          }
        }
        return entry;
      } catch (error) {
        if (history.generation === generation) {
          history.undoStack.push(entry);
        }
        throw error;
      } finally {
        history.replaying = false;
      }
    },

    async redo(root) {
      const history = histories.get(root);
      if (!history || history.replaying || history.redoStack.length === 0) {
        return null;
      }

      const entry = history.redoStack.pop()!;
      const generation = history.generation;
      history.replaying = true;

      try {
        await entry.redo();
        if (history.generation === generation) {
          history.undoStack.push(entry);
          if (history.undoStack.length > limit) {
            history.undoStack.splice(0, history.undoStack.length - limit);
          }
        }
        return entry;
      } catch (error) {
        if (history.generation === generation) {
          history.redoStack.push(entry);
        }
        throw error;
      } finally {
        history.replaying = false;
      }
    },

    canUndo(root) {
      const history = histories.get(root);
      return Boolean(
        history && !history.replaying && history.undoStack.length > 0
      );
    },

    canRedo(root) {
      const history = histories.get(root);
      return Boolean(
        history && !history.replaying && history.redoStack.length > 0
      );
    },

    clear(root) {
      const history = histories.get(root);
      if (!history) {
        return;
      }
      history.generation += 1;
      history.undoStack = [];
      history.redoStack = [];
    },

    peekUndo(root) {
      const history = histories.get(root);
      return history?.undoStack.at(-1) ?? null;
    },

    peekRedo(root) {
      const history = histories.get(root);
      return history?.redoStack.at(-1) ?? null;
    },

    isReplaying(root) {
      return Boolean(histories.get(root)?.replaying);
    },
  };
}
