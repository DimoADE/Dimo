import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { expect, it, vi } from 'vitest';

const { pick, loadExtension, removeExtension } = vi.hoisted(() => ({
  pick: vi.fn(),
  loadExtension: vi.fn(),
  removeExtension: vi.fn(),
}));

vi.mock('electron', () => ({
  dialog: { showOpenDialog: pick },
  session: {
    fromPartition: () => ({
      extensions: { loadExtension, removeExtension, getExtension: () => ({}) },
    }),
  },
}));

import { BrowserExtensions, discoverChromeExtensions } from './extensions';

it('selects the newest valid Chrome version and restores the independent copy', async () => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'dimo-extension-test-'));
  try {
    const id = 'a'.repeat(32);
    const base = path.join(root, 'Profile 1', 'Extensions', id);
    for (const version of ['1.9', '1.10', '2.0']) {
      const directory = path.join(base, version + '_0');
      await fs.mkdir(directory, { recursive: true });
      const manifest = { manifest_version: 3, name: 'Fixture', version };
      await fs.writeFile(
        path.join(directory, 'manifest.json'),
        version === '2.0' ? '{' : JSON.stringify(manifest)
      );
    }
    const found = await discoverChromeExtensions(root);
    expect(found).toHaveLength(1);
    expect(found[0]).toMatchObject({ version: '1.10', profile: 'Profile 1' });
    const source = found[0].directory;
    pick.mockResolvedValue({ canceled: false, filePaths: [source] });
    loadExtension.mockResolvedValue({
      id,
      name: 'Fixture',
      version: '1.10',
      url: `chrome-extension://${id}/`,
      manifest: {},
    });
    const browser = new BrowserExtensions(root);
    const profileId = 'default';
    const [installed] = await browser.manage({ action: 'import', profileId });
    expect(installed).toMatchObject({ name: 'Fixture', enabled: true });
    expect(await browser.manage({ action: 'list', profileId: 'work' })).toEqual(
      []
    );
    await expect(
      browser.manage({ action: 'import', profileId })
    ).rejects.toThrow(/already imported/);
    expect(loadExtension).toHaveBeenCalledTimes(1);
    await fs.rm(base, { recursive: true });
    const copy = loadExtension.mock.calls[0][0];
    expect(
      await fs.readFile(path.join(copy, 'manifest.json'), 'utf8')
    ).toContain('1.10');
    const fresh = new BrowserExtensions(root);
    await Promise.all([fresh.restore(profileId), fresh.restore(profileId)]);
    expect(loadExtension).toHaveBeenCalledTimes(2);
    await fresh.manage({ action: 'disable', profileId, key: installed.key });
    expect(removeExtension).toHaveBeenCalledWith(id);
    await new BrowserExtensions(root).restore(profileId);
    expect(loadExtension).toHaveBeenCalledTimes(2);
    await fresh.manage({ action: 'remove', profileId, key: installed.key });
    await expect(fs.stat(copy)).rejects.toMatchObject({ code: 'ENOENT' });
  } finally {
    await fs.rm(root, { force: true, recursive: true });
  }
});
