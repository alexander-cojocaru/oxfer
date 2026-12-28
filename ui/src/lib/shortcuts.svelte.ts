// Keyboard shortcuts in two layouts: like the macOS Finder or like the Windows
// Explorer. The platform only picks the default and how keys are written.

import type { MessageKey } from './i18n';

export type Layout = 'mac' | 'windows';

export type Action =
  | 'open'
  | 'up'
  | 'back'
  | 'forward'
  | 'preview'
  | 'edit'
  | 'properties'
  | 'rename'
  | 'delete'
  | 'newFolder'
  | 'clipCopy'
  | 'clipPaste'
  | 'copy'
  | 'selectAll'
  | 'toggleSelect'
  | 'refresh'
  | 'filter'
  | 'editPath'
  | 'hidden'
  | 'quickConnect'
  | 'sidebar'
  | 'queue'
  | 'leftPane'
  | 'rightPane'
  | 'shortcuts';

interface Spec {
  action: Action;
  label: MessageKey;
  /** `list` actions only work while a file list has the keyboard. */
  scope: 'list' | 'window';
  /** The first combination is the one shown in menus and tooltips. */
  mac: string[];
  windows: string[];
}

// `Mod` is Ctrl or Cmd. `Period`, `BracketLeft`, `BracketRight` also match the
// physical key, which keyboard layouts other than US label differently.
export const SHORTCUTS: readonly Spec[] = [
  { action: 'open', label: 'open', scope: 'list', mac: ['Mod+ArrowDown', 'Mod+O'], windows: ['Enter'] },
  { action: 'up', label: 'up', scope: 'list', mac: ['Mod+ArrowUp'], windows: ['Backspace', 'Alt+ArrowUp'] },
  { action: 'back', label: 'goBack', scope: 'list', mac: ['Mod+BracketLeft'], windows: ['Alt+ArrowLeft'] },
  { action: 'forward', label: 'goForward', scope: 'list', mac: ['Mod+BracketRight'], windows: ['Alt+ArrowRight'] },
  { action: 'preview', label: 'preview', scope: 'list', mac: ['Space', 'Mod+Y', 'F3'], windows: ['F3'] },
  { action: 'edit', label: 'openInEditor', scope: 'list', mac: ['Mod+E', 'F4'], windows: ['F4'] },
  { action: 'properties', label: 'properties', scope: 'list', mac: ['Mod+I', 'Alt+Enter'], windows: ['Alt+Enter'] },
  { action: 'rename', label: 'rename', scope: 'list', mac: ['Enter', 'F2'], windows: ['F2'] },
  { action: 'delete', label: 'delete', scope: 'list', mac: ['Mod+Backspace', 'Delete'], windows: ['Delete', 'Shift+Delete'] },
  { action: 'clipCopy', label: 'clipCopy', scope: 'list', mac: ['Mod+C'], windows: ['Mod+C'] },
  { action: 'clipPaste', label: 'clipPaste', scope: 'list', mac: ['Mod+V'], windows: ['Mod+V'] },
  { action: 'selectAll', label: 'selectAll', scope: 'list', mac: ['Mod+A'], windows: ['Mod+A'] },
  { action: 'toggleSelect', label: 'toggleSelect', scope: 'list', mac: [], windows: ['Space'] },
  { action: 'copy', label: 'copyToOther', scope: 'window', mac: ['F5'], windows: ['F5'] },
  { action: 'newFolder', label: 'newFolder', scope: 'window', mac: ['Mod+Shift+N', 'F7'], windows: ['Mod+Shift+N', 'F7'] },
  { action: 'refresh', label: 'refresh', scope: 'window', mac: ['Mod+R'], windows: ['Mod+R'] },
  { action: 'filter', label: 'filter', scope: 'window', mac: ['Mod+F'], windows: ['Mod+F'] },
  { action: 'editPath', label: 'editPath', scope: 'window', mac: ['Mod+Shift+G', 'Mod+L'], windows: ['Mod+L', 'Alt+D'] },
  // Cmd+H hides the application on macOS, so the Finder layout leaves it alone.
  { action: 'hidden', label: 'showHidden', scope: 'window', mac: ['Mod+Shift+Period'], windows: ['Mod+H'] },
  { action: 'quickConnect', label: 'quickConnect', scope: 'window', mac: ['Mod+K', 'Mod+N'], windows: ['Mod+N'] },
  { action: 'sidebar', label: 'sidebar', scope: 'window', mac: ['Mod+B'], windows: ['Mod+B'] },
  { action: 'queue', label: 'toggleTransfers', scope: 'window', mac: ['Mod+J'], windows: ['Mod+J'] },
  { action: 'leftPane', label: 'leftPane', scope: 'window', mac: ['Mod+1'], windows: ['Mod+1'] },
  { action: 'rightPane', label: 'rightPane', scope: 'window', mac: ['Mod+2'], windows: ['Mod+2'] },
  { action: 'shortcuts', label: 'shortcuts', scope: 'window', mac: ['F1'], windows: ['F1'] },
];

