<script lang="ts">
  import Icon from './Icon.svelte';
  import { t } from '../lib/i18n';
  import { app } from '../lib/state.svelte';
  import { tunnels } from '../lib/tunnels.svelte';
  import type { TunnelInfo } from '../lib/types';

  const local = (x: TunnelInfo) => `127.0.0.1:${x.localPort}`;
  const target = (x: TunnelInfo) => `${x.host}:${x.port} · ${x.profile}`;

  async function copy(x: TunnelInfo) {
    try {
      await navigator.clipboard.writeText(local(x));
      app.toast('info', t('tunnelCopied', { address: local(x) }));
    } catch (e) {
      app.error(e);
    }
  }
</script>

{#if tunnels.list.length}
  <h3>{t('tunnels')}</h3>
  <ul aria-label={t('tunnels')}>
    {#each tunnels.list as x (x.id)}
      {@const problem = x.closed ? t('tunnelLost') : x.error}
      <li>
        <span class="dot" class:bad={problem} aria-hidden="true"></span>
        <button type="button" class="address" title={`${t('tunnelCopy')}\n${problem ?? target(x)}`} onclick={() => copy(x)}>
          <span class="name">{local(x)}</span>
          <span class="sub" class:bad={problem}>{problem ?? `→ ${target(x)}`}</span>
        </button>
        <button
          type="button"
          class="btn icon ghost"
          aria-label={t('tunnelStop', { address: local(x) })}
          title={t('tunnelStop', { address: local(x) })}
          onclick={() => tunnels.close(x.id).catch((e) => app.error(e))}
        >
          <Icon name="x" size={14} />
        </button>
      </li>
    {/each}
  </ul>
{/if}

<style>
  h3 {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--fg-faint);
    margin: 12px 4px 4px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    flex: none;
    max-height: 25%;
    overflow: auto;
  }
  li {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 2px 2px 2px 6px;
    border-radius: var(--radius-sm);
  }
  li:hover {
    background: var(--bg-hover);
  }
  .address {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    padding: 2px 6px;
    background: none;
    border: none;
    text-align: left;
    color: var(--fg-muted);
  }
  .name {
    color: var(--fg);
    font-weight: 500;
  }
  .sub {
    font-size: 11px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sub.bad {
    color: var(--danger);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--ok);
    flex: none;
  }
  .dot.bad {
    background: var(--danger);
  }
</style>
