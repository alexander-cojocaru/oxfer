import { afterEach, describe, expect, it } from 'vitest';
import { defaultLayout, SHORTCUTS, shortcuts, type Layout } from './shortcuts.svelte';

const press = (key: string, init: KeyboardEventInit = {}) => new KeyboardEvent('keydown', { key, ...init });

afterEach(() => {
  localStorage.clear();
  shortcuts.layout = 'windows';
});

describe('shortcuts', () => {
  it('gives Enter and Space their Finder or Explorer meaning', () => {
    shortcuts.use('windows');
    expect(shortcuts.match(press('Enter'), 'list')).toBe('open');
    expect(shortcuts.match(press(' '), 'list')).toBe('toggleSelect');
    shortcuts.use('mac');
    expect(shortcuts.match(press('Enter'), 'list')).toBe('rename');
    expect(shortcuts.match(press(' '), 'list')).toBe('preview');
    expect(shortcuts.match(press('ArrowUp', { metaKey: true }), 'list')).toBe('up');
    expect(shortcuts.match(press('>', { code: 'Period', metaKey: true, shiftKey: true }), 'window')).toBe('hidden');
    expect(shortcuts.match(press('h', { metaKey: true }), 'window')).toBeNull();
  });

  it('remembers the chosen layout', () => {
    shortcuts.use('mac');
    expect(defaultLayout()).toBe('mac');
  });

  it.each<Layout>(['mac', 'windows'])('binds no combination twice (%s)', (layout) => {
    const all = SHORTCUTS.flatMap((s) => s[layout]);
    expect(new Set(all).size).toBe(all.length);
  });
});
