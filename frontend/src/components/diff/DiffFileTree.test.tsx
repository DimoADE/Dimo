import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { DiffFileTree, type DiffFile } from './DiffFileTree';

const badge = {
  label: 'M',
  color: 'bg-[hsl(var(--primary)/0.1)] text-primary',
};

describe('DiffFileTree', () => {
  it('namespaces duplicate relative paths by repository without colliding and preserves repoId on click', () => {
    const onFileClick = vi.fn();
    const files: DiffFile[] = [
      {
        id: 'repo-a:package.json',
        path: 'package.json',
        repoId: 'repo-a',
        repoLabel: 'frontend',
        badge,
        additions: 3,
        deletions: 1,
      },
      {
        id: 'repo-a:src/index.ts',
        path: 'src/index.ts',
        repoId: 'repo-a',
        repoLabel: 'frontend',
        badge,
        additions: 10,
        deletions: 2,
      },
      {
        id: 'repo-b:package.json',
        path: 'package.json',
        repoId: 'repo-b',
        repoLabel: 'backend',
        badge,
        additions: 5,
        deletions: 0,
      },
      {
        id: 'repo-b:src/index.ts',
        path: 'src/index.ts',
        repoId: 'repo-b',
        repoLabel: 'backend',
        badge,
        additions: 8,
        deletions: 4,
      },
    ];

    render(
      <DiffFileTree
        files={files}
        groupByRepo
        activeFileId="repo-b:package.json"
        onFileClick={onFileClick}
      />
    );

    const repoAGroup = screen.getByTestId('diff-tree-repo-repo-a');
    const repoBGroup = screen.getByTestId('diff-tree-repo-repo-b');
    expect(repoAGroup).toHaveTextContent('frontend');
    expect(repoBGroup).toHaveTextContent('backend');

    const repoAPkg = within(repoAGroup).getByRole('button', {
      name: /package\.json/i,
    });
    const repoBPkg = within(repoBGroup).getByRole('button', {
      name: /package\.json/i,
    });
    expect(repoAPkg).toHaveAttribute('data-file-id', 'repo-a:package.json');
    expect(repoAPkg).toHaveAttribute('data-repo-id', 'repo-a');
    expect(repoBPkg).toHaveAttribute('data-file-id', 'repo-b:package.json');
    expect(repoBPkg).toHaveAttribute('data-repo-id', 'repo-b');

    // Active highlight only applies to Repo B's package.json, not Repo A's
    expect(repoBPkg.className).toContain('border-primary/40');
    expect(repoAPkg.className).not.toContain('border-primary/40');

    // Both nested src/index.ts files are rendered under their respective repos
    expect(
      within(repoAGroup).getByRole('button', { name: /index\.ts/i })
    ).toHaveAttribute('data-file-id', 'repo-a:src/index.ts');
    expect(
      within(repoBGroup).getByRole('button', { name: /index\.ts/i })
    ).toHaveAttribute('data-file-id', 'repo-b:src/index.ts');

    fireEvent.click(repoBPkg);
    expect(onFileClick).toHaveBeenCalledWith(
      'repo-b:package.json',
      expect.objectContaining({
        id: 'repo-b:package.json',
        repoId: 'repo-b',
        path: 'package.json',
      })
    );
  });

  it('auto-groups when files span multiple repoIds even if groupByRepo is omitted', () => {
    const onFileClick = vi.fn();
    render(
      <DiffFileTree
        files={[
          {
            id: 'repo-1:README.md',
            path: 'README.md',
            repoId: 'repo-1',
            repoLabel: 'alpha',
            badge,
            additions: 1,
            deletions: 0,
          },
          {
            id: 'repo-2:README.md',
            path: 'README.md',
            repoId: 'repo-2',
            repoLabel: 'beta',
            badge,
            additions: 2,
            deletions: 0,
          },
        ]}
        onFileClick={onFileClick}
      />
    );

    expect(screen.getByTestId('diff-tree-repo-repo-1')).toBeInTheDocument();
    expect(screen.getByTestId('diff-tree-repo-repo-2')).toBeInTheDocument();
  });
});
