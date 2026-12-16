import { createHash, randomUUID } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import os from 'node:os';
import { BrowserWindow, dialog, session, type Session } from 'electron';
import { partitionForProfile, sanitizePartitionSegment } from './policy';

interface Installed {
  key: string;
  id: string;
  name: string;
  version: string;
  enabled: boolean;
  popup?: string;
  error?: string;
}

interface Candidate {
  key: string;
  directory: string;
  profile: string;
  name: string;
  version: string;
}

function sourceKey(directory: string) {
  return createHash('sha256').update(directory).digest('hex');
}

async function subdirectories(directory: string) {
  const entries = await fs
    .readdir(directory, { withFileTypes: true })
    .catch(() => []);
  return entries
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name);
}

async function manifestAt(directory: string) {
  const manifest = JSON.parse(
    await fs.readFile(path.join(directory, 'manifest.json'), 'utf8')
  );
  if (
    !manifest ||
    typeof manifest.name !== 'string' ||
    typeof manifest.version !== 'string' ||
    ![2, 3].includes(manifest.manifest_version)
  ) {
    throw new Error('Invalid Chrome extension manifest');
  }
  let name: string = manifest.name;
  const message = /^__MSG_(.+)__$/.exec(name);
  if (message && /^[\w-]+$/.test(manifest.default_locale)) {
    const messages = path.join(
      directory,
      '_locales',
      manifest.default_locale,
      'messages.json'
    );
    const translations = await fs
      .readFile(messages, 'utf8')
      .then(JSON.parse)
      .catch(() => null);
    const translated = translations?.[message[1]]?.message;
    if (typeof translated === 'string') name = translated;
  }
  // Chromium derives a stable extension ID from the manifest public key.
  const publicKey = typeof manifest.key === 'string' ? manifest.key : null;
  const id = publicKey
    ? createHash('sha256')
        .update(Buffer.from(publicKey, 'base64'))
        .digest('hex')
        .slice(0, 32)
        .replace(/[a-f0-9]/g, (digit) =>
          String.fromCharCode(97 + parseInt(digit, 16))
        )
    : undefined;
  return { name, version: manifest.version as string, id };
}

function chromeRoot() {
  switch (process.platform) {
    case 'win32':
      return path.join(
        process.env.LOCALAPPDATA ?? path.join(os.homedir(), 'AppData', 'Local'),
        'Google',
        'Chrome',
        'User Data'
      );
    case 'darwin':
      return path.join(
        os.homedir(),
        'Library',
        'Application Support',
        'Google',
        'Chrome'
      );
    default:
      return path.join(
        process.env.XDG_CONFIG_HOME || path.join(os.homedir(), '.config'),
        'google-chrome'
      );
  }
}

export async function discoverChromeExtensions(root = chromeRoot()) {
  const found: Candidate[] = [];
  for (const profile of await subdirectories(root)) {
    if (!/^(Default|Profile \d+)$/.test(profile)) continue;
    const extensions = path.join(root, profile, 'Extensions');
    for (const id of await subdirectories(extensions)) {
      if (!/^[a-p]{32}$/.test(id)) continue;
      const base = path.join(extensions, id);
      const versions = await subdirectories(base);
      versions.sort((a, b) => b.localeCompare(a, 'en', { numeric: true }));
      for (const version of versions) {
        const directory = path.join(base, version);
        const metadata = await manifestAt(directory).catch(() => null);
        if (!metadata) continue;
        found.push({ ...metadata, directory, profile, key: sourceKey(base) });
        break;
      }
    }
  }
  return found;
}

function popupUrl(extension: Electron.Extension) {
  const manifest = extension.manifest;
  const popup = (
    manifest.action ??
    manifest.browser_action ??
    manifest.page_action
  )?.default_popup;
  if (typeof popup !== 'string' || !popup) return undefined;
  const url = new URL(popup, extension.url);
  return url.protocol === 'chrome-extension:' && url.host === extension.id
    ? url.href
    : undefined;
}

