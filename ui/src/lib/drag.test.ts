import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from './api';
import { dragging, dropzone, onNativeDrag, pressDrag, type Drag } from './drag.svelte';

vi.mock('./api', () => ({ api: { dragOut: vi.fn().mockResolvedValue(undefined) } }));

const files: Drag = { kind: 'files', session: 's1', paths: ['/srv/a', '/srv/b'] };

function mouse(type: string, x: number, y: number, buttons = 1) {
  // jsdom has no PointerEvent
  const e = new MouseEvent(type, { clientX: x, clientY: y, button: 0, buttons, bubbles: true });
  window.dispatchEvent(e);
  return e as PointerEvent;
}

function setup() {
  const node = document.createElement('div');
  document.body.append(node);
  const zone = { accepts: (d: Drag | null) => d?.kind === 'files', over: vi.fn(), drop: vi.fn() };
  const action = dropzone(node, zone);
  document.elementFromPoint = () => node;
  const press = (drag: Drag = files) =>
    pressDrag(mouse('pointerdown', 10, 10), () => ({ drag, label: 'two' }), vi.fn());
  return { zone, action, press };
}

beforeEach(() => vi.clearAllMocks());
afterEach(() => {
  mouse('pointerup', 0, 0, 0);
  onNativeDrag({ type: 'leave' });
  document.body.innerHTML = '';
});

describe('pointer drags', () => {
  it('drops onto the zone under the pointer', () => {
    const { zone, press } = setup();
    press();
    mouse('pointermove', 12, 11);
    expect(dragging.view).toBeNull();
    mouse('pointermove', 40, 40);
    expect(dragging.view).toMatchObject({ label: 'two', x: 40 });
    expect(zone.over).toHaveBeenLastCalledWith(true);
    mouse('pointerup', 40, 40, 0);
    expect(zone.drop).toHaveBeenCalledWith(files);
    expect(dragging.view).toBeNull();
  });

  it('is cancelled by Escape', () => {
    const { zone, press } = setup();
    press();
    mouse('pointermove', 40, 40);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    mouse('pointerup', 40, 40, 0);
    expect(zone.drop).not.toHaveBeenCalled();
  });

  it('becomes a native drag outside the window', () => {
    const { press } = setup();
    press();
    mouse('pointermove', 40, 40);
    mouse('pointermove', -3, 40);
    expect(api.dragOut).toHaveBeenCalledWith('s1', files.paths);
    expect(dragging.view).toBeNull();
  });

  it('keeps profiles inside the window', () => {
    const { press } = setup();
    press({ kind: 'profile', name: 'web' });
    mouse('pointermove', -3, 40);
    expect(api.dragOut).not.toHaveBeenCalled();
  });
});

describe('native drags', () => {
  it('turns dropped paths into a local drag', () => {
    const { zone } = setup();
    onNativeDrag({ type: 'enter', paths: ['/home/u/x'], x: 5, y: 5 });
    expect(zone.over).toHaveBeenLastCalledWith(true);
    onNativeDrag({ type: 'drop', paths: ['/home/u/x'], x: 5, y: 5 });
    expect(zone.drop).toHaveBeenCalledWith({ kind: 'files', session: 'local', paths: ['/home/u/x'] });
  });

  it('ignores a drop without files', () => {
    const { zone } = setup();
    onNativeDrag({ type: 'enter', paths: [], x: 5, y: 5 });
    onNativeDrag({ type: 'drop', paths: [], x: 5, y: 5 });
    expect(zone.over).not.toHaveBeenCalled();
    expect(zone.drop).not.toHaveBeenCalled();
  });

  it('takes our own remote files back', () => {
    const { zone, press } = setup();
    press();
    mouse('pointermove', -3, 40);
    onNativeDrag({ type: 'drop', paths: [], x: 5, y: 5 });
    expect(zone.drop).toHaveBeenCalledWith(files);
  });
});
