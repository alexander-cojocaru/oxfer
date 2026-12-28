// Drag and drop.
//
// The window's own drags (rows between panes, profiles between folders) follow
// the pointer instead of using HTML drag and drop: the latter does not work
// once the web view hands dropped files to the app, which is the only way to
// learn their paths. Files dropped from Finder or Explorer arrive through that
// hook and land on the same drop zones. A file drag that leaves the window
// continues as a native one, so it can be dropped into another program.

import { api } from './api';

export type Drag =
  | { kind: 'files'; session: string; paths: string[] }
  | { kind: 'profile'; name: string };

export interface DropZone {
  accepts(drag: Drag | null): boolean;
  /** The pointer entered (`true`) or left the zone. */
  over(active: boolean): void;
  drop(drag: Drag): void;
}

/** A drag as shown next to the pointer. */
export interface DragView {
  label: string;
  x: number;
  y: number;
}

/** Pointer travel before a press turns into a drag. */
const THRESHOLD = 5;
/** Distance from a list's edge at which it scrolls by itself. */
const EDGE = 28;
const SCROLL_STEP = 14;
const LOCAL = 'local';

const zones = new WeakMap<Element, DropZone>();

/** Svelte action: makes an element accept drops. */
export function dropzone(node: Element, zone: DropZone) {
  zones.set(node, zone);
  return {
    update(next: DropZone) {
      zones.set(node, next);
    },
    destroy() {
      zones.delete(node);
      if (hovered?.node === node) hovered = null;
    },
  };
}

class DragState {
  view = $state.raw<DragView | null>(null);
}
export const dragging = new DragState();

let hovered: { node: Element; zone: DropZone } | null = null;
let pointer = { x: 0, y: 0 };
let scroller: ReturnType<typeof setInterval> | undefined;
/** Files of the running native drag, in case they are dropped back on us. */
let outgoing: Extract<Drag, { kind: 'files' }> | null = null;
let cancelPress: (() => void) | null = null;

function hover(next: typeof hovered) {
  if (next?.node === hovered?.node) return;
  hovered?.zone.over(false);
  hovered = next;
  hovered?.zone.over(true);
}

/** The innermost zone under the pointer that takes `drag`. */
function zoneAt(drag: Drag | null): typeof hovered {
  let node = document.elementFromPoint?.(pointer.x, pointer.y) ?? null;
  for (; node; node = node.parentElement) {
    const zone = zones.get(node);
    if (zone?.accepts(drag)) return { node, zone };
  }
  return null;
}

function autoscroll(drag: Drag | null) {
  const list = document.elementFromPoint?.(pointer.x, pointer.y)?.closest('[data-autoscroll]');
  if (!list) return;
  const r = list.getBoundingClientRect();
  const step = pointer.y < r.top + EDGE ? -SCROLL_STEP : pointer.y > r.bottom - EDGE ? SCROLL_STEP : 0;
  if (!step) return;
  list.scrollTop += step;
  hover(zoneAt(drag));
}

function move(drag: Drag | null, x: number, y: number) {
  pointer = { x, y };
  scroller ??= setInterval(() => autoscroll(drag), 50);
  hover(zoneAt(drag));
}

function finish() {
  clearInterval(scroller);
  scroller = undefined;
  hover(null);
  dragging.view = null;
  document.body.style.cursor = '';
}

/** Swallows the click that the browser sends after a drag. */
function swallowClick() {
  const stop = (e: Event) => {
    e.stopPropagation();
    e.preventDefault();
  };
  window.addEventListener('click', stop, { capture: true, once: true });
  setTimeout(() => window.removeEventListener('click', stop, { capture: true }));
}

/**
 * Call on `pointerdown` of something draggable. `start` runs once the pointer
 * has moved far enough and returns what is dragged.
 */
export function pressDrag(
  down: PointerEvent,
  start: () => { drag: Drag; label: string } | null,
  onerror: (e: unknown) => void,
) {
  if (down.button !== 0 || down.pointerType === 'touch') return;
  cancelPress?.();
  outgoing = null;
  let active: { drag: Drag; label: string } | null = null;

  const onmove = (e: PointerEvent) => {
    // The button was released where we could not see it.
    if (!(e.buttons & 1)) return stop();
    if (!active) {
      if (Math.hypot(e.clientX - down.clientX, e.clientY - down.clientY) < THRESHOLD) return;
      active = start();
      if (!active) return stop();
    }
    const { drag, label } = active;
    const outside = e.clientX < 0 || e.clientY < 0 || e.clientX >= window.innerWidth || e.clientY >= window.innerHeight;
    if (outside && drag.kind === 'files') {
      stop();
      outgoing = drag;
      api
        .dragOut(drag.session, drag.paths)
        .catch(onerror)
        // A drop back onto the window may still be on its way.
        .finally(() => setTimeout(() => outgoing === drag && (outgoing = null), 500));
      return;
    }
    move(drag, e.clientX, e.clientY);
    dragging.view = { label, x: e.clientX, y: e.clientY };
    document.body.style.cursor = hovered ? 'copy' : 'no-drop';
  };
  const onup = () => {
    const target = hovered;
    const drag = active?.drag;
    if (drag) swallowClick();
    stop();
    if (drag) target?.zone.drop(drag);
  };
  const onkey = (e: KeyboardEvent) => {
    if (e.key !== 'Escape' || !active) return;
    e.preventDefault();
    e.stopPropagation();
    swallowClick();
    stop();
  };
  const stop = () => {
    window.removeEventListener('pointermove', onmove);
    window.removeEventListener('pointerup', onup);
    window.removeEventListener('pointercancel', stop);
    window.removeEventListener('keydown', onkey, true);
    cancelPress = null;
    finish();
  };
  window.addEventListener('pointermove', onmove);
  window.addEventListener('pointerup', onup);
  window.addEventListener('pointercancel', stop);
  window.addEventListener('keydown', onkey, true);
  cancelPress = stop;
}

/** What the web view reports about a drag from outside (or our own, returning). */
export type NativeDrag =
  | { type: 'enter'; paths: string[]; x: number; y: number }
  | { type: 'over'; x: number; y: number }
  | { type: 'drop'; paths: string[]; x: number; y: number }
  | { type: 'leave' };

let incoming: Drag | null = null;

/** Dropped paths are local files; promised ones of our own drag have none. */
function incomingDrag(paths: string[]): Drag | null {
  if (!paths.length) return outgoing;
  // Like the backend, use `/` everywhere (Windows accepts it).
  const local = navigator.userAgent.includes('Windows') ? paths.map((p) => p.replaceAll('\\', '/')) : paths;
  // Our own local files coming back.
  if (outgoing?.session === LOCAL && outgoing.paths.join('\n') === local.join('\n')) return outgoing;
  return { kind: 'files', session: LOCAL, paths: local };
}

export function onNativeDrag(e: NativeDrag) {
  if (e.type === 'leave') {
    incoming = null;
    finish();
    return;
  }
  if (e.type === 'enter') incoming = incomingDrag(e.paths);
  if (e.type === 'drop') {
    const drag = incomingDrag(e.paths);
    pointer = { x: e.x, y: e.y };
    const target = drag && zoneAt(drag);
    incoming = null;
    finish();
    if (drag) target?.zone.drop(drag);
    return;
  }
  if (incoming) move(incoming, e.x, e.y);
}