class ProfileExtensions {
  private entries: Installed[] = [];
  private ready = false;
  private pending = Promise.resolve();
  private popup?: BrowserWindow;

  constructor(
    private readonly root: string,
    private readonly getSession: () => Session
  ) {}

  serialize<T>(operation: () => Promise<T>): Promise<T> {
    const result = this.pending.then(operation);
    this.pending = result.then(
      () => undefined,
      () => undefined
    );
    return result;
  }

  private get index() {
    return path.join(this.root, 'extensions.json');
  }

  private async save(next: Installed[]) {
    await fs.mkdir(this.root, { recursive: true });
    const tmp = this.index + '.tmp';
    await fs.writeFile(tmp, JSON.stringify(next, null, 2));
    await fs.rename(tmp, this.index);
    this.entries = next;
  }

  async restore() {
    if (this.ready) return;
    const raw = await fs.readFile(this.index, 'utf8').catch((error) => {
      if (error.code === 'ENOENT') return '[]';
      throw error;
    });
    const records: Installed[] = JSON.parse(raw);
    if (
      !Array.isArray(records) ||
      !records.every((entry) => /^[a-f0-9]{64}$/.test(entry.key))
    ) {
      throw new Error('Invalid browser extension index');
    }
    this.entries = records;
    for (const entry of records) {
      if (!entry.enabled) continue;
      try {
        const loaded = await this.load(entry.key, entry.id);
        Object.assign(entry, loaded);
      } catch (error) {
        entry.error = String(error);
      }
    }
    this.ready = true;
  }

  private async load(key: string, expectedId?: string): Promise<Installed> {
    const api = this.getSession().extensions;
    const directory = path.join(this.root, key);
    const ext = await api.loadExtension(directory, { allowFileAccess: false });
    try {
      if (expectedId && ext.id !== expectedId)
        throw new Error('Extension ID changed');
      return {
        key,
        id: ext.id,
        name: ext.name,
        version: ext.version,
        enabled: true,
        popup: popupUrl(ext),
        error: undefined,
      };
    } catch (error) {
      api.removeExtension(ext.id);
      throw error;
    }
  }

  private async install(source: string, key: string) {
    if (this.entries.some((item) => item.key === key))
      throw new Error('Extension already imported');
    const directory = path.join(this.root, key);
    const from = await fs.realpath(source);
    if (directory.startsWith(from + path.sep) || from === directory)
      throw new Error('Invalid extension folder');
    const { id } = await manifestAt(from);
    if (id && this.entries.some((entry) => entry.id === id)) {
      throw new Error('Extension already imported');
    }
    await fs.mkdir(this.root, { recursive: true });
    const staging = path.join(this.root, randomUUID());
    let loaded: Installed | undefined;
    let copied = false;
    try {
      await fs.cp(from, staging, {
        recursive: true,
        filter: async (file) => {
          if (path.basename(file) === '_metadata') return false;
          const stat = await fs.lstat(file);
          if (!stat.isDirectory() && !stat.isFile())
            throw new Error('Unsupported extension file');
          return true;
        },
      });
      await fs.rename(staging, directory);
      copied = true;
      loaded = await this.load(key);
      if (this.entries.some((item) => item.id === loaded?.id))
        throw new Error('Extension already imported');
      await this.save([...this.entries, loaded]);
    } catch (error) {
      if (loaded) this.getSession().extensions.removeExtension(loaded.id);
      await fs.rm(copied ? directory : staging, {
        recursive: true,
        force: true,
      });
      throw error;
    }
  }

  private closePopup() {
    if (this.popup && !this.popup.isDestroyed()) this.popup.destroy();
    this.popup = undefined;
  }

