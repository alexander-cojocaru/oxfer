<script lang="ts">
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n';
  import type { Chmod, Entry } from '../lib/types';

  let {
    entries,
    onapply,
    oncancel,
  }: {
    entries: Entry[];
    onapply: (chmod: Chmod) => void;
    oncancel: () => void;
  } = $props();

  const who = ['chmodOwner', 'chmodGroup', 'chmodOthers'] as const;
  const what = ['chmodRead', 'chmodWrite', 'chmodExecute'] as const;

  // start from the first entry; some servers do not report permissions
  // svelte-ignore state_referenced_locally
  const first = entries[0].permissions ?? (entries[0].kind === 'dir' ? 0o755 : 0o644);
  let octal = $state(first.toString(8).padStart(first & 0o7000 ? 4 : 3, '0'));
  let recursive = $state(false);
  let dirsExecutable = $state(true);

  const valid = $derived(/^[0-7]{3,4}$/.test(octal));
  const mode = $derived(valid ? parseInt(octal, 8) : 0);
  const hasDir = $derived(entries.some((e) => e.kind === 'dir'));
  const subject = $derived(entries.length === 1 ? entries[0].name : t('deleteMany', { count: entries.length }));

  function toggle(bit: number) {
    octal = (mode ^ bit).toString(8).padStart(octal.length === 4 ? 4 : 3, '0');
  }

  function submit(e: Event) {
    e.preventDefault();
    if (!valid) return;
    // three digits leave setuid, setgid and sticky as they are
    onapply({ mode, keepSpecial: octal.length === 3, recursive: hasDir && recursive, dirsExecutable });
  }
</script>

<Modal title={t('chmodTitle', { what: subject })} onclose={oncancel} width={420}>
  <form id="permissions-dialog" onsubmit={submit}>
    <table>
      <thead>
        <tr>
          <td></td>
          {#each what as w (w)}
            <th scope="col">{t(w)}</th>
          {/each}
        </tr>
      </thead>
      <tbody>
        {#each who as o, i (o)}
          <tr>
            <th scope="row">{t(o)}</th>
            {#each what as w, j (w)}
              {@const bit = 1 << (8 - i * 3 - j)}
              <td>
                <input
                  type="checkbox"
                  aria-label="{t(o)}: {t(w)}"
                  checked={(mode & bit) !== 0}
                  disabled={!valid}
                  onchange={() => toggle(bit)}
                />
              </td>
            {/each}
          </tr>
        {/each}
      </tbody>
    </table>
    <label class="octal">
      <span>{t('chmodOctal')}</span>
      <input class="mono" bind:value={octal} data-autofocus maxlength="4" inputmode="numeric" aria-invalid={!valid} />
    </label>
    {#if hasDir}
      <label class="check">
        <input type="checkbox" bind:checked={recursive} />
        {t('chmodRecursive')}
      </label>
      {#if recursive}
        <label class="check sub">
          <input type="checkbox" bind:checked={dirsExecutable} />
          {t('chmodDirsExecutable')}
        </label>
      {/if}
    {/if}
  </form>
  {#snippet footer()}
    <button type="button" class="btn" onclick={oncancel}>{t('cancel')}</button>
    <button type="submit" form="permissions-dialog" class="btn primary" disabled={!valid}>{t('chmodApply')}</button>
  {/snippet}
</Modal>

<style>
  table {
    width: 100%;
    border-collapse: collapse;
    text-align: center;
  }
  th {
    font-weight: normal;
    color: var(--fg-muted);
    padding: 4px 8px;
  }
  th[scope='row'] {
    text-align: left;
    padding-left: 0;
  }
  .octal {
    display: flex;
    align-items: center;
    gap: 12px;
    margin: 12px 0;
  }
  .octal input {
    width: 7ch;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 8px;
  }
  .sub {
    padding-left: 24px;
  }
</style>
