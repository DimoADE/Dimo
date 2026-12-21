import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import i18n from '@/i18n';
import {
  applyBrowserHostEvent,
  resetBrowserChromeForTests,
} from './browserChromeStore';
import { BrowserDownloadBar } from './BrowserStatusLayer';

const { dispatch, invoke, openExternal } = vi.hoisted(() => ({
  dispatch: vi.fn().mockResolvedValue({ ok: true }),
  invoke: vi.fn().mockResolvedValue(undefined),
  openExternal: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('./browserPrefsStore', () => ({ dispatchHostBrowser: dispatch }));
vi.mock('@/lib/desktopShell', () => ({
  getDesktopShell: () => ({ invoke, shell: { openExternal } }),
}));

it('tracks same-name downloads independently and opens the completed file', async () => {
  resetBrowserChromeForTests();
  const user = userEvent.setup();
  const label = (key: string) =>
    i18n.t(`browserPanel.${key}`, { ns: 'panels' });
  const first = {
    kind: 'download',
    id: 'a',
    tabId: 'tab',
    filename: 'report.pdf',
    receivedBytes: 40,
    totalBytes: 100,
  };
  applyBrowserHostEvent(first);
  render(<BrowserDownloadBar tabId="tab" />);
  expect(screen.getByRole('progressbar')).toHaveAttribute(
    'aria-valuenow',
    '40'
  );
  await user.click(screen.getByRole('button', { name: label('pause') }));
  expect(dispatch).toHaveBeenCalledWith('download.control', {
    tabId: 'tab',
    id: 'a',
    action: 'pause',
  });
  act(() => {
    applyBrowserHostEvent({ ...first, state: 'paused' });
    applyBrowserHostEvent({ ...first, id: 'b', totalBytes: 0 });
  });
  expect(screen.getAllByRole('progressbar')[0]).not.toHaveAttribute(
    'aria-valuenow'
  );
  await user.click(screen.getByRole('button', { name: label('resume') }));
  expect(dispatch).toHaveBeenLastCalledWith('download.control', {
    tabId: 'tab',
    id: 'a',
    action: 'resume',
  });
  const path = 'C:/Downloads/report.pdf';
  act(() => applyBrowserHostEvent({ ...first, state: 'completed', path }));
  expect(screen.getAllByRole('progressbar')).toHaveLength(1);
  await user.click(screen.getByRole('button', { name: 'report.pdf' }));
  expect(openExternal).toHaveBeenCalledWith(path);
  openExternal.mockClear();
  await user.click(screen.getByRole('button', { name: label('openFile') }));
  expect(openExternal).toHaveBeenCalledWith(path);
  await user.click(
    screen.getByRole('button', { name: label('downloadReveal') })
  );
  expect(invoke).toHaveBeenCalledWith('reveal_in_file_manager', { path });
  await user.click(screen.getByRole('button', { name: label('dismiss') }));
  expect(
    screen.queryByRole('button', { name: 'report.pdf' })
  ).not.toBeInTheDocument();
  await user.click(
    screen.getByRole('button', { name: label('cancelDownload') })
  );
  expect(dispatch).toHaveBeenLastCalledWith('download.control', {
    tabId: 'tab',
    id: 'b',
    action: 'cancel',
  });
});