  async manage(
    args: Record<string, unknown>,
    source?: { directory: string; key: string }
  ) {
    await this.restore();
    const entry = this.entries.find((item) => item.key === args.key);
    switch (args.action) {
      case 'list':
        break;
      case 'import':
        if (source) await this.install(source.directory, source.key);
        break;
      case 'enable':
      case 'disable':
      case 'remove': {
        if (!entry) throw new Error('Unknown extension');
        const api = this.getSession().extensions;
        const enable = args.action === 'enable';
        if (enable && entry.enabled && !entry.error) break;
        const next = enable
          ? await this.load(entry.key, entry.id)
          : { ...entry, enabled: false, error: undefined };
        try {
          await this.save(
            args.action === 'remove'
              ? this.entries.filter((item) => item !== entry)
              : this.entries.map((item) => (item === entry ? next : item))
          );
        } catch (error) {
          if (enable) api.removeExtension(next.id);
          throw error;
        }
        if (!enable) {
          this.closePopup();
          if (api.getExtension(entry.id)) api.removeExtension(entry.id);
        }
        if (args.action === 'remove') {
          await fs.rm(path.join(this.root, entry.key), {
            recursive: true,
            force: true,
          });
        }
        break;
      }
      case 'open': {
        if (!entry?.enabled || entry.error)
          throw new Error('Extension is disabled');
        const sess = this.getSession();
        const ext = sess.extensions.getExtension(entry.id);
        const url = ext && popupUrl(ext);
        if (!url) throw new Error('Extension has no popup');
        this.closePopup();
        const popup = new BrowserWindow({
          title: entry.name,
          width: 420,
          height: 580,
          autoHideMenuBar: true,
          webPreferences: {
            session: sess,
            sandbox: true,
            contextIsolation: true,
            nodeIntegration: false,
          },
        });
        this.popup = popup;
        popup.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
        popup.webContents.on('will-navigate', (event, target) => {
          if (!target.startsWith(ext.url)) event.preventDefault();
        });
        await popup.loadURL(url).catch((error) => {
          this.closePopup();
          throw error;
        });
        break;
      }
      default:
        throw new Error('Unknown extension action');
    }
    return this.entries;
  }

  async removeAll() {
    this.closePopup();
    for (const entry of this.entries) {
      const api = this.getSession().extensions;
      if (api.getExtension(entry.id)) api.removeExtension(entry.id);
    }
    await fs.rm(this.root, { recursive: true, force: true });
    this.entries = [];
    this.ready = false;
  }
}

export class BrowserExtensions {
  private readonly profiles = new Map<string, ProfileExtensions>();

  constructor(private readonly dataDir: string) {}

  private profile(id: string) {
    const key = sanitizePartitionSegment(id);
    if (!id || key === 'ephemeral' || key !== id.toLowerCase())
      throw new Error('Invalid persistent browser profile');
    let state = this.profiles.get(key);
    if (!state) {
      state = new ProfileExtensions(
        path.join(this.dataDir, 'browser-extensions', key),
        () => session.fromPartition(partitionForProfile(id))
      );
      this.profiles.set(key, state);
    }
    return state;
  }

  async restore(id: string) {
    if (id === 'ephemeral') return;
    const state = this.profile(id);
    await state.serialize(() => state.restore());
  }

  async removeProfile(id: string) {
    const state = this.profile(id);
    await state.serialize(() => state.removeAll());
  }

  async manage(args: Record<string, unknown>) {
    const state = this.profile(String(args.profileId ?? ''));
    if (args.action === 'discover') {
      return (await discoverChromeExtensions()).map(
        ({ key, profile, name, version }) => ({ key, profile, name, version })
      );
    }
    // Keep the session queue available for new tabs while the folder picker is open.
    if (args.action === 'import') {
      if (typeof args.key === 'string') {
        const candidate = (await discoverChromeExtensions()).find(
          (item) => item.key === args.key
        );
        if (!candidate) throw new Error('Extension no longer available');
        return state.serialize(() => state.manage(args, candidate));
      }
      const result = await dialog.showOpenDialog({
        properties: ['openDirectory'],
      });
      if (!result.canceled && result.filePaths[0]) {
        const directory = await fs.realpath(result.filePaths[0]);
        return state.serialize(() =>
          state.manage(args, { directory, key: sourceKey(directory) })
        );
      }
    }
    return state.serialize(() => state.manage(args));
  }
}
