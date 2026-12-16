import { create } from 'zustand';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { getSystemFonts } from 'tauri-plugin-system-fonts-api';
import { isMac, isTauri } from './platform';

export const CODE_SIZES = [11, 12, 13, 14, 15, 16, 18, 20];
/** Percent. */
export const UI_SIZES = [80, 90, 100, 110, 125, 150, 175, 200];
/** Percent. */
export const GUIDE_SIZES = [90, 100, 110, 125, 150, 175, 200];
export const TAB_SIZES = [2, 4, 8] as const;

export type TabSize = (typeof TAB_SIZES)[number];

export const DEFAULT_CODE_SIZE = 13;
export const DEFAULT_UI_SIZE = 100;
export const DEFAULT_TAB_SIZE: TabSize = 4;

const UI_FONT_KEY = 'diffity-ui-font';
const CODE_FONT_KEY = 'diffity-code-font';
const CODE_SIZE_KEY = 'diffity-code-size';
const UI_SIZE_KEY = 'diffity-ui-size';
const GUIDE_SIZE_KEY = 'diffity-guide-size';
const TAB_SIZE_KEY = 'diffity-tab-size';
const NOWRAP_KEY = 'diffity-nowrap';

interface TypographyState {
  /** null keeps the system font. */
  uiFont: string | null;
  /** null keeps the built-in monospace stack. */
  codeFont: string | null;
  codeSize: number;
  /** Percent. Zooms the whole window; code and the guide are scaled back, so each keeps the size picked for it. */
  uiSize: number;
  /** Percent. null lets the guide grow with the window. */
  guideSize: number | null;
  tabSize: TabSize;
  wrapLines: boolean;
}

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string | null) {
  try {
    if (value === null) {
      localStorage.removeItem(key);
    } else {
      localStorage.setItem(key, value);
    }
  } catch {
    // Still applies for this session.
  }
}

function readNumber(key: string, allowed: readonly number[], fallback: number): number {
  const value = Number(read(key));
  return allowed.includes(value) ? value : fallback;
}

function readState(): TypographyState {
  return {
    uiFont: read(UI_FONT_KEY) || null,
    codeFont: read(CODE_FONT_KEY) || null,
    codeSize: readNumber(CODE_SIZE_KEY, CODE_SIZES, DEFAULT_CODE_SIZE),
    uiSize: readNumber(UI_SIZE_KEY, UI_SIZES, DEFAULT_UI_SIZE),
    guideSize: readNumber(GUIDE_SIZE_KEY, GUIDE_SIZES, 0) || null,
    tabSize: readNumber(TAB_SIZE_KEY, TAB_SIZES, DEFAULT_TAB_SIZE) as TabSize,
    wrapLines: read(NOWRAP_KEY) !== '1',
  };
}

type Sizes = Pick<TypographyState, 'codeSize' | 'uiSize'>;

/** The code size in the zoomed window's pixels: 13px stays 13px on screen at any interface size. */
export function codePixels({ codeSize, uiSize }: Sizes): number {
  return (codeSize * 100) / uiSize;
}

/** Line height that keeps the 13px / 22px rhythm of the default code size, in the zoomed window's pixels. */
export function codeLineHeight({ codeSize, uiSize }: Sizes = useTypography.getState()): number {
  return (Math.round(codeSize * (22 / 13)) * 100) / uiSize;
}

/** The next larger (1) or smaller (-1) interface size, or the same one at either end. */
export function stepUiSize(size: number, offset: 1 | -1): number {
  return UI_SIZES[UI_SIZES.indexOf(size) + offset] ?? size;
}

/** The guide size for a window this many unzoomed pixels wide, so a 4K screen is filled with text that can be read. */
export function autoGuideSize(windowWidth: number): number {
  if (windowWidth >= 3200) {
    return 150;
  }
  if (windowWidth >= 2400) {
    return 125;
  }
  return windowWidth >= 1800 ? 110 : 100;
}

function applyGuideSize({ guideSize, uiSize }: TypographyState) {
  const size = guideSize ?? autoGuideSize((window.innerWidth * uiSize) / 100);
  document.documentElement.style.setProperty('--guide-zoom', String(size / uiSize));
}