const KEY = 'oxfer.shortcuts';

export const isMac = () => /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

export function defaultLayout(): Layout {
  try {
    const saved = localStorage.getItem(KEY);
    if (saved === 'mac' || saved === 'windows') return saved;
  } catch {
    // storage unavailable: follow the platform
  }
  return isMac() ? 'mac' : 'windows';
}

class Shortcuts {
  layout = $state<Layout>(defaultLayout());

  use(layout: Layout): void {
    this.layout = layout;
    try {
      localStorage.setItem(KEY, layout);
    } catch {
      // the choice just won't persist
    }
  }

  /** The action of a key press in the current layout. */
  match(e: KeyboardEvent, scope: Spec['scope']): Action | null {
    return SHORTCUTS.find((s) => s.scope === scope && s[this.layout].some((c) => matches(e, c)))?.action ?? null;
  }

  /** How an action's main combination is written, `''` without one. */
  hint(action: Action): string {
    const combo = SHORTCUTS.find((s) => s.action === action)?.[this.layout][0];
    return combo ? format(combo) : '';
  }

  /** `title` of a button: the name, plus the shortcut if there is one. */
  title(name: string, action: Action): string {
    const hint = this.hint(action);
    return hint ? `${name} (${hint})` : name;
  }
}

function matches(e: KeyboardEvent, combo: string): boolean {
  const parts = combo.split('+');
  const key = parts.pop()!;
  if ((e.ctrlKey || e.metaKey) !== parts.includes('Mod')) return false;
  if (e.altKey !== parts.includes('Alt')) return false;
  if (e.shiftKey !== parts.includes('Shift')) return false;
  if (key === 'Space') return e.key === ' ';
  if (key === 'Period') return e.code === key || e.key === '.';
  if (key === 'BracketLeft') return e.code === key || e.key === '[';
  if (key === 'BracketRight') return e.code === key || e.key === ']';
  return e.key.toLowerCase() === key.toLowerCase();
}

const NAMES: Record<string, [mac: string, other: string]> = {
  Mod: ['⌘', 'Ctrl'],
  Shift: ['⇧', 'Shift'],
  Alt: ['⌥', 'Alt'],
  ArrowUp: ['↑', '↑'],
  ArrowDown: ['↓', '↓'],
  ArrowLeft: ['←', '←'],
  ArrowRight: ['→', '→'],
  Backspace: ['⌫', 'Backspace'],
  Delete: ['⌦', 'Del'],
  Enter: ['↩', 'Enter'],
  BracketLeft: ['[', '['],
  BracketRight: [']', ']'],
  Period: ['.', '.'],
};

export function format(combo: string): string {
  const mac = isMac();
  return combo
    .split('+')
    .map((p) => NAMES[p]?.[mac ? 0 : 1] ?? p)
    .join(mac ? '' : '+');
}

export const shortcuts = new Shortcuts();
