import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { ComposerContextUsageRing } from './ComposerContextUsageRing';
import type { ComposerContextUsageSummary } from './composerContextUsage';

function makeSummary(
  overrides: Partial<ComposerContextUsageSummary> = {}
): ComposerContextUsageSummary {
  return {
    usedTokens: 447_400,
    windowTokens: 1_000_000,
    percentage: 45,
    filledPercentage: 44.74,
    critical: false,
    estimated: false,
    countedRows: [
      { name: 'Free space', tokens: 520_000, percentage: 52, deferred: false },
      { name: 'Messages', tokens: 425_000, percentage: 42.5, deferred: false },
      { name: 'Memory files', tokens: 200, percentage: 0, deferred: false },
    ],
    deferredRows: [
      {
        name: 'MCP tools (deferred)',
        tokens: 32_200,
        percentage: 3.2,
        deferred: true,
      },
      {
        name: 'System tools (deferred)',
        tokens: 15_500,
        percentage: 1.6,
        deferred: true,
      },
    ],
    ...overrides,
  };
}

describe('ComposerContextUsageRing', () => {
  it('opens the popover on click and renders header, progress bar, counted percentages, and deferred token counts', () => {
    render(<ComposerContextUsageRing summary={makeSummary()} />);

    const trigger = screen.getByTestId('composer-context-usage-trigger');
    expect(trigger).toHaveAttribute('data-critical', 'false');
    expect(trigger).toHaveAttribute(
      'aria-label',
      expect.stringMatching(/447\.4k\s*\/\s*1M/)
    );

    fireEvent.click(trigger);

    const popover = screen.getByTestId('composer-context-usage-popover');
    expect(popover).toBeInTheDocument();
    expect(popover).toHaveTextContent('447.4k/1M');

    const progressBar = screen.getByRole('progressbar');
    expect(progressBar).toHaveAttribute('aria-valuenow', '45');

    const counted = screen.getByTestId('composer-context-usage-counted-rows');
    expect(counted).toHaveTextContent('Free space');
    expect(counted).toHaveTextContent('52%');
    expect(counted).toHaveTextContent('Messages');
    expect(counted).toHaveTextContent('42.5%');
    expect(counted).toHaveTextContent('Memory files');
    expect(counted).toHaveTextContent('0%');

    const deferred = screen.getByTestId(
      'composer-context-usage-deferred-section'
    );
    expect(deferred).toHaveTextContent('MCP tools (deferred)');
    expect(deferred).toHaveTextContent('32.2k');
    expect(deferred).toHaveTextContent('System tools (deferred)');
    expect(deferred).toHaveTextContent('15.5k');
    expect(
      screen.queryByTestId('composer-context-usage-estimated-note')
    ).not.toBeInTheDocument();
  });

  it('marks critical state at >= 90% and shows concise percentage + estimated note when no categories exist', () => {
    render(
      <ComposerContextUsageRing
        summary={makeSummary({
          usedTokens: 184_000,
          windowTokens: 200_000,
          percentage: 92,
          filledPercentage: 92,
          critical: true,
          estimated: true,
          countedRows: [],
          deferredRows: [],
        })}
      />
    );

    const trigger = screen.getByTestId('composer-context-usage-trigger');
    expect(trigger).toHaveAttribute('data-critical', 'true');
    expect(trigger).toHaveClass('text-destructive');

    fireEvent.click(trigger);

    const popover = screen.getByTestId('composer-context-usage-popover');
    expect(popover).toHaveTextContent('184k/200k');
    expect(popover).toHaveTextContent('92%');
    expect(
      screen.queryByTestId('composer-context-usage-counted-rows')
    ).not.toBeInTheDocument();
    expect(
      screen.queryByTestId('composer-context-usage-deferred-section')
    ).not.toBeInTheDocument();
    expect(
      screen.getByTestId('composer-context-usage-estimated-note')
    ).toBeInTheDocument();
  });

  it('toggles pinned state on repeated trigger clicks and keeps pinned popover open on mouse leave', () => {
    render(<ComposerContextUsageRing summary={makeSummary()} />);

    const trigger = screen.getByTestId('composer-context-usage-trigger');
    expect(trigger).toHaveClass('composer-cockpit-footer-trigger');

    // Click opens and pins the popover.
    fireEvent.click(trigger);
    expect(
      screen.getByTestId('composer-context-usage-popover')
    ).toBeInTheDocument();

    // Mouse leave does not close a click-pinned popover.
    fireEvent.pointerLeave(trigger, { pointerType: 'mouse' });
    expect(
      screen.getByTestId('composer-context-usage-popover')
    ).toBeInTheDocument();

    // Clicking the trigger again closes it.
    fireEvent.click(trigger);
    expect(
      screen.queryByTestId('composer-context-usage-popover')
    ).not.toBeInTheDocument();
  });
});