function setFont(variable: string, font: string | null, fallback: string) {
  const root = document.documentElement.style;
  if (font === null) {
    root.removeProperty(variable);
    return;
  }
  root.setProperty(variable, `"${font.replace(/"/g, '')}", ${fallback}`);
}

/** Overrides the `--font-*` and `--code-*` tokens in app.css; a cleared setting falls back to them. */
function apply(state: TypographyState) {
  setFont('--font-sans', state.uiFont, 'system-ui, sans-serif');
  setFont('--font-mono', state.codeFont, 'ui-monospace, Menlo, monospace');
  const root = document.documentElement.style;
  root.setProperty('--code-size', `${codePixels(state)}px`);
  root.setProperty('--code-line', `${codeLineHeight(state)}px`);
  applyGuideSize(state);
  root.setProperty('--tab-size', String(state.tabSize));
  document.documentElement.toggleAttribute('data-nowrap', !state.wrapLines);
  applyUiSize(state.uiSize);
}

let appliedUiSize = DEFAULT_UI_SIZE;

/** The webview's own zoom, so menus and anything else placed by coordinates stay where they belong. */
function applyUiSize(uiSize: number) {
  if (!isTauri || uiSize === appliedUiSize) {
    return;
  }
  appliedUiSize = uiSize;
  const root = document.documentElement;
  root.style.setProperty('--ui-zoom', String(uiSize / 100));
  // macOS draws its traffic lights at a fixed size over the title bar, which keeps its own.
  root.toggleAttribute('data-fixed-title-bar', isMac);
  void getCurrentWebview().setZoom(uiSize / 100);
}

export const useTypography = create<TypographyState>(() => readState());

function update(next: Partial<TypographyState>) {
  useTypography.setState(next);
  apply(useTypography.getState());
}

export function setUiFont(uiFont: string | null) {
  write(UI_FONT_KEY, uiFont);
  update({ uiFont });
}

export function setCodeFont(codeFont: string | null) {
  write(CODE_FONT_KEY, codeFont);
  update({ codeFont });
}

export function setCodeSize(codeSize: number) {
  write(CODE_SIZE_KEY, codeSize === DEFAULT_CODE_SIZE ? null : String(codeSize));
  update({ codeSize });
}

export function setUiSize(uiSize: number) {
  write(UI_SIZE_KEY, uiSize === DEFAULT_UI_SIZE ? null : String(uiSize));
  update({ uiSize });
}

export function setGuideSize(guideSize: number | null) {
  write(GUIDE_SIZE_KEY, guideSize === null ? null : String(guideSize));
  update({ guideSize });
}

/** Always stored, so a later change of the default never moves a width someone picked. */
export function setTabSize(tabSize: TabSize) {
  write(TAB_SIZE_KEY, String(tabSize));
  update({ tabSize });
}

export function setWrapLines(wrapLines: boolean) {
  write(NOWRAP_KEY, wrapLines ? null : '1');
  update({ wrapLines });
}

export interface InstalledFonts {
  all: string[];
  monospaced: string[];
}

/** Installed font families, by name. Empty outside the app. */
export async function installedFonts(): Promise<InstalledFonts> {
  if (!isTauri) {
    return { all: [], monospaced: [] };
  }
  const fonts = await getSystemFonts();
  const names = (list: typeof fonts) => Array.from(new Set(list.map((font) => font.name))).sort((a, b) => a.localeCompare(b));
  return { all: names(fonts), monospaced: names(fonts.filter((font) => font.monospaced)) };
}

const KEYS = [UI_FONT_KEY, CODE_FONT_KEY, CODE_SIZE_KEY, UI_SIZE_KEY, GUIDE_SIZE_KEY, TAB_SIZE_KEY, NOWRAP_KEY];

if (typeof window !== 'undefined') {
  apply(useTypography.getState());
  // Also runs once a new zoom has taken effect, which changes `innerWidth`.
  window.addEventListener('resize', () => applyGuideSize(useTypography.getState()));
  window.addEventListener('storage', (event) => {
    if (!event.key || !KEYS.includes(event.key)) {
      return;
    }
    const next = readState();
    apply(next);
    useTypography.setState(next);
  });
}
