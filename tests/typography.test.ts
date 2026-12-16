import { describe, expect, it } from 'vitest';
import { autoGuideSize, codeLineHeight, codePixels, GUIDE_SIZES, stepUiSize, UI_SIZES } from '../src/lib/typography';

describe('code size in a zoomed window', () => {
  it('keeps the 13px / 22px default as it is', () => {
    expect(codePixels({ codeSize: 13, uiSize: 100 })).toBe(13);
    expect(codeLineHeight({ codeSize: 13, uiSize: 100 })).toBe(22);
  });

  it('is the same on screen at every interface size', () => {
    for (const uiSize of UI_SIZES) {
      expect((codePixels({ codeSize: 14, uiSize }) * uiSize) / 100).toBeCloseTo(14);
      expect((codeLineHeight({ codeSize: 14, uiSize }) * uiSize) / 100).toBeCloseTo(24);
    }
  });
});

describe('stepUiSize', () => {
  it('moves one size and stops at the ends', () => {
    expect(stepUiSize(100, 1)).toBe(110);
    expect(stepUiSize(100, -1)).toBe(90);
    expect(stepUiSize(200, 1)).toBe(200);
    expect(stepUiSize(80, -1)).toBe(80);
  });
});

describe('guide sizes', () => {
  it('grow with the window on automatic', () => {
    expect([800, 1280, 1799, 1920, 2560, 3840].map(autoGuideSize)).toEqual([100, 100, 100, 110, 125, 150]);
    expect([800, 1920, 2560, 3840].every((width) => GUIDE_SIZES.includes(autoGuideSize(width)))).toBe(true);
  });

  it('leave 0 free: it stands for automatic', () => {
    expect(GUIDE_SIZES).not.toContain(0);
  });
});
