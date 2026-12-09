import { render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { PortalContainerContext } from '@/contexts/PortalContainerContext';

import { CollaborationGlobalSearchModal } from './CollaborationGlobalSearchModal';

describe('CollaborationGlobalSearchModal field chrome', () => {
  it('puts the search icon inside the input and has no divider', () => {
    render(
      <CollaborationGlobalSearchModal
        query=""
        onQueryChange={vi.fn()}
        onClose={vi.fn()}
        empty
      >
        {null}
      </CollaborationGlobalSearchModal>
    );
    const modal = screen.getByTestId('collaboration-global-search-modal');
    const input = screen.getByTestId('collaboration-global-search-input');
    const icon = modal.querySelector('.collaboration-global-search-icon');
    const field = modal.querySelector('.collaboration-global-search-field');
    expect(field).not.toBeNull();
    expect(icon).not.toBeNull();
    expect(field!.contains(icon!)).toBe(true);
    expect(field!.contains(input)).toBe(true);
    expect(
      modal.querySelector('.collaboration-global-search-divider')
    ).toBeNull();
  });

  it('portals outside sidebar ancestors into document.body (or PortalContainerContext) so Dockview cannot clip it', () => {
    const { container } = render(
      <aside data-testid="sidebar-host">
        <CollaborationGlobalSearchModal
          query=""
          onQueryChange={vi.fn()}
          onClose={vi.fn()}
          empty
        >
          {null}
        </CollaborationGlobalSearchModal>
      </aside>
    );

    const backdrop = screen.getByTestId('collaboration-global-search-backdrop');
    expect(backdrop.parentElement).toBe(document.body);
    expect(container.contains(backdrop)).toBe(false);
    expect(backdrop).toHaveAttribute('data-floating-layer', 'dialog');
    expect(
      backdrop.querySelector('[data-native-surface-occlusion]')
    ).not.toBeNull();
  });

  it('renders into the provided PortalContainerContext host when mounted inside the app shell', () => {
    const portalHost = document.createElement('div');
    document.body.appendChild(portalHost);
    try {
      render(
        <PortalContainerContext.Provider value={portalHost}>
          <aside data-testid="sidebar-host">
            <CollaborationGlobalSearchModal
              query=""
              onQueryChange={vi.fn()}
              onClose={vi.fn()}
              empty
            >
              {null}
            </CollaborationGlobalSearchModal>
          </aside>
        </PortalContainerContext.Provider>
      );

      const backdrop = screen.getByTestId(
        'collaboration-global-search-backdrop'
      );
      expect(backdrop.parentElement).toBe(portalHost);
    } finally {
      portalHost.remove();
    }
  });
});
