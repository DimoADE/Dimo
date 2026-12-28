export type FileTreeCompactSegment = {
  name: string;
  path: string;
};

export type FileTreeNode = {
  name: string;
  path: string;
  type: 'file' | 'folder';
  children: FileTreeNode[];
  isLazyLoadable?: boolean;
  compactSegments?: FileTreeCompactSegment[];
};

export type FileOpenLocation = {
  line: number;
  column: number;
  endLine?: number;
};

export type FileTreeBuildNode = {
  name: string;
  path: string;
  type: 'file' | 'folder';
  children: Map<string, FileTreeBuildNode>;
  isLazyLoadable: boolean;
};
