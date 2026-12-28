<script lang="ts" module>
  export type KeyAction =
    | 'delete'
    | 'rename'
    | 'properties'
    | 'copy'
    | 'preview'
    | 'edit'
    | 'back'
    | 'forward'
    | 'clipCopy'
    | 'clipPaste';
</script>

<script lang="ts">
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import { formatBytes, formatDate } from '../lib/format';
  import type { SortKey, SortSpec } from '../lib/files';
  import {
    click,
    moveFocus,
    selectAll,
    toggleFocused,
    type Move,
    type Selection,
  } from '../lib/selection';
  import { t } from '../lib/i18n';
  import { dropzone, pressDrag, type Drag, type DropZone } from '../lib/drag.svelte';
  import { app } from '../lib/state.svelte';
  import { baseName } from '../lib/files';
  import { shortcuts } from '../lib/shortcuts.svelte';
  import type { Entry } from '../lib/types';

  const ROW = 28;
  const OVERSCAN = 8;
  /** Used when the viewport has no measured height yet (e.g. in tests). */
  const FALLBACK_HEIGHT = 600;

  let {
    entries,
    selection,
    sort,
    label,
    location = '',
    loading = false,
    emptyText,
    onselectionchange,
    onsort,
    onopen,
    onup,
    oncontextmenu,
    dragPayload,
    ondropitems,
    onkeyaction,
  }: {
    entries: Entry[];
    selection: Selection;
    sort: SortSpec;
    label: string;
    /** Identifies the shown directory; a change resets the scroll position. */
    location?: string;
    loading?: boolean;
    emptyText: string;
    onselectionchange: (s: Selection) => void;
    onsort: (key: SortKey) => void;
    onopen: (e: Entry) => void;
    onup?: () => void;
    oncontextmenu?: (ev: MouseEvent, entry: Entry | null) => void;
    /** What dragging this row takes along. */
    dragPayload?: (entry: Entry) => Extract<Drag, { kind: 'files' }> | null;
    ondropitems?: (drag: Extract<Drag, { kind: 'files' }>, target: Entry | null) => void;
    onkeyaction?: (action: KeyAction) => void;
  } = $props();

  const listId = `fl-${Math.random().toString(36).slice(2, 9)}`;
  let viewport: HTMLDivElement | undefined = $state();
  let scrollTop = $state(0);
  let height = $state(0);
  let dropTarget = $state<string | null>(null);
  let dragOver = $state(false);

  const keys = $derived(entries.map((e) => e.path));
  const viewH = $derived(height || FALLBACK_HEIGHT);
  const first = $derived(Math.max(0, Math.floor(scrollTop / ROW) - OVERSCAN));
  const last = $derived(Math.min(entries.length, Math.ceil((scrollTop + viewH) / ROW) + OVERSCAN));
  const visible = $derived(entries.slice(first, last));
  const pageRows = $derived(Math.max(1, Math.floor(viewH / ROW) - 1));
  const focusIndex = $derived(selection.focus ? keys.indexOf(selection.focus) : -1);

  function rowId(i: number) {
    return `${listId}-r${i}`;
  }

  function ensureVisible(index: number) {
    if (!viewport || index < 0) return;
    const top = index * ROW;
    const h = viewport.clientHeight || FALLBACK_HEIGHT;
    if (top < viewport.scrollTop) viewport.scrollTop = top;
    else if (top + ROW > viewport.scrollTop + h) viewport.scrollTop = top + ROW - h;
    scrollTop = viewport.scrollTop;
  }

  let shownLocation = '';
  $effect(() => {
    // another directory starts at the top, or at the entry it was opened on
    const next = location;
    untrack(() => {
      if (!viewport || next === shownLocation) return;
      shownLocation = next;
      viewport.scrollTop = 0;
      scrollTop = 0;
      ensureVisible(focusIndex);
    });
  });

  function isToggle(e: MouseEvent | KeyboardEvent) {
    return e.ctrlKey || e.metaKey;
  }

  function onrowclick(e: MouseEvent, entry: Entry) {
    onselectionchange(click(selection, keys, entry.path, { shift: e.shiftKey, toggle: isToggle(e) }));
    viewport?.focus();
  }

  function onrowcontext(e: MouseEvent, entry: Entry) {
    e.preventDefault();
    e.stopPropagation();
    if (!selection.selected.has(entry.path)) onselectionchange(click(selection, keys, entry.path));
    oncontextmenu?.(e, entry);
  }

  function onbackgroundcontext(e: MouseEvent) {
    e.preventDefault();
    oncontextmenu?.(e, null);
  }

  function move(m: Move, e: KeyboardEvent) {
    const next = moveFocus(selection, keys, m, { shift: e.shiftKey, toggle: isToggle(e) });
    onselectionchange(next);
    ensureVisible(next.focus ? keys.indexOf(next.focus) : -1);
  }

  function onkeydown(e: KeyboardEvent) {
    const focused = focusIndex >= 0 ? entries[focusIndex] : undefined;
    // F5 works everywhere, the list only has to claim it once.
    const action = shortcuts.match(e, 'list') ?? (shortcuts.match(e, 'window') === 'copy' ? 'copy' : null);
    if (action === 'open') {
      if (!focused) return;
      onopen(focused);
    } else if (action === 'up') onup?.();
    else if (action === 'selectAll') onselectionchange(selectAll(keys, selection));
    else if (action === 'toggleSelect') onselectionchange(toggleFocused(selection));
    else if (action) onkeyaction?.(action as KeyAction);
    else if (e.altKey) return;
    else if (e.key === 'ArrowDown') move(1, e);
    else if (e.key === 'ArrowUp') move(-1, e);
    else if (e.key === 'PageDown') move(pageRows, e);
    else if (e.key === 'PageUp') move(-pageRows, e);
    else if (e.key === 'Home') move('home', e);
    else if (e.key === 'End') move('end', e);
    else return;
    e.preventDefault();
  }

  function sortLabel(key: SortKey): 'ascending' | 'descending' | 'none' {
    if (sort.key !== key) return 'none';
    return sort.dir === 'asc' ? 'ascending' : 'descending';
  }

  function onrowpress(e: PointerEvent, entry: Entry) {
    pressDrag(
      e,
      () => {
        const drag = dragPayload?.(entry);
        if (!drag) return null;
        if (!selection.selected.has(entry.path)) onselectionchange(click(selection, keys, entry.path));
        viewport?.focus();
        const label = drag.paths.length === 1 ? baseName(drag.paths[0]) : t('deleteMany', { count: drag.paths.length });
        return { drag, label };
      },
      (err) => app.error(err),
    );
  }

  /** A drop zone for files: a folder row, or (without one) the whole list. */
  function zone(folder: Entry | null): DropZone {
    return {
      accepts: (drag) => drag?.kind === 'files' && (!folder || folder.kind === 'dir'),
      over: (active) => {
        if (folder) dropTarget = active ? folder.path : null;
        else dragOver = active;
      },
      drop: (drag) => {
        if (drag.kind === 'files') ondropitems?.(drag, folder);
      },
    };
  }

  function icon(e: Entry) {
    return e.kind === 'dir' ? 'folder' : e.kind === 'symlink' ? 'link' : 'file';
  }
