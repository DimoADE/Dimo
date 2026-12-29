import { act, render, screen } from '@testing-library/react';
import { expect, it, vi } from 'vitest';
import i18n from '@/i18n';
import { SessionInstanceChoices } from './SessionInstanceChoices';

it('updates the account cooldown and failover option in the open menu', async () => {
  const reset = new Date();
  reset.setDate(reset.getDate() + 1);
  reset.setHours(14, 5);
  render(
    <SessionInstanceChoices
      options={[
        {
          instanceId: 'work',
          agentId: 'codex',
          displayName: 'Work',
          isDefault: false,
          isLocal: false,
          raw: null,
          rateLimitedUntil: reset.toISOString(),
        },
      ]}
      activeInstanceId="work"
      onSelectInstance={vi.fn()}
      onToggleAutoFailover={vi.fn()}
      onAfterSelect={vi.fn()}
    />
  );
  expect(screen.getByRole('menuitem')).toHaveTextContent('限额至 14:05');
  expect(screen.getByRole('menuitemcheckbox')).toHaveTextContent(
    '限额自动切号'
  );

  await act(async () => {
    await i18n.changeLanguage('en');
  });
  expect(screen.getByRole('menuitem')).toHaveTextContent('Limited until 14:05');
  expect(screen.getByRole('menuitemcheckbox')).toHaveTextContent(
    'Switch account at the limit'
  );
});
