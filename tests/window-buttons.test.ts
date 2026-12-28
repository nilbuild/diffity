import { describe, expect, it } from 'vitest';
import { parseButtonLayout } from '../src/lib/window-buttons';

describe('parseButtonLayout', () => {
  it('puts the buttons on the right when the desktop says nothing', () => {
    expect(parseButtonLayout('')).toEqual({ start: [], end: ['minimize', 'maximize', 'close'] });
    expect(parseButtonLayout(null)).toEqual({ start: [], end: ['minimize', 'maximize', 'close'] });
  });

  it('follows GNOME and Ubuntu layouts', () => {
    expect(parseButtonLayout('appmenu:close')).toEqual({ start: [], end: ['close'] });
    expect(parseButtonLayout('appmenu:minimize,maximize,close')).toEqual({ start: [], end: ['minimize', 'maximize', 'close'] });
  });

  it('keeps buttons on the left and splits layouts', () => {
    expect(parseButtonLayout('close,minimize,maximize:')).toEqual({ start: ['close', 'minimize', 'maximize'], end: [] });
    expect(parseButtonLayout('close:maximize')).toEqual({ start: ['close'], end: ['maximize'] });
    expect(parseButtonLayout('close,maximize')).toEqual({ start: ['close', 'maximize'], end: [] });
  });

  it('skips what it does not draw and repeats', () => {
    expect(parseButtonLayout('icon,menu:spacer, minimize ,close,close')).toEqual({ start: [], end: ['minimize', 'close'] });
    expect(parseButtonLayout('appmenu:')).toEqual({ start: [], end: [] });
  });
});
