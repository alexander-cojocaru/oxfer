import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import App from './App.svelte';
import { api } from './lib/api';
import type { NativeDrag } from './lib/drag.svelte';
import { shortcuts } from './lib/shortcuts.svelte';
import type { Profile, PromptEvent, TransferEvent } from './lib/types';

let nativeDragCb: ((e: NativeDrag) => void) | undefined;
let transferCb: ((e: TransferEvent) => void) | undefined;
let promptCb: ((e: PromptEvent) => void) | undefined;

vi.mock('./lib/api', () => ({
  api: {
    listSessions: vi.fn().mockResolvedValue([{ id: 'local', label: 'Local', protocol: 'local', home: '/home/u' }]),
    listProfiles: vi.fn().mockResolvedValue([]),
    listCredentials: vi.fn().mockResolvedValue([]),
    listDir: vi.fn().mockImplementation(async (_s: string, path: string) => [
      { name: 'docs', path: `${path}/docs`, kind: 'dir', size: 0, modified: 0, permissions: 0o755 },
      { name: 'notes.txt', path: `${path}/notes.txt`, kind: 'file', size: 12, modified: 0, permissions: 0o644 },
    ]),
    startTransfer: vi.fn().mockResolvedValue(1),
    setPermissions: vi.fn().mockResolvedValue({ changed: 2, skipped: 0, failed: 0, firstError: null }),
    connect: vi.fn().mockResolvedValue({ id: 's1', label: 'web', protocol: 'sftp', home: '/srv' }),
    cancelConnect: vi.fn().mockResolvedValue(undefined),
    readPreview: vi.fn().mockResolvedValue({ content: 'hello world\nline 2', binary: false, truncated: false, size: 18 }),
    openInEditor: vi.fn().mockResolvedValue('/home/u/notes.txt'),
    answerPrompt: vi.fn().mockResolvedValue(undefined),
    clearFinishedTransfers: vi.fn().mockResolvedValue(undefined),
    onTransferEvent: vi.fn(async (cb) => {
      transferCb = cb;
      return () => {};
    }),
    onNativeDrag: vi.fn(async (cb) => {
      nativeDragCb = cb;
      return () => {};
    }),
    dragOut: vi.fn().mockResolvedValue(undefined),
    onPrompt: vi.fn(async (cb) => {
      promptCb = cb;
      return () => {};
    }),
  },
  errorMessage: (e: unknown) => String(e),
}));

const web: Profile = {
  name: 'web',
  protocol: 'sftp',
  host: 'web.example.com',
  port: null,
  user: 'bob',
  auth: { method: 'agent' },
  remoteDir: null,
  group: null,
  credential: null,
};

