<script lang="ts">
  import Modal from './Modal.svelte';
  import { api, errorMessage } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import type { ImportResult, ImportSource } from '../lib/types';

  let { mode, onclose }: { mode: 'export' | 'import'; onclose: () => void } = $props();

  let path = $state('');
  let overwrite = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let passwords = $state(true);
  let sources = $state<ImportSource[]>([]);

  $effect(() => {
    // Only a shortcut: typing the path works without it.
    if (mode === 'import') api.importSources().then((s) => (sources = s), () => {});
  });

  function report(r: ImportResult) {
    const lines = [t('imported', { added: r.added, replaced: r.replaced, skipped: r.skipped })];
    if (r.passwords) lines.push(t('importedPasswords', { count: r.passwords }));
    app.toast('success', lines.join(' '));
    if (r.unsupported.length) app.toast('info', t('importUnsupported', { names: r.unsupported.join(', ') }));
    if (r.locked.length) app.toast('info', t('importLocked', { names: r.locked.join(', ') }));
  }

  async function submit(e: Event) {
    e.preventDefault();
    if (!path.trim() || busy) return;
    busy = true;
    error = null;
    try {
      if (mode === 'export') {
        const n = await api.exportProfiles(path.trim());
        app.toast('success', t('exported', { count: n }));
      } else {
        const r = await api.importProfiles(path.trim(), overwrite, passwords);
        await app.loadProfiles();
        report(r);
      }
      onclose();
    } catch (err) {
      error = errorMessage(err);
    } finally {
      busy = false;
    }
  }
</script>

<Modal title={mode === 'export' ? t('exportProfiles') : t('importProfiles')} onclose={busy ? undefined : onclose}>
  <form id="transfer-config" onsubmit={submit}>
    {#if sources.length}
      <div class="sources" role="group" aria-label={t('foundOnComputer')}>
        <span>{t('foundOnComputer')}</span>
        {#each sources as s (s.path)}
          <button type="button" class="btn" title={s.path} aria-pressed={path === s.path} onclick={() => (path = s.path)}>{s.app}</button>
        {/each}
      </div>
    {/if}
    <label class="field">
      <span>{t('configFile')}</span>
      <input bind:value={path} data-autofocus spellcheck="false" autocomplete="off" placeholder="~/oxfer-profiles.toml" />
    </label>
    {#if mode === 'import'}
      <label class="check">
        <input type="checkbox" bind:checked={overwrite} />
        <span>{t('overwriteExisting')}</span>
      </label>
      <label class="check">
        <input type="checkbox" bind:checked={passwords} />
        <span>{t('importPasswords')}</span>
      </label>
    {/if}
    <small class="hint">{mode === 'import' ? t('importHint') : t('noPasswordsHint')}</small>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </form>
  {#snippet footer()}
    <button type="button" class="btn" onclick={onclose} disabled={busy}>{t('cancel')}</button>
    <button type="submit" form="transfer-config" class="btn primary" disabled={!path.trim() || busy}>
      {mode === 'export' ? t('export') : t('import')}
    </button>
  {/snippet}
</Modal>

<style>
  .sources {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
    margin-bottom: 10px;
  }
  .check {
    display: flex;
    gap: 8px;
    align-items: center;
    margin-top: 10px;
  }
  .hint {
    display: block;
    margin-top: 10px;
    color: var(--text-dim, inherit);
    opacity: 0.8;
  }
  .error {
    color: var(--danger);
    font-size: 12px;
    margin: 8px 0 0;
  }
</style>
