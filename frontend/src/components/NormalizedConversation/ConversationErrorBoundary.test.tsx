import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  ConversationErrorBoundary,
  ConversationItemErrorBoundary,
} from './ConversationErrorBoundary';

function ThrowingChild({
  shouldThrow,
  message = 'boom',
}: {
  shouldThrow: boolean;
  message?: string;
}) {
  if (shouldThrow) {
    throw new Error(message);
  }
  return <div data-testid="healthy-child">Recovered content</div>;
}

describe('ConversationErrorBoundary', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('isolates a throwing conversation surface without crashing sibling panes and recovers on retry', () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    let shouldThrow = true;

    function DynamicChild() {
      return <ThrowingChild shouldThrow={shouldThrow} message="panel crash" />;
    }

    render(
      <div>
        <div data-testid="sibling-pane">Sibling stays alive</div>
        <ConversationErrorBoundary resetKey="ws-1">
          <DynamicChild />
        </ConversationErrorBoundary>
      </div>
    );

    expect(screen.getByTestId('sibling-pane')).toHaveTextContent(
      'Sibling stays alive'
    );
    expect(
      screen.getByTestId('conversation-error-boundary-fallback')
    ).toHaveTextContent('panel crash');
    expect(errorSpy).toHaveBeenCalled();

    shouldThrow = false;
    fireEvent.click(screen.getByTestId('conversation-error-boundary-retry'));

    expect(screen.getByTestId('healthy-child')).toHaveTextContent(
      'Recovered content'
    );
  });

  it('resets automatically when resetKey changes', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});

    const { rerender } = render(
      <ConversationErrorBoundary resetKey="ws-1">
        <ThrowingChild shouldThrow message="first crash" />
      </ConversationErrorBoundary>
    );

    expect(
      screen.getByTestId('conversation-error-boundary-fallback')
    ).toBeInTheDocument();

    rerender(
      <ConversationErrorBoundary resetKey="ws-2">
        <ThrowingChild shouldThrow={false} />
      </ConversationErrorBoundary>
    );

    expect(screen.getByTestId('healthy-child')).toHaveTextContent(
      'Recovered content'
    );
  });
});

describe('ConversationItemErrorBoundary', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('degrades a throwing row to a raw-text fallback card without affecting sibling rows', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});

    render(
      <div>
        <div data-testid="row-0">Row 0 ok</div>
        <ConversationItemErrorBoundary
          kind="markdown"
          dataIndex={1}
          fallbackText="Raw markdown fallback text"
        >
          <ThrowingChild shouldThrow message="markdown parse crash" />
        </ConversationItemErrorBoundary>
        <div data-testid="row-2">Row 2 ok</div>
      </div>
    );

    expect(screen.getByTestId('row-0')).toHaveTextContent('Row 0 ok');
    expect(screen.getByTestId('row-2')).toHaveTextContent('Row 2 ok');
    const fallback = screen.getByTestId('conversation-item-error-fallback');
    expect(fallback).toHaveAttribute('data-index', '1');
    expect(fallback).toHaveAttribute('data-error-kind', 'markdown');
    expect(fallback).toHaveTextContent('Raw markdown fallback text');
  });

  it('isolates a throwing tool call card without crashing surrounding turn items', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});

    render(
      <div data-testid="parent-turn">
        <div data-testid="before-tool">Assistant intro</div>
        <ConversationItemErrorBoundary
          kind="tool"
          fallbackText="read_file"
          resetKey="tool-1"
        >
          <ThrowingChild shouldThrow message="tool card crash" />
        </ConversationItemErrorBoundary>
        <div data-testid="after-tool">Assistant summary</div>
      </div>
    );

    expect(screen.getByTestId('parent-turn')).toBeInTheDocument();
    expect(screen.getByTestId('before-tool')).toHaveTextContent(
      'Assistant intro'
    );
    expect(screen.getByTestId('after-tool')).toHaveTextContent(
      'Assistant summary'
    );
    const fallback = screen.getByTestId('conversation-item-error-fallback');
    expect(fallback).toHaveAttribute('data-error-kind', 'tool');
    expect(fallback).toHaveTextContent('read_file');
  });

  it('attaches measureElement ref to the fallback element for virtualizer height measurement', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const measureElement = vi.fn();

    render(
      <ConversationItemErrorBoundary
        kind="row"
        dataIndex={7}
        measureElement={measureElement}
        fallbackText="Raw row text"
      >
        <ThrowingChild shouldThrow message="row render crash" />
      </ConversationItemErrorBoundary>
    );

    const fallback = screen.getByTestId('conversation-item-error-fallback');
    expect(fallback).toHaveAttribute('data-index', '7');
    expect(measureElement).toHaveBeenCalledWith(fallback);
  });

  it('evaluates lazy fallbackText getters only when a child actually throws', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const lazyFallback = vi.fn(() => 'Lazy row fallback');

    const { rerender } = render(
      <ConversationItemErrorBoundary
        kind="row"
        fallbackText={lazyFallback}
        resetKey="row-ok"
      >
        <ThrowingChild shouldThrow={false} />
      </ConversationItemErrorBoundary>
    );

    expect(screen.getByTestId('healthy-child')).toBeInTheDocument();
    expect(lazyFallback).not.toHaveBeenCalled();

    rerender(
      <ConversationItemErrorBoundary
        kind="row"
        fallbackText={lazyFallback}
        resetKey="row-bad"
      >
        <ThrowingChild shouldThrow message="boom" />
      </ConversationItemErrorBoundary>
    );

    expect(lazyFallback).toHaveBeenCalled();
    expect(
      screen.getByTestId('conversation-item-error-fallback')
    ).toHaveTextContent('Lazy row fallback');
  });
});