describe('App (smoke)', () => {
  it('mounts both panes, reacts to events and prompts', async () => {
    render(App);
    await waitFor(() => expect(screen.getAllByText('notes.txt')).toHaveLength(2));
    expect(screen.getAllByRole('grid')).toHaveLength(2);

    // same folder on both sides: F5 is refused in the UI
    await fireEvent.click(screen.getAllByText('notes.txt')[0]);
    await fireEvent.keyDown(window, { key: 'F5' });
    expect(api.startTransfer).not.toHaveBeenCalled();
    expect((await screen.findAllByText(/source and destination are the same/)).length).toBeGreaterThan(0);

    // open "docs" in the right pane, then F5 copies the left selection there
    await fireEvent.dblClick(screen.getAllByText('docs')[1]);
    await waitFor(() => expect(api.listDir).toHaveBeenCalledWith('local', '/home/u/docs'));
    await fireEvent.click(screen.getAllByText('notes.txt')[0]);
    await fireEvent.keyDown(window, { key: 'F5' });
    expect(api.startTransfer).toHaveBeenCalledWith({
      srcSession: 'local',
      dstSession: 'local',
      sources: ['/home/u/notes.txt'],
      destDir: '/home/u/docs',
      options: { overwrite: 'ask', concurrency: 8 },
    });
  });

  it('F5 in a file list starts one transfer, and copy and paste start another', async () => {
    vi.mocked(api.startTransfer).mockClear();
    render(App);
    await waitFor(() => expect(screen.getAllByText('docs')).toHaveLength(2));
    await fireEvent.dblClick(screen.getAllByText('docs')[1]);
    await waitFor(() => expect(screen.getAllByLabelText('Local /home/u/docs')).toHaveLength(1));
    const [left, right] = screen.getAllByRole('grid');
    await fireEvent.click(screen.getAllByText('notes.txt')[0]);
    await fireEvent.keyDown(left, { key: 'F5' });
    expect(api.startTransfer).toHaveBeenCalledTimes(1);

    await fireEvent.keyDown(left, { key: 'c', ctrlKey: true });
    await fireEvent.keyDown(right, { key: 'v', ctrlKey: true });
    expect(api.startTransfer).toHaveBeenCalledTimes(2);
    expect(api.startTransfer).toHaveBeenLastCalledWith(
      expect.objectContaining({ sources: ['/home/u/notes.txt'], destDir: '/home/u/docs' }),
    );
  });

  it('switches to the Finder layout in the shortcuts dialog', async () => {
    render(App);
    await waitFor(() => expect(screen.getAllByText('notes.txt')).toHaveLength(2));
    await fireEvent.keyDown(window, { key: 'F1' });
    await fireEvent.click(screen.getByRole('radio', { name: 'macOS (Finder)' }));
    await fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Close' }));
    await fireEvent.click(screen.getAllByText('notes.txt')[0]);
    await fireEvent.keyDown(screen.getAllByRole('grid')[0], { key: 'Enter' });
    expect(screen.getByRole('dialog', { name: 'Rename' })).toBeTruthy();
    localStorage.clear();
    shortcuts.layout = 'windows';
  });

  it('mouse back/forward buttons walk the folder history of the pane', async () => {
    render(App);
    await waitFor(() => expect(screen.getAllByText('docs')).toHaveLength(2));
    const pane = screen.getAllByRole('grid')[0];
    const shown = () => screen.getAllByLabelText(/^Local \//)[0].getAttribute('aria-label');

    await fireEvent.dblClick(screen.getAllByText('docs')[0]);
    await waitFor(() => expect(shown()).toBe('Local /home/u/docs'));

    await fireEvent.mouseUp(pane, { button: 3 });
    await waitFor(() => expect(shown()).toBe('Local /home/u'));
    await fireEvent.mouseUp(pane, { button: 4 });
    await waitFor(() => expect(shown()).toBe('Local /home/u/docs'));
  });

  it('shows host key prompts from the backend', async () => {
    render(App);
    await waitFor(() => expect(promptCb).toBeDefined());
    promptCb!({
      type: 'open',
      id: 9,
      prompt: { kind: 'hostKey', host: 'h', port: 22, algorithm: 'ssh-ed25519', fingerprint: 'SHA256:zzz' },
    });
    expect(await screen.findByText('SHA256:zzz')).toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: 'Accept once' }));
    expect(api.answerPrompt).toHaveBeenCalledWith(9, { kind: 'hostKey', decision: 'acceptOnce' });

    transferCb!({
      type: 'queued',
      transferId: 5,
      srcSession: 'local',
      dstSession: 'local',
      sources: ['/x/a.bin'],
      destDir: '/y',
      retryOf: null,
    });
    expect(await screen.findByText('a.bin → /y')).toBeInTheDocument();
  });

  it('double-clicking a file previews it; F4 opens it in the editor', async () => {
    render(App);
    await waitFor(() => expect(screen.getAllByText('notes.txt')).toHaveLength(2));
    await fireEvent.dblClick(screen.getAllByText('notes.txt')[0]);
    const dialog = await screen.findByRole('dialog', { name: 'notes.txt' });
    expect(api.readPreview).toHaveBeenCalledWith('local', '/home/u/notes.txt', false);
    expect(await screen.findByLabelText('Contents of notes.txt')).toHaveTextContent('hello world line 2');
    expect(dialog).toHaveTextContent('2 lines');
    await fireEvent.click(screen.getByRole('button', { name: 'Open in editor' }));
    expect(api.openInEditor).toHaveBeenCalledWith('local', '/home/u/notes.txt');
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'notes.txt' })).not.toBeInTheDocument());

    vi.mocked(api.openInEditor).mockClear();
    await fireEvent.click(screen.getAllByText('notes.txt')[1]);
    await fireEvent.keyDown(screen.getAllByRole('grid')[1], { key: 'F4' });
    expect(api.openInEditor).toHaveBeenCalledWith('local', '/home/u/notes.txt');
  });

  it('connecting to an open server switches to its session instead of opening another', async () => {
    vi.mocked(api.listProfiles).mockResolvedValueOnce([web]);
    render(App);
    const connectWeb = await screen.findByRole('button', { name: 'Connect web' });
    await fireEvent.click(connectWeb);
    // toast and status bar
    expect((await screen.findAllByText('Connected to web')).length).toBeGreaterThan(0);
    await fireEvent.click(connectWeb);
    expect((await screen.findAllByText(/Already connected to web/)).length).toBeGreaterThan(0);
    expect(api.connect).toHaveBeenCalledTimes(2);
    // still one entry under "Connections"
    expect(screen.getAllByRole('button', { name: 'Disconnect web' })).toHaveLength(1);
  });

  it('a profile connection can be cancelled from the sidebar', async () => {
    vi.mocked(api.listProfiles).mockResolvedValueOnce([web]);
    let fail: (e: unknown) => void = () => {};
    vi.mocked(api.connect).mockClear();
    vi.mocked(api.connect).mockReturnValueOnce(new Promise((_, reject) => (fail = reject)));
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Connect web' }));
    await fireEvent.click(await screen.findByRole('button', { name: 'Cancel connecting to web' }));
    expect(api.cancelConnect).toHaveBeenCalledWith(vi.mocked(api.connect).mock.calls[0][1]);

    fail({ code: 'cancelled', message: 'cancelled by user' });
    expect((await screen.findAllByText('Connection to web cancelled')).length).toBeGreaterThan(0);
    expect(screen.queryByRole('button', { name: 'Cancel connecting to web' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Connect web' })).toBeEnabled();
  });
});

describe('App drag and drop', () => {
  it('uploads files dropped from another program into the folder under the pointer', async () => {
    render(App);
    await waitFor(() => expect(screen.getAllByText('notes.txt')).toHaveLength(2));
    vi.mocked(api.startTransfer).mockClear();
    const folder = screen.getAllByText('docs')[1];
    document.elementFromPoint = () => folder;
    nativeDragCb!({ type: 'drop', paths: ['/tmp/photo.jpg'], x: 1, y: 1 });
    await waitFor(() =>
      expect(api.startTransfer).toHaveBeenCalledWith(
        expect.objectContaining({ srcSession: 'local', sources: ['/tmp/photo.jpg'], destDir: '/home/u/docs' }),
      ),
    );
  });
});

describe('Change permissions', () => {
  it('applies the chosen mode from the right-click menu, optionally recursively', async () => {
    render(App);
    await waitFor(() => expect(screen.getAllByText('docs')).toHaveLength(2));

    await fireEvent.contextMenu(screen.getAllByText('docs')[0]);
    await fireEvent.click(screen.getByRole('menuitem', { name: /Change permissions/ }));
    const dialog = screen.getByRole('dialog');
    const octal = within(dialog).getByRole('textbox', { name: 'Octal' });
    expect(octal).toHaveValue('755');
    await fireEvent.click(within(dialog).getByRole('checkbox', { name: 'Others: Read' }));
    expect(octal).toHaveValue('751');
    await fireEvent.click(within(dialog).getByRole('checkbox', { name: /everything inside/ }));
    await fireEvent.click(within(dialog).getByRole('button', { name: 'Apply' }));

    expect(api.setPermissions).toHaveBeenCalledWith('local', ['/home/u/docs'], {
      mode: 0o751,
      keepSpecial: true,
      recursive: true,
      dirsExecutable: true,
    });
    expect((await screen.findAllByText('Permissions changed (2).'))[0]).toBeInTheDocument();
  });
});
