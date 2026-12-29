import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, it } from 'vitest';
import i18n from '@/i18n';
import { McpAppFrame } from './McpAppFrame';

it('updates the MCP App error and expansion controls when the language changes', async () => {
  const user = userEvent.setup();
  render(
    <McpAppFrame
      descriptor={{
        serverName: null,
        resourceUri: 'ui://example/view',
        prefersBorder: false,
      }}
    />
  );
  expect(await screen.findByText('无法确定 MCP App 所属服务器')).toBeVisible();
  expect(screen.getByTitle('全屏展开')).toBeVisible();

  await act(async () => {
    await i18n.changeLanguage('en');
  });
  expect(
    await screen.findByText(
      'Could not determine which server this MCP App belongs to'
    )
  ).toBeVisible();
  await user.click(screen.getByTitle('Expand'));
  expect(screen.getByTitle('Collapse')).toBeVisible();
});
