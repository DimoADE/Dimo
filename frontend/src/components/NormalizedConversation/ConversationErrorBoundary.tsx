import { Component, type ErrorInfo, type ReactNode } from 'react';
import { Button } from '@/components/ui/button';

export interface ConversationErrorBoundaryProps {
  children: ReactNode;
  resetKey?: string | number | null;
  label?: string;
  onRetry?: () => void;
}

interface ConversationErrorBoundaryState {
  error: Error | null;
  retryGeneration: number;
}

function normalizeBoundaryError(error: unknown): Error {
  return error instanceof Error
    ? error
    : new Error(String(error ?? 'Unknown render error'));
}

/**
 * Isolates Portal-rendered conversation surfaces so a render failure in one
 * conversation never takes down the whole window.
 */
export class ConversationErrorBoundary extends Component<
  ConversationErrorBoundaryProps,
  ConversationErrorBoundaryState
> {
  state: ConversationErrorBoundaryState = {
    error: null,
    retryGeneration: 0,
  };

  static getDerivedStateFromError(
    error: unknown
  ): Partial<ConversationErrorBoundaryState> {
    return { error: normalizeBoundaryError(error) };
  }

  componentDidCatch(error: Error, errorInfo: ErrorInfo): void {
    console.error(
      '[ConversationErrorBoundary] Conversation render failed:',
      error,
      errorInfo.componentStack
    );
  }

  componentDidUpdate(prevProps: ConversationErrorBoundaryProps): void {
    if (this.state.error && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ error: null });
    }
  }

  private handleRetry = (): void => {
    this.setState((prev) => ({
      error: null,
      retryGeneration: prev.retryGeneration + 1,
    }));
    this.props.onRetry?.();
  };

  render(): ReactNode {
    if (this.state.error) {
      const heading = this.props.label ?? 'Conversation failed to render';
      return (
        <div
          role="alert"
          data-testid="conversation-error-boundary-fallback"
          className="flex h-full w-full flex-col items-center justify-center gap-3 p-6 text-center"
        >
          <p className="text-sm font-medium text-foreground">{heading}</p>
          <p className="max-w-md break-words text-xs text-muted-foreground">
            {this.state.error.message}
          </p>
          <Button
            type="button"
            size="sm"
            variant="outline"
            data-testid="conversation-error-boundary-retry"
            onClick={this.handleRetry}
          >
            Retry
          </Button>
        </div>
      );
    }

    if (this.state.retryGeneration > 0) {
      return (
        <div
          key={this.state.retryGeneration}
          className="contents"
        >
          {this.props.children}
        </div>
      );
    }

    return this.props.children;
  }
}

export interface ConversationItemErrorBoundaryProps {
  children: ReactNode;
  fallbackText?: string | (() => string | null | undefined) | null;
  resetKey?: string | number | null;
  kind?: 'row' | 'markdown' | 'tool';
  dataIndex?: number;
  measureElement?: (node: HTMLDivElement | null) => void;
}

interface ConversationItemErrorBoundaryState {
  error: Error | null;
}

/**
 * Lightweight per-item error boundary for individual timeline rows, markdown
 * blocks, and tool call cards. Degrades to a safe plain-text fallback card.
 */
export class ConversationItemErrorBoundary extends Component<
  ConversationItemErrorBoundaryProps,
  ConversationItemErrorBoundaryState
> {
  state: ConversationItemErrorBoundaryState = {
    error: null,
  };

  static getDerivedStateFromError(
    error: unknown
  ): ConversationItemErrorBoundaryState {
    return { error: normalizeBoundaryError(error) };
  }

  componentDidCatch(error: Error): void {
    console.error(
      `[ConversationItemErrorBoundary:${this.props.kind ?? 'item'}] Render failed:`,
      error
    );
  }

  componentDidUpdate(prevProps: ConversationItemErrorBoundaryProps): void {
    if (this.state.error && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ error: null });
    }
  }

  private handleRetry = (): void => {
    this.setState({ error: null });
  };

  render(): ReactNode {
    if (this.state.error) {
      let rawText: string | undefined;
      if (typeof this.props.fallbackText === 'function') {
        try {
          rawText = this.props.fallbackText()?.trim();
        } catch {
          rawText = undefined;
        }
      } else {
        rawText = this.props.fallbackText?.trim();
      }
      return (
        <div
          ref={this.props.measureElement}
          role="alert"
          data-index={this.props.dataIndex}
          data-testid="conversation-item-error-fallback"
          data-error-kind={this.props.kind ?? 'item'}
          className="my-1 rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs text-muted-foreground"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium text-foreground">
              Display fallback
            </span>
            <button
              type="button"
              onClick={this.handleRetry}
              className="shrink-0 rounded border border-border bg-background px-1.5 py-0.5 text-[11px] text-foreground hover:bg-accent"
            >
              Retry
            </button>
          </div>
          {rawText ? (
            <pre className="mt-1.5 max-h-60 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px] text-foreground/90">
              {rawText}
            </pre>
          ) : (
            <p className="mt-1 break-words text-[11px]">
              {this.state.error.message}
            </p>
          )}
        </div>
      );
    }

    return this.props.children;
  }
}
