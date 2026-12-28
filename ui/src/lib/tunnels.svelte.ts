// The running SSH tunnels. They live in the backend; the list is polled while
// there are any, to notice lost connections and failed forwardings.

import { api } from './api';
import type { TunnelInfo } from './types';

const POLL_MS = 2000;

class Tunnels {
  list = $state.raw<TunnelInfo[]>([]);
  private timer: ReturnType<typeof setInterval> | undefined;

  async refresh(): Promise<void> {
    try {
      this.list = await api.listTunnels();
    } catch {
      return; // the next poll tries again
    }
    if (this.list.length && this.timer === undefined) {
      this.timer = setInterval(() => void this.refresh(), POLL_MS);
    } else if (!this.list.length) {
      clearInterval(this.timer);
      this.timer = undefined;
    }
  }

  async close(id: number): Promise<void> {
    await api.closeTunnel(id);
    await this.refresh();
  }
}

export const tunnels = new Tunnels();