</script>

<div class="list" class:drag-over={dragOver}>
  <div class="header" role="row">
    {#each [['name', t('name')], ['size', t('size')], ['modified', t('modified')]] as [key, text] (key)}
      <span class="col {key}" role="columnheader" aria-sort={sortLabel(key as SortKey)}>
        <button type="button" onclick={() => onsort(key as SortKey)}>
          {text}
          {#if sort.key === key}
            <span class="arrow" aria-hidden="true">{sort.dir === 'asc' ? '▲' : '▼'}</span>
          {/if}
        </button>
      </span>
    {/each}
  </div>
  <div
    class="viewport"
    role="grid"
    aria-label={label}
    aria-multiselectable="true"
    aria-rowcount={entries.length}
    aria-busy={loading}
    aria-activedescendant={focusIndex >= 0 ? rowId(focusIndex) : undefined}
    tabindex="0"
    bind:this={viewport}
    bind:clientHeight={height}
    onscroll={() => (scrollTop = viewport?.scrollTop ?? 0)}
    {onkeydown}
    oncontextmenu={onbackgroundcontext}
    use:dropzone={zone(null)}
    data-autoscroll
  >
    <div class="spacer" style:height="{entries.length * ROW}px">
      {#each visible as entry, i (entry.path)}
        {@const index = first + i}
        <div
          id={rowId(index)}
          class="row"
          class:selected={selection.selected.has(entry.path)}
          class:focused={index === focusIndex}
          class:drop={dropTarget === entry.path}
          role="row"
          aria-rowindex={index + 1}
          aria-selected={selection.selected.has(entry.path)}
          tabindex="-1"
          style:transform="translateY({index * ROW}px)"
          onclick={(e) => onrowclick(e, entry)}
          ondblclick={() => onopen(entry)}
          oncontextmenu={(e) => onrowcontext(e, entry)}
          onkeydown={() => {}}
          onpointerdown={(e) => onrowpress(e, entry)}
          use:dropzone={zone(entry)}
        >
          <span class="cell name" role="gridcell">
            <span class="icon" class:dir={entry.kind === 'dir'}><Icon name={icon(entry)} /></span>
            <span class="text" title={entry.name}>{entry.name}</span>
          </span>
          <span class="cell size" role="gridcell">{entry.kind === 'dir' ? '' : formatBytes(entry.size)}</span>
          <span class="cell modified" role="gridcell">{formatDate(entry.modified)}</span>
        </div>
      {/each}
    </div>
    {#if !loading && entries.length === 0}
      <div class="empty">
        <Icon name="folder" size={28} />
        <p>{emptyText}</p>
      </div>
    {/if}
  </div>
</div>

<style>
  .list {
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1;
    border-radius: var(--radius-sm);
  }
  .header,
  .row {
    display: grid;
    grid-template-columns: minmax(120px, 1fr) 88px 150px;
    align-items: center;
  }
  .header {
    border-bottom: 1px solid var(--border);
    background: var(--bg-sunken);
  }
  .col {
    display: flex;
  }
  .col button {
    flex: 1;
    background: none;
    border: none;
    text-align: left;
    padding: 6px 10px;
    font-size: 12px;
    font-weight: 600;
    color: var(--fg-muted);
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .col.size button {
    justify-content: flex-end;
  }
  .col button:hover,
  .col button:focus-visible {
    color: var(--fg);
  }
  .col button:focus-visible {
    outline-offset: -2px;
  }
  .arrow {
    font-size: 8px;
    color: var(--accent);
  }
  .viewport {
    position: relative;
    flex: 1;
    overflow: auto;
    min-height: 0;
    outline: none;
  }
  .viewport:focus-visible {
    box-shadow: inset 0 0 0 2px var(--focus);
  }
  .drag-over .viewport {
    background: var(--drop);
  }
  .spacer {
    position: relative;
    min-height: 100%;
  }
  .row {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    height: 28px;
    cursor: default;
    border-radius: 4px;
  }
  .row:hover:not(.selected) {
    background: var(--bg-hover);
  }
  .row.selected {
    background: var(--bg-selected);
  }
  .viewport:focus .row.selected {
    background: var(--bg-selected-strong);
  }
  .viewport:focus .row.focused {
    box-shadow: inset 0 0 0 1px var(--focus);
  }
  .row.drop {
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .cell {
    padding: 0 10px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .cell.name {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .text {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .icon {
    display: inline-flex;
    color: var(--fg-faint);
    flex: none;
  }
  .icon.dir {
    color: var(--accent);
  }
  .cell.size {
    text-align: right;
    color: var(--fg-muted);
    font-variant-numeric: tabular-nums;
  }
  .cell.modified {
    color: var(--fg-muted);
    font-variant-numeric: tabular-nums;
  }
  .empty {
    position: absolute;
    inset: 40px 0 auto;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    color: var(--fg-faint);
  }
  .empty p {
    margin: 0;
  }
  @media (max-width: 1000px) {
    .header,
    .row {
      grid-template-columns: minmax(100px, 1fr) 72px;
    }
    .col.modified,
    .cell.modified {
      display: none;
    }
  }
</style>
