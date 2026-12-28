<script lang="ts">
  import Modal from './Modal.svelte';
  import { api, errorMessage } from '../lib/api';
  import { isCancelled, newAttempt } from '../lib/attempt';
  import { t } from '../lib/i18n';
  import { app } from '../lib/state.svelte';
  import { tunnels } from '../lib/tunnels.svelte';

  let { profile, onclose }: { profile: string; onclose: () => void } = $props();

  // The last target used for this profile; storage may be unavailable.
  // svelte-ignore state_referenced_locally
  const KEY = `oxfer.tunnel.${profile}`;
  function last(): { localPort: string; host: string; port: string } {
    const empty = { localPort: '', host: 'localhost', port: '' };
    try {
      return { ...empty, ...JSON.parse(localStorage.getItem(KEY) ?? '{}') };
    } catch {
      return empty;
    }
  }

  const initial = last();
  let localPort = $state(initial.localPort);
  let host = $state(initial.host);
  let port = $state(initial.port);
  let attempt = $state<number | null>(null);
  let error = $state<string | null>(null);

  const isPort = (v: string) => /^\d+$/.test(v) && +v > 0 && +v < 65536;
  const valid = $derived(host.trim() !== '' && isPort(port) && (localPort === '' || isPort(localPort)));

  async function submit(e: Event) {
    e.preventDefault();
    if (!valid || attempt !== null) return;
    error = null;
    attempt = newAttempt();
    try {
      const tunnel = await api.openTunnel(
        { profile, localPort: localPort ? Number(localPort) : null, host: host.trim(), port: Number(port) },
        attempt,
      );
      try {
        localStorage.setItem(KEY, JSON.stringify({ localPort, host: host.trim(), port }));
      } catch {
        // not remembered; fine
      }
      await tunnels.refresh();
      app.toast('success', t('tunnelOpened', { address: `127.0.0.1:${tunnel.localPort}` }));
      onclose();
    } catch (err) {
      if (!isCancelled(err)) error = errorMessage(err);
    } finally {
      attempt = null;
    }
  }

  // Stops connecting and keeps the form open; closes it otherwise.
  function cancel() {
    if (attempt !== null) api.cancelConnect(attempt).catch((e) => (error = errorMessage(e)));
    else onclose();
  }
</script>

<Modal title={t('tunnelTitle', { name: profile })} onclose={cancel} width={460}>
  <form id="tunnel-form" class="grid" onsubmit={submit} aria-busy={attempt !== null}>
    <p class="hint wide">{t('tunnelIntro')}</p>
    <label class="field wide">
      <span>{t('tunnelHost')}</span>
      <input bind:value={host} required spellcheck="false" autocomplete="off" />
    </label>
    <label class="field">
      <span>{t('tunnelPort')}</span>
      <input bind:value={port} inputmode="numeric" placeholder="5432" data-autofocus />
    </label>
    <label class="field">
      <span>{t('tunnelLocalPort')}</span>
      <input bind:value={localPort} inputmode="numeric" placeholder={t('tunnelAnyPort')} />
    </label>
    {#if error}
      <p class="error wide" role="alert">{error}</p>
    {/if}
  </form>
  {#snippet footer()}
    <button type="button" class="btn" onclick={cancel}>{t('cancel')}</button>
    <button type="submit" form="tunnel-form" class="btn primary" disabled={!valid || attempt !== null}>
      {attempt !== null ? t('connecting') : t('tunnelStart')}
    </button>
  {/snippet}
</Modal>

<style>
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  .wide {
    grid-column: 1 / -1;
  }
  .hint {
    margin: 0;
  }
  .error {
    margin: 0;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
