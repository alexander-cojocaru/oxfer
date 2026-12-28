import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import ConnectionDialog from './ConnectionDialog.svelte';
import TunnelDialog from './TunnelDialog.svelte';
import TunnelList from './TunnelList.svelte';
import { api } from '../lib/api';
import { app } from '../lib/state.svelte';
import { tunnels } from '../lib/tunnels.svelte';

vi.mock('../lib/api', () => ({
  api: { openTunnel: vi.fn(), listTunnels: vi.fn(), closeTunnel: vi.fn(), cancelConnect: vi.fn(), saveProfile: vi.fn() },
  errorMessage: (e: { message?: string }) => e?.message ?? String(e),
}));

const mocked = vi.mocked(api);
const tunnel = { id: 1, profile: 'web', localPort: 15432, host: 'localhost', port: 5432, closed: false, error: null };

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  tunnels.list = [];
});

describe('SSH tunnels', () => {
  it('starts a tunnel and remembers the target', async () => {
    const user = userEvent.setup();
    mocked.openTunnel.mockResolvedValue(tunnel);
    mocked.listTunnels.mockResolvedValue([]);
    const onclose = vi.fn();
    render(TunnelDialog, { props: { profile: 'web', onclose } });

    const start = screen.getByRole('button', { name: 'Start tunnel' });
    expect(start).toBeDisabled();
    await user.type(screen.getByLabelText('Target port'), '5432');
    await user.click(start);

    expect(mocked.openTunnel).toHaveBeenCalledWith(
      { profile: 'web', localPort: null, host: 'localhost', port: 5432 },
      expect.any(Number),
    );
    expect(onclose).toHaveBeenCalled();
    expect(localStorage.getItem('oxfer.tunnel.web')).toContain('5432');
  });

  it('lists running tunnels and stops them', async () => {
    const user = userEvent.setup();
    mocked.listTunnels.mockResolvedValue([]);
    mocked.closeTunnel.mockResolvedValue(undefined);
    tunnels.list = [tunnel, { ...tunnel, id: 2, localPort: 8080, closed: true }];
    render(TunnelList);

    expect(screen.getByText('SSH connection lost')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Stop tunnel 127.0.0.1:15432' }));
    expect(mocked.closeTunnel).toHaveBeenCalledWith(1);
  });

  it('saves a VNC profile that goes through an SSH profile', async () => {
    const user = userEvent.setup();
    app.profiles = [
      { name: 'web', protocol: 'sftp', host: 'web', port: null, user: null, auth: { method: 'agent' }, remoteDir: null, group: null, credential: null },
    ];
    mocked.saveProfile.mockImplementation(async (_, p) => p);
    render(ConnectionDialog, { props: { mode: 'profile', onclose: vi.fn() } });

    await user.type(screen.getByLabelText('Profile name'), 'desk');
    await user.selectOptions(screen.getByLabelText('Protocol'), 'vnc');
    await user.type(screen.getByLabelText('Host'), 'localhost');
    await user.selectOptions(screen.getByLabelText('Connect through SSH'), 'web');
    await user.click(screen.getByRole('button', { name: 'Save' }));

    expect(mocked.saveProfile.mock.calls[0][1]).toMatchObject({ protocol: 'vnc', sshVia: 'web' });
  });
});
