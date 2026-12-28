<script lang="ts">
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n';
  import { format, SHORTCUTS, shortcuts, type Layout } from '../lib/shortcuts.svelte';

  let { onclose }: { onclose: () => void } = $props();

  const layouts: { value: Layout; label: string }[] = [
    { value: 'mac', label: t('layoutMac') },
    { value: 'windows', label: t('layoutWindows') },
  ];
  const rows = $derived(SHORTCUTS.filter((s) => s[shortcuts.layout].length > 0));
</script>

<Modal title={t('shortcuts')} {onclose} width={520}>
  <fieldset>
    <legend>{t('layout')}</legend>
    {#each layouts as l (l.value)}
      <label>
        <input type="radio" name="layout" checked={shortcuts.layout === l.value} onchange={() => shortcuts.use(l.value)} />
        {l.label}
      </label>
    {/each}
  </fieldset>
  <table>
    <tbody>
      {#each rows as s (s.action)}
        <tr>
          <th scope="row">{t(s.label)}</th>
          <td>
            {#each s[shortcuts.layout] as combo (combo)}
              <kbd>{format(combo)}</kbd>
            {/each}
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
  {#snippet footer()}
    <button type="button" class="btn primary" data-autofocus onclick={onclose}>{t('close')}</button>
  {/snippet}
</Modal>

<style>
  fieldset {
    display: flex;
    gap: 16px;
    margin: 0 0 12px;
    padding: 0;
    border: none;
  }
  legend {
    padding: 0;
    margin-bottom: 4px;
    font-size: 12px;
    color: var(--fg-muted);
  }
  label {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  input {
    min-height: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th,
  td {
    padding: 4px 0;
    border-top: 1px solid var(--border);
    text-align: left;
    font-weight: 400;
  }
  td {
    text-align: right;
  }
  kbd {
    display: inline-block;
    margin-left: 6px;
    padding: 1px 6px;
    font-family: var(--font);
    font-size: 12px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background: var(--bg-sunken);
  }
</style>
