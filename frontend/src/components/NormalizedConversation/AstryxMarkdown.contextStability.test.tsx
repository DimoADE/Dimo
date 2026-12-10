import { useContext } from 'react';
import { render } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  AstryxMarkdown,
  resetMarkdownBlockElementCache,
} from './AstryxMarkdown';

const observedMaps: Array<ReadonlyMap<string, string> | undefined> = [];

vi.mock('./MarkdownResourceLink', async () => {
  const actual = await vi.importActual<typeof import('./MarkdownResourceLink')>(
    './MarkdownResourceLink'
  );
  return {
    ...actual,
    MarkdownResourceLink: (
      props: React.ComponentProps<typeof actual.MarkdownResourceLink>
    ) => {
      const ctx = useContext(actual.MarkdownFileLinkContext);
      observedMaps.push(ctx);
      return <actual.MarkdownResourceLink {...props} />;
    },
  };
});

describe('AstryxMarkdown fileDisambiguationMap stability', () => {
  beforeEach(() => {
    observedMaps.length = 0;
    resetMarkdownBlockElementCache();
  });

  it('preserves MarkdownFileLinkContext reference across streaming flushes when disambiguated files do not change', () => {
    const baseMarkdown =
      'Compare `packages/a/index.ts` and `packages/b/index.ts`.\n\n';
    const { rerender } = render(
      <AstryxMarkdown
        value={`${baseMarkdown}Streaming token 1`}
        workspacePath="/repo"
        isStreaming
      />
    );

    expect(observedMaps.length).toBeGreaterThanOrEqual(2);
    const firstMap = observedMaps[0];
    expect(firstMap).toBeInstanceOf(Map);
    expect(firstMap?.size).toBeGreaterThanOrEqual(2);
    const rendersAfterInitial = observedMaps.length;

    // Stream additional prose in a subsequent block that does not change the
    // set of disambiguated files. Closed block consumers must NOT re-render.
    rerender(
      <AstryxMarkdown
        value={`${baseMarkdown}Streaming token 1 and token 2`}
        workspacePath="/repo"
        isStreaming
      />
    );

    expect(observedMaps.length).toBe(rendersAfterInitial);

    // Adding a third conflicting file path updates the map cleanly.
    rerender(
      <AstryxMarkdown
        value={`${baseMarkdown}Streaming token 1 and token 2 and \`packages/c/index.ts\``}
        workspacePath="/repo"
        isStreaming
      />
    );

    const latestMap = observedMaps[observedMaps.length - 1];
    expect(latestMap).toBeInstanceOf(Map);
    expect(latestMap).not.toBe(firstMap);
    expect(latestMap?.size).toBe(3);
  });

  it('keeps MarkdownFileLinkContext stable when streaming plain prose with no disambiguated files', () => {
    const { rerender } = render(
      <AstryxMarkdown
        value={'See `src/app.ts`.\n\nStreaming start'}
        workspacePath="/repo"
        isStreaming
      />
    );

    expect(observedMaps.length).toBe(1);
    expect(observedMaps[0]).toBeUndefined();

    rerender(
      <AstryxMarkdown
        value={'See `src/app.ts`.\n\nStreaming start and more prose'}
        workspacePath="/repo"
        isStreaming
      />
    );

    expect(observedMaps.length).toBe(1);
  });
});
